//! A trusted workspace owns preparation. The editor owns the debug transport and process group.
use super::*;
use std::{collections::BTreeMap, io::Write, os::unix::fs::MetadataExt, path::Component};
use toml_edit::{DocumentMut, Item, Table, TableLike};

const CONFIG: &str = "Warudoo.toml";
const MAX_CONFIG: u64 = 256 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Profile {
    pub id: String,
    pub name: String,
    pub prepare: Vec<String>,
    pub entry: String,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
}

impl Profile {
    pub fn describe(&self) -> String {
        format!(
            "Prepare: {:?}\nLaunch: {:?} {:?}\nEnvironment: {:?}\nThe launcher or its child must connect to SEKAIO_DEBUG_SOCKET.",
            self.prepare,
            self.entry,
            self.args,
            self.env.keys().collect::<Vec<_>>()
        )
    }
    pub(super) fn configure(&self, cmd: &mut Command, root: &Path) {
        cmd.args(&self.args);
        for (key, value) in &self.env {
            cmd.env(key, value.replace("{workspace}", &root.to_string_lossy()));
        }
    }
}
fn strings(item: Option<&Item>, field: &str) -> Result<Vec<String>, String> {
    let Some(item) = item else { return Ok(vec![]) };
    item.as_array()
        .ok_or_else(|| format!("expected {field} array"))?
        .iter()
        .map(|x| {
            x.as_str()
                .filter(|s| !s.contains('\0'))
                .map(String::from)
                .ok_or_else(|| format!("invalid {field} argument"))
        })
        .collect()
}
fn identifier(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
}
fn parse(text: &str) -> Result<Vec<Profile>, String> {
    let doc = text
        .parse::<DocumentMut>()
        .map_err(|e| e.message().to_string())?;
    if doc.iter().any(|(k, _)| k != "launch") {
        return Err("expected [launch.ID] tables".into());
    }
    let launch = doc
        .get("launch")
        .and_then(Item::as_table)
        .ok_or("expected [launch.ID]")?;
    let mut profiles = vec![];
    for (id, item) in launch.iter() {
        if !identifier(id) || id.starts_with('-') {
            return Err("invalid profile ID".into());
        }
        let fields = item.as_table().ok_or("expected profile table")?;
        for (key, _) in fields.iter() {
            if !matches!(key, "name" | "prepare" | "entry" | "args" | "env") {
                return Err(format!("unknown launch.{id}.{key}"));
            }
        }
        let name = match fields.get("name") {
            Some(v) => v
                .as_str()
                .filter(|s| !s.trim().is_empty() && !s.chars().any(char::is_control))
                .ok_or("invalid profile name")?,
            None => id,
        };
        let entry = fields
            .get("entry")
            .and_then(Item::as_str)
            .ok_or_else(|| format!("missing launch.{id}.entry"))?;
        if entry.trim().is_empty()
            || entry.chars().any(char::is_control)
            || Path::new(entry)
                .components()
                .any(|c| !matches!(c, Component::Normal(_)))
        {
            return Err(format!(
                "launch.{id}.entry must be workspace-relative without parent traversal"
            ));
        }
        let prepare = strings(fields.get("prepare"), "prepare")?;
        if fields.contains_key("prepare") && prepare.first().is_none_or(|s| s.trim().is_empty()) {
            return Err("expected preparation executable".into());
        }
        let args = strings(fields.get("args"), "args")?;
        let mut env = BTreeMap::new();
        if let Some(values) = fields.get("env") {
            for (k, v) in values.as_table_like().ok_or("expected env table")?.iter() {
                if !identifier(k) || k == SOCKET {
                    return Err(format!("invalid or reserved environment key {k:?}"));
                }
                env.insert(
                    k.to_owned(),
                    v.as_str()
                        .filter(|s| !s.contains('\0'))
                        .ok_or("expected string environment value")?
                        .to_owned(),
                );
            }
        }
        profiles.push(Profile {
            id: id.into(),
            name: name.into(),
            prepare,
            entry: entry.into(),
            args,
            env,
        });
    }
    Ok(profiles)
}
fn config(root: &Path) -> Result<Option<fs::File>, String> {
    use rustix::fs::{Mode, OFlags, open};
    if !root.symlink_metadata().map_err(io_error)?.is_dir() {
        return Err("Expected a non-symlink workspace directory".into());
    }
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK;
    let file = match open(root.join(CONFIG), flags, Mode::empty()) {
        Ok(fd) => fs::File::from(fd),
        Err(rustix::io::Errno::NOENT) => return Ok(None),
        Err(e) => return Err(e.to_string()),
    };
    let info = file.metadata().map_err(io_error)?;
    if !info.is_file() || info.len() > MAX_CONFIG {
        return Err("expected a regular profile file up to 256 KiB".into());
    }
    Ok(Some(file))
}

