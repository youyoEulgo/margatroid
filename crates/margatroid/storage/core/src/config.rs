//! One private merge patch per Agent. Defaults are captured when the Driver opens
//! storage; only an existing v11 database can consult the old local TOML file.
use super::*;
use serde_json::{json, Value};

pub(super) fn parse(text: &str) -> Result<Value, StorageError> {
    let table = parse_config(text)?;
    let json = serde_json::to_value(&table).map_err(|_| invalid_config())?;
    // JSON null means deletion, never a non-finite TOML float.
    if decode(json.clone())? != table {
        return Err(invalid_config());
    }
    Ok(json)
}
fn decode(value: Value) -> Result<toml::Table, StorageError> {
    serde_json::from_value(value).map_err(|_| invalid_config())
}

pub(super) fn read_patch(db: &Connection) -> Result<Value, StorageError> {
    let raw: String = db
        .query_row("SELECT patch FROM agent_config WHERE id=1", [], |r| {
            r.get(0)
        })
        .map_err(schema_err)?;
    let patch: Value = serde_json::from_str(&raw).map_err(|_| invalid_config())?;
    if !patch.is_object() {
        return Err(invalid_config());
    }
    Ok(patch)
}
fn store(db: &Connection, patch: &Value, defaults: &Value) -> Result<(), StorageError> {
    let text = serde_json::to_string(patch).map_err(|_| invalid_config())?;
    // Reject values that cannot be read back, including excessive nesting.
    let checked: Value = serde_json::from_str(&text).map_err(|_| invalid_config())?;
    let table = decode(merge(defaults.clone(), &checked))?;
    toml::to_string(&table).map_err(|_| invalid_config())?;
    if db
        .execute("UPDATE agent_config SET patch=?1 WHERE id=1", [text])
        .map_err(write_err)?
        != 1
    {
        return Err(schema_err("missing Agent configuration"));
    }
    Ok(())
}

fn merge(mut base: Value, patch: &Value) -> Value {
    let Some(fields) = patch.as_object() else {
        return patch.clone();
    };
    if !base.is_object() {
        base = json!({});
    }
    let dst = base.as_object_mut().unwrap();
    for (key, value) in fields {
        let old = dst.remove(key).unwrap_or_default();
        if !value.is_null() {
            let absent = old.is_null();
            let merged = merge(old, value);
            if !(absent
                && merged.as_object().is_some_and(|m| m.is_empty())
                && value.as_object().is_some_and(|m| !m.is_empty()))
            {
                dst.insert(key.clone(), merged);
            }
        }
    }
    base
}

// A full-document edit changes only fields the user actually edited. Keep
// explicit pins (including values equal to a default) and invisible tombstones.
fn diff(before: &Value, after: &Value, patch: &mut Value) {
    if before == after {
        return;
    }
    let (Some(old), Some(new)) = (before.as_object(), after.as_object()) else {
        *patch = after.clone();
        return;
    };
    if !patch.is_object() {
        *patch = json!({});
    }
    for key in old.keys().filter(|k| !new.contains_key(*k)) {
        patch[key] = Value::Null;
    }
    for (key, value) in new {
        match old.get(key) {
            None => patch[key] = value.clone(),
            Some(v) if v != value => diff(v, value, &mut patch[key]),
            _ => {}
        }
    }
}

fn contains_null(v: &Value) -> bool {
    match v {
        Value::Null => true,
        Value::Object(fields) => fields.values().any(contains_null),
        Value::Array(items) => items.iter().any(contains_null),
        _ => false,
    }
}

// Remove ancestors left empty by a reset so they cannot mask future scalar defaults.
fn reset(node: &mut Value, path: &str) -> bool {
    let Some(map) = node.as_object_mut() else {
        return false;
    };
    if let Some((key, rest)) = path.split_once('.') {
        let Some(child) = map.get_mut(key) else {
            return false;
        };
        if !reset(child, rest) {
            return false;
        }
        if child.as_object().is_some_and(|m| m.is_empty()) {
            map.remove(key);
        }
        true
    } else {
        map.remove(path).is_some()
    }
}

