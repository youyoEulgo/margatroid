//! Edit only a checked field list or behavior attribute, never the enclosing item.
use crate::discovery::Declaration;
use crate::{
    model::Workspace,
    source::{Change, checked_file},
};
use sekaio_architecture::Role;
use sekaio_syntax::{Contract, Options};
use std::{collections::HashSet, fs, ops::Range, path::PathBuf};
use syn::{Item, Token, Type, parse::Parser, punctuated::Punctuated};

const UNSUPPORTED: &str =
    "Read-only: expected a simple named struct or behavior at the library root.";
const STALE: &str = "Definition changed. Refresh and reopen the editor.";
fn message(e: impl std::fmt::Display) -> String {
    e.to_string()
}

pub fn role(kind: &str) -> Option<Role> {
    match kind {
        "Component" | "Resource" | "Event" => Some(Role::Core),
        "System" | "AsyncTask" => Some(Role::Plugin),
        _ => None,
    }
}

#[derive(PartialEq, Eq)]
pub struct Snapshot {
    path: PathBuf,
    source: String,
    part: Part,
}
#[derive(PartialEq, Eq)]
struct Part {
    span: Range<usize>,
    rows: Vec<String>,
    fields: bool,
}

fn simple(ty: &Type) -> bool {
    match ty {
        Type::Path(p) => {
            p.qself.is_none()
                && p.path.segments.iter().all(|s| match &s.arguments {
                    syn::PathArguments::None => true,
                    syn::PathArguments::AngleBracketed(a) => {
                        !a.args.is_empty()
                            && a.args
                                .iter()
                                .all(|arg| matches!(arg,syn::GenericArgument::Type(t) if simple(t)))
                    }
                    _ => false,
                })
        }
        Type::Tuple(t) => t.elems.iter().all(simple),
        Type::Array(a) => {
            simple(&a.elem)
                && matches!(&a.len,syn::Expr::Lit(l) if matches!(l.lit,syn::Lit::Int(_)))
        }
        _ => false,
    }
}
fn clean(text: &str) -> Result<(), String> {
    if text.contains("//") || text.contains("/*") {
        return Err("Read-only: comments in editable source.".into());
    }
    if !text
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "_ :;,<>()[]\n\r\t".contains(c))
    {
        return Err(UNSUPPORTED.into());
    }
    Ok(())
}
fn line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}
fn fields(rows: &[String]) -> Result<(), String> {
    let mut names = HashSet::new();
    for row in rows {
        clean(row)?;
        let f = syn::Field::parse_named.parse_str(row).map_err(message)?;
        let name = f.ident.ok_or(UNSUPPORTED)?.to_string();
        if name == "gen"
            || name == "_"
            || !simple(&f.ty)
            || !f.attrs.is_empty()
            || !matches!(
                f.vis,
                syn::Visibility::Public(_) | syn::Visibility::Inherited
            )
        {
            return Err(UNSUPPORTED.into());
        }
        if !names.insert(name.clone()) {
            return Err(format!("Duplicate field: {name}"));
        }
    }
    Ok(())
}
fn contract(args: &str, task: bool) -> Result<(), String> {
    clean(args)?;
    let c = Contract::parse(
        args.parse().map_err(message)?,
        task,
        proc_macro2::Span::call_site(),
    )
    .map_err(message)?;
    if !c.relations().all(|(_, tys)| tys.iter().all(simple)) {
        return Err(UNSUPPORTED.into());
    }
    Ok(())
}
fn api(path: &syn::Path, name: &str) -> bool {
    path.is_ident(name)
        || (path.segments.len() == 2
            && path.segments[0].ident == "sekaio"
            && path.segments[1].ident == name)
}
fn system_signature(sig: &syn::Signature) -> bool {
    if sig.inputs.len() != 1 || !matches!(sig.output, syn::ReturnType::Default) {
        return false;
    }
    let syn::FnArg::Typed(arg) = &sig.inputs[0] else {
        return false;
    };
    let Type::Reference(r) = &*arg.ty else {
        return false;
    };
    arg.attrs.is_empty()
        && r.mutability.is_some()
        && r.lifetime.is_none()
        && matches!(&*r.elem,Type::Path(p) if p.qself.is_none() && api(&p.path,"World"))
}
fn locate(src: &str, d: &Declaration, replacement: Option<Range<usize>>) -> Result<Part, String> {
    // syn::parse_file strips shebangs and BOMs before assigning spans.
    if src.starts_with('\u{feff}') || (src.starts_with("#!") && !src.starts_with("#![")) {
        return Err(UNSUPPORTED.into());
    }
    let file = syn::parse_file(src).map_err(message)?;
    if file.shebang.is_some() || !d.conditions.is_empty() {
        return Err(UNSUPPORTED.into());
    }
    let mut items = file.items.iter().filter(|i| match i {
        Item::Struct(s) => s.ident == d.name.as_str(),
        Item::Fn(f) => f.sig.ident == d.name.as_str(),
        _ => false,
    });
    let item = items.next().ok_or(UNSUPPORTED)?;
    if items.next().is_some() {
        return Err(UNSUPPORTED.into());
    }
    let (id, attrs) = match item {
        Item::Struct(s) => (&s.ident, &s.attrs),
        Item::Fn(f) => (&f.sig.ident, &f.attrs),
        _ => return Err(UNSUPPORTED.into()),
    };
    let pos = id.span().start();
    if (replacement.is_none() && (pos.line, pos.column + 1) != (d.line, d.column))
        || src.get(id.span().byte_range()) != Some(d.name.as_str())
    {
        return Err(STALE.into());
    }
    let mut attrs = attrs.iter().filter(|a| !a.path().is_ident("doc"));
    let task = d.kind == "AsyncTask";
    let (span, rows, is_fields) = match item {
        Item::Struct(s)
            if role(&d.kind) == Some(Role::Core)
                && s.generics.params.is_empty()
                && s.generics.where_clause.is_none() =>
        {
            let syn::Fields::Named(n) = &s.fields else {
                return Err(UNSUPPORTED.into());
            };
            let mut found = 0;
            for a in attrs {
                if a.path().is_ident("sekaio") {
                    continue;
                }
                if !a.path().is_ident("derive") {
                    return Err(UNSUPPORTED.into());
                }
                for p in a
                    .parse_args_with(Punctuated::<syn::Path, Token![,]>::parse_terminated)
                    .map_err(message)?
                {
                    if api(&p, &d.kind) {
                        found += 1
                    }
                }
            }
            if found != 1 {
                return Err(STALE.into());
            }
            Options::parse(&d.kind, &s.attrs, id.span()).map_err(message)?;
            let span = n.brace_token.span.open().byte_range().end
                ..n.brace_token.span.close().byte_range().start;
            clean(src.get(span.clone()).ok_or(STALE)?)?;
            let mut rows = Vec::new();
            let mut start = span.start;
            for pair in n.named.pairs() {
                let end = pair.punct().map_or(span.end, |p| p.span.byte_range().start);
                rows.push(line(src.get(start..end).ok_or(STALE)?));
                start = end + 1;
            }
            fields(&rows)?;
            (span, rows, true)
        }
        Item::Fn(f) if role(&d.kind) == Some(Role::Plugin) => {
            let sig = &f.sig;
            if sig.asyncness.is_some() != task
                || !sig.generics.params.is_empty()
                || sig.generics.where_clause.is_some()
                || sig.abi.is_some()
                || sig.unsafety.is_some()
                || sig.constness.is_some()
                || sig.variadic.is_some()
                || sig.receiver().is_some()
                || (!task && !system_signature(sig))
            {
                return Err(UNSUPPORTED.into());
            }
            let a = attrs.next().ok_or(STALE)?;
            if attrs.next().is_some() || !api(a.path(), if task { "async_task" } else { "system" })
            {
                return Err(UNSUPPORTED.into());
            }
            let span = a
                .path()
                .segments
                .last()
                .ok_or(STALE)?
                .ident
                .span()
                .byte_range()
                .end..a.bracket_token.span.close().byte_range().start;
            let args = src.get(span.clone()).ok_or(STALE)?.trim();
            clean(args)?;
            let args = if args.is_empty() {
                String::new()
            } else {
                line(
                    args.strip_prefix('(')
                        .and_then(|s| s.strip_suffix(')'))
                        .ok_or(UNSUPPORTED)?,
                )
            };
            contract(&args, task)?;
            (span, vec![args], false)
        }
        _ => return Err(UNSUPPORTED.into()),
    };
    if replacement.is_some_and(|r| r != span) {
        return Err(STALE.into());
    }
    Ok(Part {
        span,
        rows,
        fields: is_fields,
    })
}

