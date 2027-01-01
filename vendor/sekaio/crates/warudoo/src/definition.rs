//! Plan one new declaration without mutating the workspace or an assembly draft.
use crate::{assembly::standard, bindings, model::Workspace, source::Change};
use sekaio_architecture::Role;
use sekaio_syntax::{Composition, Contract};
use std::{collections::HashSet, fs};
use syn::{Item, Token, parse::Parser, punctuated::Punctuated, spanned::Spanned, visit::Visit};

#[derive(Default)]
struct Names(HashSet<String>);

impl Names {
    fn record(&mut self, id: &syn::Ident) {
        self.0
            .insert(id.to_string().trim_start_matches("r#").into());
    }
}

impl<'ast> syn::visit::Visit<'ast> for Names {
    fn visit_item(&mut self, item: &'ast Item) {
        match item {
            Item::Const(i) => self.record(&i.ident),
            Item::Enum(i) => self.record(&i.ident),
            Item::ExternCrate(i) => {
                self.record(i.rename.as_ref().map_or(&i.ident, |(_, name)| name))
            }
            Item::Fn(i) => self.record(&i.sig.ident),
            Item::ForeignMod(i) => {
                for entry in &i.items {
                    match entry {
                        syn::ForeignItem::Fn(f) => self.record(&f.sig.ident),
                        syn::ForeignItem::Static(s) => self.record(&s.ident),
                        syn::ForeignItem::Type(t) => self.record(&t.ident),
                        _ => {}
                    }
                }
            }
            Item::Macro(i) => {
                if is_compose(i)
                    && let Ok(c) = i.mac.parse_body::<Composition>()
                {
                    self.record(&c.name);
                }
                if let Some(id) = &i.ident {
                    self.record(id);
                }
            }
            Item::Mod(i) => self.record(&i.ident),
            Item::Static(i) => self.record(&i.ident),
            Item::Struct(i) => self.record(&i.ident),
            Item::Trait(i) => self.record(&i.ident),
            Item::TraitAlias(i) => self.record(&i.ident),
            Item::Type(i) => self.record(&i.ident),
            Item::Union(i) => self.record(&i.ident),
            _ => {}
        }
        syn::visit::visit_item(self, item);
    }

    fn visit_use_tree(&mut self, tree: &'ast syn::UseTree) {
        match tree {
            syn::UseTree::Name(i) => self.record(&i.ident),
            syn::UseTree::Rename(i) => self.record(&i.rename),
            syn::UseTree::Path(i) => {
                if let syn::UseTree::Group(group) = &*i.tree
                    && group
                        .items
                        .iter()
                        .any(|v| matches!(v, syn::UseTree::Name(n) if n.ident == "self"))
                {
                    self.record(&i.ident);
                }
            }
            _ => {}
        }
        syn::visit::visit_use_tree(self, tree);
    }
}

fn is_compose(item: &syn::ItemMacro) -> bool {
    item.mac
        .path
        .segments
        .last()
        .is_some_and(|s| s.ident == "compose")
}

fn validate_name(name: &str, snake: bool) -> Result<(), String> {
    let valid = if snake {
        name.starts_with(|c: char| c.is_ascii_lowercase())
            && name
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
    } else {
        name.starts_with(|c: char| c.is_ascii_uppercase())
            && name.bytes().all(|c| c.is_ascii_alphanumeric())
    };
    if !valid || name == "gen" || syn::parse_str::<syn::Ident>(name).is_err() {
        return Err(if snake {
            "Choose a snake_case Rust identifier."
        } else {
            "Choose a PascalCase Rust identifier."
        }
        .into());
    }
    Ok(())
}

