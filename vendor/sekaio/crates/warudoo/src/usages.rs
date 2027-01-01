//! Reverse index of registrations in saved, top-level compose blocks.
mod contracts;

use crate::model::Workspace;
use cargo_metadata::{DependencyKind, Package, Target};
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    rc::Rc,
};
use syn::{Item, UseTree, Visibility};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Usage {
    pub assembly: usize,
    pub slot: usize,
    /// None identifies a schedule mount rather than a system inside it.
    pub system: Option<usize>,
}

#[derive(Default)]
pub struct Index {
    pub contracts: Vec<HashMap<String, usize>>,
    pub initializers: Vec<Vec<usize>>,
    pub registrations: Vec<Vec<Usage>>,
    // A path is only meaningful in its own composition's import context.
    pub paths: Vec<HashMap<String, usize>>,
}
pub fn index(w: &Workspace) -> Index {
    let mut result = Index {
        contracts: vec![HashMap::new(); w.definitions.len()],
        initializers: vec![vec![]; w.definitions.len()],
        registrations: vec![vec![]; w.definitions.len()],
        paths: vec![HashMap::new(); w.assemblies.len()],
    };

    let Some(mut resolver) = Resolver::new(w) else {
        return result;
    };
    for (i, d) in w.definitions.iter().enumerate() {
        for (relation, types) in &d.relations {
            for ty in types {
                let id = if matches!(relation.as_str(), "on" | "emits" | "spawns") {
                    resolver.contract(i, ty)
                } else {
                    // Preserve absolute dragged paths for other contract kinds.
                    let path = ty.replace(' ', "");
                    if !path.starts_with("::") && !path.starts_with("crate::") {
                        continue;
                    }
                    resolver.find(&d.package, &w.root.join(&d.file), &path)
                };
                if let Some(id) = id {
                    result.contracts[i].insert(ty.clone(), id);
                }
            }
        }
    }
    for (assembly, a) in w.assemblies.iter().enumerate() {
        if a.error.is_some() {
            continue;
        }
        for expression in &a.setup.resources {
            let Ok(expr) = syn::parse_str::<syn::Expr>(expression) else {
                continue;
            };
            let path = match expr {
                syn::Expr::Path(p) => p.path,
                syn::Expr::Struct(s) => s.path,
                syn::Expr::Call(c) => {
                    let syn::Expr::Path(mut p) = *c.func else {
                        continue;
                    };
                    if p.path.segments.len() > 1
                        && p.path.segments.last().is_some_and(|s| {
                            matches!(s.ident.to_string().as_str(), "default" | "new")
                        })
                    {
                        p.path.segments.pop();
                        p.path.segments.pop_punct();
                    }
                    p.path
                }
                _ => continue,
            };
            let path = quote::ToTokens::to_token_stream(&path)
                .to_string()
                .replace(' ', "");
            if let Some(id) = resolver.find(&a.package, &a.file, &path)
                && w.definitions[id].kind == "Resource"
                && result.initializers[id].last() != Some(&assembly)
            {
                result.initializers[id].push(assembly);
            }
        }
        for (slot, schedule) in a.schedules.iter().enumerate() {
            if let Some(id) = resolver.find(&a.package, &a.file, &schedule.label)
                && w.definitions[id].kind == "Schedule"
            {
                result.paths[assembly].insert(schedule.label.clone(), id);
                result.registrations[id].push(Usage {
                    assembly,
                    slot,
                    system: None,
                });
            }
            for (system, path) in schedule.systems.iter().enumerate() {
                if let Some(id) = resolver.find(&a.package, &a.file, path)
                    && w.definitions[id].kind == "System"
                {
                    result.paths[assembly].insert(path.clone(), id);
                    result.registrations[id].push(Usage {
                        assembly,
                        slot,
                        system: Some(system),
                    });
                }
            }
        }
    }
    result
}

pub fn lookup(w: &Workspace, assembly: usize, path: &str) -> Option<usize> {
    w.usages.paths.get(assembly)?.get(path).copied()
}

// Keep collisions as tombstones: even a third declaration cannot restore uniqueness.
fn insert<K: std::hash::Hash + Eq, V>(map: &mut HashMap<K, Option<V>>, key: K, value: Option<V>) {
    map.entry(key).and_modify(|v| *v = None).or_insert(value);
}

fn library(p: &Package) -> Option<&Target> {
    let mut libs = p
        .targets
        .iter()
        .filter(|t| t.is_lib() || t.is_rlib() || t.is_dylib());
    let lib = libs.next()?;
    libs.next().is_none().then_some(lib)
}

