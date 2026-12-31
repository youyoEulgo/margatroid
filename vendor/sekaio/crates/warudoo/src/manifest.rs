//! Member manifest edits. Cargo metadata supplies identity; the local TOML decides writability.
use crate::{
    model::Workspace,
    source::{Change, checked_file},
};
use cargo_metadata::{Dependency, DependencyKind, Package, Target, semver::Version};
use std::{fs, path::Path};
use toml_edit::{DocumentMut, InlineTable, Item, Table, Value};

pub fn package(w: &Workspace, i: usize) -> Option<&Package> {
    let path = &w.members.get(i)?.manifest;
    w.metadata
        .as_ref()?
        .packages
        .iter()
        .find(|p| p.manifest_path.as_std_path() == path)
}

pub fn member(w: &Workspace, d: &Dependency) -> Option<usize> {
    let path = d.path.as_ref()?.join("Cargo.toml");
    w.members
        .iter()
        .position(|m| m.manifest == path.as_std_path())
        .or_else(|| {
            let canonical = path.canonicalize().ok()?;
            w.members.iter().position(|m| m.manifest == canonical)
        })
}

pub fn read(w: &Workspace, i: usize) -> Result<(String, DocumentMut), String> {
    let path = &w.members.get(i).ok_or("Missing package")?.manifest;
    checked_file(&w.root, path)?;
    let text = fs::read_to_string(path).map_err(|e| e.to_string())?;
    let doc = text.parse::<DocumentMut>().map_err(|e| e.to_string())?;
    if doc
        .get("package")
        .and_then(|p| p.get("name"))
        .and_then(Item::as_str)
        != Some(w.members[i].name.as_str())
    {
        return Err("Package changed or unsupported manifest; refresh workspace".into());
    }
    Ok((text, doc))
}

