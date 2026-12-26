//! MGA v1: one zstd frame, containing a strictly framed GNU tar stream.
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{self, BufRead, BufReader, BufWriter, Read, Seek, Write},
    path::{Path, PathBuf},
};
use tar::{EntryType, Header};

pub(crate) const MAX_UPLOAD: u64 = 1024 * 1024 * 1024;
const MAX_TOTAL: u64 = 4 * MAX_UPLOAD;
const MAX_FILES: usize = 8192;
const MANIFEST: &str = "manifest.json";
const STATE: &str = "state.sqlite";
const WORK: &str = "snapshots/@.sqlite";
const CHECKS: &str = "checksums.json";
const LONG: &str = "././@LongLink";
const ZERO: [u8; 512] = [0; 512];

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "invalid or oversized MGA package",
    )
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    format: String,
    version: u32,
    driver: String,
}

#[derive(Default)]
struct Inventory {
    total: u64,
    hashes: BTreeMap<String, String>,
}

impl Inventory {
    fn check(&mut self, name: &str, size: u64) -> io::Result<()> {
        let limit = match name {
            MANIFEST => 64 * 1024,
            "setting.toml" => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "package contains source settings; re-export with the updated server",
                ));
            }
            STATE | WORK => 2 * MAX_UPLOAD,
            _ => {
                let stem = name
                    .strip_prefix("snapshots/")
                    .and_then(|s| s.strip_suffix(".sqlite"))
                    .ok_or_else(invalid)?;
                if stem.is_empty()
                    || stem.len() > 200
                    || stem.starts_with('.')
                    || stem.ends_with('.')
                    || !stem
                        .chars()
                        .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.'))
                {
                    return Err(invalid());
                }
                2 * MAX_UPLOAD
            }
        };
        if size > limit
            || size > MAX_TOTAL - self.total
            || self.hashes.len() >= MAX_FILES
            || self.hashes.contains_key(name)
        {
            return Err(invalid());
        }
        self.total += size;
        Ok(())
    }

    fn checksums(&self) -> io::Result<Vec<u8>> {
        if ![MANIFEST, STATE, WORK]
            .iter()
            .all(|name| self.hashes.contains_key(*name))
        {
            return Err(invalid());
        }
        Ok(serde_json::to_vec(&self.hashes)?)
    }
}

// Rebuild headers on input rather than letting an archive reader silently apply
// PAX overrides, skip padding or accept EOF in place of the tar terminator.
fn header(name: &str, size: u64, kind: EntryType) -> Header {
    let mut h = Header::new_gnu();
    let len = name.len().min(100);
    h.as_mut_bytes()[..len].copy_from_slice(&name.as_bytes()[..len]);
    h.set_entry_type(kind);
    h.set_mode(0o600);
    h.set_size(size);
    h.set_cksum();
    h
}

fn padding(size: u64) -> usize {
    ((512 - size % 512) % 512) as usize
}

fn transfer(input: &mut impl Read, output: &mut impl Write, size: u64) -> io::Result<String> {
    let mut hash = Sha256::new();
    let mut buf = [0; 64 * 1024];
    let mut left = size;
    while left > 0 {
        let n = left.min(buf.len() as u64) as usize;
        input.read_exact(&mut buf[..n])?;
        hash.update(&buf[..n]);
        output.write_all(&buf[..n])?;
        left -= n as u64;
    }
    Ok(format!("{:x}", hash.finalize()))
}

fn append(out: &mut impl Write, name: &str, size: u64, mut data: impl Read) -> io::Result<String> {
    if name.len() > 100 {
        let len = name.len() as u64 + 1;
        out.write_all(header(LONG, len, EntryType::GNULongName).as_bytes())?;
        out.write_all(name.as_bytes())?;
        out.write_all(&ZERO[..1 + padding(len)])?;
    }
    out.write_all(header(name, size, EntryType::Regular).as_bytes())?;
    let hash = transfer(&mut data, out, size)?;
    out.write_all(&ZERO[..padding(size)])?;
    Ok(hash)
}

