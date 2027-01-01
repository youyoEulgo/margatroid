//! Resolve contract heads, not their type arguments. Imports and aliases are
//! interpreted where declared, even when reached via a dependency's reexport.
use super::*;

fn head(ty: &syn::Type) -> Option<String> {
    let syn::Type::Path(p) = ty else { return None };
    if p.qself.is_some() {
        return None;
    }
    let mut path = p.path.clone();
    path.segments.last_mut()?.arguments = syn::PathArguments::None;
    if path.segments.iter().any(|s| !s.arguments.is_none()) {
        return None;
    }
    Some(
        quote::ToTokens::to_token_stream(&path)
            .to_string()
            .replace(' ', ""),
    )
}

pub(super) fn alias(t: &syn::ItemType) -> Option<String> {
    let path = head(&t.ty)?;
    let first = path.split("::").next()?;
    // A parameter is not a reference to a same-named module item.
    (!t.generics.type_params().any(|p| p.ident == first)).then_some(path)
}

struct Module<'a> {
    origin: Origin<'a>,
    parent: Option<Rc<Self>>,
    name: String,
    file: PathBuf,
    dir: PathBuf,
    scope: Rc<Scope>,
}
type Context<'a> = Rc<Module<'a>>;

impl Module<'_> {
    fn matches_file(&self, root: &Path, source: &Path) -> bool {
        // Discovery canonicalizes source paths, Cargo may retain a symlink
        // above the workspace (e.g. macOS /var). Scope already checked the file.
        self.file == root.join(source)
            || (source.is_absolute() && self.file.canonicalize().is_ok_and(|p| p == source))
    }
}

enum Binding<'a> {
    Module(Context<'a>),
    Definition(usize),
}

impl Symbol {
    fn visible(&self, owner: &Module<'_>, caller: &Module<'_>) -> bool {
        if self.public {
            return true;
        }
        if owner.origin.1.src_path != caller.origin.1.src_path {
            return false;
        }
        if self.crate_visible {
            return true;
        }
        let boundary = if self.restricted {
            owner.parent.as_deref().unwrap_or(owner)
        } else {
            owner
        };
        caller.name == boundary.name
            || caller
                .name
                .strip_prefix(&boundary.name)
                .is_some_and(|s| s.starts_with("::"))
    }
}

impl<'a> Resolver<'a> {
    fn root_module(&mut self, origin: Origin<'a>) -> Option<Context<'a>> {
        let file = origin.1.src_path.as_std_path();
        if origin.1.edition.to_string() == "2015" {
            return None;
        }
        Some(Rc::new(Module {
            origin,
            parent: None,
            name: origin.1.name.replace('-', "_"),
            file: file.to_owned(),
            dir: file.parent()?.to_owned(),
            scope: self.scope(file)?,
        }))
    }

    fn child(
        &mut self,
        parent: &Context<'a>,
        name: &str,
        inline: &Option<Rc<Scope>>,
    ) -> Option<Context<'a>> {
        let dir = parent.dir.join(name.trim_start_matches("r#"));
        let (file, scope) = match inline {
            Some(scope) => (parent.file.clone(), scope.clone()),
            None => {
                let file = self.module_file(&dir)?;
                let scope = self.scope(&file)?;
                (file, scope)
            }
        };
        Some(Rc::new(Module {
            origin: parent.origin,
            parent: Some(parent.clone()),
            name: format!("{}::{name}", parent.name),
            file,
            dir,
            scope,
        }))
    }