type Origin<'a> = (&'a Package, &'a Target);
type Externs<'a> = HashMap<String, Option<Origin<'a>>>;

// Match bindings::resolve's absolute extern paths. With no-deps metadata only
// a direct manifest path proves identity; never accept a proposed dependency.
fn externs<'a>(
    owner: &'a Package,
    dest: &Target,
    packages: &HashMap<&str, Option<&'a Package>>,
) -> Externs<'a> {
    let mut names = HashMap::new();
    if dest.is_bin()
        && let Some(lib) = library(owner)
    {
        insert(&mut names, lib.name.clone(), Some((owner, lib)));
    }
    let mut counts = HashMap::new();
    for dep in &owner.dependencies {
        *counts.entry(dep.name.as_str()).or_insert(0usize) += 1;
    }
    for dep in &owner.dependencies {
        let origin = packages
            .get(dep.name.as_str())
            .copied()
            .flatten()
            .and_then(|p| {
                let dir = dep.path.as_ref()?;
                (dir.join("Cargo.toml") == p.manifest_path).then_some((p, library(p)?))
            });
        let key = dep.rename.as_deref().unwrap_or(&dep.name);
        let name = dep
            .rename
            .as_deref()
            .or_else(|| origin.map(|(_, lib)| lib.name.as_str()))
            .unwrap_or(key)
            .replace('-', "_");
        let valid = counts[dep.name.as_str()] == 1
            && dep.kind == DependencyKind::Normal
            && !dep.optional
            && dep.target.is_none()
            && !owner
                .targets
                .iter()
                .any(|t| t.name.replace('-', "_") == name)
            && !matches!(name.as_str(), "std" | "core" | "alloc" | "proc_macro");
        insert(&mut names, name, origin.filter(|_| valid));
    }
    names
}

#[derive(Default)]
struct Scope {
    names: HashMap<String, Option<Symbol>>,
    globs: Vec<Option<Symbol>>,
}

struct Symbol {
    public: bool,
    restricted: bool,
    crate_visible: bool,
    kind: Kind,
}

enum Kind {
    Definition(usize, usize),
    Module(Option<Rc<Scope>>),
    Import(String),
    Alias(Option<String>),
}

fn unconditional(attrs: &[syn::Attribute]) -> bool {
    !attrs.iter().any(|a| {
        ["cfg", "cfg_attr", "path", "test", "no_implicit_prelude"]
            .iter()
            .any(|k| a.path().is_ident(k))
    })
}

impl Scope {
    fn items(items: &[Item]) -> Self {
        let mut scope = Scope::default();
        for item in items {
            let (id, vis, attrs, kind) = match item {
                Item::Use(u) => {
                    scope.imports(
                        &u.tree,
                        if u.leading_colon.is_some() { "::" } else { "" },
                        &u.vis,
                        unconditional(&u.attrs),
                    );
                    continue;
                }
                Item::Fn(f) => {
                    let loc = f.sig.ident.span().start();
                    (
                        &f.sig.ident,
                        &f.vis,
                        &f.attrs,
                        Kind::Definition(loc.line, loc.column + 1),
                    )
                }
                Item::Struct(st) => {
                    let loc = st.ident.span().start();
                    (
                        &st.ident,
                        &st.vis,
                        &st.attrs,
                        Kind::Definition(loc.line, loc.column + 1),
                    )
                }
                Item::Enum(e) => {
                    let loc = e.ident.span().start();
                    (
                        &e.ident,
                        &e.vis,
                        &e.attrs,
                        Kind::Definition(loc.line, loc.column + 1),
                    )
                }
                Item::Type(t) => (&t.ident, &t.vis, &t.attrs, Kind::Alias(contracts::alias(t))),
                Item::Mod(m) => (
                    &m.ident,
                    &m.vis,
                    &m.attrs,
                    Kind::Module(
                        m.content
                            .as_ref()
                            .map(|(_, items)| Rc::new(Self::items(items))),
                    ),
                ),
                other => {
                    let id = match other {
                        Item::Const(i) => &i.ident,
                        Item::Static(i) => &i.ident,
                        Item::Union(i) => &i.ident,
                        Item::Trait(i) => &i.ident,
                        Item::ExternCrate(i) => i.rename.as_ref().map_or(&i.ident, |(_, id)| id),
                        _ => continue,
                    };
                    insert(
                        &mut scope.names,
                        id.to_string().trim_start_matches("r#").to_owned(),
                        None,
                    );
                    continue;
                }
            };
            scope.add(id.to_string(), vis, unconditional(attrs), kind);
        }
        scope
    }

