use crate::source::Change;
use cargo_metadata::{Metadata, MetadataCommand};
use std::{
    collections::BTreeSet,
    fs::{self, File},
    io::{self, Write},
    path::{Component, Path, PathBuf},
};
use toml_edit::{Array, DocumentMut, InlineTable, Item, Value, value};

const APPLICATION_FILES: &[(&str, &str)] = &[
    ("app/Cargo.toml", include_str!("../templates/entry.toml")),
    ("app/src/main.rs", include_str!("../templates/entry.rs.in")),
    (
        "compose/Cargo.toml",
        include_str!("../templates/compose.toml"),
    ),
    (
        "compose/src/lib.rs",
        include_str!("../templates/compose.rs.in"),
    ),
];
const DOMAIN_FILES: &[(&str, &str)] = &[
    ("core/Cargo.toml", include_str!("../templates/core.toml")),
    ("core/src/lib.rs", include_str!("../templates/core.rs.in")),
    (
        "core/src/types.rs",
        include_str!("../templates/types.rs.in"),
    ),
    (
        "plugin/Cargo.toml",
        include_str!("../templates/plugin.toml"),
    ),
    (
        "plugin/src/lib.rs",
        include_str!("../templates/plugin.rs.in"),
    ),
    (
        "plugin/src/handler.rs",
        include_str!("../templates/handler.rs.in"),
    ),
];
const NEED_SEKAIO: &str = "Define sekaio in [workspace.dependencies] in the root Cargo.toml. Without it, exactly one unambiguous local sekaio path dependency is required.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Domain,
    Application,
    Foundation,
    App,
    Compose,
    Core,
    Plugin,
}
impl Kind {
    pub const ALL: [Self; 7] = [
        Self::Domain,
        Self::Application,
        Self::Foundation,
        Self::App,
        Self::Compose,
        Self::Core,
        Self::Plugin,
    ];
    pub fn key(self) -> &'static str {
        match self {
            Self::Domain => "domain",
            Self::Application => "application",
            Self::Foundation => "foundation",
            Self::App => "app",
            Self::Compose => "compose",
            Self::Core => "core",
            Self::Plugin => "plugin",
        }
    }
    pub fn from_key(key: &str) -> Option<Self> {
        if key == "lib" {
            return Some(Self::Foundation);
        }
        Self::ALL.into_iter().find(|k| k.key() == key)
    }
    pub fn parent(self) -> &'static str {
        if matches!(self, Self::App | Self::Application) {
            "apps"
        } else {
            "crates"
        }
    }
    fn pair(self) -> Option<[&'static str; 2]> {
        match self {
            Self::Domain => Some(["core", "plugin"]),
            Self::Application => Some(["app", "compose"]),
            _ => None,
        }
    }
    pub fn packages(self, name: &str) -> Vec<(&'static str, String)> {
        match self.pair() {
            Some(roles) => roles
                .into_iter()
                .map(|r| (r, format!("{name}_{r}")))
                .collect(),
            None => vec![("", name.to_owned())],
        }
    }
    pub fn validate(self, name: &str) -> Result<(), String> {
        if self.pair().is_some() {
            return validate_pair(name);
        }
        if !name.starts_with(|c: char| c.is_ascii_lowercase())
            || name.split(['-', '_']).any(|part| {
                part.is_empty()
                    || !part
                        .bytes()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
            })
        {
            return Err("Use a lowercase package name, e.g. game_client or game-client.".into());
        }
        // Cargo normalizes hyphens to underscores in crate names.
        const RESERVED: &str = "sekaio core std alloc proc_macro test self super crate as break
            const continue else enum extern false fn for if impl in let loop match mod move
            mut pub ref return static struct trait true type unsafe use where while async
            await dyn abstract become box do final macro override priv typeof unsized virtual yield try gen";
        let ident = name.replace('-', "_");
        if RESERVED.split_whitespace().any(|word| word == ident) {
            return Err(format!("Choose a different name: {name} is reserved."));
        }
        Ok(())
    }
    fn files(self, name: &str) -> Vec<(&'static str, String)> {
        let template = match self {
            Self::Domain | Self::Application => {
                let files = if self == Self::Domain {
                    DOMAIN_FILES
                } else {
                    APPLICATION_FILES
                };
                return files
                    .iter()
                    .map(|&(path, s)| (path, s.to_owned()))
                    .collect();
            }
            Self::Foundation => include_str!("../templates/foundation.rs.in"),
            Self::App => include_str!("../templates/app.rs.in"),
            Self::Compose => include_str!("../templates/compose.rs.in"),
            Self::Core => include_str!("../templates/core.rs.in"),
            Self::Plugin => include_str!("../templates/single-plugin.rs.in"),
        };
        let mut manifest = format!(
            "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2024\"\npublish = false\n"
        );
        if self != Self::Foundation {
            manifest.push_str(&format!(
                "\n[package.metadata.sekaio]\nrole = \"{}\"\n",
                self.key()
            ));
            if self != Self::App {
                manifest.push_str("\n[dependencies]\nsekaio = {{dependency}}\n");
            }
            if self == Self::Compose {
                manifest.push_str("sekaio-runtime = {{runtime}}\n");
            }
        }
        let entry = if self == Self::App {
            "src/main.rs"
        } else {
            "src/lib.rs"
        };
        let mut files = vec![("Cargo.toml", manifest), (entry, template.to_owned())];
        if self == Self::Core {
            files.push((
                "src/types.rs",
                include_str!("../templates/types.rs.in").to_owned(),
            ));
        }
        files
    }
}