// Types in fields and contracts may contain nested generics, but must not introduce
// executable macro invocations, attributes or arbitrary const blocks.
fn validate_type(ty: &syn::Type) -> Result<(), String> {
    struct Check(bool);
    impl<'ast> Visit<'ast> for Check {
        fn visit_type(&mut self, ty: &'ast syn::Type) {
            if matches!(
                ty,
                syn::Type::Macro(_)
                    | syn::Type::Verbatim(_)
                    | syn::Type::Infer(_)
                    | syn::Type::ImplTrait(_)
            ) {
                self.0 = false;
            } else {
                syn::visit::visit_type(self, ty);
            }
        }
        fn visit_attribute(&mut self, _: &'ast syn::Attribute) {
            self.0 = false;
        }
        fn visit_expr(&mut self, expr: &'ast syn::Expr) {
            if matches!(
                expr,
                syn::Expr::Lit(_)
                    | syn::Expr::Path(_)
                    | syn::Expr::Binary(_)
                    | syn::Expr::Paren(_)
                    | syn::Expr::Unary(_)
            ) {
                syn::visit::visit_expr(self, expr);
            } else {
                self.0 = false;
            }
        }
    }
    let mut check = Check(true);
    check.visit_type(ty);
    check
        .0
        .then_some(())
        .ok_or_else(|| "Expected a concrete type without macros, attributes or code blocks".into())
}

fn fields(options: &str) -> Result<String, String> {
    if options.is_empty() {
        return Ok(";".into());
    }
    let parser = |input: syn::parse::ParseStream| {
        Punctuated::<syn::Field, Token![,]>::parse_terminated_with(input, syn::Field::parse_named)
    };
    let fields = parser
        .parse_str(options)
        .map_err(|e| format!("Expected name: Type, ...: {e}"))?;
    let mut seen = HashSet::new();
    let mut body = String::from(" {\n");
    for f in fields {
        let id = f.ident.as_ref().ok_or("Expected a field name")?;
        if !f.attrs.is_empty()
            || !matches!(f.vis, syn::Visibility::Inherited)
            || id == "gen"
            || id == "_"
        {
            return Err("Supply plain fields without attributes or visibility".into());
        }
        if !seen.insert(id.to_string().trim_start_matches("r#").to_owned()) {
            return Err(format!("Duplicate field: {id}"));
        }
        validate_type(&f.ty)?;
        let ty = options
            .get(f.ty.span().byte_range())
            .ok_or("Invalid type span")?;
        body.push_str(&format!("    pub {id}: {ty},\n"));
    }
    body.push('}');
    Ok(body)
}

fn behavior(name: &str, options: &str, task: bool) -> Result<String, String> {
    let tokens = options
        .parse()
        .map_err(|e: proc_macro2::LexError| e.to_string())?;
    let contract =
        Contract::parse(tokens, task, proc_macro2::Span::call_site()).map_err(|e| e.to_string())?;
    for (_, types) in contract.relations() {
        for ty in types {
            validate_type(ty)?;
        }
    }
    Ok(if task {
        format!("#[::sekaio::async_task({options})]\npub async fn {name}() {{}}")
    } else {
        format!("#[::sekaio::system({options})]\npub fn {name}(_world: &mut ::sekaio::World) {{}}")
    })
}

fn copy_composition(
    before: &str,
    ast: &syn::File,
    source: &str,
    name: &str,
) -> Result<String, String> {
    let mut copy = None;
    for item in &ast.items {
        let Item::Macro(m) = item else { continue };
        if !is_compose(m) {
            continue;
        }
        let c = m
            .mac
            .parse_body::<Composition>()
            .map_err(|e| e.to_string())?;
        if c.name != source {
            continue;
        }
        if copy.is_some()
            || m.attrs
                .iter()
                .any(|a| a.path().is_ident("cfg") || a.path().is_ident("cfg_attr"))
        {
            return Err(format!("Ambiguous or conditional composition: {source}"));
        }
        // Keep comments, literals and paths intact. Only replace the declaration token.
        let base = usize::from(before.starts_with('\u{feff}')) * '\u{feff}'.len_utf8()
            + ast.shebang.as_ref().map_or(0, String::len);
        let span = m.mac.delimiter.span();
        let start = base + span.open().byte_range().end;
        let end = base + span.close().byte_range().start;
        let id = c.name.span().byte_range();
        if before.get(base + id.start..base + id.end) != Some(source) {
            return Err("Invalid composition name span".into());
        }
        let left = before
            .get(start..base + id.start)
            .ok_or("Invalid composition start")?;
        let right = before
            .get(base + id.end..end)
            .ok_or("Invalid composition end")?;
        copy = Some(format!("{left}{name}{right}"));
    }
    copy.ok_or_else(|| format!("No root composition named {source} in this file"))
}

