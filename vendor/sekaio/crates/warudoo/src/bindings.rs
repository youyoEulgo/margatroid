//! Conservative source-level bindings. Never infer an export from the file name alone.
use crate::model::Workspace;
use crate::source::{Change, checked_file as checked};
use cargo_metadata::{DependencyKind, Metadata, Package, Target};
use sekaio_architecture::{Role, member_role};
use sekaio_discovery::Declaration;
use std::{collections::BTreeSet, fs, path::Path};
use syn::{Attribute, Item, UseTree, Visibility, visit::Visit};
use toml_edit::{DocumentMut, InlineTable, Table};

#[derive(Debug)]
pub struct Binding {
    pub path: String,
    pub dependency: Option<String>,
}

fn one<T>(mut it: impl Iterator<Item = T>, what: &str) -> Result<T, String> {
    let first = it
        .next()
        .ok_or_else(|| format!("Missing or unsupported {what}"))?;
    if it.next().is_some() {
        return Err(format!("Ambiguous {what}"));
    }
    Ok(first)
}
fn package<'a>(meta: &'a Metadata, name: &str) -> Result<&'a Package, String> {
    one(
        meta.workspace_packages()
            .into_iter()
            .filter(|p| p.name.as_str() == name),
        &format!("workspace package {name}"),
    )
}
fn compose<'a>(meta: &'a Metadata, name: &str) -> Result<&'a Package, String> {
    let p = package(meta, name)?;
    if member_role(p).ok() != Some(Role::Compose) {
        return Err(format!("{name} is not a compose package"));
    }
    Ok(p)
}

pub fn core_target(w: &Workspace, owner: &str) -> Result<std::path::PathBuf, String> {
    creation_target(w, owner, Role::Core)
}

/// Only edit an exclusive library root. Foundation modules need no framework dependency.
pub fn creation_target(
    w: &Workspace,
    owner: &str,
    role: Role,
) -> Result<std::path::PathBuf, String> {
    let meta = w.metadata.as_ref().ok_or("Reload workspace metadata")?;
    let owner = package(meta, owner)?;
    if role == Role::App || member_role(owner).ok() != Some(role) {
        return Err(format!("Select a {role:?} library for this declaration."));
    }
    let target = library(owner)?;
    if !target.required_features.is_empty() || target.edition.to_string() == "2015" {
        return Err("Expected an unconditional Rust 2018+ library".into());
    }
    if role != Role::Foundation {
        let dep = one(
            owner.dependencies.iter().filter(|d| d.name == "sekaio"),
            "sekaio dependency",
        )?;
        if dep.rename.is_some()
            || dep.kind != DependencyKind::Normal
            || dep.optional
            || dep.target.is_some()
        {
            return Err("Expected an unrenamed unconditional normal sekaio dependency".into());
        }
    }
    let path = target.src_path.as_std_path();
    let manifest = owner.manifest_path.as_std_path();
    checked(&w.root, manifest)?;
    let dir = manifest.parent().ok_or("Missing package directory")?;
    if meta.workspace_root.as_std_path() != w.root
        || path.extension().is_none_or(|ext| ext != "rs")
        || !path.starts_with(dir)
    {
        return Err("Expected a Rust library root within the selected package.".into());
    }
    checked(&w.root, path)?;
    // Another target can point at this root through a relative path or symlink.
    for p in meta.workspace_packages() {
        for other in &p.targets {
            if !std::ptr::eq(target, other)
                && (other.src_path == target.src_path
                    || other
                        .src_path
                        .canonicalize()
                        .is_ok_and(|alias| alias == path))
            {
                return Err(
                    "Choose a library root owned exclusively by the selected target.".into(),
                );
            }
        }
    }
    Ok(path.to_owned())
}

fn library(p: &Package) -> Result<&Target, String> {
    one(
        p.targets
            .iter()
            .filter(|t| t.is_lib() || t.is_rlib() || t.is_dylib()),
        &format!("library target for {}", p.name),
    )
}
fn read(path: &Path) -> Result<String, String> {
    fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))
}
fn rust_name(s: &str) -> String {
    s.replace('-', "_")
}

fn reaches<'a>(
    meta: &'a Metadata,
    p: &'a Package,
    owner: &Package,
    seen: &mut BTreeSet<&'a str>,
) -> bool {
    if p.id == owner.id {
        return true;
    }
    if !seen.insert(p.name.as_str()) {
        return false;
    }
    p.dependencies
        .iter()
        .filter(|d| d.kind != DependencyKind::Development)
        .filter_map(|d| d.path.as_ref())
        .any(|dir| {
            meta.workspace_packages()
                .into_iter()
                .any(|q| q.manifest_path == dir.join("Cargo.toml") && reaches(meta, q, owner, seen))
        })
}