#[derive(Clone, Copy, Debug)]
pub enum Action {
    Field(&'static str),
    Add(usize),
    Remove(usize),
}

fn library(p: &Package) -> Option<&Target> {
    p.targets
        .iter()
        .find(|t| t.is_lib() || t.is_dylib() || t.is_rlib() || t.is_proc_macro())
}

fn rust_name(name: &str) -> String {
    name.replace('-', "_")
}

pub fn candidate(w: &Workspace, i: usize, j: usize) -> Result<(), String> {
    let a = w.members.get(i).ok_or("Missing package")?;
    let b = w.members.get(j).ok_or("Missing dependency")?;
    if i == j {
        return Err("Cannot depend on this package itself".into());
    }
    if !a.role.zip(b.role).is_some_and(|(x, y)| x.permits(y)) {
        return Err(format!("Role policy forbids {} → {}", a.name, b.name));
    }
    if package(w, j).and_then(library).is_none() {
        return Err("Dependency needs a library target".into());
    }
    if package(w, i)
        .ok_or("Reload workspace")?
        .dependencies
        .iter()
        .any(|d| d.name == b.name || member(w, d) == Some(j))
    {
        return Err(format!(
            "{} is already a dependency or has a namesake",
            b.name
        ));
    }
    let mut seen = vec![false; w.members.len()];
    let mut stack = vec![j];
    while let Some(n) = stack.pop() {
        if n == i {
            return Err("Dependency would create a cycle".into());
        }
        if !seen[n] {
            seen[n] = true;
            stack.extend(w.edges.iter().filter(|e| e.from == n).map(|e| e.to));
        }
    }
    Ok(())
}

fn add(w: &Workspace, i: usize, j: usize, key: &str, doc: &mut DocumentMut) -> Result<(), String> {
    candidate(w, i, j)?;
    let owner = package(w, i).ok_or("Reload workspace")?;
    let target = package(w, j).and_then(library).ok_or("Missing library")?;
    checked_file(&w.root, target.src_path.as_std_path())?;
    let name = &w.members[j].name;
    let alias = rust_name(key);
    let prefix = if key == name {
        rust_name(&target.name)
    } else {
        alias.clone()
    };
    let conflicts = |s: &str| {
        let n = rust_name(s);
        n == alias || n == prefix
    };
    if key.starts_with('-')
        || !key
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
        || [&alias, &prefix].iter().any(|n| {
            syn::parse_str::<syn::Ident>(n).is_err()
                || matches!(n.as_str(), "std" | "core" | "alloc" | "proc_macro" | "gen")
        })
        || conflicts(owner.name.as_str())
        || owner.targets.iter().any(|t| conflicts(&t.name))
        || owner.dependencies.iter().any(|d| {
            conflicts(&d.name)
                || d.rename.as_deref().is_some_and(conflicts)
                || member(w, d)
                    .and_then(|k| package(w, k))
                    .and_then(library)
                    .is_some_and(|t| conflicts(&t.name))
        })
    {
        return Err(format!("Invalid or conflicting dependency alias: {key}"));
    }
    let path = relative_path(w, i, j)?;
    let deps = doc
        .entry("dependencies")
        .or_insert(Item::Table(Table::new()))
        .as_table_mut()
        .ok_or("Expected [dependencies]")?;
    if deps.contains_key(key) {
        return Err("Dependency key already exists".into());
    }
    let mut spec = InlineTable::new();
    if key != name {
        spec.insert("package", name.as_str().into());
    }
    spec.insert("path", path.into());
    deps.insert(key, toml_edit::value(spec));
    Ok(())
}

fn relative_path(w: &Workspace, i: usize, j: usize) -> Result<String, String> {
    let from = w.members[i]
        .manifest
        .parent()
        .ok_or("Missing package directory")?;
    let to = w.members[j]
        .manifest
        .parent()
        .ok_or("Missing dependency directory")?;
    let base = from
        .ancestors()
        .find(|p| to.starts_with(p))
        .ok_or("No common directory")?;
    let mut path = vec![".."; from.strip_prefix(base).unwrap().components().count()];
    for part in to.strip_prefix(base).unwrap() {
        path.push(part.to_str().ok_or("Non-UTF8 path")?);
    }
    let path = path.join("/");
    if path.contains('\\') || path.is_empty() {
        return Err("Invalid dependency path".into());
    }
    Ok(path)
}

// Only remove an unambiguous, unconditional path entry, optionally with an alias.
pub fn removable<'a>(w: &'a Workspace, i: usize, j: usize, doc: &DocumentMut) -> Option<&'a str> {
    let name = &w.members.get(j)?.name;
    let mut matches = package(w, i)?
        .dependencies
        .iter()
        .filter(|d| d.name == *name);
    let d = matches.next()?;
    if matches.next().is_some()
        || member(w, d) != Some(j)
        || d.kind != DependencyKind::Normal
        || d.optional
        || d.target.is_some()
    {
        return None;
    }
    let key = d.rename.as_deref().unwrap_or(name);
    let spec = doc
        .get("dependencies")?
        .as_table()?
        .get(key)?
        .as_inline_table()?;
    let path = spec.get("path")?.as_str()?;
    if Path::new(path) != Path::new(&relative_path(w, i, j).ok()?)
        || spec.iter().any(|(k, _)| !matches!(k, "path" | "package"))
        || spec.get("package").and_then(Value::as_str) != d.rename.as_ref().map(|_| name.as_str())
    {
        return None;
    }
    Some(key)
}