    fn add(&mut self, name: String, vis: &Visibility, valid: bool, kind: Kind) {
        let symbol = valid.then_some(Symbol {
            public: matches!(vis, Visibility::Public(_)),
            restricted: matches!(vis, Visibility::Restricted(v) if v.path.is_ident("crate") || v.path.is_ident("super")),
            crate_visible: matches!(vis, Visibility::Restricted(v) if v.path.is_ident("crate")),
            kind,
        });
        match name.as_str() {
            "_" => (),
            "*" => self.globs.push(symbol),
            _ => insert(
                &mut self.names,
                name.trim_start_matches("r#").to_owned(),
                symbol,
            ),
        }
    }

    fn imports(&mut self, tree: &UseTree, prefix: &str, vis: &Visibility, valid: bool) {
        let (id, rename) = match tree {
            UseTree::Path(p) => {
                return self.imports(&p.tree, &format!("{prefix}{}::", p.ident), vis, valid);
            }
            UseTree::Group(g) => {
                for tree in &g.items {
                    self.imports(tree, prefix, vis, valid);
                }
                return;
            }
            UseTree::Glob(_) => {
                self.add(
                    "*".into(),
                    vis,
                    valid,
                    Kind::Import(prefix.trim_end_matches("::").to_owned()),
                );
                return;
            }
            UseTree::Name(n) => (&n.ident, None),
            UseTree::Rename(r) => (&r.ident, Some(r.rename.to_string())),
        };
        let path = if id == "self" {
            prefix.trim_end_matches("::").to_owned()
        } else {
            format!("{prefix}{id}")
        };
        let name = rename.unwrap_or_else(|| path.rsplit("::").next().unwrap().to_owned());
        self.add(name, vis, valid, Kind::Import(path));
    }

    // Expand only explicit root imports. A cycle or a conditional/shadowed
    // binding is not a reason to fall back to an extern of the same name.
    fn expand(&self, path: &str, external: bool) -> Option<(String, bool)> {
        let mut path = path.to_owned();
        let mut imported = false;
        for _ in 0..32 {
            let local = path
                .strip_prefix("crate::")
                .or_else(|| path.strip_prefix("self::"));
            if external && !imported && local.is_some() {
                return None;
            }
            let rest = local.unwrap_or(&path);
            let (head, tail) = rest.split_once("::").unwrap_or((rest, ""));
            let Some(entry) = self.names.get(head.trim_start_matches("r#")) else {
                if external
                    || local.is_some()
                    || (!self.globs.is_empty() && !path.starts_with("::"))
                {
                    return None;
                }
                return Some((format!("::{}", path.trim_start_matches("::")), imported));
            };
            let symbol = entry.as_ref()?;
            let Kind::Import(target) = &symbol.kind else {
                return Some((rest.to_owned(), imported));
            };
            if external && (!symbol.public || !tail.is_empty()) {
                return None;
            }
            imported = true;
            path = if tail.is_empty() {
                target.clone()
            } else {
                format!("{target}::{tail}")
            };
        }
        None
    }
}

// Resolve in the opposite direction from the editor: start with paths actually
// present, not every (compose target, System) pair. Keep only scope summaries,
// not syntax trees, and share them across targets and blocks for this load.
type DeclarationKey<'a> = (&'a str, &'a str, &'a str, &'a str, &'a str);

struct Resolver<'a> {
    w: &'a Workspace,
    packages: HashMap<&'a str, Option<&'a Package>>,
    definitions: HashMap<DeclarationKey<'a>, Option<usize>>,
    externs: HashMap<(&'a str, &'a Path), Externs<'a>>,
    files: HashMap<PathBuf, Option<Rc<Scope>>>,
    modules: HashMap<PathBuf, Option<PathBuf>>,
}

impl<'a> Resolver<'a> {
    fn new(w: &'a Workspace) -> Option<Self> {
        let mut packages = HashMap::new();
        for p in w.metadata.as_ref()?.workspace_packages() {
            insert(&mut packages, p.name.as_str(), Some(p));
        }
        let mut definitions = HashMap::new();
        for (id, d) in w.definitions.iter().enumerate() {
            let key = (
                d.package.as_str(),
                d.target.as_str(),
                d.target_kind.as_str(),
                d.module.as_str(),
                d.name.as_str(),
            );
            insert(
                &mut definitions,
                key,
                (d.conditions.is_empty()
                    && match d.kind.as_str() {
                        "System" => d.always.is_some(),
                        "Schedule" => d.once.is_some(),
                        _ => true,
                    })
                .then_some(id),
            );
        }
        Some(Self {
            w,
            packages,
            definitions,
            externs: HashMap::new(),
            files: HashMap::new(),
            modules: HashMap::new(),
        })
    }