fn validate_pair(name: &str) -> Result<(), String> {
    if !name.starts_with(|c: char| c.is_ascii_lowercase())
        || name.split('_').any(|part| {
            part.is_empty()
                || !part
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        })
    {
        return Err("Use lowercase snake_case starting with a letter, e.g. player_stats.".into());
    }
    Ok(())
}

fn metadata(manifest: &Path) -> Result<Metadata, String> {
    // Cargo looks up .cargo/config.toml from cwd, not from --manifest-path.
    let cwd = manifest.ancestors().last().unwrap();
    let meta = MetadataCommand::new()
        .current_dir(cwd)
        .manifest_path(manifest)
        .no_deps()
        .other_options(vec!["--offline".into()])
        .exec()
        .map_err(|e| format!("cargo metadata --offline --no-deps failed: {e}"))?;
    if Some(meta.workspace_root.as_std_path()) != manifest.parent() {
        return Err("Select the Cargo workspace root.".into());
    }
    Ok(meta)
}

fn inherited() -> Value {
    let mut spec = InlineTable::new();
    spec.insert("workspace", true.into());
    spec.into()
}

// Only share the foundation's source, never its feature flags.
pub(crate) fn plugin_dependency(
    root: &Path,
    workspace: Option<&Item>,
    package: &Path,
    foundation: &Item,
    name: &str,
) -> Result<Value, String> {
    let shared = workspace.and_then(|ws| ws.get("dependencies"));
    if let Some(plugin) = shared.and_then(|deps| deps.get(name)) {
        if plugin
            .get("package")
            .is_some_and(|p| p.as_str() != Some(name))
        {
            return Err(format!(
                "Expected workspace.dependencies.{name} to refer to {name}"
            ));
        }
        return Ok(inherited());
    }
    let inherited = foundation.get("workspace").and_then(Item::as_bool) == Some(true);
    let spec = if inherited {
        shared
            .and_then(|deps| deps.get("sekaio"))
            .ok_or(NEED_SEKAIO)?
    } else {
        foundation
    };
    if let Some(path) = spec.get("path").and_then(Item::as_str) {
        let suffix = Path::new("crates").join(name.strip_prefix("sekaio-").unwrap());
        if inherited || Path::new(path).is_absolute() {
            return relative_dependency(package, &root.join(path).join(suffix));
        }
        return path_dependency(&Path::new(path).join(suffix));
    }
    if let Some(version) = spec.as_str() {
        return Ok(version.into());
    }
    let mut source = InlineTable::new();
    for key in ["version", "registry", "git", "rev", "tag", "branch"] {
        if let Some(v) = spec.get(key).and_then(Item::as_str) {
            source.insert(key, v.into());
        }
    }
    if !source.contains_key("version") && !source.contains_key("git") {
        return Err(format!("Define {name} in [workspace.dependencies]"));
    }
    Ok(source.into())
}