    pub(super) fn contract(&mut self, source: usize, ty: &str) -> Option<usize> {
        let d = &self.w.definitions[source];
        let owner = (*self.packages.get(d.package.as_str())?)?;
        let mut targets = owner.targets.iter().filter(|t| {
            t.name == d.target
                && t.kind
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(",")
                    == d.target_kind
        });
        let target = targets.next()?;
        if targets.next().is_some() || !(target.is_lib() || target.is_bin()) {
            return None;
        }
        let mut ctx = self.root_module((owner, target))?;
        for part in d.module.split("::").skip(1) {
            let symbol = ctx
                .scope
                .names
                .get(part.trim_start_matches("r#"))?
                .as_ref()?;
            let Kind::Module(inline) = &symbol.kind else {
                return None;
            };
            ctx = self.child(&ctx, part, inline)?;
        }
        if ctx.name != d.module || !ctx.matches_file(&self.w.root, &d.file) {
            return None;
        }
        let path = head(&syn::parse_str(ty).ok()?)?;
        // Shared across branches: cycles and excessive glob fan-out fail closed.
        let mut budget = 64usize;
        match self.resolve_path(&ctx, &path, false, &mut budget)? {
            Binding::Definition(id) => Some(id),
            Binding::Module(_) => None,
        }
    }

    fn external_module(&mut self, (owner, target): Origin<'a>, name: &str) -> Option<Context<'a>> {
        let names = self
            .externs
            .entry((owner.name.as_str(), target.src_path.as_std_path()))
            .or_insert_with(|| externs(owner, target, &self.packages));
        let origin = (*names.get(name)?)?;
        self.root_module(origin)
    }

    fn resolve_path(
        &mut self,
        caller: &Context<'a>,
        path: &str,
        glob_prefix: bool,
        budget: &mut usize,
    ) -> Option<Binding<'a>> {
        let mut parts = path.split("::").peekable();
        let first = parts.next()?;
        let mut binding = match first {
            "" => Binding::Module(self.external_module(caller.origin, parts.next()?)?),
            "crate" => Binding::Module(self.root_module(caller.origin)?),
            "self" => Binding::Module(caller.clone()),
            "super" => {
                let mut parent = caller.parent.clone()?;
                while parts.peek() == Some(&"super") {
                    parts.next();
                    parent = parent.parent.clone()?;
                }
                Binding::Module(parent)
            }
            name => {
                // A glob cannot be used to establish its own source module.
                let local = self
                    .member(caller, caller, name, !glob_prefix, budget)
                    .ok()?;
                match local {
                    Some(binding) => binding,
                    None => Binding::Module(self.external_module(caller.origin, name)?),
                }
            }
        };
        for name in parts {
            let Binding::Module(module) = binding else {
                return None;
            };
            binding = self.member(&module, caller, name, true, budget).ok()??;
        }
        Some(binding)
    }

    // Only a proven absence (Ok(None)) permits another glob or extern to win.
    fn member(
        &mut self,
        ctx: &Context<'a>,
        caller: &Context<'a>,
        name: &str,
        globs: bool,
        budget: &mut usize,
    ) -> Result<Option<Binding<'a>>, ()> {
        *budget = budget.checked_sub(1).ok_or(())?;
        let Some(entry) = ctx.scope.names.get(name.trim_start_matches("r#")) else {
            let mut found = None;
            if globs {
                for glob in &ctx.scope.globs {
                    let symbol = glob.as_ref().ok_or(())?;
                    if !symbol.visible(ctx, caller) {
                        continue;
                    }
                    let Kind::Import(path) = &symbol.kind else {
                        return Err(());
                    };
                    let Some(Binding::Module(module)) = self.resolve_path(ctx, path, true, budget)
                    else {
                        return Err(());
                    };
                    if let Some(hit) = self.member(&module, ctx, name, true, budget)? {
                        if found.is_some() {
                            return Err(());
                        }
                        found = Some(hit);
                    }
                }
            }
            return Ok(found);
        };
        let symbol = entry.as_ref().ok_or(())?;
        if !symbol.visible(ctx, caller) {
            return Err(());
        }
        let binding = match &symbol.kind {
            Kind::Module(inline) => Binding::Module(self.child(ctx, name, inline).ok_or(())?),
            Kind::Import(path) | Kind::Alias(Some(path)) => {
                self.resolve_path(ctx, path, false, budget).ok_or(())?
            }
            Kind::Alias(None) => return Err(()),
            Kind::Definition(line, column) => {
                let (p, target) = ctx.origin;
                let kind = target
                    .kind
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(",");
                let key = (
                    p.name.as_str(),
                    target.name.as_str(),
                    kind.as_str(),
                    ctx.name.as_str(),
                    name,
                );
                let id = self.definitions.get(&key).copied().flatten().ok_or(())?;
                let d = &self.w.definitions[id];
                if (*line, *column) != (d.line, d.column)
                    || !ctx.matches_file(&self.w.root, &d.file)
                {
                    return Err(());
                }
                Binding::Definition(id)
            }
        };
        Ok(Some(binding))
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{fixture, id};
    use super::*;