struct Limited<'a>(&'a mut File, u64);
impl Write for Limited<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if buf.len() as u64 > self.1 {
            return Err(invalid());
        }
        let n = self.0.write(buf)?;
        self.1 -= n as u64;
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

// All names passed to open_at are single components. Keep the parent pinned
// across the metadata check and open, including for the snapshots directory.
struct Directory {
    path: PathBuf,
    #[cfg(unix)]
    handle: File,
}
impl Directory {
    fn open(path: &Path) -> io::Result<Self> {
        if !path.symlink_metadata()?.is_dir() {
            return Err(invalid());
        }
        #[cfg(unix)]
        use std::os::unix::fs::OpenOptionsExt;
        Ok(Self {
            path: path.to_owned(),
            #[cfg(unix)]
            handle: File::options()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW | libc::O_DIRECTORY)
                .open(path)?,
        })
    }
    #[cfg(unix)]
    fn open_at(&self, name: &str, flags: libc::c_int) -> io::Result<File> {
        use std::os::fd::{AsRawFd, FromRawFd};
        let name = std::ffi::CString::new(name).map_err(|_| invalid())?;
        // The descriptor and C string remain live through openat. A successful
        // call transfers one new descriptor into File.
        let fd = unsafe {
            libc::openat(
                self.handle.as_raw_fd(),
                name.as_ptr(),
                flags | libc::O_CLOEXEC | libc::O_NOFOLLOW,
                0o600 as libc::c_int,
            )
        };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(unsafe { File::from_raw_fd(fd) })
    }
    fn snapshots(&self, create: bool) -> io::Result<Self> {
        let path = self.path.join("snapshots");
        #[cfg(unix)]
        {
            use std::os::fd::AsRawFd;
            // Both arguments remain valid throughout mkdirat.
            if create
                && unsafe { libc::mkdirat(self.handle.as_raw_fd(), c"snapshots".as_ptr(), 0o700) }
                    != 0
            {
                return Err(io::Error::last_os_error());
            }
            Ok(Self {
                path,
                handle: self.open_at("snapshots", libc::O_RDONLY | libc::O_DIRECTORY)?,
            })
        }
        #[cfg(not(unix))]
        {
            if create {
                fs::create_dir(&path)?;
            }
            Self::open(&path)
        }
    }
    fn create(&self, name: &str) -> io::Result<File> {
        #[cfg(unix)]
        return self.open_at(name, libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL);
        #[cfg(not(unix))]
        File::create_new(self.path.join(name))
    }
    fn source(&self, name: &str) -> io::Result<File> {
        let path = self.path.join(name);
        if !path.symlink_metadata()?.is_file() {
            return Err(invalid());
        }
        #[cfg(unix)]
        let file = self.open_at(name, libc::O_RDONLY | libc::O_NONBLOCK)?;
        #[cfg(not(unix))]
        let file = File::open(path)?;
        let meta = file.metadata()?;
        if !meta.is_file() {
            return Err(invalid());
        }
        #[cfg(unix)]
        if std::os::unix::fs::MetadataExt::nlink(&meta) != 1 {
            return Err(invalid());
        }
        Ok(file)
    }
}

pub(crate) fn encode(dir: &Path, driver: &str, output: &mut File) -> Result<(), String> {
    pack(dir, driver, output).map_err(|e| e.to_string())
}