// With no-deps metadata, a matching package name alone does not establish identity.
fn external(
    meta: &Metadata,
    owner: &Package,
    p: &Package,
    allow_core: bool,
) -> Result<Binding, String> {
    let root = meta.workspace_root.as_std_path();
    checked(root, p.manifest_path.as_std_path())?;
    let lib = library(p)?;
    checked(root, lib.src_path.as_std_path())?;
    let name = p.name.as_str();
    let mut same = owner.dependencies.iter().filter(|d| d.name == name);
    let dep = same.next();
    let (prefix, dependency) = if let Some(d) = dep {
        if same.next().is_some()
            || d.kind != DependencyKind::Normal
            || d.optional
            || d.target.is_some()
            || d.path.as_ref().map(|path| path.join("Cargo.toml")) != Some(p.manifest_path.clone())
        {
            return Err(format!(
                "{name} must be a unique unconditional normal path dependency of {}",
                owner.name
            ));
        }
        (rust_name(d.rename.as_deref().unwrap_or(&lib.name)), None)
    } else {
        let role = member_role(p).ok();
        if p.id == owner.id
            || !(role == Some(Role::Plugin) || (allow_core && role == Some(Role::Core)))
        {
            return Err(format!("Cannot propose a missing dependency for {name}"));
        }
        if reaches(meta, p, owner, &mut BTreeSet::new()) {
            return Err(format!("Adding {name} would create a dependency cycle"));
        }
        (rust_name(&lib.name), Some(name.to_owned()))
    };
    // Check both Cargo keys and Rust crate names (including custom [lib] names).
    let key = rust_name(dep.and_then(|d| d.rename.as_deref()).unwrap_or(name));
    let conflicts = |other: &str| {
        let n = rust_name(other);
        n == key || n == prefix
    };
    if syn::parse_str::<syn::Ident>(&prefix).is_err()
        || matches!(
            prefix.as_str(),
            "std" | "core" | "alloc" | "proc_macro" | "gen"
        )
        || owner.targets.iter().any(|t| conflicts(&t.name))
        || owner
            .dependencies
            .iter()
            .filter(|d| d.name != name)
            .any(|d| {
                conflicts(d.rename.as_deref().unwrap_or(&d.name))
                    || (d.rename.is_none()
                        && d.path.as_ref().is_some_and(|path| {
                            meta.workspace_packages().into_iter().any(|q| {
                                q.manifest_path == path.join("Cargo.toml")
                                    && library(q).is_ok_and(|t| conflicts(&t.name))
                            })
                        }))
            })
    {
        return Err(format!("Invalid or conflicting dependency name: {prefix}"));
    }
    // Absolute extern-prelude paths cannot be captured by a local import or module.
    Ok(Binding {
        path: format!("::{prefix}"),
        dependency,
    })
}

pub fn resolve(w: &Workspace, owner: &str, file: &Path, id: usize) -> Result<Binding, String> {
    let meta = w.metadata.as_ref().ok_or("Reload workspace metadata")?;
    let owner = compose(meta, owner)?;
    let root = meta.workspace_root.as_std_path();
    checked(root, file)?;
    let dest = one(
        owner
            .targets
            .iter()
            .filter(|t| t.src_path.as_std_path() == file),
        "compose target root (select lib.rs or a binary root)",
    )?;
    if !(dest.is_lib() || dest.is_bin())
        || !dest.required_features.is_empty()
        || dest.edition.to_string() == "2015"
    {
        return Err("Select an unconditional compose lib or bin root (Rust 2018+)".into());
    }
    bind_declaration(w, meta, owner, dest, id)
}

/// Contract links use Core types or a task from the destination Plugin itself.
pub fn contract(w: &Workspace, owner: &str, id: usize) -> Result<Binding, String> {
    creation_target(w, owner, Role::Plugin)?;
    let meta = w.metadata.as_ref().ok_or("Reload workspace metadata")?;
    let owner = package(meta, owner)?;
    bind_declaration(w, meta, owner, library(owner)?, id)
}

fn bind_declaration(
    w: &Workspace,
    meta: &Metadata,
    owner: &Package,
    dest: &Target,
    id: usize,
) -> Result<Binding, String> {
    let root = meta.workspace_root.as_std_path();
    let file = dest.src_path.as_std_path();
    let d = w
        .definitions
        .get(id)
        .ok_or("Unknown declaration; reload workspace")?;
    if !d.conditions.is_empty() {
        return Err("Select an unconditional declaration (no cfg or cfg_attr)".into());
    }
    let p = package(meta, &d.package)?;
    let core = member_role(p).ok() == Some(Role::Core);
    match (member_role(owner).ok(), d.kind.as_str()) {
        (Some(Role::Compose), "System") if d.always.is_some() => {}
        (Some(Role::Compose), "Schedule") if core && d.once.is_some() => {}
        (Some(Role::Plugin), "Component" | "Resource" | "Event") if core => {}
        (Some(Role::Plugin), "AsyncTask") if owner.id == p.id => {}
        (Some(Role::Plugin), _) => {
            return Err("Select a Core type or an AsyncTask in this Plugin".into());
        }
        _ => {
            return Err(
                "Expected a valid System or Core Schedule; check discovery diagnostics".into(),
            );
        }
    }
    let target = one(
        p.targets.iter().filter(|t| {
            t.name == d.target
                && t.kind
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(",")
                    == d.target_kind
        }),
        "declaration target",
    )?;
    let mut binding = if p.id == owner.id && target == dest {
        Binding {
            path: "crate".into(),
            dependency: None,
        }
    } else {
        let destination = parse(root, file)?;
        if destination
            .attrs
            .iter()
            .any(|a| a.path().is_ident("no_implicit_prelude"))
        {
            return Err("Cannot verify external paths without the extern prelude".into());
        }
        if library(p)? != target {
            return Err("A different binary cannot export a declaration".into());
        }
        if p.id == owner.id {
            if owner
                .dependencies
                .iter()
                .any(|d| rust_name(d.rename.as_deref().unwrap_or(&d.name)) == target.name)
            {
                return Err("Ambiguous compose library name".into());
            }
            Binding {
                path: format!("::{}", target.name),
                dependency: None,
            }
        } else {
            external(meta, owner, p, d.kind != "System")?
        }
    };
    let mut modules = d.module.split("::");
    if modules.next() != Some(rust_name(&target.name).as_str()) {
        return Err("Declaration module changed; reload workspace".into());
    }
    let src = target.src_path.as_std_path();
    let ast = parse(root, src)?;
    let export = exported(
        root,
        p,
        d,
        src,
        src.parent().unwrap(),
        &ast.items,
        &modules.collect::<Vec<_>>(),
    )?;
    if d.kind == "Schedule"
        && matches!(
            export.rsplit("::").next().unwrap().trim_start_matches("r#"),
            "Startup" | "PreUpdate" | "Update" | "PostUpdate"
        )
    {
        return Err("Standard schedule names cannot be qualified".into());
    }
    binding.path.push_str("::");
    binding.path.push_str(&export);
    syn::parse_str::<syn::Path>(&binding.path).map_err(|e| format!("Invalid Rust path: {e}"))?;
    Ok(binding)
}