fn compose(before: &str, ast: &syn::File, name: &str, options: &str) -> Result<String, String> {
    let body = match options {
        "Empty" => format!("\n    pub {name} {{\n        schedules {{}}\n    }}\n"),
        "Standard" => format!(
            "\n    pub {name} {{\n        runtime {{ Runtime::default(), }}\n        schedules {{\n            Startup {{}}\n            PreUpdate {{}}\n            Update {{}}\n            PostUpdate {{}}\n        }}\n    }}\n"
        ),
        _ => {
            let source = options
                .strip_prefix("Copy:")
                .ok_or("Choose Empty, Standard or Copy:Name")?;
            copy_composition(before, ast, source, name)?
        }
    };
    let parsed = syn::parse_str::<Composition>(&body).map_err(|e| e.to_string())?;
    if parsed.name != name {
        return Err("Invalid composition name".into());
    }
    Ok(format!("::sekaio::compose! {{{body}}}"))
}

fn append(before: &str, kind: &str, name: &str, options: &str) -> Result<String, String> {
    validate_name(name, matches!(kind, "System" | "AsyncTask" | "Module"))?;
    let ast = syn::parse_file(before).map_err(|e| e.to_string())?;
    if ast.attrs.iter().any(|a| {
        a.path().is_ident("cfg")
            || a.path().is_ident("cfg_attr")
            || (kind != "Module" && a.path().is_ident("no_implicit_prelude"))
    }) {
        return Err("Expected an unconditional library root with the extern prelude".into());
    }
    let mut names = Names::default();
    names.visit_file(&ast);
    if names.0.contains(name) {
        return Err(format!("Duplicate declaration: {name}"));
    }
    let options = options.trim();
    if options.contains("//") || options.contains("/*") {
        return Err("Comments are not accepted in options".into());
    }
    let item = match kind {
        "Schedule" => {
            if standard(name) {
                return Err("Choose a custom schedule label".into());
            }
            if !matches!(options, "once" | "recurring") {
                return Err("Choose once or recurring".into());
            }
            format!("#[derive(::sekaio::Schedule)]\n#[sekaio({options})]\npub struct {name};")
        }
        "Component" | "Resource" | "Event" => format!(
            "#[derive(::sekaio::{kind})]\npub struct {name}{}",
            fields(options)?
        ),
        "System" | "AsyncTask" => behavior(name, options, kind == "AsyncTask")?,
        "Compose" => compose(before, &ast, name, options)?,
        "Module" if options.is_empty() => format!("pub mod {name} {{}}"),
        "Module" => return Err("Module takes no options".into()),
        _ => return Err(format!("Unsupported declaration: {kind}")),
    };
    let nl = if before.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let mut after = before.to_owned();
    if !before.is_empty() {
        if !before.ends_with('\n') {
            after.push_str(nl);
        }
        after.push_str(nl);
    }
    after.push_str(&item.replace("\r\n", "\n").replace('\n', nl));
    after.push_str(nl);
    let updated = syn::parse_file(&after).map_err(|e| e.to_string())?;
    if updated.items.len() != ast.items.len() + 1 {
        return Err("Expected exactly one new item".into());
    }
    Ok(after)
}

/// Preview an append to the selected package. Only `Change::commit` writes the file.
/// System and AsyncTask accept the contents of the macro attribute, e.g.
/// `on(Ping), emits(Pong)` and `emits(Ping), spawns(other_task)` respectively.
pub fn create(
    w: &Workspace,
    package: &str,
    kind: &str,
    name: &str,
    options: &str,
) -> Result<Change, String> {
    let path = match kind {
        "Schedule" | "Component" | "Resource" | "Event" => bindings::core_target(w, package),
        "System" | "AsyncTask" => bindings::creation_target(w, package, Role::Plugin),
        "Compose" => bindings::creation_target(w, package, Role::Compose),
        "Module" => bindings::creation_target(w, package, Role::Foundation),
        _ => return Err(format!("Unsupported declaration: {kind}")),
    }?;
    let before = fs::read_to_string(&path).map_err(|e| e.to_string())?;
    let after = append(&before, kind, name, options)?;
    Ok(Change {
        root: w.root.clone(),
        path,
        before,
        after,
    })
}

