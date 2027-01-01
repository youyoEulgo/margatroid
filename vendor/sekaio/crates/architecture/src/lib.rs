//! Workspace-wide checks of declared Cargo dependency edges, independent of
//! enabled features and the host platform.
use cargo_metadata::{Metadata, MetadataCommand, Package};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    #[default]
    Off,
    Warn,
    Strict,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    /// Only the absence of a label denotes a foundation library.
    #[default]
    #[serde(skip_deserializing)]
    Foundation,
    Core,
    Plugin,
    Compose,
    App,
}

impl Role {
    pub fn permits(self, dependency: Self) -> bool {
        use Role::*;
        match dependency {
            Foundation => true,
            Core => matches!(self, Plugin | Compose | App),
            Plugin => matches!(self, Compose | App),
            Compose => self == App,
            App => false,
        }
    }
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct WorkspaceSettings {
    architecture: Mode,
}
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct PackageSettings {
    role: Role,
}

fn settings<T: serde::de::DeserializeOwned + Default>(
    metadata: &serde_json::Value,
) -> Result<T, serde_json::Error> {
    match metadata.get("sekaio") {
        Some(v) => serde_json::from_value(v.clone()),
        None => Ok(T::default()),
    }
}

#[derive(Debug, Serialize)]
pub struct Report {
    pub mode: Mode,
    pub manifests: Vec<PathBuf>,
    pub checked_edges: usize,
    /// Configuration mistakes cannot silently turn strict into warn or off.
    pub errors: Vec<String>,
    pub violations: Vec<String>,
}
impl Report {
    pub fn failed(&self) -> bool {
        !self.errors.is_empty() || (self.mode == Mode::Strict && !self.violations.is_empty())
    }
}

/// Role of a workspace member, including unlabelled foundation crates.
pub fn member_role(pkg: &Package) -> Result<Role, serde_json::Error> {
    settings::<PackageSettings>(&pkg.metadata).map(|cfg| cfg.role)
}

fn directory(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_owned())
}

pub fn check(manifest: &Path) -> Result<Report, cargo_metadata::Error> {
    let meta = MetadataCommand::new()
        .manifest_path(manifest)
        .no_deps()
        .other_options(vec!["--offline".into()])
        .exec()?;
    Ok(analyze(&meta))
}

/// Compare member paths, not package names: an external namesake is not a member.
pub fn analyze(meta: &Metadata) -> Report {
    let root = meta.workspace_root.join("Cargo.toml").into_std_path_buf();
    let members = meta.workspace_packages();
    let mut manifests = vec![root.clone()];
    manifests.extend(
        members
            .iter()
            .map(|p| p.manifest_path.as_std_path().to_owned()),
    );
    manifests.sort();
    manifests.dedup();
    let mut report = Report {
        mode: Mode::Off,
        manifests,
        checked_edges: 0,
        errors: vec![],
        violations: vec![],
    };
    match settings::<WorkspaceSettings>(&meta.workspace_metadata) {
        Ok(cfg) => report.mode = cfg.architecture,
        Err(e) => report.errors.push(format!(
            "{} [workspace.metadata.sekaio]: {e}",
            root.display()
        )),
    }
    if report.mode == Mode::Off && report.errors.is_empty() {
        return report;
    }
    let mut roles = HashMap::new();
    for pkg in &members {
        match member_role(pkg) {
            Ok(role) => {
                roles.insert(
                    directory(pkg.manifest_path.parent().unwrap().as_std_path()),
                    (*pkg, role),
                );
            }
            Err(e) => report.errors.push(format!(
                "{} [package.metadata.sekaio]: {e}",
                pkg.manifest_path
            )),
        }
    }
    // --no-deps omits packages in separate workspaces. Read role declarations
    // directly, without resolving features or executing external build scripts.
    let mut external = HashMap::new();
    for dep in members.iter().flat_map(|p| &p.dependencies) {
        let Some(path) = dep.path.as_ref() else {
            continue;
        };
        let dir = directory(path.as_std_path());
        if roles.contains_key(&dir) || external.contains_key(&dir) {
            continue;
        }
        let file = dir.join("Cargo.toml");
        report.manifests.push(file.clone());
        let role = match external_role(&file) {
            Ok(role) => role,
            Err(e) => {
                report.errors.push(format!("{}: {e}", file.display()));
                None
            }
        };
        external.insert(dir, role);
    }
    report.manifests.sort();
    report.manifests.dedup();
    for &(pkg, role) in roles.values() {
        check_edges(pkg, role, &roles, &external, &mut report);
    }
    report.errors.sort();
    report.violations.sort();
    report
}

fn external_role(file: &Path) -> Result<Option<Role>, String> {
    let source = std::fs::read_to_string(file).map_err(|e| e.to_string())?;
    let doc = source
        .parse::<toml_edit::DocumentMut>()
        .map_err(|e| e.to_string())?;
    let Some(cfg) = doc
        .get("package")
        .and_then(|p| p.get("metadata"))
        .and_then(|m| m.get("sekaio"))
    else {
        return Ok(None);
    };
    let table = cfg
        .as_table_like()
        .ok_or("invalid package.metadata.sekaio")?;
    if table.iter().any(|(k, _)| k != "role") {
        return Err("unknown package.metadata.sekaio key".into());
    }
    let Some(value) = table.get("role") else {
        return Ok(Some(Role::Foundation));
    };
    serde_json::from_value(serde_json::Value::from(
        value.as_str().ok_or("expected role name")?,
    ))
    .map(Some)
    .map_err(|e| e.to_string())
}

fn check_edges(
    pkg: &Package,
    role: Role,
    roles: &HashMap<PathBuf, (&Package, Role)>,
    external: &HashMap<PathBuf, Option<Role>>,
    report: &mut Report,
) {
    for dep in &pkg.dependencies {
        let Some(path) = &dep.path else { continue };
        let dir = directory(path.as_std_path());
        let Some(to) = roles
            .get(&dir)
            .map(|(_, role)| *role)
            .or_else(|| external.get(&dir).copied().flatten())
        else {
            continue;
        };
        report.checked_edges += 1;
        if role.permits(to) {
            continue;
        }
        let mut details = vec![dep.kind.to_string()];
        if let Some(alias) = &dep.rename {
            details.push(format!("alias={alias}"));
        }
        if dep.optional {
            details.push("optional".into());
        }
        if let Some(target) = &dep.target {
            details.push(format!("target={target}"));
        }
        report.violations.push(format!(
            "{}: {} ({role:?}) -> {} ({to:?}) [{}] is not allowed",
            pkg.manifest_path,
            pkg.name,
            dep.name,
            details.join(", ")
        ));
    }
}

/// Call from the build script of a workspace member selected by Cargo.
pub fn check_build() {
    let dir = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("Cargo build script"));
    let report = check(&dir.join("Cargo.toml"))
        .expect("cannot load workspace for Sekaio architecture check");
    for file in &report.manifests {
        println!("cargo:rerun-if-changed={}", file.display());
    }
    for error in &report.errors {
        println!("cargo::error={error}");
    }
    let severity = if report.mode == Mode::Warn {
        "warning"
    } else {
        "error"
    };
    for violation in &report.violations {
        println!("cargo::{severity}={violation}");
    }
}