fn io_error(e: io::Error) -> String {
    format!("{CONFIG}: {e}")
}

fn read_config(file: &fs::File) -> Result<String, String> {
    let text = io::read_to_string(file.take(MAX_CONFIG + 1)).map_err(io_error)?;
    if text.len() as u64 > MAX_CONFIG {
        return Err("Profile file exceeds 256 KiB".into());
    }
    Ok(text)
}

pub(crate) fn load(root: &Path) -> Result<Vec<Profile>, String> {
    Ok(ProfileStore::load(root)?.profiles)
}

/// A review snapshot, not a live view. Reload after every successful edit.
pub struct ProfileStore {
    pub profiles: Vec<Profile>,
    root: PathBuf,
    snapshot: Option<String>,
}

impl ProfileStore {
    pub fn load(root: &Path) -> Result<Self, String> {
        let snapshot = config(root)?.as_ref().map(read_config).transpose()?;
        let profiles = snapshot
            .as_deref()
            .map(parse)
            .transpose()?
            .unwrap_or_default();
        Ok(Self {
            root: root.to_owned(),
            snapshot,
            profiles,
        })
    }

    fn document(&self) -> Result<DocumentMut, String> {
        if let Some(text) = &self.snapshot {
            return text
                .parse::<DocumentMut>()
                .map_err(|e| e.message().to_string());
        }
        let mut doc = DocumentMut::new();
        let mut launch = Table::new();
        launch.set_implicit(true);
        doc["launch"] = Item::Table(launch);
        Ok(doc)
    }

    pub fn save(
        &self,
        original: Option<&str>,
        profile: &Profile,
        make_default: bool,
    ) -> Result<(), String> {
        let mut doc = self.document()?;
        // The snapshot was already checked by parse; never trust the mutable UI list.
        let launch = doc["launch"].as_table_mut().unwrap();
        let id = profile.id.as_str();
        if original != Some(id) && launch.contains_key(id) {
            return Err(format!("Profile {id} already exists"));
        }
        let mut order: Vec<_> = launch.iter().map(|(k, _)| k.to_owned()).collect();
        if let Some(old) = original {
            let index = order
                .iter()
                .position(|k| k == old)
                .ok_or("Unknown launch profile")?;
            if old != id {
                let item = launch.remove(old).unwrap();
                launch.insert(id, item);
                order[index] = id.to_owned();
            }
        } else {
            launch.insert(id, Item::Table(Table::new()));
            order.push(id.to_owned());
        }
        let fields = launch[id].as_table_mut().unwrap();
        let name = if profile.name.is_empty() {
            id
        } else {
            &profile.name
        };
        if name != id || fields.contains_key("name") {
            set_string(fields, "name", name);
        }
        set_string(fields, "entry", &profile.entry);
        set_array(fields, "prepare", &profile.prepare);
        set_array(fields, "args", &profile.args);
        if !profile.env.is_empty() || fields.contains_key("env") {
            let env = fields
                .entry("env")
                .or_insert(Item::Table(Table::new()))
                .as_table_like_mut()
                .unwrap();
            let removed: Vec<_> = env
                .iter()
                .filter(|(key, _)| !profile.env.contains_key(*key))
                .map(|(key, _)| key.to_owned())
                .collect();
            for key in removed {
                env.remove(&key);
            }
            for (key, value) in &profile.env {
                set_string(env, key, value);
            }
        }

        if make_default {
            let index = order.iter().position(|k| k == id).unwrap();
            order[..=index].rotate_right(1);
        }
        // toml_edit writes headers by source position, not insertion order.
        // A renamed table keeps its position. Move only the selected headers,
        // leaving all other sections (including interleaved env tables) alone.
        if make_default || original.is_none() {
            let position = if make_default { 0 } else { usize::MAX };
            fields.set_position(position);
            if let Some(env) = fields.get_mut("env").and_then(Item::as_table_mut) {
                env.set_position(position);
            }
        }
        let text = doc.to_string();
        let parsed = parse(&text)?;
        if !parsed.iter().map(|p| &p.id).eq(order.iter()) {
            return Err("Cannot preserve launch profile order".into());
        }
        self.persist(&text)
    }