pub fn open(w: &Workspace, id: usize) -> Result<Snapshot, String> {
    let d = w.definitions.get(id).ok_or(STALE)?;
    let expected = role(&d.kind).ok_or(UNSUPPORTED)?;
    let member = w
        .members
        .iter()
        .find(|m| m.name == d.package && m.role == Some(expected))
        .ok_or(STALE)?;
    let dir = member.manifest.parent().ok_or(STALE)?;
    let path = w.root.join(&d.file);
    if !path.starts_with(dir) || path.extension().is_none_or(|e| e != "rs") {
        return Err(UNSUPPORTED.into());
    }
    checked_file(&w.root, &member.manifest)?;
    checked_file(&w.root, &w.root.join("Cargo.toml"))?;
    if checked_file(&w.root, &path)?.permissions().readonly() {
        return Err("Source is read-only".into());
    }
    let source = fs::read_to_string(&path).map_err(message)?;
    let meta = cargo_metadata::MetadataCommand::new()
        .manifest_path(w.root.join("Cargo.toml"))
        .no_deps()
        .other_options(vec!["--offline".into()])
        .exec()
        .map_err(message)?;
    let pkg = meta
        .workspace_packages()
        .into_iter()
        .find(|p| p.manifest_path.as_std_path() == member.manifest && p.name.as_str() == d.package)
        .ok_or(STALE)?;
    if meta.workspace_root.as_std_path() != w.root
        || sekaio_architecture::member_role(pkg).ok() != Some(expected)
        || meta
            .workspace_packages()
            .iter()
            .any(|p| p.id != pkg.id && p.targets.iter().any(|t| t.src_path.as_std_path() == path))
        || !pkg.targets.iter().any(|t| {
            t.is_lib()
                && t.name == d.target
                && t.src_path.as_std_path() == path
                && t.required_features.is_empty()
        })
    {
        return Err(UNSUPPORTED.into());
    }
    let index = crate::discovery::index_workspace(&meta);
    let mut defs = index
        .definitions
        .iter()
        .filter(|v| v.file == d.file && v.line == d.line && v.column == d.column);
    let v = defs.next().ok_or(STALE)?;
    if defs.next().is_some()
        || v.package != d.package
        || v.target != d.target
        || v.target_kind != d.target_kind
        || v.module != d.module
        || v.kind != d.kind
        || v.name != d.name
        || !v.conditions.is_empty()
        || v.relations != d.relations
        || v.always != d.always
        || v.requires_listener != d.requires_listener
    {
        return Err(STALE.into());
    }
    let part = locate(&source, d, None)?;
    Ok(Snapshot { path, source, part })
}