    fn scope(&mut self, file: &Path) -> Option<Rc<Scope>> {
        self.files
            .entry(file.to_owned())
            .or_insert_with(|| {
                crate::source::checked_file(&self.w.root, file).ok()?;
                let ast = syn::parse_file(&fs::read_to_string(file).ok()?).ok()?;
                unconditional(&ast.attrs).then(|| Rc::new(Scope::items(&ast.items)))
            })
            .clone()
    }

    fn module_file(&mut self, dir: &Path) -> Option<PathBuf> {
        self.modules
            .entry(dir.to_owned())
            .or_insert_with(|| {
                let flat = dir.with_extension("rs");
                let nested = dir.join("mod.rs");
                match (flat.exists(), nested.exists()) {
                    (true, false) => Some(flat),
                    (false, true) => Some(nested),
                    _ => None,
                }
            })
            .clone()
    }

    fn find(&mut self, package: &str, file: &Path, path: &str) -> Option<usize> {
        let owner = (*self.packages.get(package)?)?;
        let mut targets = owner
            .targets
            .iter()
            .filter(|t| t.src_path.as_std_path() == file);
        let dest = targets.next()?;
        if targets.next().is_some()
            || !(dest.is_lib() || dest.is_bin())
            || dest.edition.to_string() == "2015"
        {
            return None;
        }
        let (path, _) = self.scope(file)?.expand(path, false)?;
        let Some(absolute) = path.strip_prefix("::") else {
            return self.declaration((owner, dest), &path, false, false);
        };
        let (prefix, suffix) = absolute.split_once("::")?;
        if suffix.starts_with("::") || suffix.is_empty() {
            return None;
        }
        let names = self
            .externs
            .entry((owner.name.as_str(), dest.src_path.as_std_path()))
            .or_insert_with(|| externs(owner, dest, &self.packages));
        let origin = (*names.get(prefix)?)?;
        let (path, reexport) = self
            .scope(origin.1.src_path.as_std_path())?
            .expand(suffix, true)?;
        self.declaration(origin, &path, true, reexport)
    }

