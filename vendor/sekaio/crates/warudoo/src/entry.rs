//! Only whole, known entry templates can be replaced. Never patch arbitrary main bodies.
use crate::{
    model::Workspace,
    source::{Change, checked_file},
};
use cargo_metadata::{CrateType, Dependency, DependencyKind, Package, Target};
use quote::ToTokens;
use sekaio_architecture::Role;
use std::{
    fs,
    path::{Path, PathBuf},
};

fn package(w: &Workspace, i: usize) -> Option<&Package> {
    let m = w.members.get(i)?;
    w.metadata
        .as_ref()?
        .workspace_packages()
        .into_iter()
        .find(|p| m.role == Some(Role::App) && p.manifest_path.as_std_path() == m.manifest)
}

pub fn targets(w: &Workspace, i: usize) -> impl Iterator<Item = (usize, &Target)> {
    package(w, i)
        .into_iter()
        .flat_map(|p| p.targets.iter().enumerate())
        .filter(|(_, t)| t.is_bin() || (t.is_example() && t.crate_types.contains(&CrateType::Bin)))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Builder {
    pub index: usize,
    pub path: String,
    pub runtime: bool,
    wrapper: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub file: PathBuf,
    pub builders: Vec<Builder>,
    pub current: Option<usize>,
    pub runtime: bool,
    pub api: Option<String>,
    before: String,
}

fn normal(d: &Dependency) -> bool {
    d.kind == DependencyKind::Normal && !d.optional && d.target.is_none()
}

fn ident(name: &str) -> Option<String> {
    let name = name.replace('-', "_");
    syn::parse_str::<syn::Ident>(&name)
        .ok()
        .filter(|_| name != "gen")?;
    Some(name)
}

fn read(root: &Path, file: &Path) -> Result<String, String> {
    checked_file(root, file)?;
    fs::read_to_string(file).map_err(|e| e.to_string())
}

fn builders(w: &Workspace, app: &Package) -> Vec<Builder> {
    let mut result = Vec::new();
    for d in app.dependencies.iter().filter(|d| normal(d)) {
        let Some(dir) = d.path.as_ref() else { continue };
        let Some(p) = w
            .metadata
            .as_ref()
            .unwrap()
            .workspace_packages()
            .into_iter()
            .find(|p| {
                p.name.as_str() == d.name
                    && p.manifest_path.parent() == Some(dir.as_path())
                    && p.metadata["sekaio"]["role"] == "compose"
            })
        else {
            continue;
        };
        let Some(lib) = p
            .targets
            .iter()
            .find(|t| t.is_lib() && t.required_features.is_empty())
        else {
            continue;
        };
        let Some(alias) = ident(d.rename.as_deref().unwrap_or(&lib.name)) else {
            continue;
        };
        let file = lib.src_path.as_std_path();
        let Ok(text) = read(&w.root, file) else {
            continue;
        };
        let Ok(ast) = syn::parse_file(&text) else {
            continue;
        };
        if ast.attrs.iter().any(|a| !a.path().is_ident("doc")) {
            continue;
        }
        for (index, a) in w
            .assemblies
            .iter()
            .enumerate()
            .filter(|(_, a)| a.file == file && a.package == d.name && a.error.is_none())
        {
            // A conditional export or an ambiguous same-name macro is not a stable binding.
            let mut exports = ast.items.iter().filter_map(|item| {
                let syn::Item::Macro(m) = item else {
                    return None;
                };
                if m.mac.path.segments.last()?.ident != "compose" {
                    return None;
                }
                let c = syn::parse2::<sekaio_syntax::Composition>(m.mac.tokens.clone()).ok()?;
                (c.name == a.name).then_some((m, c))
            });
            let Some((m, c)) = exports.next() else {
                continue;
            };
            if exports.next().is_some() || m.attrs.iter().any(|a| !a.path().is_ident("doc")) {
                continue;
            }
            let name = c.name;
            let expected = quote::quote!(pub fn build_app() -> sekaio::App { #name::build() });
            let wrapper = ast.items.iter().any(|item| {
                let syn::Item::Fn(f) = item else { return false };
                if f.sig.ident != "build_app" {
                    return false;
                }
                let mut f = f.clone();
                f.attrs.retain(|a| !a.path().is_ident("doc"));
                f.to_token_stream().to_string() == expected.to_string()
            });
            result.push(Builder {
                index,
                path: format!("{alias}::{name}::build"),
                runtime: c.runtime.is_some(),
                wrapper,
            });
        }
    }
    result
}

fn render(path: &str, api: Option<&str>) -> String {
    let (imports, call) = match api {
        Some(api) => (format!("use {api}::AppRunExt;\n\n"), "run"),
        None => (String::new(), "tick"),
    };
    format!("{imports}fn main() {{\n    let mut app = {path}();\n    app.{call}();\n}}\n")
}

pub fn documentation<'a>(w: &'a Workspace, i: usize, t: &Target) -> &'a str {
    w.members[i]
        .target_docs
        .iter()
        .find(|d| d.file == t.src_path.as_std_path())
        .map_or("", |d| &d.docs)
}

// Keep leading crate documentation byte-for-byte when switching a generated entry.
fn doc_prefix(source: &str) -> &str {
    let end = source
        .split_inclusive('\n')
        .take_while(|line| line.trim().is_empty() || line.trim_start().starts_with("//!"))
        .map(str::len)
        .sum::<usize>();
    if source[..end].contains("//!") {
        &source[..end]
    } else {
        ""
    }
}

fn tokens(s: &str) -> Option<String> {
    Some(s.parse::<proc_macro2::TokenStream>().ok()?.to_string())
}

const CUSTOM: &str = "Read-only: custom or unresolved entry. Edit the source directly.";
impl Entry {
    pub fn inspect(w: &Workspace, i: usize, target: usize) -> Result<Self, String> {
        let app = package(w, i).ok_or("Missing App package")?;
        let (_, t) = targets(w, i)
            .find(|(n, _)| *n == target)
            .ok_or("Missing entry")?;
        let file = t.src_path.as_std_path();
        if t.edition.to_string() == "2015"
            || file.extension().is_none_or(|s| s != "rs")
            || !file.starts_with(app.manifest_path.parent().unwrap().as_std_path())
            || w.metadata
                .as_ref()
                .unwrap()
                .workspace_packages()
                .iter()
                .flat_map(|p| &p.targets)
                .filter(|other| other.src_path == t.src_path)
                .count()
                != 1
        {
            return Err("Read-only: expected an exclusive Rust 2018+ package source.".into());
        }
        let before = read(&w.root, file)?;
        let api = ["sekaio", "sekaio-runtime"].into_iter().find_map(|name| {
            let d = app
                .dependencies
                .iter()
                .find(|d| normal(d) && d.name == name)?;
            ident(d.rename.as_deref().unwrap_or(name))
        });
        let mut entry = Self {
            file: file.into(),
            before,
            api,
            builders: builders(w, app),
            current: None,
            runtime: false,
        };
        entry.recognize()?;
        Ok(entry)
    }

    fn recognize(&mut self) -> Result<(), String> {
        let s = self.before[doc_prefix(&self.before).len()..].trim();
        let scaffold = include_str!("../templates/app.rs.in");
        if s.replace("\r\n", "\n") == scaffold.trim() {
            return Ok(());
        }
        // Token streams omit comments; do not silently remove even a single user note.
        if s.contains('/') {
            return Err(CUSTOM.into());
        }
        let source = tokens(s).ok_or(CUSTOM)?;
        if Some(&source) == tokens("fn main() {}").as_ref()
            || Some(&source) == tokens(scaffold).as_ref()
        {
            return Ok(());
        }
        for b in &self.builders {
            let alias = b.path.split("::").next().unwrap();
            for api in std::iter::once(None).chain(self.api.as_deref().map(Some)) {
                let matches = |path| tokens(&render(path, api)).as_ref() == Some(&source);
                if matches(&b.path) || (b.wrapper && matches(&format!("{alias}::build_app"))) {
                    self.current = Some(b.index);
                    self.runtime = api.is_some();
                    return Ok(());
                }
            }
        }
        Err(CUSTOM.into())
    }

    pub fn plan(&self, root: &Path, index: usize, runtime: bool) -> Result<Change, String> {
        let b = self
            .builders
            .iter()
            .find(|b| b.index == index)
            .ok_or("Add the Compose package in Package → Dependencies + first.")?;
        let api = if runtime {
            if !b.runtime {
                return Err("Configure Runtime in the composition first.".into());
            }
            Some(self.api.as_deref().ok_or(
                "Runtime needs AppRunExt. Add sekaio or sekaio-runtime in Package → Dependencies +.",
            )?)
        } else {
            None
        };
        let mut after = render(&b.path, api);
        if self.before.contains("\r\n") {
            after = after.replace('\n', "\r\n");
        }
        after.insert_str(0, doc_prefix(&self.before));
        if after == self.before {
            return Err("Entry already matches this selection.".into());
        }
        Ok(Change {
            root: root.into(),
            path: self.file.clone(),
            before: self.before.clone(),
            after,
        })
    }
}

pub fn apply(
    w: &Workspace,
    i: usize,
    target: usize,
    index: usize,
    runtime: bool,
    review: &Change,
) -> Result<(), String> {
    let fresh = Workspace::load(&w.root)?;
    let entry = Entry::inspect(&fresh, i, target)?;
    let original = w
        .assemblies
        .get(index)
        .ok_or("Missing reviewed composition")?;
    let current = fresh
        .assemblies
        .get(index)
        .ok_or("Composition no longer exists")?;
    if original.package != current.package
        || original.file != current.file
        || original.name != current.name
        || entry.plan(&fresh.root, index, runtime)? != *review
    {
        return Err("Entry or dependencies changed. Reload and review again.".into());
    }
    review.commit()
}

// A new binary is added only via Cargo's conventional discovery directory.
// No existing source (not even an empty one) can be replaced by creation.
pub fn new_binary(w: &Workspace, owner: &str, name: &str) -> Result<Change, String> {
    let i = w
        .members
        .iter()
        .position(|m| m.name == owner)
        .ok_or("Missing App")?;
    let app = package(w, i).ok_or("Select an App package")?;
    if !name.starts_with(|c: char| c.is_ascii_lowercase())
        || !name
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
        || matches!(
            name,
            "build" | "deps" | "examples" | "incremental" | "test" | "bench" | "gen"
        )
        || syn::parse_str::<syn::Ident>(name).is_err()
    {
        return Err("Use a snake_case binary name.".into());
    }
    let (_, doc) = crate::manifest::read(w, i)?;
    if app.edition.to_string() == "2015"
        || doc["package"].get("autobins").and_then(|v| v.as_bool()) == Some(false)
    {
        return Err("Entry creation requires automatic binary discovery and Rust 2018+.".into());
    }
    let dir = w.members[i]
        .manifest
        .parent()
        .ok_or("Missing App directory")?;
    let src = dir.join("src");
    let bin = src.join("bin");
    let path = bin.join(format!("{name}.rs"));
    for folder in [&src, &bin] {
        match fs::symlink_metadata(folder) {
            Ok(info) if info.is_dir() => {}
            Err(e) if folder == &bin && e.kind() == std::io::ErrorKind::NotFound => {}
            _ => return Err("Expected an ordinary App src directory without symlinks".into()),
        }
    }
    if app
        .targets
        .iter()
        .any(|t| t.name.eq_ignore_ascii_case(name))
        || [&path, &bin.join(name)].iter().any(
            |p| !matches!(fs::symlink_metadata(p),Err(e) if e.kind()==std::io::ErrorKind::NotFound),
        )
    {
        return Err("Target or source path is occupied.".into());
    }
    Ok(Change {
        root: w.root.clone(),
        path,
        before: String::new(),
        after: "fn main() {}\n".into(),
    })
}

pub fn create_binary(review: &Change) -> Result<(), String> {
    use std::io::Write;
    let dir = review.path.parent().ok_or("Missing binary directory")?;
    let message = |e: std::io::Error| e.to_string();
    if !dir.try_exists().map_err(message)? {
        fs::create_dir(dir).map_err(message)?;
    }
    if !fs::symlink_metadata(dir).map_err(message)?.is_dir()
        || dir.canonicalize().map_err(message)? != dir
    {
        return Err("Unsafe binary directory".into());
    }
    let mut tmp = tempfile::NamedTempFile::new_in(dir).map_err(message)?;
    tmp.write_all(review.after.as_bytes()).map_err(message)?;
    tmp.as_file().sync_all().map_err(message)?;
    tmp.persist_noclobber(&review.path)
        .map_err(|e| e.to_string())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> (tempfile::TempDir, Workspace, usize) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        for folder in ["app/src", "game/src"] {
            fs::create_dir_all(root.join(folder)).unwrap();
        }
        fs::write(
            root.join("Cargo.toml"),
            "[workspace]\nmembers=['app','game']\nresolver='3'\n",
        )
        .unwrap();
        fs::write(
            root.join("app/Cargo.toml"),
            r#"[package]
name='app'
version='0.1.0'
edition='2024'
[package.metadata.sekaio]
role='app'
[dependencies]
play-game={package='game',path='../game'}
engine={package='sekaio',version='1'}
"#,
        )
        .unwrap();
        fs::write(root.join("app/src/lib.rs"), "").unwrap();
        fs::write(
            root.join("app/src/main.rs"),
            include_str!("../templates/entry.rs.in").replace("{{name}}_compose", "play_game"),
        )
        .unwrap();
        fs::write(root.join("game/Cargo.toml"),"[package]\nname='game'\nversion='0.1.0'\nedition='2024'\n[package.metadata.sekaio]\nrole='compose'\n").unwrap();
        fs::write(
            root.join("game/src/lib.rs"),
            include_str!("../templates/compose.rs.in").replace("{{Domain}}", "Game")
                + "\nsekaio::compose! {pub Manual {schedules {Update {}}}}\n",
        )
        .unwrap();
        let w = Workspace::load(&root).unwrap();
        let target = targets(&w, 0).next().unwrap().0;
        assert_ne!(target, 0);
        (dir, w, target)
    }

    #[test]
    fn binary_creation_is_exclusive() {
        let (_dir, w, _) = fixture();
        assert!(new_binary(&w, "app", "../game").is_err());
        assert!(new_binary(&w, "game", "server").is_err());
        let change = new_binary(&w, "app", "server").unwrap();
        assert!(!change.path.exists());
        create_binary(&change).unwrap();
        assert!(create_binary(&change).is_err());
        let fresh = Workspace::load(&w.root).unwrap();
        assert!(fresh.entries.len() > w.entries.len());
        assert!(new_binary(&fresh, "app", "server").is_err());
    }
    #[test]
    fn scaffold_and_renamed_builders_round_trip() {
        let (_dir, w, target) = fixture();
        let e = Entry::inspect(&w, 0, target).unwrap();
        assert_eq!(e.current, Some(0));
        assert_eq!(e.builders.len(), 2);
        assert!(e.plan(&w.root, 1, true).is_err());
        let review = e.plan(&w.root, 0, true).unwrap();
        assert!(review.after.contains("use engine::AppRunExt;"));
        assert!(review.after.contains("play_game::Game::build()"));
        assert!(review.after.contains("app.run();"));
        apply(&w, 0, target, 0, true, &review).unwrap();
        let e = Entry::inspect(&w, 0, target).unwrap();
        assert!(e.runtime);
        let tick = e.plan(&w.root, 1, false).unwrap();
        assert!(tick.after.contains("play_game::Manual::build()"));
        assert!(tick.after.contains("app.tick();"));
        assert!(!tick.after.contains("AppRunExt"));
    }

    #[test]
    fn never_replace_custom_or_stale_sources() {
        let (_dir, w, target) = fixture();
        let e = Entry::inspect(&w, 0, target).unwrap();
        let review = e.plan(&w.root, 1, false).unwrap();
        for text in [
            format!("{}// keep\n", e.before),
            e.before.replace("app.tick();", "setup(); app.tick();"),
            "fn main() { todo!() }".into(),
        ] {
            fs::write(&e.file, &text).unwrap();
            assert!(Entry::inspect(&w, 0, target).is_err());
        }
        let changed = include_str!("../templates/app.rs.in");
        fs::write(&e.file, changed).unwrap();
        assert!(Entry::inspect(&w, 0, target).is_ok());
        assert!(apply(&w, 0, target, 1, false, &review).is_err());
        assert_eq!(fs::read_to_string(e.file).unwrap(), changed);
    }

    #[test]
    fn conditional_export_and_custom_wrapper_are_not_assumed() {
        let (_dir, w, target) = fixture();
        let lib = w.root.join("game/src/lib.rs");
        let original = fs::read_to_string(&lib).unwrap();
        fs::write(
            &lib,
            original.replace("Game::build()", "setup(); Game::build()"),
        )
        .unwrap();
        assert!(Entry::inspect(&w, 0, target).is_err());
        fs::write(&lib, format!("#[cfg(test)]\n{original}")).unwrap();
        assert!(Entry::inspect(&w, 0, target).is_err());
    }

    #[test]
    fn recheck_dependencies_and_runtime() {
        let (_dir, w, target) = fixture();
        let e = Entry::inspect(&w, 0, target).unwrap();
        let review = e.plan(&w.root, 0, true).unwrap();
        let manifest = &w.members[0].manifest;
        let content = fs::read_to_string(manifest).unwrap();
        fs::write(manifest, content.split("engine=").next().unwrap()).unwrap();
        assert!(apply(&w, 0, target, 0, true, &review).is_err());
        fs::write(manifest, content.replace("path=", "optional=true,path=")).unwrap();
        fs::write(&e.file, "fn main() {}").unwrap();
        let fresh = Workspace::load(&w.root).unwrap();
        let empty = Entry::inspect(&fresh, 0, target).unwrap();
        assert!(empty.builders.is_empty());
        assert!(empty.plan(&fresh.root, 0, false).is_err());
    }
}