fn pack(dir: &Path, driver: &str, output: &mut File) -> io::Result<()> {
    let root = Directory::open(dir)?;
    let snaps = root.snapshots(false)?;
    if driver.is_empty() || driver.len() > 65536 {
        return Err(invalid());
    }
    let manifest = serde_json::to_vec(&Manifest {
        format: "margatroid-agent".into(),
        version: 1,
        driver: driver.into(),
    })?;
    output.rewind()?;
    output.set_len(0)?;
    let mut out = zstd::stream::Encoder::new(BufWriter::new(Limited(output, MAX_UPLOAD)), 3)?;
    out.include_checksum(true)?;
    let mut inventory = Inventory::default();
    let mut add = |name: &str, size: u64, mut data: &mut dyn Read| -> io::Result<()> {
        inventory.check(name, size)?;
        let hash = append(&mut out, name, size, &mut data)?;
        if data.read(&mut [0])? != 0 {
            return Err(invalid());
        }
        inventory.hashes.insert(name.into(), hash);
        Ok(())
    };
    add(MANIFEST, manifest.len() as u64, &mut manifest.as_slice())?;
    let mut state = root.source(STATE)?;
    add(STATE, state.metadata()?.len(), &mut state)?;
    for item in fs::read_dir(&snaps.path)? {
        let file_name = item?.file_name();
        if Path::new(&file_name).extension() != Some("sqlite".as_ref()) {
            continue;
        }
        let name = file_name.to_str().ok_or_else(invalid)?;
        let mut file = snaps.source(name)?;
        add(
            &format!("snapshots/{name}"),
            file.metadata()?.len(),
            &mut file,
        )?;
    }
    let checks = inventory.checksums()?;
    append(&mut out, CHECKS, checks.len() as u64, checks.as_slice())?;
    out.write_all(&[0; 1024])?;
    out.finish()?.flush()
}

fn expect(input: &mut impl Read, bytes: &[u8]) -> io::Result<()> {
    let mut buf = [0; 4096];
    for chunk in bytes.chunks(buf.len()) {
        input.read_exact(&mut buf[..chunk.len()])?;
        if &buf[..chunk.len()] != chunk {
            return Err(invalid());
        }
    }
    Ok(())
}

fn next_file(input: &mut impl Read) -> io::Result<(String, u64)> {
    let mut h = Header::new_gnu();
    input.read_exact(h.as_mut_bytes())?;
    let name = if h.entry_type() == EntryType::GNULongName {
        let size = h.size()?;
        if !(102..=218).contains(&size)
            || h.as_bytes() != header(LONG, size, EntryType::GNULongName).as_bytes()
        {
            return Err(invalid());
        }
        let mut name = vec![0; size as usize - 1];
        input.read_exact(&mut name)?;
        expect(input, &ZERO[..1 + padding(size)])?;
        input.read_exact(h.as_mut_bytes())?;
        name
    } else {
        h.as_bytes()[..100]
            .split(|b| *b == 0)
            .next()
            .unwrap()
            .to_vec()
    };
    let name = String::from_utf8(name).map_err(|_| invalid())?;
    let size = h.size()?;
    if h.as_bytes() != header(&name, size, EntryType::Regular).as_bytes() {
        return Err(invalid());
    }
    Ok((name, size))
}

pub(crate) fn decode(input: &mut File, dir: &Path) -> Result<String, String> {
    unpack(input, dir).map_err(|e| e.to_string())
}