fn check_unused(w: &Workspace, i: usize, j: usize, key: &str) -> Result<(), String> {
    let owner = package(w, i).ok_or("Missing package")?;
    let lib = package(w, j).and_then(library).ok_or("Missing library")?;
    let ident = rust_name(if key == w.members[j].name {
        &lib.name
    } else {
        key
    });
    if w.assemblies.iter().enumerate().any(|(index, a)| {
        a.package == owner.name.as_str()
            && w.usages.paths.get(index).is_some_and(|paths| {
                paths
                    .values()
                    .any(|id| w.definitions[*id].package == w.members[j].name)
            })
    }) {
        return Err(format!("{key} is used by a saved composition"));
    }
    if owner
        .features
        .values()
        .flatten()
        .any(|f| f.strip_prefix("dep:").unwrap_or(f).split(['?', '/']).next() == Some(key))
    {
        return Err(format!("{key} is referenced by Cargo features"));
    }
    // Include modules, tests, examples, build scripts and macro input, not just indexed declarations.
    let dir = w.members[i]
        .manifest
        .parent()
        .ok_or("Missing package directory")?;
    let mut paths: Vec<_> = owner
        .targets
        .iter()
        .map(|t| t.src_path.as_std_path().to_owned())
        .collect();
    for sub in ["src", "tests", "examples", "benches"] {
        let path = dir.join(sub);
        if path.try_exists().map_err(|e| e.to_string())? {
            paths.push(path);
        }
    }
    while let Some(path) = paths.pop() {
        let info = fs::symlink_metadata(&path).map_err(|e| e.to_string())?;
        if info.is_symlink() {
            return Err("Cannot verify usage through source symlinks".into());
        }
        if info.is_dir() {
            for entry in fs::read_dir(path).map_err(|e| e.to_string())? {
                paths.push(entry.map_err(|e| e.to_string())?.path());
            }
        } else if path.extension().is_some_and(|e| e == "rs") {
            checked_file(&w.root, &path)?;
            let src = fs::read_to_string(&path).map_err(|e| e.to_string())?;
            if src
                .split(|c: char| c != '_' && !c.is_alphanumeric())
                .any(|s| s == ident)
            {
                return Err(format!("{ident} may still be used in {}", path.display()));
            }
        }
    }
    Ok(())
}

fn field(
    w: &Workspace,
    i: usize,
    doc: &mut DocumentMut,
    key: &str,
    input: &str,
) -> Result<(), String> {
    match key {
        "version" => {
            let version = Version::parse(input).map_err(|e| e.to_string())?;
            for p in w
                .metadata
                .as_ref()
                .ok_or("Reload workspace")?
                .workspace_packages()
            {
                for d in &p.dependencies {
                    if member(w, d) == Some(i)
                        && !d.req.comparators.is_empty()
                        && !d.req.matches(&version)
                    {
                        return Err(format!("{} requires {} {}", p.name, d.name, d.req));
                    }
                }
            }
        }
        "edition" => {
            let minor = match input {
                "2015" => 0,
                "2018" => 31,
                "2021" => 56,
                "2024" => 85,
                _ => return Err("Expected edition 2015, 2018, 2021 or 2024".into()),
            };
            if let Some(msrv) = package(w, i).and_then(|p| p.rust_version.as_ref())
                && msrv < &Version::new(1, minor, 0)
            {
                return Err(format!(
                    "Edition {input} conflicts with rust-version {msrv}"
                ));
            }
        }
        "description" => {}
        _ => return Err("Unsupported field".into()),
    }
    let pkg = doc["package"].as_table_mut().ok_or("Expected [package]")?;
    let mut value = Value::from(input);
    if let Some(old) = pkg.get(key) {
        if !old.is_str() {
            return Err("Inherited fields are read-only".into());
        }
        if old.as_str() == Some(input) {
            return Err("No changes".into());
        }
        *value.decor_mut() = old.as_value().unwrap().decor().clone();
    }
    pkg[key] = Item::Value(value);
    Ok(())
}