pub fn plan(w: &Workspace, package: &str, name: &str, once: bool) -> Result<Change, String> {
    create(
        w,
        package,
        "Schedule",
        name,
        if once { "once" } else { "recurring" },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_declares_a_type() {
        let source = "use tools::{Other as Alias};\r\nmod inner { struct r#Existing; }";
        for n in [
            "Alias",
            "Existing",
            "Startup",
            "lower",
            "Bad_Name",
            "Self",
            "X; fn bad() {}",
        ] {
            assert!(append(source, "Schedule", n, "recurring").is_err(), "{n}");
        }
        let text = append(source, "Schedule", "Physics", "recurring").unwrap();
        assert_eq!(
            text,
            format!(
                "{source}\r\n\r\n#[derive(::sekaio::Schedule)]\r\n#[sekaio(recurring)]\r\npub struct Physics;\r\n"
            )
        );
        assert!(append(&text, "Schedule", "Physics", "once").is_err());
    }

    #[test]
    fn rejects_conflicts_and_injection() {
        let src = "use types::{X as Alias}; mod r#util {} fn tick() {} compose! {pub Game { schedules {} }}";
        for (kind, name, options) in [
            ("Module", "util", ""),
            ("Module", "gen", ""),
            ("Module", "type", ""),
            ("Module", "extra", "pub fn bad() {}"),
            ("Module", "x {} mod y", ""),
            ("Component", "Alias", ""),
            ("Event", "Game", ""),
            ("Compose", "Game", "Empty"),
            ("Compose", "Other", "Copy:Missing"),
            ("Compose", "Other", "Copy:Game} pub fn bad() {}"),
            ("Schedule", "Tick", "once, recurring"),
            ("Event", "Ping", "a: u32, r#a: u8"),
            ("Event", "Ping", "x: u8 } pub struct Bad { y: u8"),
            ("Resource", "Log", "#[cfg(test)] x: u8"),
            ("Resource", "Log", "pub x: u8"),
            ("Resource", "Log", "_: u8"),
            ("Resource", "Log", "x: [u8; { panic!() }]"),
            ("Resource", "Log", "x: Vec<bad!()>"),
            ("System", "tick", "always"),
            ("System", "run", "always, on(X)"),
            ("System", "run", "always)] pub fn bad() {} #[system(always"),
            ("System", "run", "always, reads(X), writes(X)"),
            ("System", "run", "always //"),
            ("AsyncTask", "work", "on(X)"),
            ("AsyncTask", "work", "always"),
            ("AsyncTask", "work", "emits(X,X)"),
            ("AsyncTask", "work", "emits(include!(\"file\"))"),
        ] {
            assert!(
                append(src, kind, name, options).is_err(),
                "{kind} {name} {options}"
            );
        }
    }

    #[test]
    fn copy_changes_only_name_and_preserves_crlf() {
        let body = "pub Base {\r\n    // Base\r\n    runtime { Runtime::fixed(60) }\r\n    resources { Title(\"Base\") }\r\n    schedules { Update { plug::tick } }\r\n}";
        let src = format!("\u{feff}// 日本語\r\nsekaio::compose! {{ {body} }}");
        let out = append(&src, "Compose", "Next", "Copy:Base").unwrap();
        assert_eq!(
            out,
            format!(
                "{src}\r\n\r\n::sekaio::compose! {{ {} }}\r\n",
                body.replacen("Base", "Next", 1)
            )
        );
        for prefix in ["#[cfg(test)]", &src] {
            let duplicate = format!("{prefix}\r\ncompose! {{ {body} }}");
            assert!(append(&duplicate, "Compose", "Next", "Copy:Base").is_err());
        }
    }

    #[test]
    fn generated_libraries_compile_and_are_discoverable() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let framework = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap();
        fs::write(
            root.join("Cargo.toml"),
            "[workspace]\nmembers=['data','logic','game','shared','client']\nresolver='3'\n",
        )
        .unwrap();
        for (package, role, source, deps) in [
            ("data", "core", "// Fields\r\n", ""),
            (
                "logic",
                "plugin",
                "use data::{Ping, Pong};",
                "data={path='../data'}",
            ),
            ("game", "compose", "", "logic={path='../logic'}"),
            ("shared", "", "#![forbid(unsafe_code)]", ""),
            ("client", "app", "", "game={path='../game'}"),
        ] {
            let base = root.join(package);
            fs::create_dir(&base).unwrap();
            let mut text = format!(
                "[package]\nname='{package}'\nversion='0.1.0'\nedition='2024'\n[lib]\npath='root.rs'\n"
            );
            if role == "app" {
                text.push_str(&format!(
                    "[package.metadata.sekaio]\nrole='app'\n[dependencies]\n{deps}\n"
                ));
            } else if !role.is_empty() {
                text.push_str(&format!("[package.metadata.sekaio]\nrole='{role}'\n[dependencies]\nsekaio={{path='{}',default-features=false,features=['macros']}}\n{deps}\n",framework.display()));
            }
            if role == "compose" {
                text.push_str(&format!(
                    "sekaio-runtime={{path='{}/crates/runtime'}}\n",
                    framework.display()
                ));
            }
            fs::write(base.join("Cargo.toml"), text).unwrap();
            fs::write(base.join("root.rs"), source).unwrap();
        }
        let w = Workspace::load(&root).unwrap();
        for (package, kind, name, options) in [
            ("data", "Schedule", "Init", "once"),
            ("data", "Schedule", "Phase", "recurring"),
            ("data", "Event", "Ping", ""),
            ("data", "Event", "Pong", "id: u64"),
            ("data", "Component", "Position", "x: u32, y: Vec<u8>"),
            (
                "data",
                "Resource",
                "Store",
                "map: std::collections::HashMap<String, (u8, [u8; 4])>,",
            ),
            ("logic", "AsyncTask", "other_task", ""),
            (
                "logic",
                "AsyncTask",
                "work",
                "emits(Ping), spawns(other_task)",
            ),
            ("logic", "System", "poll", "always"),
            (
                "logic",
                "System",
                "handle",
                "on(Ping), emits(Pong), spawns(work)",
            ),
            ("game", "Compose", "Blank", "Empty"),
            ("game", "Compose", "Game", "Standard"),
            ("game", "Compose", "Alternative", "Copy:Game"),
            ("shared", "Module", "helpers", ""),
        ] {
            for wrong in ["data", "logic", "game", "shared", "client"] {
                if wrong != package {
                    assert!(create(&w, wrong, kind, name, options).is_err());
                }
            }
            let change = create(&w, package, kind, name, options).unwrap();
            assert_eq!(change.path, root.join(package).join("root.rs"));
            assert_eq!(fs::read_to_string(&change.path).unwrap(), change.before);
            if kind == "Schedule" {
                assert_eq!(plan(&w, package, name, options == "once").unwrap(), change);
            }
            if package == "data" {
                assert!(!change.after.replace("\r\n", "").contains('\n'));
            }
            if kind == "Component" {
                assert!(change.after.contains("pub x: u32,\r\n    pub y: Vec<u8>,"));
            }
            if kind == "Module" {
                assert!(change.after.contains("pub mod helpers {}"));
            }
            change.commit().unwrap();
            assert!(create(&w, package, kind, name, options).is_err());
        }
        let updated = Workspace::load(&root).unwrap();
        assert_eq!(updated.definitions.len(), 10);
        assert_eq!(updated.assemblies.len(), 3);
        assert!(updated.assemblies.iter().all(|a| a.error.is_none()));
        let output = std::process::Command::new(env!("CARGO"))
            .current_dir(&root)
            .args([
                "check",
                "--offline",
                "--workspace",
                "--target-dir",
                "target",
            ])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}