fn dependency(workspace: &Item, meta: &Metadata, package: &Path) -> Result<Value, String> {
    if let Some(dep) = workspace
        .get("dependencies")
        .and_then(|deps| deps.get("sekaio"))
    {
        if dep
            .get("package")
            .is_some_and(|p| p.as_str() != Some("sekaio"))
        {
            return Err(NEED_SEKAIO.into());
        }
        let mut source = inherited();
        // Generated modules use definition macros even in a minimal workspace.
        if dep.get("default-features").and_then(Item::as_bool) == Some(false) {
            let mut features = Array::new();
            features.push("macros");
            source
                .as_inline_table_mut()
                .unwrap()
                .insert("features", features.into());
        }
        return Ok(source);
    }
    if let Some(framework) = meta
        .workspace_packages()
        .into_iter()
        .find(|p| p.name.as_str() == "sekaio")
    {
        return relative_dependency(
            package,
            framework.manifest_path.parent().unwrap().as_std_path(),
        );
    }
    let mut paths = BTreeSet::new();
    for dep in meta
        .workspace_packages()
        .iter()
        .flat_map(|p| &p.dependencies)
        .filter(|d| d.name == "sekaio")
    {
        let path = dep.path.as_ref().ok_or(NEED_SEKAIO)?;
        paths.insert(
            path.canonicalize()
                .map_err(|e| format!("{NEED_SEKAIO} {e}"))?,
        );
    }
    if paths.len() != 1 {
        return Err(NEED_SEKAIO.into());
    }
    let target = paths.first().unwrap();
    let source =
        fs::read_to_string(target.join("Cargo.toml")).map_err(|e| format!("{NEED_SEKAIO} {e}"))?;
    let doc = source.parse::<DocumentMut>().map_err(|_| NEED_SEKAIO)?;
    if doc
        .get("package")
        .and_then(|p| p.get("name"))
        .and_then(Item::as_str)
        != Some("sekaio")
    {
        return Err(NEED_SEKAIO.into());
    }
    relative_dependency(package, target)
}
fn path_dependency(path: &Path) -> Result<Value, String> {
    let mut spec = InlineTable::new();
    spec.insert("path", portable(path)?.into());
    Ok(spec.into())
}
fn relative_dependency(package: &Path, target: &Path) -> Result<Value, String> {
    let mut relative = PathBuf::new();
    for base in package.ancestors() {
        if let Ok(rest) = target.strip_prefix(base) {
            relative.push(rest);
            return path_dependency(&relative);
        }
        relative.push("..");
    }
    Err(NEED_SEKAIO.into())
}

fn portable(path: &Path) -> Result<String, String> {
    let s = path.to_str().ok_or("Expected a UTF-8 path.")?;
    if !cfg!(windows) && s.contains('\\') {
        return Err("Invalid path separator.".into());
    }
    Ok(s.replace('\\', "/"))
}

// Track successful exclusive creates, including partially written files. Never
// remove a tree: a failed operation may leave unrelated entries in a directory.
#[derive(Default)]
struct Created {
    dirs: Vec<PathBuf>,
    files: Vec<PathBuf>,
}