fn unconditional(attrs: &[Attribute]) -> bool {
    !attrs.iter().any(|a| {
        ["cfg", "cfg_attr", "path", "test"]
            .iter()
            .any(|k| a.path().is_ident(k))
    })
}
fn parse(root: &Path, path: &Path) -> Result<syn::File, String> {
    checked(root, path)?;
    let ast = syn::parse_file(&read(path)?).map_err(|e| format!("{}: {e}", path.display()))?;
    if !unconditional(&ast.attrs) {
        return Err(format!("Conditional source file {}", path.display()));
    }
    Ok(ast)
}
fn public(vis: &Visibility) -> bool {
    matches!(vis, Visibility::Public(_))
}
struct Generic(bool);
impl<'ast> Visit<'ast> for Generic {
    fn visit_type_impl_trait(&mut self, _: &'ast syn::TypeImplTrait) {
        self.0 = true;
    }
}

// Flatten explicit use trees only. A glob never proves a binding.
fn imports(tree: &UseTree, prefix: &str, out: &mut Vec<(String, String)>) {
    match tree {
        UseTree::Path(p) => imports(&p.tree, &format!("{prefix}{}::", p.ident), out),
        UseTree::Group(g) => {
            for item in &g.items {
                imports(item, prefix, out)
            }
        }
        UseTree::Name(n) => out.push((format!("{prefix}{}", n.ident), n.ident.to_string())),
        UseTree::Rename(r) => out.push((format!("{prefix}{}", r.ident), r.rename.to_string())),
        UseTree::Glob(_) => {}
    }
}
fn unique(items: &[Item], name: &str) -> Result<(), String> {
    let same = |s: &str| s.trim_start_matches("r#") == name.trim_start_matches("r#");
    let mut count = 0;
    for item in items {
        let id = match item {
            Item::Fn(f) => &f.sig.ident,
            Item::Mod(m) => &m.ident,
            Item::Struct(s) => &s.ident,
            Item::Enum(s) => &s.ident,
            Item::Type(s) => &s.ident,
            Item::Union(s) => &s.ident,
            Item::Static(s) => &s.ident,
            Item::Const(s) => &s.ident,
            Item::Trait(s) => &s.ident,
            Item::ExternCrate(e) => e.rename.as_ref().map_or(&e.ident, |(_, i)| i),
            Item::Use(u) => {
                let mut names = vec![];
                imports(&u.tree, "", &mut names);
                count += names.iter().filter(|(_, n)| same(n)).count();
                continue;
            }
            _ => continue,
        };
        count += usize::from(same(&id.to_string()));
    }
    if count != 1 {
        return Err(format!("Ambiguous Rust name {name}"));
    }
    Ok(())
}

// Match discovery's accepted crate aliases even after a source edit.
fn framework_path(package: &Package, path: &syn::Path) -> bool {
    let prefix = &path.segments[0].ident;
    path.segments.iter().all(|s| s.arguments.is_empty())
        && (path.segments.len() == 1
            || (package.name.as_str() == "sekaio" && prefix == "sekaio")
            || package.dependencies.iter().any(|dep| {
                dep.name == "sekaio"
                    && prefix == rust_name(dep.rename.as_deref().unwrap_or("sekaio")).as_str()
            }))
}

