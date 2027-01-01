//! A trusted workspace owns preparation. The editor owns the debug transport and process group.
use super::*;
use std::{collections::BTreeMap, path::Component};
use toml_edit::{DocumentMut, Item};

const CONFIG: &str = "Warudoo.toml";
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Profile {
    pub id: String,
    pub name: String,
    prepare: Vec<String>,
    entry: String,
    args: Vec<String>,
    env: BTreeMap<String, String>,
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
        if entry.is_empty()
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
        if fields.contains_key("prepare") && prepare.first().is_none_or(|s| s.is_empty()) {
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
    let path = root.join(CONFIG);
    let info = match path.symlink_metadata() {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.to_string()),
    };
    if !info.is_file() || info.len() > 256 * 1024 {
        return Err("expected a regular profile file up to 256 KiB".into());
    }
    fs::File::open(path).map(Some).map_err(|e| e.to_string())
}
pub(crate) fn load(root: &Path) -> Result<Vec<Profile>, String> {
    let Some(file) = config(root)? else {
        return Ok(vec![]);
    };
    parse(&io::read_to_string(file).map_err(|e| e.to_string())?)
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
}