impl Created {
    fn mkdir(&mut self, path: &Path, allow_existing: bool) -> io::Result<()> {
        match fs::create_dir(path) {
            Ok(()) => self.dirs.push(path.to_owned()),
            Err(e) if allow_existing && e.kind() == io::ErrorKind::AlreadyExists => {
                if !fs::symlink_metadata(path)?.is_dir() {
                    return Err(io::Error::other(format!(
                        "Not a real directory: {}",
                        path.display()
                    )));
                }
            }
            Err(e) => return Err(io::Error::new(e.kind(), format!("{}: {e}", path.display()))),
        }
        Ok(())
    }

    fn generate(
        &mut self,
        kind: Kind,
        root: &Path,
        parent: &Path,
        name: &str,
        files: &[Change],
    ) -> io::Result<()> {
        let mut dir = root.to_owned();
        for part in parent {
            dir.push(part);
            self.mkdir(&dir, true)?;
        }
        dir.push(name);
        self.mkdir(&dir, false)?;
        for (sub, _) in kind.packages(name) {
            if !sub.is_empty() {
                self.mkdir(&dir.join(sub), false)?;
            }
            self.mkdir(&dir.join(sub).join("src"), false)?;
        }
        for file in files {
            let mut out = File::create_new(&file.path)?;
            self.files.push(file.path.clone());
            out.write_all(file.after.as_bytes())?;
        }
        Ok(())
    }

    fn rollback(self, error: &mut String) {
        for result in self
            .files
            .iter()
            .map(fs::remove_file)
            .chain(self.dirs.iter().rev().map(fs::remove_dir))
        {
            if let Err(e) = result {
                error.push_str(&format!("; cleanup failed: {e}"));
            }
        }
    }
}

fn replace_manifest(path: &Path, expected: &str, text: &str) -> io::Result<()> {
    let mut tmp = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
    tmp.write_all(text.as_bytes())?;
    let info = fs::symlink_metadata(path)?;
    if !info.is_file() || fs::read_to_string(path)? != expected {
        return Err(io::Error::other("Cargo.toml changed during generation"));
    }
    tmp.as_file().set_permissions(info.permissions())?;
    tmp.persist(path)?;
    Ok(())
}

pub fn create(kind: Kind, root: &Path, parent: &Path, name: &str) -> Result<(), String> {
    generate(kind, root, parent, name, true).map(drop)
}

fn render(
    kind: Kind,
    root: &Path,
    dir: &Path,
    name: &str,
    dep: &str,
    runtime: &str,
) -> Vec<Change> {
    let mut domain = String::new();
    for part in name.split(['_', '-']) {
        domain.push_str(&part[..1].to_ascii_uppercase());
        domain.push_str(&part[1..]);
    }
    let mut changes = Vec::new();
    for (path, template) in kind.files(name) {
        let text = template
            .replace("{{name}}", name)
            .replace("{{ident}}", &name.replace('-', "_"))
            .replace("{{Domain}}", &domain)
            .replace("{{dependency}}", dep)
            .replace("{{runtime}}", runtime);
        changes.push(Change {
            root: root.to_owned(),
            path: dir.join(path),
            before: String::new(),
            after: text,
        });
    }
    changes
}