    #[test]
    fn generic_contracts_in_file_modules_follow_imports_and_reexports() {
        let (tmp, _) = fixture("mod system;");
        let root = tmp.path().canonicalize().unwrap();
        fs::write(
            root.join("game/src/system.rs"),
            r#"
            use the_domain::{StartAgent, work as run};
            use one::*;
            type Request<T> = StartAgent<T>;
            #[system(on(StartAgent<AgentStorage>, StartWorkspaceAgent<tool::Response, tool::Error>),
                     emits(Request<Vec<u8>>, ::the_domain::StartAgent<u16>), spawns(run))]
            fn dispatch() {}
        "#,
        )
        .unwrap();
        fs::write(
            root.join("domain/src/lib.rs"),
            r#"
            mod events { #[derive(Event)] pub struct StartAgent<T>(T); }
            pub use events::StartAgent;
            #[async_task] pub fn work() {}
        "#,
        )
        .unwrap();
        fs::write(root.join("one/src/lib.rs"), r#"
            mod events { #[derive(Event)] pub enum StartWorkspaceAgent<R,E> { New(R), Existing(E) } }
            mod types { pub struct Another; }
            pub use events::*;
            pub use types::*;
        "#).unwrap();
        let w = Workspace::load(&root).unwrap();
        let source = id(&w, "game", "dispatch");
        let agent = id(&w, "domain", "StartAgent");
        for (relation, expected) in [
            ("on", vec![agent, id(&w, "one", "StartWorkspaceAgent")]),
            ("emits", vec![agent, agent]),
            ("spawns", vec![id(&w, "domain", "work")]),
        ] {
            let actual: Vec<_> = w.definitions[source].relations[relation]
                .iter()
                .map(|ty| w.usages.contracts[source][ty])
                .collect();
            assert_eq!(actual, expected);
        }
    }

    #[test]
    fn paths_are_relative_to_the_declaring_module() {
        let (_tmp, w) = fixture(
            r#"
            #[derive(Event)] struct Root;
            mod nested {
                mod data { #[derive(Event)] pub(super) struct Local; }
                use self::data as api;
                type Alias = api::Local;
                #[system(on(super::Root, self::Alias), emits(crate::Root, data::Local))]
                fn dispatch() {}
            }
        "#,
        );
        let source = id(&w, "game", "dispatch");
        for relation in ["on", "emits"] {
            let types = &w.definitions[source].relations[relation];
            assert_eq!(
                w.usages.contracts[source][&types[0]],
                id(&w, "game", "Root")
            );
            assert_eq!(
                w.usages.contracts[source][&types[1]],
                id(&w, "game", "Local")
            );
        }
    }

    #[test]
    fn ambiguous_shadowed_cyclic_and_unimported_names_stay_unresolved() {
        let (_tmp, w) = fixture(
            r#"
            mod a { #[derive(Event)] pub struct Ping<T>(T); #[derive(Event)] pub struct Hidden; }
            mod b { #[derive(Event)] pub struct Ping<T>(T); }
            mod nested {
                use super::a::*;
                use super::b::*;
                type A = B;
                type B = A;
                #[cfg(test)] use super::a::Hidden;
                #[system(on(Ping<u8>, Hidden, A, domain::Ping<u8>))] fn dispatch() {}
            }
            #[system(on(Hidden))] fn no_import() {}
        "#,
        );
        for name in ["dispatch", "no_import"] {
            let source = id(&w, "game", name);
            assert!(!w.definitions[source].relations["on"].is_empty());
            assert!(w.usages.contracts[source].is_empty());
        }
    }
}