fn validate_derive(package: &Package, d: &Declaration, items: &[Item]) -> Result<(), String> {
    let (id, vis, attrs, generics) = one(
        items.iter().filter_map(|item| match item {
            Item::Struct(s)
                if s.ident == d.name.as_str()
                    && (d.kind != "Schedule" || matches!(s.fields, syn::Fields::Unit)) =>
            {
                Some((&s.ident, &s.vis, &s.attrs, &s.generics))
            }
            Item::Enum(e) if e.ident == d.name.as_str() && d.kind != "Schedule" => {
                Some((&e.ident, &e.vis, &e.attrs, &e.generics))
            }
            _ => None,
        }),
        "derived declaration",
    )?;
    let loc = id.span().start();
    if (loc.line, loc.column + 1) != (d.line, d.column)
        || !public(vis)
        || !unconditional(attrs)
        || !generics.params.is_empty()
        || generics.lt_token.is_some()
        || generics.where_clause.is_some()
    {
        return Err(format!(
            "Expected an unchanged unconditional non-generic public {}",
            d.kind
        ));
    }
    let mut derives = 0;
    for attr in attrs.iter().filter(|a| a.path().is_ident("derive")) {
        let paths = attr
            .parse_args_with(
                syn::punctuated::Punctuated::<syn::Path, syn::Token![,]>::parse_terminated,
            )
            .map_err(|e| e.to_string())?;
        for path in paths {
            if !path
                .segments
                .last()
                .is_some_and(|s| s.ident == d.kind.as_str())
            {
                continue;
            }
            if !framework_path(package, &path) {
                return Err("Invalid derive path".into());
            }
            derives += 1;
        }
    }
    let options =
        sekaio_syntax::Options::parse(&d.kind, attrs, id.span()).map_err(|e| e.to_string())?;
    if derives != 1 || options.once != d.once || options.listener != d.requires_listener {
        return Err("Derive or options changed; reload workspace".into());
    }
    Ok(())
}

// Follow only the indexed module chain. On the way back out, each private
// boundary must have an explicit public re-export of the verified child path.
fn exported(
    root: &Path,
    package: &Package,
    d: &Declaration,
    file: &Path,
    dir: &Path,
    items: &[Item],
    modules: &[&str],
) -> Result<String, String> {
    let Some((&name, rest)) = modules.split_first() else {
        unique(items, &d.name)?;
        if d.file.is_absolute() || root.join(&d.file) != file {
            return Err("Declaration file changed; reload workspace".into());
        }
        if !matches!(d.kind.as_str(), "System" | "AsyncTask") {
            validate_derive(package, d, items)?;
            return Ok(d.name.clone());
        }
        let task = d.kind == "AsyncTask";
        let attr_name = if task { "async_task" } else { "system" };
        let f = one(
            items.iter().filter_map(|i| match i {
                Item::Fn(f) if f.sig.ident == d.name.as_str() => Some(f),
                _ => None,
            }),
            "behavior function",
        )?;
        let sig = &f.sig;
        let loc = sig.ident.span().start();
        if (loc.line, loc.column + 1) != (d.line, d.column) {
            return Err("Behavior declaration changed; reload workspace".into());
        }
        let attr = one(
            f.attrs.iter().filter(|a| {
                a.path()
                    .segments
                    .last()
                    .is_some_and(|s| s.ident == attr_name)
            }),
            attr_name,
        )?;
        if !framework_path(package, attr.path()) {
            return Err("Unknown behavior attribute path".into());
        }
        let tokens = match &attr.meta {
            syn::Meta::List(list) => list.tokens.clone(),
            syn::Meta::Path(_) => Default::default(),
            _ => return Err("Invalid behavior attribute".into()),
        };
        let contract = sekaio_syntax::Contract::parse(tokens, task, sig.ident.span())
            .map_err(|e| e.to_string())?;
        if !task && Some(contract.always) != d.always {
            return Err("System trigger changed; reload workspace".into());
        }
        if !public(&f.vis) || !unconditional(&f.attrs) {
            return Err(format!("{} must be an unconditional pub fn", d.name));
        }
        let mut generic = Generic(false);
        generic.visit_signature(sig);
        if generic.0
            || !sig.generics.params.is_empty()
            || sig.generics.where_clause.is_some()
            || sig.unsafety.is_some()
            || sig.asyncness.is_some() != task
            || sig.constness.is_some()
            || sig.abi.is_some()
            || sig.variadic.is_some()
            || sig.receiver().is_some()
            || (!task && (sig.inputs.len() != 1 || !matches!(sig.output, syn::ReturnType::Default)))
        {
            return Err("Expected a safe, non-generic behavior with a valid signature".into());
        }
        return Ok(d.name.clone());
    };
    unique(items, name)?;
    let m = one(
        items.iter().filter_map(|i| match i {
            Item::Mod(m) if m.ident == name => Some(m),
            _ => None,
        }),
        "declaration module",
    )?;
    if !unconditional(&m.attrs) {
        return Err(format!(
            "Conditional or #[path] module {name} is unsupported"
        ));
    }
    let child = dir.join(name.trim_start_matches("r#"));
    let suffix = if let Some((_, inner)) = &m.content {
        exported(root, package, d, file, &child, inner, rest)?
    } else {
        let path = one(
            [child.with_extension("rs"), child.join("mod.rs")]
                .into_iter()
                .filter(|p| p.exists()),
            &format!("module file for {name}"),
        )?;
        let ast = parse(root, &path)?;
        exported(root, package, d, &path, &child, &ast.items, rest)?
    };
    let direct = format!("{name}::{suffix}");
    let mut paths = vec![];
    if public(&m.vis) {
        paths.push(direct.clone())
    }
    for item in items {
        let Item::Use(u) = item else { continue };
        if !public(&u.vis) || !unconditional(&u.attrs) || u.leading_colon.is_some() {
            continue;
        }
        let mut names = vec![];
        imports(&u.tree, "", &mut names);
        for (path, alias) in names {
            if alias != "_"
                && (path == direct
                    || path == format!("self::{direct}")
                    || (modules.len() + 1 == d.module.split("::").count()
                        && path == format!("crate::{direct}")))
            {
                unique(items, &alias)?;
                paths.push(alias);
            }
        }
    }
    one(
        paths.into_iter(),
        &format!("public path for {direct}; use pub mod or pub use"),
    )
}