fn unpack(input: &mut File, dir: &Path) -> io::Result<String> {
    if input.metadata()?.len() > MAX_UPLOAD {
        return Err(invalid());
    }
    input.rewind()?;
    let mut stream = zstd::stream::Decoder::with_buffer(BufReader::new(input))?.single_frame();
    stream.window_log_max(24)?;
    let root = Directory::open(dir)?;
    let snaps = root.snapshots(true)?;
    let mut inventory = Inventory::default();
    let mut driver = None;
    loop {
        let (name, size) = next_file(&mut stream)?;
        if name == CHECKS {
            // Require the exact canonical map, including the manifest digest.
            let checks = inventory.checksums()?;
            if size != checks.len() as u64 {
                return Err(invalid());
            }
            expect(&mut stream, &checks)?;
            expect(&mut stream, &ZERO[..padding(size)])?;
            expect(&mut stream, &[0; 1024])?;
            break;
        }
        inventory.check(&name, size)?;
        let digest = if name == MANIFEST {
            let mut bytes = Vec::with_capacity(size as usize);
            let digest = transfer(&mut stream, &mut bytes, size)?;
            // Serde also accepts structs encoded as positional arrays; v1
            // requires a JSON object with exactly the three named fields.
            if bytes.iter().find(|b| !b.is_ascii_whitespace()) != Some(&b'{') {
                return Err(invalid());
            }
            let meta: Manifest = serde_json::from_slice(&bytes)?;
            if meta.format != "margatroid-agent" || meta.version != 1 || meta.driver.is_empty() {
                return Err(invalid());
            }
            driver = Some(meta.driver);
            digest
        } else {
            let mut file = match name.strip_prefix("snapshots/") {
                Some(base) => snaps.create(base)?,
                None => root.create(&name)?,
            };
            transfer(&mut stream, &mut file, size)?
        };
        inventory.hashes.insert(name, digest);
        expect(&mut stream, &ZERO[..padding(size)])?;
    }
    // Drive the decoder through its frame checksum, then check compressed EOF
    // including bytes already fetched by the underlying buffered reader.
    if stream.read(&mut [0])? != 0 || !stream.finish().fill_buf()?.is_empty() {
        return Err(invalid());
    }
    driver.ok_or_else(invalid)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::{TempDir, tempdir, tempfile};

    const DRIVER: &str = "driver:margatroid/assistant:dev";
    fn source() -> TempDir {
        let dir = tempdir().unwrap();
        fs::create_dir(dir.path().join("snapshots")).unwrap();
        for (path, bytes) in [
            (STATE, "database"),
            (WORK, "timeline"),
            ("setting.toml", "secret"),
            ("other.sqlite", "secret"),
            ("snapshots/@.sqlite-wal", "secret"),
        ] {
            fs::write(dir.path().join(path), bytes).unwrap();
        }
        dir
    }
    fn package(dir: &Path) -> File {
        let mut file = tempfile().unwrap();
        encode(dir, DRIVER, &mut file).unwrap();
        file
    }
    fn reject(bytes: &[u8]) {
        let mut f = tempfile().unwrap();
        f.write_all(bytes).unwrap();
        assert!(decode(&mut f, tempdir().unwrap().path()).is_err());
    }
    fn reject_tar(bytes: &[u8]) {
        reject(&zstd::encode_all(bytes, 1).unwrap());
    }

    #[test]
    fn roundtrip_only_storage_and_driver_metadata() {
        let src = source();
        let long = format!("snapshots/{}.sqlite", "版".repeat(66));
        let data = vec![7; 150_000];
        fs::write(src.path().join(&long), &data).unwrap();
        let mut file = package(src.path());
        let dest = tempdir().unwrap();
        assert_eq!(decode(&mut file, dest.path()).unwrap(), DRIVER);
        for name in [STATE, WORK, &long] {
            assert_eq!(
                fs::read(src.path().join(name)).unwrap(),
                fs::read(dest.path().join(name)).unwrap()
            );
        }
        assert!(!dest.path().join("setting.toml").exists());
        assert_eq!(fs::read_dir(dest.path()).unwrap().count(), 2);
        file.rewind().unwrap();
        let mut archive = tar::Archive::new(zstd::Decoder::new(file).unwrap());
        let mut entries = BTreeMap::new();
        for entry in archive.entries().unwrap() {
            let mut entry = entry.unwrap();
            let name = entry.path().unwrap().to_str().unwrap().to_owned();
            let mut bytes = Vec::new();
            entry.read_to_end(&mut bytes).unwrap();
            assert!(entries.insert(name, bytes).is_none());
        }
        assert_eq!(entries.len(), 5);
        assert!(!entries.contains_key("setting.toml"));
        assert_eq!(entries[&long], data);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&entries[MANIFEST]).unwrap(),
            serde_json::json!({"format":"margatroid-agent","version":1,"driver":DRIVER})
        );
        let checks = entries.remove(CHECKS).unwrap();
        let hashes: BTreeMap<String, String> = serde_json::from_slice(&checks).unwrap();
        assert_eq!(hashes.len(), entries.len());
        for (name, data) in entries {
            assert_eq!(hashes[&name], format!("{:x}", Sha256::digest(data)));
        }
    }

    #[test]
    fn rejects_corruption_truncation_and_trailing_data_at_both_layers() {
        let mut file = package(source().path());
        file.rewind().unwrap();
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes).unwrap();
        let tar = zstd::decode_all(bytes.as_slice()).unwrap();
        reject(&bytes[..bytes.len() - 1]);
        reject(&[bytes.as_slice(), &[0]].concat());
        reject(&bytes.repeat(2));
        *bytes.last_mut().unwrap() ^= 1;
        reject(&bytes);
        reject_tar(&tar[..tar.len() - 512]);
        reject_tar(&[tar.as_slice(), &[0]].concat());
        for pos in [
            101,
            1023,
            tar.windows(8).position(|b| b == b"database").unwrap(),
        ] {
            let mut bad = tar.clone();
            bad[pos] ^= 1;
            reject_tar(&bad);
        }
        reject_tar(&[&tar[..1024], &tar].concat());
    }

    #[test]
    fn rejects_unknown_manifest_even_with_matching_hashes() {
        for meta in [
            r#"["margatroid-agent",1,"d"]"#,
            r#"{"format":"other","version":1,"driver":"d"}"#,
            r#"{"format":"margatroid-agent","version":2,"driver":"d"}"#,
            r#"{"format":"margatroid-agent","version":1,"driver":"d","alias":"x"}"#,
        ] {
            let mut tar = Vec::new();
            let mut inv = Inventory::default();
            for (name, text) in [(MANIFEST, meta), (STATE, "s"), (WORK, "w")] {
                let digest = append(&mut tar, name, text.len() as u64, text.as_bytes()).unwrap();
                inv.hashes.insert(name.to_owned(), digest);
            }
            let checks = inv.checksums().unwrap();
            append(&mut tar, CHECKS, checks.len() as u64, checks.as_slice()).unwrap();
            tar.extend([0; 1024]);
            reject_tar(&tar);
        }
    }

    #[test]
    fn rejects_bad_paths_types_duplicates_and_limits() {
        let mut inv = Inventory::default();
        for name in [
            "setting.toml",
            "../state.sqlite",
            "/state.sqlite",
            "snapshots/../x.sqlite",
            "snapshots/a/b.sqlite",
            r"snapshots/..\x.sqlite",
            "snapshots/a:stream.sqlite",
            "other.sqlite",
        ] {
            assert!(inv.check(name, 0).is_err());
        }
        for kind in [
            EntryType::Symlink,
            EntryType::Link,
            EntryType::Directory,
            EntryType::Fifo,
            EntryType::XHeader,
        ] {
            assert!(next_file(&mut header(STATE, 0, kind).as_bytes().as_slice()).is_err());
        }
        inv.hashes.insert(STATE.into(), String::new());
        assert!(inv.check(STATE, 0).is_err());
        assert!(inv.checksums().is_err());
        assert!(inv.check(WORK, u64::MAX).is_err());
        inv.total = MAX_TOTAL;
        assert!(inv.check(WORK, 1).is_err());
        let mut file = tempfile().unwrap();
        file.set_len(MAX_UPLOAD + 1).unwrap();
        let dir = tempdir().unwrap();
        assert!(decode(&mut file, dir.path()).is_err());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[cfg(unix)]
    #[test]
    fn rejects_links_and_never_overwrites_targets() {
        use std::os::unix::fs::symlink;
        let src = source();
        let mut file = package(src.path());
        let dest = tempdir().unwrap();
        let secret = src.path().join("setting.toml");
        symlink(&secret, dest.path().join(STATE)).unwrap();
        assert!(decode(&mut file, dest.path()).is_err());
        assert_eq!(fs::read(&secret).unwrap(), b"secret");
        for name in [STATE, WORK, "snapshots"] {
            let dir = source();
            let path = dir.path().join(name);
            fs::rename(&path, dir.path().join("original")).unwrap();
            symlink(src.path().join(name), &path).unwrap();
            assert!(encode(dir.path(), DRIVER, &mut file).is_err());
        }
        fs::hard_link(&secret, src.path().join("snapshots/x.sqlite")).unwrap();
        assert!(encode(src.path(), DRIVER, &mut file).is_err());
    }
}