    pub fn delete(&self, id: &str) -> Result<(), String> {
        let mut doc = self.document()?;
        let launch = doc["launch"].as_table_mut().unwrap();
        launch.remove(id).ok_or("Unknown launch profile")?;
        if launch.is_empty() {
            launch.set_implicit(false);
        }
        let text = doc.to_string();
        parse(&text)?;
        self.persist(&text)
    }

    fn persist(&self, text: &str) -> Result<(), String> {
        if text.len() as u64 > MAX_CONFIG {
            return Err("Profile file exceeds 256 KiB".into());
        }
        let path = self.root.join(CONFIG);
        let existing = config(&self.root)?;
        let mut temp = tempfile::NamedTempFile::new_in(&self.root).map_err(io_error)?;
        temp.write_all(text.as_bytes()).map_err(io_error)?;
        temp.as_file().sync_all().map_err(io_error)?;
        let Some(snapshot) = &self.snapshot else {
            temp.persist_noclobber(path)
                .map_err(|e| io_error(e.error))?;
            return Ok(());
        };
        // Share the running profile's advisory lock. Check both contents and
        // identity after locking in case another editor replaced the inode.
        let changed = "Warudoo.toml changed; reload before editing";
        let lock = existing.ok_or(changed)?;
        lock.try_lock()
            .map_err(|e| format!("Cannot lock {CONFIG}: {e}"))?;
        let meta = lock.metadata().map_err(io_error)?;
        temp.as_file()
            .set_permissions(meta.permissions())
            .map_err(io_error)?;
        if read_config(&lock)? != *snapshot {
            return Err(changed.into());
        }
        let current = path.symlink_metadata().map_err(io_error)?;
        if (meta.dev(), meta.ino()) != (current.dev(), current.ino()) {
            return Err(changed.into());
        }
        temp.persist(path).map_err(|e| io_error(e.error))?;
        Ok(())
    }
}

// Edit existing values in place: replacing the item would discard key and
// value decoration, including leading and end-of-line comments.
fn set_string(table: &mut dyn TableLike, key: &str, text: &str) {
    if let Some(old) = table.get_mut(key).and_then(Item::as_value_mut) {
        if old.as_str() != Some(text) {
            let mut value = Value::from(text);
            *value.decor_mut() = old.decor().clone();
            *old = value;
        }
    } else {
        table.insert(key, toml_edit::value(text));
    }
}

fn set_array(fields: &mut Table, key: &str, values: &[String]) {
    if values.is_empty() && key == "prepare" {
        fields.remove(key);
    } else if let Some(array) = fields.get_mut(key).and_then(Item::as_array_mut) {
        while array.len() > values.len() {
            array.remove(array.len() - 1);
        }
        for (i, value) in values.iter().enumerate() {
            if i == array.len() {
                array.push(value.as_str());
            } else if array.get(i).and_then(Value::as_str) != Some(value) {
                array.replace(i, value.as_str());
            }
        }
    } else if !values.is_empty() {
        fields.insert(
            key,
            toml_edit::value(values.iter().map(String::as_str).collect::<Array>()),
        );
    }
}

