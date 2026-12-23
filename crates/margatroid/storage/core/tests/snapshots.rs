use rusqlite::Connection;
use serde_json::json;
use std::{fs, path::Path};
use storage_core::*;

fn open(dir: &Path) -> Result<AgentStorage, StorageError> {
    open_storage(&dir.join("state.sqlite"), &dir.join("setting.toml"), "")
}

fn db(dir: &Path) -> Connection {
    Connection::open(dir.join("state.sqlite")).unwrap()
}

fn staging(dir: &Path) -> std::path::PathBuf {
    let id: String = db(dir)
        .query_row("SELECT hex(identity) FROM page_pool", [], |row| row.get(0))
        .unwrap();
    dir.join("snapshots").join(format!(".{id}.pending"))
}

fn write(s: &AgentStorage, name: &str, text: &str) {
    with_pages(s, |pages| {
        pages.create_block(name)?;
        let refs = pages
            .save(&serde_json::from_value(json!([{"type":"user","content":text}])).unwrap())?;
        pages.set(name, &refs)
    })
    .unwrap();
}

fn read(s: &AgentStorage, name: &str) -> String {
    read_block_versioned(s, name).unwrap().0[0]["content"]
        .as_str()
        .unwrap()
        .to_owned()
}

#[test]
fn snapshot_copies_only_pointers_restore_renames_all_blocks_and_keeps_pool_and_session() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path().join("snapshots");
    let work = root.join("@.sqlite");
    let s = open(d.path()).unwrap();
    write(&s, "a", "first");
    write(&s, "b", &"b".repeat(1024 * 1024));
    let before = fs::read(&work).unwrap();
    assert!(before.len() < 1024 * 1024);
    snapshot_block(&s, Some("第一版")).unwrap();
    assert_eq!(before, fs::read(root.join("第一版.sqlite")).unwrap());
    write(&s, "a", "second");
    write(&s, "b", "changed");
    write(&s, "later", "new");
    let later = with_pages(&s, |p| p.read("later")).unwrap();
    snapshot_block(&s, None).unwrap();
    write_session_extension(&s, Some("current session")).unwrap();
    let session = read_session_state(&s).unwrap();
    #[cfg(unix)]
    let inode = std::os::unix::fs::MetadataExt::ino(&work.metadata().unwrap());
    restore_block(&s, 1).unwrap();
    #[cfg(unix)]
    assert_eq!(
        inode,
        std::os::unix::fs::MetadataExt::ino(&root.join("snapshot_3.sqlite").metadata().unwrap())
    );
    assert_eq!(before, fs::read(&work).unwrap());
    assert_eq!(read(&s, "a"), "first");
    assert_eq!(read(&s, "b").len(), 1024 * 1024);
    assert_eq!(
        read_block_versioned(&s, "later").unwrap_err().kind,
        StorageErrorKind::BlockMissing
    );
    assert_eq!(with_pages(&s, |p| p.materialize(&later)).unwrap().len(), 1);
    assert_eq!(
        db(d.path())
            .query_row("SELECT count(*) FROM pages", [], |r| r.get::<_, usize>(0))
            .unwrap(),
        5
    );
    let catalog = read_block_snapshots(&s).unwrap();
    assert_eq!(
        catalog["timeline"],
        json!({"snapshot_id":0,"name":"@","file_name":"@.sqlite","upstream_id":1})
    );
    assert_eq!(catalog["snapshots"][0]["name"], "第一版");
    assert_eq!(catalog["snapshots"][1]["upstream_id"], 1);
    assert_eq!(catalog["snapshots"][2]["upstream_id"], 2);
    close_storage(&s).unwrap();
    assert!(snapshot_block(&s, None).is_err());
    assert!(with_pages(&s, |p| p.read("a")).is_err());
    let s = open(d.path()).unwrap();
    assert_eq!(read_session_state(&s).unwrap(), session);
    assert_eq!(read_block_snapshots(&s).unwrap(), catalog);
    restore_block(&s, 3).unwrap();
    assert_eq!(read(&s, "later"), "new");
    assert_eq!(
        read_block_snapshots(&s).unwrap()["snapshots"][3]["upstream_id"],
        1
    );
}