fn edit(
    patch: &mut Value,
    current: &Value,
    path: &str,
    value: Option<Value>,
) -> Result<(), StorageError> {
    if path
        .split('.')
        .any(|k| k.is_empty() || k.trim() != k || k.contains(['[', ']']))
        || path.split('.').count() > 96
    {
        return Err(err(K::ConfigPathInvalid, path));
    }
    let Some(value) = value else {
        reset(patch, path);
        return Ok(());
    };
    let mut parts = path.split('.');
    let last = parts.next_back().unwrap();
    let mut node = patch;
    let mut base = Some(current);
    for key in parts {
        base = base.and_then(|b| b.get(key));
        if base.is_some_and(|v| !v.is_object()) {
            return Err(err(K::ConfigTypeMismatch, key));
        }
        if !node.get(key).is_some_and(Value::is_object) {
            node[key] = json!({});
        }
        node = &mut node[key];
    }
    node[last] = value;
    Ok(())
}

pub(super) fn execute(
    db: &Connection,
    defaults: &Value,
    op: StorageOperation,
) -> Result<StorageValue, StorageError> {
    use StorageOperation::*;
    let mut patch = read_patch(db)?;
    let current = merge(defaults.clone(), &patch);
    match op {
        ReadConfig => return decode(current).map(StorageValue::Config),
        ReadConfigText | UpdateConfig { .. } => {
            let text = toml::to_string(&decode(current.clone())?).map_err(|_| invalid_config())?;
            let revision = config_revision(&text);
            let UpdateConfig {
                content,
                revision: expected,
            } = op
            else {
                return Ok(StorageValue::ConfigText {
                    revision,
                    content: text,
                });
            };
            if content.len() > 1024 * 1024 {
                return Err(err(K::ConfigInvalid, "configuration exceeds 1 MiB"));
            }
            if expected != revision {
                return Err(err(K::ConfigConflict, "configuration revision mismatch"));
            }
            let desired = parse(&content)?;
            diff(&current, &desired, &mut patch);
            // Recreating a previously masked table must not resurrect its defaults.
            let merged = merge(defaults.clone(), &patch);
            if merged != desired {
                diff(&merged, &desired, &mut patch);
            }
            if merge(defaults.clone(), &patch) != desired {
                return Err(invalid_config());
            }
        }
        SetConfig { path, value } => {
            let v = serde_json::to_value(&value).map_err(|_| invalid_config())?;
            if contains_null(&v) {
                return Err(invalid_config());
            }
            edit(&mut patch, &current, &path, Some(v))?;
        }
        DeleteConfig { path } => edit(&mut patch, &current, &path, Some(Value::Null))?,
        ResetConfig { path } => edit(&mut patch, &current, &path, None)?,
        _ => return Err(err(K::InvalidRequest, "not a configuration operation")),
    }
    store(db, &patch, defaults)?;
    Ok(StorageValue::Unit)
}