/// Call only after confirming the exact profile on a trusted workspace.
pub fn build_profile(w: &Workspace, p: &Profile, cancel: &AtomicBool) -> Result<Launch, String> {
    let root = &w.root;
    let lock = config(root)?.ok_or("Warudoo.toml removed; reload workspace")?;
    lock.try_lock()
        .map_err(|e| format!("Cannot lock Warudoo.toml; is another profile running? {e}"))?;
    let fresh = || -> Result<(), String> {
        if !load(root)?.contains(p) {
            return Err("Launch profile changed; reload and confirm again".into());
        }
        if cancel.load(Ordering::Acquire) {
            return Err("Build cancelled".into());
        }
        Ok(())
    };
    fresh()?;
    if let Some((program, args)) = p.prepare.split_first() {
        let mut cmd = Command::new(program);
        cmd.args(args)
            .current_dir(root)
            .stdin(Stdio::null())
            .env_remove(SOCKET);
        let mut output = Vec::new();
        let (status, err) = run(&mut cmd, cancel, |line| {
            output.extend_from_slice(line);
            output.drain(..output.len().saturating_sub(4096));
        })
        .map_err(|e| format!("Profile preparation failed: {e}"))?;
        if !status.success() {
            return Err(format!(
                "Profile preparation failed ({status}): {}{}",
                String::from_utf8_lossy(&output),
                String::from_utf8_lossy(&err)
            ));
        }
        fresh()?;
    }
    let path = root.join(&p.entry);
    executable(&path)?;
    if path.canonicalize().map_err(|e| e.to_string())? != path {
        return Err("Expected a non-symlink workspace executable".into());
    }
    Ok(Launch {
        root: root.clone(),
        executable: path,
        host: None,
        profile: Some((p.clone(), lock)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_unsafe_or_ambiguous_settings() {
        for entry in ["/bin/tool", "../tool", "a/../tool", ""] {
            assert!(parse(&format!("[launch.demo]\nentry='{entry}'")).is_err());
        }
        for field in [
            "env={SEKAIO_DEBUG_SOCKET='override'}",
            "prepare='shell'",
            "prepare=[]",
            "command='x'",
            "args=[42]",
            "env={KEY=5}",
        ] {
            assert!(parse(&format!("[launch.demo]\nentry='tool'\n{field}")).is_err());
        }
        let dir = tempfile::tempdir().unwrap();
        assert!(load(dir.path()).unwrap().is_empty());
        std::os::unix::fs::symlink("missing", dir.path().join(CONFIG)).unwrap();
        assert!(load(dir.path()).is_err());
    }

    fn sample(id: &str) -> Profile {
        Profile {
            id: id.into(),
            name: id.into(),
            entry: "target/not-built".into(),
            prepare: vec!["touch".into(), "ran".into()],
            args: vec!["two words".into(), "".into()],
            env: BTreeMap::from([("DATA".into(), "{workspace}/data".into())]),
        }
    }

    #[test]
    fn crud_default_and_last_delete_without_execution() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let store = || ProfileStore::load(root).unwrap();
        let mut a = sample("a");
        let b = sample("b");
        store().save(None, &a, false).unwrap();
        store().save(None, &b, false).unwrap();
        assert_eq!(store().profiles, [a.clone(), b.clone()]);
        a.id = "renamed".into();
        a.prepare.clear();
        a.args.clear();
        a.env.clear();
        store().save(Some("a"), &a, false).unwrap();
        assert_eq!(store().profiles, [a.clone(), b.clone()]);
        store().save(Some("b"), &b, true).unwrap();
        assert_eq!(store().profiles, [b.clone(), a.clone()]);
        store().save(None, &sample("new"), true).unwrap();
        assert_eq!(store().profiles, [sample("new"), b, a]);
        for id in ["new", "b", "renamed"] {
            store().delete(id).unwrap();
        }
        assert!(
            parse(&fs::read_to_string(root.join(CONFIG)).unwrap())
                .unwrap()
                .is_empty()
        );
        assert!(!root.join("ran").exists());
    }

    #[test]
    fn comments_survive_rename_edit_and_reorder() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(CONFIG);
        let untouched = "# keep\n[launch.first]\nentry = 'original' # first\nenv={A='1'}\n";
        let edited = r#"
# second
[launch.old] # heading
# user name
name = 'old' # name
entry='old' # entry
prepare=['make'] # prepare
args = [
    'before', # item
] # arguments
[launch.old.env] # environment
DATA = 'before' # value
# end
"#;
        fs::write(&path, format!("{untouched}{edited}")).unwrap();
        let store = ProfileStore::load(dir.path()).unwrap();
        let mut profile = sample("other");
        profile.args.truncate(1);
        store.save(Some("old"), &profile, true).unwrap();
        let saved = fs::read_to_string(&path).unwrap();
        assert!(saved.contains(untouched), "{saved}");
        for comment in edited.lines().filter_map(|line| line.split_once('#')) {
            assert!(saved.contains(&format!("#{}", comment.1)), "{saved}");
        }
        assert_eq!(load(dir.path()).unwrap()[0], profile);
        let store = ProfileStore::load(dir.path()).unwrap();
        let mut first = store.profiles[1].clone();
        first.env.insert("A".into(), "updated".into());
        store.save(Some("first"), &first, false).unwrap();
        assert_eq!(load(dir.path()).unwrap()[1], first);
    }

    #[test]
    fn invalid_edits_and_conflicts_do_not_write() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(CONFIG);
        let text = "[launch.one]\nentry='one'\n[launch.two]\nentry='two'\n";
        fs::write(&path, text).unwrap();
        let store = ProfileStore::load(dir.path()).unwrap();
        assert!(store.delete("missing").is_err());
        assert!(store.save(Some("missing"), &sample("x"), false).is_err());
        assert!(store.save(None, &sample("one"), false).is_err());
        assert!(store.save(Some("one"), &sample("two"), false).is_err());
        let invalid = |p| assert!(store.save(None, &p, false).is_err(), "{p:?}");
        for id in ["", "a.b", "-bad", "a b"] {
            invalid(sample(id));
        }
        for entry in ["", "  ", "/tool", "a/../b", "a\nb"] {
            invalid(Profile {
                entry: entry.into(),
                ..sample("x")
            });
        }
        invalid(Profile {
            name: "\t".into(),
            ..sample("x")
        });
        invalid(Profile {
            args: vec!["\0".into()],
            ..sample("x")
        });
        invalid(Profile {
            prepare: vec![String::new()],
            ..sample("x")
        });
        for (k, v) in [(SOCKET, "x"), ("BAD=KEY", "x"), ("ENV", "\0")] {
            invalid(Profile {
                env: BTreeMap::from([(k.into(), v.into())]),
                ..sample("x")
            });
        }
        assert_eq!(fs::read_to_string(path).unwrap(), text);
    }

    #[test]
    fn invalid_and_oversized_configs_are_not_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(CONFIG);
        for text in [
            "[launch.a]\nentry=42".to_owned(),
            "#".repeat(MAX_CONFIG as usize + 1),
        ] {
            fs::write(&path, &text).unwrap();
            assert!(ProfileStore::load(dir.path()).is_err());
            assert_eq!(fs::read_to_string(&path).unwrap(), text);
        }
        fs::write(&path, "[launch]\n").unwrap();
        let store = ProfileStore::load(dir.path()).unwrap();
        let mut profile = sample("large");
        profile.args.push("a".repeat(MAX_CONFIG as usize));
        assert!(store.save(None, &profile, false).is_err());
        assert_eq!(fs::read_to_string(path).unwrap(), "[launch]\n");
    }

    #[test]
    fn stale_locked_or_linked_config_cannot_be_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let path = root.join(CONFIG);
        let empty = ProfileStore::load(root).unwrap();
        let text = "[launch.a]\nentry='tool'\n";
        fs::write(&path, text).unwrap();
        assert!(empty.save(None, &sample("a"), false).is_err());
        let store = ProfileStore::load(root).unwrap();
        let locked = fs::File::open(&path).unwrap();
        locked.try_lock().unwrap();
        assert!(store.delete("a").is_err());
        drop(locked);
        let changed = format!("{text}# new comment\n");
        fs::write(&path, &changed).unwrap();
        assert!(store.save(Some("a"), &sample("a"), false).is_err());
        assert!(store.delete("a").is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), changed);
        fs::remove_file(&path).unwrap();
        assert!(store.delete("a").is_err());
        let target = root.join("other");
        fs::write(&target, text).unwrap();
        std::os::unix::fs::symlink(&target, &path).unwrap();
        assert!(store.delete("a").is_err());
        assert!(path.is_symlink());
        assert_eq!(fs::read_to_string(target).unwrap(), text);
    }
}