#[test]
fn invalid_names_ids_and_unregistered_destinations_do_not_consume_ids() {
    let d = tempfile::tempdir().unwrap();
    let s = open(d.path()).unwrap();
    for name in [
        "",
        "@",
        ".",
        "..",
        "a/b",
        "a\\b",
        "../escape",
        "/tmp/out",
        "a\0b",
        "a\nb",
    ] {
        assert_eq!(
            snapshot_block(&s, Some(name)).unwrap_err().kind,
            StorageErrorKind::InvalidRequest
        );
    }
    for id in [0, 1, u64::MAX] {
        assert!(restore_block(&s, id).is_err());
    }
    snapshot_block(&s, Some("snapshot_2")).unwrap();
    assert!(snapshot_block(&s, Some("snapshot_2")).is_err());
    snapshot_block(&s, None).unwrap();
    let path = d.path().join("snapshots/snapshot_3.sqlite");
    fs::write(&path, "unregistered").unwrap();
    assert!(restore_block(&s, 1).is_err());
    assert_eq!(fs::read_to_string(&path).unwrap(), "unregistered");
    assert_eq!(
        read_block_snapshots(&s).unwrap()["snapshots"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert!(s.is_open());
}

#[test]
fn restore_resumes_one_intent_before_rename_after_rename_mid_copy_and_after_publication() {
    for stage in 0..4 {
        let d = tempfile::tempdir().unwrap();
        let s = open(d.path()).unwrap();
        write(&s, "a", "target");
        snapshot_block(&s, Some("saved")).unwrap();
        write(&s, "a", "archived");
        close_storage(&s).unwrap();
        let root = d.path().join("snapshots");
        let work = root.join("@.sqlite");
        db(d.path())
            .execute_batch("INSERT INTO snapshot_intent VALUES(1,2,'archive',1)")
            .unwrap();
        if stage >= 1 {
            fs::rename(&work, root.join("archive.sqlite")).unwrap();
        }
        if stage == 2 {
            fs::write(staging(d.path()), b"partial").unwrap();
        }
        if stage == 3 {
            fs::copy(root.join("saved.sqlite"), &work).unwrap();
        }
        let s = open(d.path()).unwrap();
        assert_eq!(read(&s, "a"), "target");
        assert_eq!(
            read_block_snapshots(&s).unwrap()["snapshots"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        restore_block(&s, 2).unwrap();
        assert_eq!(read(&s, "a"), "archived");
        assert!(!staging(d.path()).exists());
    }
}

#[test]
fn bootstrap_recovery_reuses_pool_identity_and_only_rebuilds_its_own_pending_file() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path().join("snapshots");
    fs::write(&root, b"not a directory").unwrap();
    assert!(open(d.path()).is_err());
    assert_eq!(fs::read(&root).unwrap(), b"not a directory");
    fs::remove_file(&root).unwrap();
    fs::create_dir(&root).unwrap();
    let owned = staging(d.path());
    fs::write(&owned, b"partial").unwrap();
    let foreign = root.join(".foreign.pending");
    fs::write(&foreign, b"external").unwrap();
    let s = open(d.path()).unwrap();
    assert_eq!(staging(d.path()), owned);
    assert!(!owned.exists());
    assert_eq!(fs::read(foreign).unwrap(), b"external");
    assert_eq!(read_block_snapshots(&s).unwrap()["snapshots"], json!([]));
}

#[test]
fn failed_catalog_commit_retires_clones_and_replays_without_extra_archive() {
    for restoring in [false, true] {
        let d = tempfile::tempdir().unwrap();
        let s = open(d.path()).unwrap();
        write(&s, "a", "one");
        snapshot_block(&s, None).unwrap();
        write(&s, "a", "two");
        let other = s.clone();
        let conn = db(d.path());
        conn.execute_batch("CREATE TRIGGER fail BEFORE INSERT ON block_snapshots BEGIN SELECT RAISE(ABORT,'fail'); END;").unwrap();
        assert!(if restoring {
            restore_block(&s, 1)
        } else {
            snapshot_block(&s, None)
        }
        .is_err());
        assert!(!other.is_open());
        assert!(read_block_versioned(&other, "a").is_err());
        close_storage(&s).unwrap();
        conn.execute_batch("DROP TRIGGER fail").unwrap();
        let s = open(d.path()).unwrap();
        assert_eq!(read(&s, "a"), if restoring { "one" } else { "two" });
        assert_eq!(
            read_block_snapshots(&s).unwrap()["snapshots"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        assert_eq!(
            conn.query_row("SELECT count(*) FROM snapshot_intent", [], |r| r
                .get::<_, usize>(0))
                .unwrap(),
            0
        );
    }
}

#[test]
fn missing_corrupt_or_foreign_pointer_database_is_not_recreated() {
    for mode in 0..4 {
        let d = tempfile::tempdir().unwrap();
        let s = open(d.path()).unwrap();
        write(&s, "a", "one");
        snapshot_block(&s, None).unwrap();
        close_storage(&s).unwrap();
        let path = d.path().join("snapshots/@.sqlite");
        match mode {
            0 => fs::remove_file(&path).unwrap(),
            1 => Connection::open(&path)
                .unwrap()
                .execute_batch("UPDATE block_1 SET page_id=999")
                .unwrap(),
            2 => Connection::open(&path)
                .unwrap()
                .execute_batch("UPDATE page_pool SET identity=randomblob(16)")
                .unwrap(),
            _ => Connection::open(d.path().join("snapshots/snapshot_1.sqlite"))
                .unwrap()
                .execute_batch("CREATE TABLE messages(old TEXT)")
                .unwrap(),
        }
        let before = fs::read(&path).ok();
        assert!(open(d.path()).is_err());
        assert_eq!(before, fs::read(&path).ok());
    }
}

#[cfg(unix)]
#[test]
fn symlinks_hardlinks_and_unsafe_sidecars_are_rejected() {
    use std::os::unix::fs::symlink;
    let d = tempfile::tempdir().unwrap();
    let root = d.path().join("snapshots");
    let victim = d.path().join("untouched");
    fs::write(&victim, "external").unwrap();
    let s = open(d.path()).unwrap();
    symlink(&victim, root.join("bad.sqlite")).unwrap();
    fs::hard_link(&victim, root.join("linked.sqlite")).unwrap();
    symlink(&victim, root.join("unsafe.sqlite-journal")).unwrap();
    for name in ["bad", "linked", "unsafe"] {
        assert!(snapshot_block(&s, Some(name)).is_err());
    }
    close_storage(&s).unwrap();
    fs::rename(&root, d.path().join("real")).unwrap();
    symlink(d.path().join("real"), &root).unwrap();
    assert!(open(d.path()).is_err());
    assert_eq!(fs::read_to_string(&victim).unwrap(), "external");
}