pub fn plan(
    w: &Workspace,
    i: usize,
    action: Action,
    input: &str,
    snapshot: &str,
) -> Result<Change, String> {
    let (before, mut doc) = read(w, i)?;
    if before != snapshot {
        return Err("Cargo.toml changed; refresh and try again".into());
    }
    let path = w.members[i].manifest.clone();
    let meta = w.metadata.as_ref().ok_or("Reload workspace")?;
    checked_file(&w.root, &w.root.join("Cargo.toml"))?;
    if let Action::Add(j) | Action::Remove(j) = action {
        read(w, j)?;
    }
    let fresh = cargo_metadata::MetadataCommand::new()
        .manifest_path(&path)
        .no_deps()
        .other_options(vec!["--offline".into()])
        .exec()
        .map_err(|e| e.to_string())?;
    if fresh.workspace_root != meta.workspace_root
        || fresh.packages.len() != meta.packages.len()
        || !meta.packages.iter().all(|p| fresh.packages.contains(p))
    {
        return Err("Workspace manifests changed; refresh and try again".into());
    }
    match action {
        Action::Field(key) => field(w, i, &mut doc, key, input)?,
        Action::Add(j) => add(w, i, j, input, &mut doc)?,
        Action::Remove(j) => {
            let key = removable(w, i, j, &doc).ok_or("Complex dependencies are read-only")?;
            check_unused(w, i, j, key)?;
            doc["dependencies"].as_table_mut().unwrap().remove(key);
        }
    }
    let mut after = doc.to_string();
    if before.contains("\r\n") {
        after = after.replace('\n', "\r\n");
    }
    if !before.ends_with('\n') {
        after.truncate(after.trim_end_matches(['\n', '\r']).len());
    }
    if after == before {
        return Err("No changes".into());
    }
    after.parse::<DocumentMut>().map_err(|e| e.to_string())?;
    Ok(Change {
        root: w.root.clone(),
        path,
        before,
        after,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use Action::*;

    fn fixture(deps: &str) -> (tempfile::TempDir, Workspace) {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        fs::write(root.join("Cargo.toml"),"[workspace]\nresolver='2'\nmembers=['app','lib','util']\n[workspace.package]\nedition='2021'\n").unwrap();
        for (name, extra) in [
            (
                "app",
                format!("[package.metadata.sekaio]\nrole='app'\n{deps}"),
            ),
            ("lib", String::new()),
            ("util", "[dependencies]\nlib={path='../lib'}\n".to_owned()),
        ] {
            let dir = root.join(name);
            fs::create_dir_all(dir.join("src")).unwrap();
            fs::write(dir.join("src/lib.rs"), "").unwrap();
            fs::write(dir.join("Cargo.toml"),format!("[package]\nname='{name}'\nversion='1.0.0' # keep\nedition.workspace=true\n{extra}")).unwrap();
        }
        let w = Workspace::load(root).unwrap();
        (tmp, w)
    }

    #[test]
    fn metadata_preserves_comments_and_rejects_inheritance_and_stale_edits() {
        let (_tmp, w) = fixture("");
        let (before, mut doc) = read(&w, 0).unwrap();
        assert!(field(&w, 0, &mut doc, "edition", "2024").is_err());
        assert!(field(&w, 0, &mut doc, "edition", "2025").is_err());
        assert!(field(&w, 0, &mut doc, "version", "1.0").is_err());
        assert!(field(&w, 0, &mut doc, "name", "new").is_err());
        let change = plan(&w, 0, Field("version"), "2.0.0", &before).unwrap();
        assert_eq!(change.after, before.replace("'1.0.0'", "\"2.0.0\""));
        let desc = "游戏 \"client\"";
        let preview = plan(&w, 0, Field("description"), desc, &before).unwrap();
        assert_eq!(
            preview.after.parse::<DocumentMut>().unwrap()["package"]["description"].as_str(),
            Some(desc)
        );
        assert_eq!(read(&w, 0).unwrap().0, before);
        change.commit().unwrap();
        assert!(preview.commit().is_err());
        assert!(plan(&w, 0, Field("description"), desc, &before).is_err());
        assert_eq!(read(&w, 0).unwrap().0, change.after);
    }

    #[test]
    fn dependency_guards_and_alias_round_trip() {
        let (_tmp, w) = fixture("[dependencies]\nother-name='1'\n");
        assert!(candidate(&w, 0, 0).is_err());
        assert!(candidate(&w, 1, 0).unwrap_err().contains("policy"));
        assert!(candidate(&w, 1, 2).unwrap_err().contains("cycle"));
        assert!(candidate(&w, 2, 1).is_err());
        let (before, mut doc) = read(&w, 0).unwrap();
        for key in [
            "",
            "foo bar",
            "3bad",
            "self",
            "std",
            "gen",
            "other_name",
            "app",
            "bad.alias",
        ] {
            assert!(add(&w, 0, 1, key, &mut doc).is_err(), "{key}");
        }
        let change = plan(&w, 0, Add(1), "my-lib", &before).unwrap();
        assert_eq!(read(&w, 0).unwrap().0, before);
        let doc = change.after.parse::<DocumentMut>().unwrap();
        assert_eq!(
            doc["dependencies"]["my-lib"]["path"].as_str(),
            Some("../lib")
        );
        assert_eq!(
            doc["dependencies"]["my-lib"]["package"].as_str(),
            Some("lib")
        );
        change.commit().unwrap();
        let w = Workspace::load(&w.root).unwrap();
        let remove = plan(&w, 0, Remove(1), "", &change.after).unwrap();
        assert_eq!(remove.after, before);
        fs::write(w.root.join("app/src/module.rs"), "use my_lib::Event;\n").unwrap();
        assert!(
            plan(&w, 0, Remove(1), "", &change.after)
                .unwrap_err()
                .contains("used")
        );
        assert_eq!(read(&w, 0).unwrap().0, change.after);
        fs::write(w.root.join("app/src/module.rs"), "").unwrap();
        plan(&w, 0, Remove(1), "", &change.after)
            .unwrap()
            .commit()
            .unwrap();
        assert_eq!(read(&w, 0).unwrap().0, before);
    }

    #[test]
    fn complex_and_external_namesakes_are_not_replaced() {
        let (_tmp, w) = fixture("[dependencies]\nlib={path='../lib',optional=true}\nutil='1'\n");
        let (_, doc) = read(&w, 0).unwrap();
        assert!(removable(&w, 0, 1, &doc).is_none());
        assert!(candidate(&w, 0, 2).is_err());
        assert_eq!(
            package(&w, 0)
                .unwrap()
                .dependencies
                .iter()
                .filter(|d| member(&w, d).is_none())
                .count(),
            1
        );
    }

    #[test]
    fn respects_version_constraints_and_feature_references() {
        let (_tmp, w) = fixture(
            "[dependencies]\nlib={path='../lib',version='1'}\nutil={path='../util'}\n[features]\nextra=['util/default']\n",
        );
        let (before, _) = read(&w, 1).unwrap();
        assert!(
            plan(&w, 1, Field("version"), "2.0.0", &before)
                .unwrap_err()
                .contains("requires")
        );
        let (before, _) = read(&w, 0).unwrap();
        assert!(
            plan(&w, 0, Remove(2), "", &before)
                .unwrap_err()
                .contains("features")
        );
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_manifest_is_not_edited() {
        let (_tmp, w) = fixture("");
        let (before, _) = read(&w, 0).unwrap();
        let path = &w.members[0].manifest;
        let other = path.with_extension("original");
        fs::rename(path, &other).unwrap();
        std::os::unix::fs::symlink(&other, path).unwrap();
        assert!(plan(&w, 0, Add(1), "lib", &before).is_err());
        assert_eq!(fs::read_to_string(other).unwrap(), before);
    }

    #[test]
    fn changed_target_manifest_invalidates_review() {
        let (_tmp, w) = fixture("");
        let (before, _) = read(&w, 0).unwrap();
        let (target, _) = read(&w, 1).unwrap();
        fs::write(
            &w.members[1].manifest,
            target + "[package.metadata.sekaio]\nrole='app'\n",
        )
        .unwrap();
        assert!(
            plan(&w, 0, Add(1), "lib", &before)
                .unwrap_err()
                .contains("changed")
        );
    }
}