pub struct Review {
    pub change: Change,
    pub old: String,
    pub new: String,
}
impl Snapshot {
    pub fn rows(&self) -> &[String] {
        &self.part.rows
    }
    fn plan(&self, w: &Workspace, id: usize, rows: &[String]) -> Result<Review, String> {
        let d = w.definitions.get(id).ok_or(STALE)?;
        if self.rows() == rows {
            return Err("No changes to review.".into());
        }
        let nl = if self.source.contains("\r\n") {
            "\r\n"
        } else {
            "\n"
        };
        let new = if self.part.fields {
            fields(rows)?;
            if rows.is_empty() {
                String::new()
            } else {
                format!("{nl}    {},{nl}", rows.join(&format!(",{nl}    ")))
            }
        } else {
            let [args] = rows else {
                return Err(UNSUPPORTED.into());
            };
            contract(args, d.kind == "AsyncTask")?;
            format!("({args})")
        };
        let old = self.source[self.part.span.clone()].to_owned();
        let mut after = self.source.clone();
        after.replace_range(self.part.span.clone(), &new);
        // A changed attribute may move the identifier. Validate the new item at
        // its shifted position without allowing edits to the signature or body.
        let start = self.part.span.start;
        locate(&after, d, Some(start..start + new.len()))?;
        Ok(Review {
            change: Change {
                root: w.root.clone(),
                path: self.path.clone(),
                before: self.source.clone(),
                after,
            },
            old,
            new,
        })
    }
    pub fn review(&self, w: &Workspace, id: usize, rows: &[String]) -> Result<Review, String> {
        if open(w, id)? != *self {
            return Err(STALE.into());
        }
        self.plan(w, id, rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture(role: &str, src: &str) -> (tempfile::TempDir, Workspace) {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        fs::create_dir(root.join("src")).unwrap();
        fs::write(root.join("Cargo.toml"),format!("[package]\nname='sekaio'\nversion='0.1.0'\nedition='2024'\n[package.metadata.sekaio]\nrole='{role}'\n[workspace]\n")).unwrap();
        fs::write(root.join("src/lib.rs"), src).unwrap();
        (temp, Workspace::load(&root).unwrap())
    }
    #[test]
    fn named_fields_and_stale_guards() {
        let src = "// 名\r\n#[derive(::sekaio::Component, Default)]\r\npub struct A {pub old: u8, x: (u8, u8)}\r\n#[derive(Resource)] struct B {}\r\n#[derive(Event)] struct C { pub count: usize }\r\n";
        let (_temp, w) = fixture("core", src);
        let a = open(&w, 0).unwrap();
        assert_eq!(a.rows(), ["pub old: u8", "x: (u8, u8)"]);
        let rows = ["x: u32".into(), "pub next: Vec<[u8; 2]>".into()];
        let r = a.review(&w, 0, &rows).unwrap();
        assert_eq!(
            r.change.after,
            src.replace(
                "pub old: u8, x: (u8, u8)",
                "\r\n    x: u32,\r\n    pub next: Vec<[u8; 2]>,\r\n"
            )
        );
        assert!(open(&w, 1).unwrap().plan(&w, 1, &rows).is_ok());
        assert!(open(&w, 2).unwrap().plan(&w, 2, &[]).is_ok());
        for bad in [
            "x: u8, y: u32",
            "x: u32 } fn f() {",
            "x: u8 /* note */",
            "x: m!()",
            "#[cfg(test)] x: u32",
        ] {
            assert!(fields(&[bad.into()]).is_err())
        }
        assert!(fields(&["x: usize".into(), "pub x: u32".into()]).is_err());
        fs::write(&a.path, format!("{src}// changed")).unwrap();
        assert!(a.review(&w, 0, &rows).is_err());
        assert!(r.change.commit().is_err());
        fs::write(&a.path, src).unwrap();
        let manifest = w.root.join("Cargo.toml");
        fs::write(
            &manifest,
            fs::read_to_string(&manifest)
                .unwrap()
                .replace("core", "plugin"),
        )
        .unwrap();
        assert!(a.review(&w, 0, &rows).is_err());
    }
    #[test]
    fn arguments_only() {
        let src = "/// α\n#[sekaio::system(always)] pub fn run(_: &mut World) { /* keep */ log!(\"{}\", 1); }\n#[async_task] async fn job() -> usize { 42 }";
        let (_temp, w) = fixture("plugin", src);
        let run = open(&w, 0).unwrap();
        let task = open(&w, 1).unwrap();
        let r = run.review(&w, 0, &["on(A), reads(B)".into()]).unwrap();
        assert_eq!(r.change.after, src.replace("always", "on(A), reads(B)"));
        let r = task.review(&w, 1, &["emits(A)".into()]).unwrap();
        assert_eq!(
            r.change.after,
            src.replace("async_task", "async_task(emits(A))")
        );
        assert!(task.plan(&w, 1, &["always".into()]).is_err());
        for bad in [
            "on(A), always",
            "always, reads(A), writes(A)",
            "always)] #[other(",
            "always // note",
        ] {
            assert!(run.plan(&w, 0, &[bad.into()]).is_err());
        }
        r.change.commit().unwrap();
        assert_eq!(fs::read_to_string(&task.path).unwrap(), r.change.after);
    }
    #[test]
    fn handwritten_and_moved_are_read_only() {
        let src = "#[derive(Event)] struct A { /* keep */ x: u8 }\n#[derive(Event)] struct B<T>{x:T}\n#[derive(Event)] struct C(u8);\n#[system(always /* keep */)] fn f(_: &mut World) {}";
        let (_temp, w) = fixture("core", src);
        for d in &w.definitions {
            assert!(locate(src, d, None).is_err())
        }
        assert!(
            locate(
                &format!("\n{}", src.replace("/* keep */", "")),
                &w.definitions[0],
                None
            )
            .is_err()
        );
    }
}