// Called inside the schema transaction. Never delete the original settings file.
pub(super) fn migrate(
    db: &Connection,
    legacy: &Path,
    defaults: &Value,
) -> Result<(), StorageError> {
    let mut patch = json!({});
    if legacy.try_exists().map_err(read_err)? {
        diff(
            defaults,
            &parse(&fs::read_to_string(legacy).map_err(read_err)?)?,
            &mut patch,
        );
    }
    let mut data = BTreeMap::new();
    let mut public = BTreeMap::new();
    {
        let mut stmt = db
            .prepare("SELECT key,value,visibility FROM agent_data")
            .map_err(read_err)?;
        let mut rows = stmt.query([]).map_err(read_err)?;
        while let Some(row) = rows.next().map_err(read_err)? {
            let key: String = row.get(0).map_err(read_err)?;
            let text: String = row.get(1).map_err(read_err)?;
            if row.get::<_, String>(2).map_err(read_err)? == "workspace" {
                if let Ok(s) = serde_json::from_str::<String>(&text) {
                    public.insert(key.clone(), s);
                }
            }
            data.insert(key, text);
        }
    }
    let effective = merge(defaults.clone(), &patch);
    if let (Some(description), Some(guide), Some(custom)) = (
        public.get("delegation.description"),
        public.get("delegation.guide"),
        effective
            .pointer("/initialization/custom")
            .and_then(Value::as_array),
    ) {
        if !description.trim().is_empty()
            && description.chars().count() <= 1024
            && !guide.trim().is_empty()
            && effective
                .pointer("/tools/agent_introduce")
                .and_then(Value::as_str)
                .is_some()
            && !custom.iter().any(|c| c["tool"] == "agent_introduce")
        {
            let mut entries = custom.clone();
            let arguments = json!({"description": description, "guide": guide}).to_string();
            entries.push(json!({"tool": "agent_introduce", "arguments": arguments}));
            patch["initialization"]["custom"] = Value::Array(entries);
            data.remove("delegation.description");
            data.remove("delegation.guide");
        }
    }
    // Arbitrary legacy JSON (including null) cannot be represented by TOML.
    // Preserve the raw JSON strings without interpreting keys as config paths.
    if !data.is_empty() {
        if effective.get("legacy_agent_data").is_some() {
            return Err(err(K::ConfigConflict, "legacy_agent_data already exists"));
        }
        patch["legacy_agent_data"] = json!(data);
    }
    db.execute_batch(AGENT_CONFIG).map_err(write_err)?;
    store(db, &patch, defaults)?;
    db.execute_batch("DROP TABLE agent_data;")
        .map_err(write_err)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn v11_migrates_once_and_rolls_back_on_bad_toml() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("state.sqlite");
        let cfg = root.path().join("setting.toml");
        let storage = open_storage(&path, &cfg, "").unwrap();
        with_pages(&storage, |pages| {
            pages.create_block("session")?;
            let messages = serde_json::from_str(r#"[{"type":"user","content":"hello"}]"#).unwrap();
            let refs = pages.save(&messages)?;
            pages.append("session", &refs)
        })
        .unwrap();
        snapshot_block(&storage, Some("history")).unwrap();
        drop(storage);
        let snapshots = || {
            fs::read_dir(root.path().join("snapshots"))
                .unwrap()
                .map(|entry| {
                    let file = entry.unwrap();
                    (file.file_name(), fs::read(file.path()).unwrap())
                })
                .collect::<BTreeMap<_, _>>()
        };
        let original = snapshots();
        let db = Connection::open(&path).unwrap();
        db.execute_batch(&format!(r#"DROP TABLE agent_config;{AGENT_DATA}PRAGMA user_version=11;
   INSERT INTO agent_data VALUES('delegation.description','"desc"','workspace'),('delegation.guide','"guide"','workspace'),('secret','null','private');"#)).unwrap();
        drop(db);
        let before = fs::read(&path).unwrap();
        validate_package_storage(root.path()).unwrap();
        assert_eq!(
            inspect_storage(&path).unwrap(),
            StorageVersion {
                version: 11,
                current: 12,
                can_upgrade: true
            }
        );
        assert_eq!(
            open_storage(&path, &cfg, "").err().unwrap().kind,
            K::SchemaMismatch
        );
        let failed = root.path().join("failed.bak");
        fs::write(&cfg, "[").unwrap();
        assert_eq!(
            upgrade_storage(&path, &cfg, "", &failed).unwrap_err().kind,
            K::ConfigInvalid
        );
        assert_eq!(fs::read(&failed).unwrap(), before);
        assert_eq!(fs::read(&path).unwrap(), before);
        assert_eq!(snapshots(), original);
        let old = "tools.agent_introduce='tool'\ninitialization.custom=[]\nmodel='mine'";
        fs::write(&cfg, old).unwrap();
        let defaults = format!("{old}\nnew=true");
        let backup = root.path().join("state.bak");
        assert!(upgrade_storage(&path, &cfg, &defaults, &failed).is_err());
        upgrade_storage(&path, &cfg, &defaults, &backup).unwrap();
        assert_eq!(fs::read(&backup).unwrap(), before);
        assert_eq!(fs::read_to_string(&cfg).unwrap(), old);
        assert_eq!(snapshots(), original);
        validate_package_storage(root.path()).unwrap();
        assert_eq!(
            inspect_storage(&path).unwrap(),
            StorageVersion {
                version: 12,
                current: 12,
                can_upgrade: false
            }
        );
        assert_eq!(
            upgrade_storage(&path, &cfg, &defaults, &backup)
                .unwrap_err()
                .kind,
            K::SchemaMismatch
        );
        let s = open_storage(&path, &cfg, &defaults).unwrap();
        let db = Connection::open(&path).unwrap();
        let p = read_patch(&db).unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(
                p["initialization"]["custom"][0]["arguments"]
                    .as_str()
                    .unwrap()
            )
            .unwrap()["guide"],
            "guide"
        );
        assert_eq!(p["legacy_agent_data"]["secret"], "null");
        assert!(p.get("new").unwrap().is_null());
        drop(s);
        fs::write(&cfg, "[").unwrap();
        assert!(open_storage(&path, &cfg, old).is_ok());
    }
}