fn relative(from: &Path, to: &Path) -> Result<String, String> {
    let common = from
        .ancestors()
        .find(|base| to.starts_with(base))
        .ok_or("No common workspace directory")?;
    let mut parts = vec![".."; from.strip_prefix(common).unwrap().components().count()];
    for part in to.strip_prefix(common).unwrap() {
        parts.push(part.to_str().ok_or("Non-UTF8 dependency path")?)
    }
    Ok(parts.join("/"))
}

/// Plan explicitly confirmed proposals together, without changing the manifest.
pub fn plan_dependencies(
    w: &Workspace,
    owner: &str,
    packages: &[String],
) -> Result<Option<Change>, String> {
    plan_with_plugins(w, owner, packages, false, false)
}

pub(crate) fn plan_with_plugins(
    w: &Workspace,
    owner: &str,
    packages: &[String],
    runtime: bool,
    executor: bool,
) -> Result<Option<Change>, String> {
    if packages.is_empty() && !runtime && !executor {
        return Ok(None);
    }
    let meta = w.metadata.as_ref().ok_or("Reload workspace metadata")?;
    let owner = package(meta, owner)?;
    let role = member_role(owner).map_err(|e| e.to_string())?;
    if !matches!(role, Role::Plugin | Role::Compose) {
        return Err("Expected a Plugin or Compose package".into());
    }
    let mut plugins = vec![];
    for (needed, name) in [
        (runtime, "sekaio-runtime"),
        (executor, "sekaio-async-runtime"),
    ] {
        if !needed {
            continue;
        }
        if role != Role::Compose {
            return Err("Expected a Compose package".into());
        }
        if owner.dependencies.iter().any(|d| {
            d.name == name && d.kind == DependencyKind::Normal && !d.optional && d.target.is_none()
        }) {
            continue;
        }
        if owner.dependencies.iter().any(|d| {
            d.name == name || rust_name(d.rename.as_deref().unwrap_or(&d.name)) == rust_name(name)
        }) {
            return Err(format!(
                "Expected an unconditional normal dependency on {name}"
            ));
        }
        plugins.push(name);
    }
    if packages.is_empty() && plugins.is_empty() {
        return Ok(None);
    }
    let root = meta.workspace_root.as_std_path();
    let path = owner.manifest_path.as_std_path();
    checked(root, path)?;
    checked(root, &root.join("Cargo.toml"))?;
    let before = read(path)?;
    let mut doc = before.parse::<DocumentMut>().map_err(|e| e.to_string())?;
    let mut entries = Vec::new();
    let mut reserved = BTreeSet::new();
    for name in packages.iter().collect::<BTreeSet<_>>() {
        let p = package(meta, name)?;
        if role == Role::Plugin && member_role(p).ok() != Some(Role::Core) {
            return Err("Plugin contracts may only propose Core dependencies".into());
        }
        if external(meta, owner, p, true)?.dependency.is_none() {
            return Err(format!("{name} is already a dependency; reload workspace"));
        }
        let key = rust_name(name);
        let prefix = rust_name(&library(p)?.name);
        if !reserved.insert(key.clone()) || (key != prefix && !reserved.insert(prefix)) {
            return Err(format!("Conflicting new dependency: {name}"));
        }
        let dir = p.manifest_path.as_std_path().parent().unwrap();
        let mut spec = InlineTable::new();
        spec.insert("path", relative(path.parent().unwrap(), dir)?.into());
        entries.push((name.as_str(), toml_edit::Value::from(spec)));
    }
    if !plugins.is_empty() {
        let root_doc = read(&root.join("Cargo.toml"))?
            .parse::<DocumentMut>()
            .map_err(|e| e.to_string())?;
        let workspace = root_doc.get("workspace");
        let foundation = doc
            .get("dependencies")
            .and_then(|deps| deps.get("sekaio"))
            .ok_or("Missing sekaio dependency")?;
        for name in plugins {
            if !reserved.insert(rust_name(name)) {
                return Err(format!("Conflicting new dependency: {name}"));
            }
            let spec = crate::scaffold::plugin_dependency(
                root,
                workspace,
                path.parent().unwrap(),
                foundation,
                name,
            )?;
            if let Some(path_spec) = spec
                .as_inline_table()
                .and_then(|table| table.get("path"))
                .and_then(toml_edit::Value::as_str)
            {
                let manifest = path.parent().unwrap().join(path_spec).join("Cargo.toml");
                if !manifest.is_file() {
                    return Err(format!(
                        "Missing {}; define {name} in [workspace.dependencies]",
                        manifest.display()
                    ));
                }
            }
            entries.push((name, spec));
        }
    }
    // Catch newly inherited, renamed, target-specific or optional dependencies,
    // not just exact keys in the local [dependencies] table. No build/resolve.
    let fresh = cargo_metadata::MetadataCommand::new()
        .manifest_path(path)
        .no_deps()
        .other_options(vec!["--offline".into()])
        .exec()
        .map_err(|e| e.to_string())?;
    if fresh.workspace_root != meta.workspace_root
        || fresh.packages.len() != meta.packages.len()
        || !meta.packages.iter().all(|p| fresh.packages.contains(p))
    {
        return Err("Workspace manifests changed; reload and confirm dependencies again".into());
    }
    let deps = doc
        .entry("dependencies")
        .or_insert(toml_edit::Item::Table(Table::new()))
        .as_table_mut()
        .ok_or("Expected a [dependencies] table")?;
    for (name, spec) in entries {
        if deps.contains_key(name) {
            return Err(format!("Refusing to replace dependency {name}"));
        }
        deps.insert(name, toml_edit::value(spec));
    }
    let after = doc.to_string();
    Ok(Some(Change {
        root: root.to_owned(),
        path: path.to_owned(),
        before,
        after,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    const SYSTEM: &str = "#[system(always)] pub fn run(_: &mut World) {}";
    const SCHEDULE: &str =
        "#[derive(Debug, sekaio::Schedule)]\n#[sekaio(recurring)]\npub struct Phase;";
    fn fixture(source: &str, dependency: &str) -> (tempfile::TempDir, Workspace) {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        fs::write(
            root.join("Cargo.toml"),
            "[workspace]\nmembers=['game','plugin','sekaio']\nresolver='2'\n",
        )
        .unwrap();
        for (dir, name, role, src) in [
            ("game", "game", "compose", SYSTEM),
            ("plugin", "my-plugin", "plugin", source),
            ("sekaio", "sekaio", "core", ""),
        ] {
            let base = root.join(dir);
            fs::create_dir_all(base.join("src")).unwrap();
            let mut text = format!(
                "[package]\nname='{name}'\nversion='0.1.0'\nedition='2021'\n[package.metadata.sekaio]\nrole='{role}'\n"
            );
            if dir != "sekaio" {
                text.push_str("[dependencies]\nsekaio = { path = '../sekaio' } # keep me\n")
            }
            if dir == "game" {
                text.push_str(dependency)
            }
            fs::write(base.join("Cargo.toml"), text).unwrap();
            fs::write(base.join("src/lib.rs"), src).unwrap();
        }
        fs::write(root.join("game/src/main.rs"), SYSTEM.replace("run", "tick")).unwrap();
        fs::write(
            root.join("plugin/src/handler.rs"),
            include_str!("../templates/handler.rs.in")
                .replace("{{name}}", "my")
                .replace("{{Domain}}", "My"),
        )
        .unwrap();
        (tmp, Workspace::load(&root).unwrap())
    }
    fn bind(w: &Workspace) -> Result<Binding, String> {
        let id = w
            .definitions
            .iter()
            .position(|d| d.package == "my-plugin")
            .unwrap();
        resolve(w, "game", &w.root.join("game/src/lib.rs"), id)
    }
    #[test]
    fn domain_proposal_apply_and_guarded_rollback() {
        let src = include_str!("../templates/plugin.rs.in").replace("{{name}}", "my");
        let (_tmp, w) = fixture(&src, "");
        let path = w.root.join("game/Cargo.toml");
        let before = read(&path).unwrap();
        let b = bind(&w).unwrap();
        assert_eq!(b.path, "::my_plugin::handle_my");
        assert_eq!(b.dependency.as_deref(), Some("my-plugin"));
        assert_eq!(read(&path).unwrap(), before);
        let names = [b.dependency.unwrap(), "my-plugin".into()];
        let change = plan_dependencies(&w, "game", &names).unwrap().unwrap();
        assert_eq!(read(&path).unwrap(), before);
        change.commit().unwrap();
        let after = read(&path).unwrap();
        assert!(after.contains("# keep me"));
        assert!(after.contains("../plugin"));
        let updated = Workspace::load(&w.root).unwrap();
        assert_eq!(bind(&updated).unwrap().dependency, None);
        assert!(plan_dependencies(&updated, "game", &names).is_err());
        change.rollback().unwrap();
        assert_eq!(read(&path).unwrap(), before);
        change.commit().unwrap();
        let edited = format!("{after}\n# concurrent edit\n");
        fs::write(&path, &edited).unwrap();
        assert!(change.rollback().is_err());
        assert!(change.commit().is_err());
        assert_eq!(read(&path).unwrap(), edited);
    }
    #[test]
    fn renamed_standalone_and_local_targets() {
        let src = include_str!("../templates/single-plugin.rs.in").replace("{{ident}}", "my");
        let (_tmp, w) = fixture(&src, "the-plugin={package='my-plugin',path='../plugin'}\n");
        let b = bind(&w).unwrap();
        assert_eq!(b.path, "::the_plugin::run_my");
        assert_eq!(b.dependency, None);
        let lib = w.root.join("game/src/lib.rs");
        let bin = w.root.join("game/src/main.rs");
        let id = |name: &str| w.definitions.iter().position(|d| d.name == name).unwrap();
        assert_eq!(
            resolve(&w, "game", &lib, id("run")).unwrap().path,
            "crate::run"
        );
        assert_eq!(
            resolve(&w, "game", &bin, id("run")).unwrap().path,
            "::game::run"
        );
        assert_eq!(
            resolve(&w, "game", &bin, id("tick")).unwrap().path,
            "crate::tick"
        );
        assert!(resolve(&w, "game", &lib, id("tick")).is_err());
        assert!(resolve(&w, "game", &w.root.join("plugin/src/lib.rs"), id("run")).is_err());
    }
    #[test]
    fn public_modules_and_unsafe_cases() {
        let (_tmp, w) = fixture(&format!("pub mod a {{ pub mod b {{ {SYSTEM} }} }}"), "");
        assert_eq!(bind(&w).unwrap().path, "::my_plugin::a::b::run");
        for src in [
            format!("mod hidden {{ {SYSTEM} }}"),
            format!("#[cfg(test)] {SYSTEM}"),
            SYSTEM.replace("pub ", ""),
            SYSTEM.replace("run", "run<T>"),
            format!("{SYSTEM}\n{SYSTEM}"),
            "mod handler; #[cfg(test)] pub use handler::handle_my;".into(),
            "mod handler; pub use handler::handle_my; pub use handler::handle_my as alias;".into(),
        ] {
            let (_tmp, w) = fixture(&src, "");
            assert!(bind(&w).is_err(), "{src}");
        }
    }
    fn core_fixture(src: &str, dependency: &str) -> (tempfile::TempDir, Workspace) {
        let (tmp, w) = fixture(src, dependency);
        let path = w.root.join("plugin/Cargo.toml");
        fs::write(
            &path,
            read(&path).unwrap().replace("role='plugin'", "role='core'"),
        )
        .unwrap();
        (tmp, Workspace::load(&w.root).unwrap())
    }
    #[test]
    fn schedule_reexport_renamed_dependency_and_local_root() {
        let src = format!("mod labels {{ {SCHEDULE} }} pub use labels::Phase as Stage;");
        let (_tmp, w) = core_fixture(&src, "phases={package='my-plugin',path='../plugin'}");
        let b = bind(&w).unwrap();
        assert_eq!(b.path, "::phases::Stage");
        assert_eq!(b.dependency, None);
        let file = w.root.join("game/src/lib.rs");
        fs::write(&file, SCHEDULE.replace("recurring", "once")).unwrap();
        let w = Workspace::load(&w.root).unwrap();
        let id = w
            .definitions
            .iter()
            .position(|d| d.package == "game" && d.once == Some(true))
            .unwrap();
        assert!(resolve(&w, "game", &file, id).is_err());
    }
    #[test]
    fn schedule_rechecks_source_and_contract() {
        let (_tmp, w) = fixture(SCHEDULE, "");
        assert!(bind(&w).is_err());
        let (_tmp, w) = core_fixture(SCHEDULE, "");
        let b = bind(&w).unwrap();
        assert_eq!(b.path, "::my_plugin::Phase");
        assert_eq!(b.dependency.as_deref(), Some("my-plugin"));
        for src in [
            format!("\n{SCHEDULE}"),
            SCHEDULE.replace("pub ", "    "),
            SCHEDULE.replace("Phase;", "Phase();"),
            SCHEDULE.replace("Phase;", "Phase<T>;"),
            SCHEDULE.replace("Phase;", "Phase where Self: Copy;"),
            SCHEDULE.replace("recurring", "once"),
            SCHEDULE.replace("recurring", "recurring, once"),
            SCHEDULE.replace("sekaio(recurring)", "cfg(test)"),
            SCHEDULE.replace("sekaio::Schedule", "other::Schedule"),
            SCHEDULE.replace("sekaio::Schedule", "Clone"),
            SCHEDULE.replace("Debug", "Schedule"),
            format!("#[cfg_attr(test, allow(dead_code))] {SCHEDULE}"),
            format!("{SCHEDULE}\n{SCHEDULE}"),
        ] {
            fs::write(w.root.join("plugin/src/lib.rs"), &src).unwrap();
            assert!(bind(&w).is_err(), "{src}");
        }
    }
    #[test]
    fn missing_core_is_proposed_only_for_schedules() {
        let (_tmp, w) = fixture(SYSTEM, "");
        let manifest = w.root.join("game/Cargo.toml");
        let before = read(&manifest)
            .unwrap()
            .split("[dependencies]")
            .next()
            .unwrap()
            .to_owned();
        fs::write(&manifest, &before).unwrap();
        fs::write(
            w.root.join("sekaio/src/lib.rs"),
            format!("{SCHEDULE}\n{SYSTEM}"),
        )
        .unwrap();
        let w = Workspace::load(&w.root).unwrap();
        let file = w.root.join("game/src/lib.rs");
        let core = |kind: &str| {
            let id = w
                .definitions
                .iter()
                .position(|d| d.package == "sekaio" && d.kind == kind)
                .unwrap();
            resolve(&w, "game", &file, id)
        };
        assert!(core("System").is_err());
        let b = core("Schedule").unwrap();
        assert_eq!(b.path, "::sekaio::Phase");
        assert_eq!(b.dependency.as_deref(), Some("sekaio"));
        assert!(core_target(&w, "game").is_err());
        assert!(plan_dependencies(&w, "game", &[]).unwrap().is_none());
        let names = [b.dependency.unwrap(), bind(&w).unwrap().dependency.unwrap()];
        let change = plan_dependencies(&w, "game", &names).unwrap().unwrap();
        assert_eq!(read(&manifest).unwrap(), before);
        assert!(change.after.contains("../sekaio"));
        assert!(change.after.contains("../plugin"));
    }
    #[test]
    fn creation_requires_core_and_plain_sekaio_dependency() {
        let (_tmp, w) = core_fixture("", "");
        core_target(&w, "my-plugin").unwrap();
        assert!(core_target(&w, "game").is_err());
        let manifest = w.root.join("plugin/Cargo.toml");
        let original = read(&manifest).unwrap();
        let (base, _) = original.split_once("[dependencies]").unwrap();
        for spec in [
            "[dependencies]\napi={package='sekaio', path='../sekaio'}",
            "[dependencies]\nsekaio={optional=true, path='../sekaio'}",
            "[dev-dependencies]\nsekaio={path='../sekaio'}",
            "[target.'cfg(unix)'.dependencies]\nsekaio={path='../sekaio'}",
        ] {
            fs::write(&manifest, format!("{base}{spec}\n")).unwrap();
            let updated = Workspace::load(&w.root).unwrap();
            assert!(core_target(&updated, "my-plugin").is_err(), "{spec}");
        }
    }
    #[test]
    fn contract_links_verify_exports_and_only_propose_core_dependencies() {
        let src = "mod types { #[derive(sekaio::Event)] pub enum Ping {} } pub use types::Ping as Signal;";
        let (_tmp, w) = core_fixture(src, "");
        let manifest = w.root.join("game/Cargo.toml");
        fs::write(
            &manifest,
            read(&manifest)
                .unwrap()
                .replace("role='compose'", "role='plugin'"),
        )
        .unwrap();
        let task = "#[sekaio::async_task] pub async fn work() {}";
        let file = w.root.join("game/src/lib.rs");
        fs::write(&file, task).unwrap();
        let w = Workspace::load(&w.root).unwrap();
        let link = |w: &Workspace, name: &str| {
            let id = w.definitions.iter().position(|d| d.name == name).unwrap();
            contract(w, "game", id)
        };
        let local = link(&w, "work").unwrap();
        assert_eq!(local.path, "crate::work");
        assert!(local.dependency.is_none());
        assert!(link(&w, "tick").is_err());
        let external = link(&w, "Ping").unwrap();
        assert_eq!(external.path, "::my_plugin::Signal");
        let proposal = plan_dependencies(&w, "game", &[external.dependency.unwrap()])
            .unwrap()
            .unwrap();
        assert_eq!(read(&manifest).unwrap(), proposal.before);
        proposal.commit().unwrap();
        let updated = Workspace::load(&w.root).unwrap();
        assert!(link(&updated, "Ping").unwrap().dependency.is_none());
        fs::write(&file, task.replace("async fn", "fn")).unwrap();
        assert!(link(&updated, "work").is_err());
        fs::write(
            w.root.join("plugin/src/lib.rs"),
            src.replace("pub use", "use"),
        )
        .unwrap();
        assert!(link(&updated, "Ping").is_err());
    }

    #[test]
    fn creation_rejects_shared_or_foreign_roots() {
        let (_tmp, mut w) = fixture("", "");
        let owner = w.root.join("plugin/src/lib.rs");
        let other = w.root.join("game/src/lib.rs");
        let check = |w: &Workspace| creation_target(w, "my-plugin", Role::Plugin);
        assert_eq!(check(&w).unwrap(), owner);
        let set = |w: &mut Workspace, name: &str, path: &Path| {
            let metadata = w.metadata.as_mut().unwrap();
            let package = metadata
                .packages
                .iter_mut()
                .find(|p| p.name.as_str() == name)
                .unwrap();
            package
                .targets
                .iter_mut()
                .find(|t| t.is_lib())
                .unwrap()
                .src_path = path.to_owned().try_into().unwrap();
        };
        set(&mut w, "game", &owner);
        assert!(check(&w).is_err());
        set(&mut w, "game", &other);
        set(&mut w, "my-plugin", &other.with_file_name("main.rs"));
        assert!(check(&w).is_err());
        set(&mut w, "my-plugin", &owner);
        #[cfg(unix)]
        {
            fs::remove_file(&owner).unwrap();
            std::os::unix::fs::symlink(&other, &owner).unwrap();
            assert!(check(&w).is_err());
        }
    }
    #[test]
    fn stale_proposal_does_not_overwrite_an_alias() {
        let (_tmp, w) = fixture(SYSTEM, "");
        let path = w.root.join("game/Cargo.toml");
        let edited = read(&path).unwrap() + "alias={package='my-plugin',path='../plugin'}\n";
        fs::write(&path, &edited).unwrap();
        assert!(plan_dependencies(&w, "game", &["my-plugin".into()]).is_err());
        assert_eq!(read(&path).unwrap(), edited);
    }
    #[test]
    fn conflicting_dependencies_are_not_replaced() {
        for dep in [
            "my-plugin={path='../plugin',optional=true}",
            "[dev-dependencies]\nmy-plugin={path='../plugin'}",
            "my_plugin='1'",
            "my-plugin='1'",
        ] {
            let (_tmp, w) = fixture(SYSTEM, dep);
            let path = w.root.join("game/Cargo.toml");
            let before = read(&path).unwrap();
            assert!(bind(&w).is_err());
            assert!(plan_dependencies(&w, "game", &["my-plugin".into()]).is_err());
            assert_eq!(read(&path).unwrap(), before);
        }
    }
}
