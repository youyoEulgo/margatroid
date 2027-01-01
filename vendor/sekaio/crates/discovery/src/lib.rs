//! Static source index for Sekaio workspaces.
//!
//! Records declarations, not compiled instances or registrations. No application
//! code, build scripts or procedural macros are executed by this scanner.
use proc_macro2::Span;
use quote::ToTokens;
use sekaio_syntax::{Contract, Options};
use serde::Serialize;
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};
use syn::{
    punctuated::Punctuated,
    spanned::Spanned,
    visit::{self, Visit},
    Attribute, Item, Meta, Token,
};

#[derive(Debug, Serialize, Default)]
pub struct Index {
    pub definitions: Vec<Declaration>,
    pub diagnostics: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct Declaration {
    pub package: String,
    pub target: String,
    pub target_kind: String,
    pub module: String,
    pub file: PathBuf,
    pub line: usize,
    pub column: usize,
    pub kind: String,
    pub name: String,
    pub docs: String,
    /// Saved Rust syntax only, never field values or function bodies.
    pub shape: Shape,
    pub conditions: Vec<String>,
    pub requires_listener: Option<bool>,
    pub once: Option<bool>,
    pub always: Option<bool>,
    /// Unresolved type syntax, not compiler-resolved paths.
    pub relations: BTreeMap<String, Vec<String>>,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct Shape {
    pub visibility: String,
    pub signature: String,
    pub fields: Vec<(String, String)>,
    pub variants: Vec<(String, String)>,
}

fn syntax(item: &impl ToTokens) -> String {
    item.to_token_stream()
        .to_string()
        .replace(" :: ", "::")
        .replace(" < ", "<")
        .replace("< ", "<")
        .replace(" >", ">")
        .replace(" ,", ",")
        .replace(" : ", ": ")
        .replace(" (", "(")
        .replace("& ", "&")
}
fn shape(item: &Item) -> Shape {
    let mut result = Shape::default();
    let vis = match item {
        Item::Struct(s) => {
            result.signature = format!("struct {}{}", s.ident, syntax(&s.generics));
            for (i, field) in s.fields.iter().enumerate() {
                let name = field
                    .ident
                    .as_ref()
                    .map_or_else(|| i.to_string(), ToString::to_string);
                let ty = format!("{} {}", syntax(&field.vis), syntax(&field.ty));
                result.fields.push((name, ty.trim().into()));
            }
            &s.vis
        }
        Item::Enum(e) => {
            result.signature = format!("enum {}{}", e.ident, syntax(&e.generics));
            for v in &e.variants {
                let fields = match &v.fields {
                    syn::Fields::Unit => "unit".to_string(),
                    fields => syntax(fields),
                };
                result.variants.push((v.ident.to_string(), fields));
            }
            &e.vis
        }
        Item::Fn(f) => {
            result.signature = syntax(&f.sig);
            &f.vis
        }
        _ => return result,
    };
    result.visibility = if matches!(vis, syn::Visibility::Inherited) {
        "private".into()
    } else {
        syntax(vis)
    };
    result
}

impl Declaration {
    fn location(&self) -> (&str, &str, &str, &Path, usize, usize) {
        (
            &self.package,
            &self.target,
            &self.target_kind,
            &self.file,
            self.line,
            self.column,
        )
    }
}

/// Walk Cargo targets belonging to workspace packages that use Sekaio.
pub fn discover(manifest: &Path) -> Result<Index, cargo_metadata::Error> {
    let meta = cargo_metadata::MetadataCommand::new()
        .manifest_path(manifest)
        .no_deps()
        .other_options(vec!["--offline".into()])
        .exec()?;
    Ok(index_workspace(&meta))
}

/// Reuse the exact Cargo snapshot used by other workspace views.
pub fn index_workspace(meta: &cargo_metadata::Metadata) -> Index {
    let mut index = Index::default();
    for package in meta.workspace_packages() {
        let mut aliases = Vec::new();
        if package.name.as_str() == "sekaio" {
            aliases.push("sekaio".to_owned());
        }
        for dep in &package.dependencies {
            if dep.name == "sekaio" {
                aliases.push(dep.rename.as_ref().unwrap_or(&dep.name).replace('-', "_"));
            }
        }
        if aliases.is_empty() {
            continue;
        }
        for target in &package.targets {
            let file = target.src_path.as_std_path();
            let mut scanner = Scanner {
                index: &mut index,
                aliases: &aliases,
                root: meta.workspace_root.as_std_path(),
                package: package.name.as_str(),
                target: &target.name,
                target_kind: target
                    .kind
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(","),
                scope: vec![target.name.replace('-', "_")],
                conditions: vec![],
                files: vec![],
                path_base: file.parent().unwrap().to_owned(),
                dir: file.parent().unwrap().to_owned(),
            };
            scanner.scan(file);
        }
    }
    index
        .definitions
        .sort_by(|a, b| a.location().cmp(&b.location()));
    index.diagnostics.sort();
    index
}

struct Scanner<'a> {
    index: &'a mut Index,
    aliases: &'a [String],
    root: &'a Path,
    package: &'a str,
    target: &'a str,
    target_kind: String,
    scope: Vec<String>,
    conditions: Vec<String>,
    files: Vec<PathBuf>,
    dir: PathBuf,
    path_base: PathBuf,
}

/// Literal Rust documentation only. Never expand macros or read included files.
pub fn documentation(attrs: &[Attribute]) -> String {
    attrs
        .iter()
        .filter(|a| a.path().is_ident("doc"))
        .filter_map(sekaio_syntax::literal)
        .map(|line| line.strip_prefix(' ').unwrap_or(&line).to_owned())
        .collect::<Vec<_>>()
        .join("\n")
}

impl Scanner<'_> {
    fn scan(&mut self, path: &Path) {
        let file = match path.canonicalize() {
            Ok(p) => p,
            Err(e) => {
                self.index
                    .diagnostics
                    .push(format!("{}: {e}", path.display()));
                return;
            }
        };
        if self.files.contains(&file) {
            self.index
                .diagnostics
                .push(format!("module cycle at {}", file.display()));
            return;
        }
        let parsed = fs::read_to_string(&file)
            .map_err(|e| e.to_string())
            .and_then(|text| {
                syn::parse_file(&text).map_err(|e| format!("{}: {e}", e.span().start().line))
            });
        match parsed {
            Ok(ast) => {
                self.files.push(file);
                let n = self.conditions.len();
                self.conditions(&ast.attrs);
                self.visit_file(&ast);
                self.conditions.truncate(n);
                self.files.pop();
            }
            Err(e) => self
                .index
                .diagnostics
                .push(format!("{}: {e}", file.display())),
        }
    }
    fn conditions(&mut self, attrs: &[Attribute]) {
        self.conditions.extend(
            attrs
                .iter()
                .filter(|a| a.path().is_ident("cfg") || a.path().is_ident("cfg_attr"))
                .map(|a| a.meta.to_token_stream().to_string()),
        );
    }
    fn kind(&self, path: &syn::Path) -> Option<String> {
        if path.segments.len() > 1
            && !self
                .aliases
                .iter()
                .any(|a| path.segments[0].ident == a.as_str())
        {
            return None;
        }
        Some(path.segments.last()?.ident.to_string())
    }
    fn record(
        &mut self,
        attrs: &[Attribute],
        name: String,
        span: Span,
        kind: &str,
        attr: Option<&Attribute>,
    ) {
        let loc = span.start();
        let path = self.files.last().unwrap();
        let file = path.strip_prefix(self.root).unwrap_or(path).to_owned();
        let mut decl = Declaration {
            package: self.package.into(),
            target: self.target.into(),
            target_kind: self.target_kind.clone(),
            module: self.scope.join("::"),
            file,
            line: loc.line,
            column: loc.column + 1,
            kind: kind.into(),
            name,
            docs: documentation(attrs),
            shape: Shape::default(),
            conditions: self.conditions.clone(),
            once: None,
            requires_listener: None,
            always: None,
            relations: BTreeMap::new(),
        };
        let result = if matches!(kind, "System" | "AsyncTask") {
            let tokens = match attr.map(|a| &a.meta) {
                Some(Meta::List(list)) => list.tokens.clone(),
                _ => Default::default(),
            };
            Contract::parse(tokens, kind == "AsyncTask", span).map(|contract| {
                if kind == "System" {
                    decl.always = Some(contract.always);
                }
                for (key, types) in contract.relations() {
                    decl.relations.insert(
                        key.into(),
                        types
                            .iter()
                            .map(|t| t.to_token_stream().to_string())
                            .collect(),
                    );
                }
            })
        } else {
            Options::parse(kind, attrs, span).map(|opt| {
                decl.once = opt.once;
                decl.requires_listener = opt.listener;
            })
        };
        if let Err(errors) = result {
            for e in errors {
                self.index.diagnostics.push(format!(
                    "{}:{}: {}: {e}",
                    decl.file.display(),
                    e.span().start().line,
                    decl.name
                ));
            }
        }
        self.index.definitions.push(decl);
    }
    fn module(&mut self, m: &syn::ItemMod) {
        let id = m.ident.to_string();
        let old = self.dir.clone();
        let old_base = self.path_base.clone();
        let base = self.dir.join(id.trim_start_matches("r#"));
        self.scope.push(id);
        let explicit = m
            .attrs
            .iter()
            .find(|a| a.path().is_ident("path"))
            .and_then(sekaio_syntax::literal);
        if let Some((_, items)) = &m.content {
            self.dir = explicit.map(|p| old.join(p)).unwrap_or(base);
            self.path_base = self.dir.clone();
            for item in items {
                self.visit_item(item);
            }
        } else if let Some(p) = explicit {
            let path = self.path_base.join(p);
            let Some(parent) = path.parent() else {
                self.index
                    .diagnostics
                    .push(format!("invalid module path {}", path.display()));
                self.scope.pop();
                return;
            };
            self.dir = parent.into();
            self.path_base = self.dir.clone();
            self.scan(&path);
        } else {
            let flat = base.with_extension("rs");
            let nested = base.join("mod.rs");
            self.dir = base;
            if flat.exists() && nested.exists() {
                self.index
                    .diagnostics
                    .push(format!("ambiguous module {}", self.scope.join("::")));
            } else if nested.exists() {
                self.path_base = self.dir.clone();
                self.scan(&nested);
            } else {
                self.path_base = old.clone();
                self.scan(&flat);
            }
        }
        self.scope.pop();
        self.dir = old;
        self.path_base = old_base;
    }
}