pub fn generate(
    kind: Kind,
    root: &Path,
    parent: &Path,
    name: &str,
    apply: bool,
) -> Result<Vec<Change>, String> {
    kind.validate(name)?;
    let parent = if parent.as_os_str().is_empty() {
        Path::new(kind.parent())
    } else {
        parent
    };
    if parent
        .components()
        .any(|c| !matches!(c, Component::Normal(_)))
        || portable(parent)?.contains(['*', '?', '[', ']', ':'])
    {
        return Err("Expected a relative parent directory such as crates/game.".into());
    }
    let root = root.canonicalize().map_err(|e| e.to_string())?;
    let manifest = root.join("Cargo.toml");
    if !fs::symlink_metadata(&manifest)
        .map_err(|e| e.to_string())?
        .is_file()
    {
        return Err("Expected a regular root Cargo.toml, not a symlink.".into());
    }
    let original = fs::read_to_string(&manifest).map_err(|e| e.to_string())?;
    let mut doc = original.parse::<DocumentMut>().map_err(|e| e.to_string())?;
    let workspace = doc
        .get_mut("workspace")
        .ok_or("Expected [workspace] in the root Cargo.toml.")?;
    let before = metadata(&manifest)?;
    let packages = kind.packages(name);
    for pkg in before.workspace_packages() {
        if packages
            .iter()
            .any(|(_, new)| pkg.name.replace('-', "_") == new.replace('-', "_"))
        {
            return Err(format!("Package {} already exists.", pkg.name));
        }
    }
    let dir = parent.join(name);
    // Resolve relative paths from the package that consumes the foundation.
    let source = root.join(&dir).join(match kind {
        Kind::Application => "compose",
        Kind::Domain => "core",
        _ => "",
    });
    let mut dep = String::new();
    let mut runtime = String::new();
    if !matches!(kind, Kind::Foundation | Kind::App) {
        let foundation = dependency(workspace, &before, &source)?;
        dep = foundation.to_string();
        if matches!(kind, Kind::Application | Kind::Compose) {
            runtime = plugin_dependency(
                &root,
                Some(workspace),
                &source,
                &Item::Value(foundation),
                "sekaio-runtime",
            )?
            .to_string();
        }
    }
    if workspace.get("members").is_none() {
        workspace["members"] = value(Array::new());
    }
    let members = workspace["members"]
        .as_array_mut()
        .ok_or("Expected workspace.members to be an array.")?;
    for (sub, _) in &packages {
        let member = if sub.is_empty() {
            dir.clone()
        } else {
            dir.join(sub)
        };
        members.push(portable(&member)?);
    }
    let mut updated = doc.to_string();
    if original.contains("\r\n") {
        updated = updated.replace("\r\n", "\n").replace('\n', "\r\n");
    }
    let mut changes = render(kind, &root, &root.join(&dir), name, &dep, &runtime);
    changes.push(Change {
        root: root.clone(),
        path: manifest.clone(),
        before: original.clone(),
        after: updated.clone(),
    });
    if !apply {
        let mut path = root.clone();
        for part in &dir {
            path.push(part);
            match fs::symlink_metadata(&path) {
                Ok(info) if !info.is_dir() || path == root.join(&dir) => {
                    return Err(format!(
                        "Cannot create {}: path already exists",
                        path.display()
                    ));
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => break,
                Err(e) => return Err(e.to_string()),
                _ => {}
            }
        }
        return Ok(changes);
    }
    let mut created = Created::default();
    let mut published = false;
    let result =
        (|| {
            created
                .generate(kind, &root, parent, name, &changes[..changes.len() - 1])
                .map_err(|e| e.to_string())?;
            replace_manifest(&manifest, &original, &updated).map_err(|e| e.to_string())?;
            published = true;
            let after = metadata(&manifest)?;
            for (sub, package) in &packages {
                let path = root.join(&dir).join(sub).join("Cargo.toml");
                if !after.workspace_packages().iter().any(|pkg| {
                    pkg.name.as_str() == package && pkg.manifest_path.as_std_path() == path
                }) {
                    return Err(format!(
                        "Cargo did not register {} as a workspace member.",
                        path.display()
                    ));
                }
            }
            Ok(())
        })();
    result.map(|()| changes).map_err(|mut error| {
        if published && let Err(e) = replace_manifest(&manifest, &updated, &original) {
            error.push_str(&format!("; failed to restore Cargo.toml: {e}"));
        }
        created.rollback(&mut error);
        error
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::{TempDir, tempdir};

    fn create(root: &Path, parent: &Path, name: &str) -> Result<(), String> {
        super::create(Kind::Domain, root, parent, name)
    }
    const BUSINESS: &str = "# keep me\n[workspace]\nresolver = '3'\nmembers = [] # members\n\n[workspace.dependencies]\nsekaio = '1' # shared\n";

    fn workspace(text: &str) -> TempDir {
        let dir = tempdir().unwrap();
        fs::write(dir.path().join("Cargo.toml"), text).unwrap();
        dir
    }

    fn package(dir: &Path, name: &str, extra: &str) {
        fs::create_dir_all(dir.join("src")).unwrap();
        fs::write(dir.join("src/lib.rs"), "").unwrap();
        fs::write(
            dir.join("Cargo.toml"),
            format!("[package]\nname = '{name}'\nversion = '1.0.0'\nedition = '2024'\n{extra}"),
        )
        .unwrap();
    }

    #[test]
    fn foundation_needs_no_engine_or_role_tag() {
        let ws = workspace(
            "[workspace]\nmembers=[]\n[workspace.metadata.sekaio]\narchitecture='strict'\n",
        );
        let root = ws.path();
        super::create(Kind::Foundation, root, Path::new(""), "shared-types").unwrap();
        let meta = metadata(&root.canonicalize().unwrap().join("Cargo.toml")).unwrap();
        let pkg = meta.workspace_packages()[0];
        assert!(pkg.dependencies.is_empty());
        assert!(pkg.metadata.get("sekaio").is_none());
        assert!(root.join("crates/shared-types/src/lib.rs").is_file());
        assert!(super::create(Kind::Foundation, root, Path::new("other"), "shared_types").is_err());
        super::create(Kind::App, root, Path::new(""), "client").unwrap();
        assert_eq!(
            fs::read_to_string(root.join("apps/client/src/main.rs")).unwrap(),
            "fn main() {}\n"
        );
        assert!(
            !fs::read_to_string(root.join("apps/client/Cargo.toml"))
                .unwrap()
                .contains("[dependencies]")
        );
    }

    #[test]
    fn single_packages_have_matching_roles_and_targets() {
        let ws = workspace(BUSINESS);
        let root = ws.path();
        for (kind, name) in [
            (Kind::App, "game-client"),
            (Kind::Compose, "game_compose"),
            (Kind::Core, "combat"),
            (Kind::Plugin, "sound_plugin"),
        ] {
            super::create(kind, root, Path::new(""), name).unwrap();
            let dir = root.join(kind.parent()).join(name);
            let manifest = fs::read_to_string(dir.join("Cargo.toml"))
                .unwrap()
                .parse::<DocumentMut>()
                .unwrap();
            assert_eq!(
                manifest["package"]["metadata"]["sekaio"]["role"].as_str(),
                Some(kind.key())
            );
            let entry = if kind == Kind::App {
                "src/main.rs"
            } else {
                "src/lib.rs"
            };
            let source = fs::read_to_string(dir.join(entry)).unwrap();
            assert!(!source.contains("{{"));
            if kind == Kind::Plugin {
                assert!(source.contains("pub fn run_sound_plugin"));
                assert!(!source.contains("impl Plugin"));
            }
        }
        for invalid in ["crate", "../agent", "a--b", "Bad", "proc-macro", "sekaio"] {
            assert!(Kind::App.validate(invalid).is_err());
        }
    }

    #[test]
    fn application_is_a_pair_with_an_explicit_composition_root() {
        let ws = workspace(BUSINESS);
        let root = ws.path();
        let kind = Kind::Application;
        assert!(kind.validate("bad-name").is_err());
        super::create(kind, root, Path::new(""), "game_client").unwrap();
        let meta = metadata(&root.canonicalize().unwrap().join("Cargo.toml")).unwrap();
        assert_eq!(meta.workspace_members.len(), 2);
        for pkg in meta.workspace_packages() {
            let role = pkg.metadata["sekaio"]["role"].as_str().unwrap();
            assert_eq!(pkg.name.as_str(), format!("game_client_{role}"));
            let names: Vec<_> = pkg.dependencies.iter().map(|d| d.name.as_str()).collect();
            if role == "app" {
                assert_eq!(names, ["game_client_compose"]);
            } else {
                assert_eq!(names, ["sekaio", "sekaio-runtime"]);
            }
        }
        let dir = root.join("apps/game_client");
        let main = fs::read_to_string(dir.join("app/src/main.rs")).unwrap();
        assert!(main.contains("game_client_compose::build_app()"));
        let assembly = fs::read_to_string(dir.join("compose/src/lib.rs")).unwrap();
        assert!(assembly.contains("sekaio::compose!"));
        assert!(assembly.contains("GameClient::build()"));
        assert!(assembly.contains("pub fn build_app() -> GameClient"));
        assert!(dir.join("compose/src/lib.rs").is_file());
        assert!(super::create(kind, root, Path::new("more"), "game_client").is_err());
        assert!(!root.join("more").exists());
    }

    #[test]
    fn runtime_prefers_workspace_then_matches_foundation_source() {
        let runtime = |spec: &str| {
            let ws = workspace(&BUSINESS.replace("'1' # shared", spec));
            let plan = generate(Kind::Compose, ws.path(), Path::new(""), "client", false).unwrap();
            let doc = plan[0].after.parse::<DocumentMut>().unwrap();
            doc["dependencies"]["sekaio-runtime"].clone()
        };
        assert_eq!(
            runtime("'2'\nsekaio-runtime='3'")["workspace"].as_bool(),
            Some(true)
        );
        assert_eq!(runtime("'2'").as_str(), Some("2"));
        assert_eq!(
            runtime("{ path='engine' }")["path"].as_str(),
            Some("../../engine/crates/runtime")
        );
        let git = runtime(
            "{ git='https://example.org/engine', tag='v2', version='2', features=['inspector'] }",
        );
        assert_eq!(git["git"].as_str(), Some("https://example.org/engine"));
        assert_eq!(git["tag"].as_str(), Some("v2"));
        assert_eq!(git["version"].as_str(), Some("2"));
        assert!(git.get("features").is_none());
    }

    #[test]
    fn snake_case() {
        for bad in [
            "", "9foo", "foo_", "_foo", "foo__bar", "Foo", "a-b", "a b", "../x", "a/b", "é",
        ] {
            assert!(validate_pair(bad).is_err(), "{bad}");
        }
        for good in ["a", "player_stats", "map2_data"] {
            validate_pair(good).unwrap();
        }
    }

    #[test]
    fn registers_both_members_and_preserves_comments() {
        let ws = workspace(BUSINESS);
        let root = ws.path();
        create(root, Path::new("crates/game"), "player_stats").unwrap();
        let manifest = root.join("Cargo.toml").canonicalize().unwrap();
        let text = fs::read_to_string(&manifest).unwrap();
        for keep in [
            "# keep me",
            "# members",
            "sekaio = '1' # shared",
            "resolver = '3'",
        ] {
            assert!(text.contains(keep));
        }
        let meta = metadata(&manifest).unwrap();
        assert_eq!(meta.workspace_members.len(), 2);
        for pkg in meta.workspace_packages() {
            let role = pkg.metadata["sekaio"]["role"].as_str().unwrap();
            assert_eq!(pkg.name.as_str(), format!("player_stats_{role}"));
            assert!(pkg.dependencies.iter().any(|d| d.name == "sekaio"));
            if role == "plugin" {
                assert!(
                    pkg.dependencies
                        .iter()
                        .any(|d| d.name == "player_stats_core" && d.path.is_some())
                );
            }
        }
        let dir = root.join("crates/game/player_stats");
        for (path, _) in DOMAIN_FILES {
            let text = fs::read_to_string(dir.join(path)).unwrap();
            assert!(!text.contains("{{"));
            if path.ends_with("types.rs") || path.ends_with("handler.rs") {
                assert!(
                    text.contains("PlayerStatsRequested") && text.contains("PlayerStatsCompleted")
                );
            }
        }
        let plugin = fs::read_to_string(dir.join("plugin/src/lib.rs")).unwrap();
        assert!(plugin.contains("pub use handler::handle_player_stats;"));
        assert!(!plugin.contains("add_system"));
        assert!(create(root, Path::new("other"), "player_stats").is_err());
        assert!(!root.join("other").exists());
        assert_eq!(fs::read_to_string(manifest).unwrap(), text);
        assert!(!root.join("Cargo.lock").exists());
    }

    #[test]
    fn reuses_unique_relative_path_with_default_parent() {
        let ws = workspace("[workspace]\nmembers = ['app']\n");
        let root = ws.path();
        package(&root.join("engine"), "sekaio", "");
        package(
            &root.join("app"),
            "app",
            "[dependencies]\nsekaio = { path = '../engine' }",
        );
        create(root, Path::new(""), "health").unwrap();
        for role in ["core", "plugin"] {
            let path = root.join(format!("crates/health/{role}/Cargo.toml"));
            let doc = fs::read_to_string(path)
                .unwrap()
                .parse::<DocumentMut>()
                .unwrap();
            assert_eq!(
                doc["dependencies"]["sekaio"]["path"].as_str(),
                Some("../../../engine")
            );
        }
    }

    #[test]
    fn refuses_missing_or_ambiguous_sources() {
        let ws = workspace("[workspace]\nmembers = ['a', 'b']\nexclude = ['one', 'two']\n");
        let root = ws.path();
        for (app, engine) in [("a", "one"), ("b", "two")] {
            package(&root.join(app), app, "");
            package(&root.join(engine), "sekaio", "");
        }
        let check = || {
            let e = create(root, Path::new(""), "demo").unwrap_err();
            assert!(e.contains("[workspace.dependencies]"), "{e}");
            assert!(!root.join("crates").exists());
        };
        check();
        for (app, engine) in [("a", "one"), ("b", "two")] {
            package(
                &root.join(app),
                app,
                &format!("[dependencies]\nsekaio = {{ path = '../{engine}' }}"),
            );
        }
        check();
    }

    #[test]
    fn strict_framework_foundation_is_usable() {
        let ws = workspace(
            "[workspace]\nmembers = ['framework']\n[workspace.metadata.sekaio]\narchitecture = 'strict'\n",
        );
        package(&ws.path().join("framework"), "sekaio", "");
        create(ws.path(), Path::new(""), "demo").unwrap();
    }

    #[test]
    fn rejects_traversal_and_existing_directory() {
        let ws = workspace(BUSINESS);
        let root = ws.path();
        let dir = root.join("crates/demo");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("keep"), "original").unwrap();
        for parent in [
            Path::new("crates/../other"),
            root,
            Path::new("crates"),
            Path::new("*"),
        ] {
            assert!(create(root, parent, "demo").is_err());
        }
        assert_eq!(fs::read_to_string(dir.join("keep")).unwrap(), "original");
        assert_eq!(
            fs::read_to_string(root.join("Cargo.toml")).unwrap(),
            BUSINESS
        );
    }

    #[cfg(unix)]
    #[test]
    fn refuses_symlink_escape() {
        let ws = workspace(BUSINESS);
        let outside = tempdir().unwrap();
        std::os::unix::fs::symlink(outside.path(), ws.path().join("crates")).unwrap();
        assert!(create(ws.path(), Path::new("crates/game"), "demo").is_err());
        assert!(!outside.path().join("game").exists());
    }

    #[test]
    fn cargo_failure_restores_manifest_and_removes_only_new_paths() {
        // The unused workspace dependency becomes invalid only when inherited.
        let text = BUSINESS.replace("'1'", "{ path = 'missing' }");
        let ws = workspace(&text);
        let root = ws.path();
        fs::create_dir(root.join("crates")).unwrap();
        let e = create(root, Path::new("crates/game"), "demo").unwrap_err();
        assert!(e.contains("cargo metadata") && e.contains("missing"), "{e}");
        assert_eq!(fs::read_to_string(root.join("Cargo.toml")).unwrap(), text);
        assert!(root.join("crates").is_dir());
        assert!(!root.join("crates/game").exists());
    }
}