    fn declaration(
        &mut self,
        (p, target): Origin<'a>,
        path: &str,
        external: bool,
        reexport: bool,
    ) -> Option<usize> {
        let (modules, name) = path.rsplit_once("::").unwrap_or(("", path));
        let mut module = target.name.replace('-', "_");
        if !modules.is_empty() {
            module.push_str("::");
            module.push_str(modules);
        }
        let kind = target
            .kind
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(",");
        let id = (*self.definitions.get(&(
            p.name.as_str(),
            target.name.as_str(),
            kind.as_str(),
            module.as_str(),
            name,
        ))?)?;
        let d = &self.w.definitions[id];
        let mut file = target.src_path.as_std_path().to_owned();
        let mut dir = file.parent()?.to_owned();
        let mut scope = self.scope(&file)?;
        for (depth, segment) in modules.split("::").filter(|s| !s.is_empty()).enumerate() {
            let symbol = scope
                .names
                .get(segment.trim_start_matches("r#"))?
                .as_ref()?;
            if !symbol.public && ((external && !reexport) || (depth > 0 && !symbol.restricted)) {
                return None;
            }
            dir.push(segment.trim_start_matches("r#"));
            scope = match &symbol.kind {
                Kind::Module(Some(child)) => child.clone(),
                Kind::Module(None) => {
                    file = self.module_file(&dir)?;
                    self.scope(&file)?
                }
                _ => return None,
            };
        }
        let symbol = scope.names.get(name.trim_start_matches("r#"))?.as_ref()?;
        if !symbol.public && (external || (!modules.is_empty() && !symbol.restricted)) {
            return None;
        }
        match symbol.kind {
            Kind::Definition(line, column)
                if (line, column) == (d.line, d.column) && file == self.w.root.join(&d.file) =>
            {
                Some(id)
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn fixture(game: &str) -> (tempfile::TempDir, Workspace) {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        fs::write(
            root.join("Cargo.toml"),
            "[workspace]\nmembers=['game','sekaio','domain','one','other']\nresolver='2'\n",
        )
        .unwrap();
        let domain = include_str!("../templates/plugin.rs.in").replace("{{name}}", "demo");
        let single = include_str!("../templates/single-plugin.rs.in").replace("{{ident}}", "demo");
        for (name, role, source) in [
            ("game", "compose", game),
            ("sekaio", "core", ""),
            ("domain", "plugin", domain.as_str()),
            ("one", "plugin", single.as_str()),
            ("other", "plugin", single.as_str()),
        ] {
            let dir = root.join(name);
            fs::create_dir_all(dir.join("src")).unwrap();
            let mut manifest = format!(
                "[package]\nname='{name}'\nversion='0.1.0'\nedition='2021'\n[package.metadata.sekaio]\nrole='{role}'\n[dependencies]\n"
            );
            if name != "sekaio" {
                manifest.push_str("sekaio={path='../sekaio'}\n");
            }
            if name == "game" {
                manifest.push_str(
                    "the-domain={package='domain',path='../domain'}\none={path='../one'}\n",
                );
            }
            fs::write(dir.join("Cargo.toml"), manifest).unwrap();
            fs::write(dir.join("src/lib.rs"), source).unwrap();
        }
        fs::write(
            root.join("domain/src/handler.rs"),
            include_str!("../templates/handler.rs.in")
                .replace("{{name}}", "demo")
                .replace("{{Domain}}", "Demo"),
        )
        .unwrap();
        (tmp, Workspace::load(&root).unwrap())
    }

    pub(super) fn id(w: &Workspace, package: &str, name: &str) -> usize {
        w.definitions
            .iter()
            .position(|d| d.package == package && d.name == name)
            .unwrap()
    }

    #[test]
    fn saved_positions_across_blocks_and_slots() {
        let (_tmp, w) = fixture(
            r#"
            #[system(always)] fn start(_: &mut World) {}
            mod logic { #[system(always)] pub(crate) fn tick(_: &mut World) {} }
            use self::logic::{self as l, tick as step};
            compose! { pub A { schedules { First { start, l::tick } Second { self::start, step } } } }
            compose! { pub B { schedules { First { crate::logic::tick, crate::start } } } }
        "#,
        );
        let rows = index(&w).registrations;
        let at = |assembly, slot, system| Usage {
            assembly,
            slot,
            system: Some(system),
        };
        assert_eq!(rows.len(), w.definitions.len());
        assert_eq!(
            rows[id(&w, "game", "start")],
            [at(0, 0, 0), at(0, 1, 0), at(1, 0, 1)]
        );
        assert_eq!(
            rows[id(&w, "game", "tick")],
            [at(0, 0, 1), at(0, 1, 1), at(1, 0, 0)]
        );
        assert_eq!(lookup(&w, 0, "step"), Some(id(&w, "game", "tick")));
    }

    #[test]
    fn generated_plugins_agree_with_editor_bindings() {
        let (_tmp, w) = fixture(
            r#"
            use ::the_domain::{self as api, handle_demo as act};
            use one as single;
            compose! { pub Game { schedules { Play {
                ::the_domain::handle_demo, act, api::handle_demo, single::run_demo, ::one::run_demo,
                domain::handle_demo, the_domain::handler::handle_demo, other::run_demo, run_demo
            } } } }
        "#,
        );
        let rows = index(&w).registrations;
        for (package, name, positions) in [
            ("domain", "handle_demo", &[0, 1, 2][..]),
            ("one", "run_demo", &[3, 4][..]),
        ] {
            let id = id(&w, package, name);
            let binding = crate::bindings::resolve(&w, "game", &w.assemblies[0].file, id).unwrap();
            assert!(binding.dependency.is_none());
            assert_eq!(lookup(&w, 0, &binding.path), Some(id));
            assert_eq!(
                rows[id].iter().filter_map(|u| u.system).collect::<Vec<_>>(),
                positions
            );
        }
        assert!(rows[id(&w, "other", "run_demo")].is_empty());
    }

    #[test]
    fn no_glob_guess_or_fallback_past_shadowing() {
        let (_tmp, w) = fixture(
            r#"
            use ::one::*;
            use ::one::run_demo as duplicate;
            use ::the_domain::handle_demo as duplicate;
            #[cfg(test)] use ::one::run_demo as conditional;
            mod one {}
            compose! { pub Game { schedules { Play {
                run_demo, duplicate, conditional, one::run_demo, ::one::run_demo
            } } } }
        "#,
        );
        assert_eq!(
            index(&w)
                .registrations
                .into_iter()
                .flatten()
                .collect::<Vec<_>>(),
            [Usage {
                assembly: 0,
                slot: 0,
                system: Some(4)
            }]
        );
        assert_eq!(lookup(&w, usize::MAX, "run_demo"), None);
    }
}