impl<'ast> Visit<'ast> for Scanner<'_> {
    fn visit_item(&mut self, item: &'ast Item) {
        let (attrs, name, span) = match item {
            Item::Mod(m) => {
                let n = self.conditions.len();
                self.conditions(&m.attrs);
                self.module(m);
                self.conditions.truncate(n);
                return;
            }
            Item::Struct(s) => (&s.attrs, s.ident.to_string(), s.ident.span()),
            Item::Enum(s) => (&s.attrs, s.ident.to_string(), s.ident.span()),
            Item::Fn(f) => (&f.attrs, f.sig.ident.to_string(), f.sig.ident.span()),
            Item::Impl(i) => (
                &i.attrs,
                i.self_ty.to_token_stream().to_string(),
                i.self_ty.span(),
            ),
            _ => return visit::visit_item(self, item),
        };
        let n = self.conditions.len();
        self.conditions(attrs);
        let first = self.index.definitions.len();
        for a in attrs {
            match self.kind(a.path()).as_deref() {
                Some("derive") => {
                    if let Ok(paths) =
                        a.parse_args_with(Punctuated::<syn::Path, Token![,]>::parse_terminated)
                    {
                        for path in paths {
                            if let Some(kind) = self.kind(&path).filter(|k| {
                                matches!(
                                    k.as_str(),
                                    "Component" | "Resource" | "Event" | "Schedule"
                                )
                            }) {
                                self.record(attrs, name.clone(), span, &kind, None);
                            }
                        }
                    }
                }
                Some("system") => self.record(attrs, name.clone(), span, "System", Some(a)),
                Some("async_task") => self.record(attrs, name.clone(), span, "AsyncTask", Some(a)),
                _ => {}
            }
        }
        for d in &mut self.index.definitions[first..] {
            d.shape = shape(item);
        }
        let scoped = matches!(item, Item::Fn(_) | Item::Impl(_));
        if scoped {
            self.scope.push(name);
        }
        visit::visit_item(self, item);
        if scoped {
            self.scope.pop();
        }
        self.conditions.truncate(n);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn inspect_shapes_without_function_bodies() {
        let s = shape(&syn::parse_quote! {pub struct Start<T: Send>{pub payload:T, count:usize}});
        assert_eq!(s.signature, "struct Start<T: Send>");
        assert_eq!(s.visibility, "pub");
        assert_eq!(s.fields[0], ("payload".into(), "pub T".into()));
        let tuple = shape(&syn::parse_quote! {struct Id(u64);});
        assert_eq!(tuple.fields[0], ("0".into(), "u64".into()));
        let e = shape(&syn::parse_quote! {enum Result<T>{Pending,Done(T)}});
        assert_eq!(e.variants[1], ("Done".into(), "(T)".into()));
        let f = shape(&syn::parse_quote! {pub(crate) fn run(w:&mut World){ w.tick(); }});
        assert_eq!(f.visibility, "pub(crate)");
        assert_eq!(f.signature, "fn run(w: &mut World)");
    }
}
