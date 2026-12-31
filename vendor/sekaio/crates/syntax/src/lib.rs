//! Shared definition and composition grammar for procedural macros and source analysis.
mod compose;
pub use compose::{Composition, RuntimeSpec, ScheduleBlock};

use proc_macro2::{Span, TokenStream as Tokens};
use quote::ToTokens;
use syn::{parenthesized, punctuated::Punctuated, Error, Result, Token, Type};

/// Return the value of a string literal attribute, without macro expansion.
pub fn literal(attr: &syn::Attribute) -> Option<String> {
    if let syn::Meta::NameValue(n) = &attr.meta {
        if let syn::Expr::Lit(syn::ExprLit {
            lit: syn::Lit::Str(s),
            ..
        }) = &n.value
        {
            return Some(s.value());
        }
    }
    None
}

#[derive(Default)]
pub struct Contract {
    pub always: bool,
    pub inputs: Vec<Type>,
    pub reads: Vec<Type>,
    pub writes: Vec<Type>,
    pub resources: Vec<Type>,
    pub resources_mut: Vec<Type>,
    pub emits: Vec<Type>,
    pub spawns: Vec<Type>,
}

impl Contract {
    pub fn parse(attr: Tokens, task: bool, span: Span) -> Result<Self> {
        use syn::parse::Parser;
        let mut contract = Contract::default();
        let parser = syn::meta::parser(|meta| {
            if !task && meta.path.is_ident("always") && !contract.always {
                contract.always = true;
                return Ok(());
            }
            let list = if !task && meta.path.is_ident("on") {
                &mut contract.inputs
            } else if !task && meta.path.is_ident("reads") {
                &mut contract.reads
            } else if !task && meta.path.is_ident("writes") {
                &mut contract.writes
            } else if !task && meta.path.is_ident("resources") {
                &mut contract.resources
            } else if !task && meta.path.is_ident("resources_mut") {
                &mut contract.resources_mut
            } else if meta.path.is_ident("emits") {
                &mut contract.emits
            } else if meta.path.is_ident("spawns") {
                &mut contract.spawns
            } else {
                return Err(meta.error(format!(
                    "unknown or repeated {} option `{}`",
                    if task { "async_task" } else { "system" },
                    meta.path.to_token_stream()
                )));
            };
            if !list.is_empty() {
                return Err(meta.error(format!("duplicate `{}` list", meta.path.to_token_stream())));
            }
            let content;
            parenthesized!(content in meta.input);
            let types = Punctuated::<Type, Token![,]>::parse_terminated(&content)?;
            if types.is_empty() {
                return Err(meta.error("expected at least one type"));
            }
            list.extend(types);
            Ok(())
        });
        parser.parse2(attr)?;
        if !task && contract.always != contract.inputs.is_empty() {
            return Err(Error::new(
                span,
                "choose exactly one of always or on(Event, ...)",
            ));
        }
        let mut errors: Option<Error> = None;
        for group in [
            &["on"][..],
            &["reads", "writes"],
            &["resources", "resources_mut"],
            &["emits"],
            &["spawns"],
        ] {
            let mut seen = std::collections::HashMap::new();
            for (label, types) in contract.relations().filter(|(k, _)| group.contains(k)) {
                for ty in types {
                    let key = ty.to_token_stream().to_string();
                    if let Some(prev) = seen.insert(key.clone(), label) {
                        let message = if prev == label {
                            format!("duplicate `{key}` in `{label}`")
                        } else {
                            format!("`{key}` appears in both `{prev}` and `{label}`; keep only the mutable declaration")
                        };
                        let error = Error::new_spanned(ty, message);
                        if let Some(all) = &mut errors {
                            all.combine(error);
                        } else {
                            errors = Some(error);
                        }
                    }
                }
            }
        }
        if let Some(e) = errors {
            return Err(e);
        }
        Ok(contract)
    }

    pub fn relations(&self) -> impl Iterator<Item = (&'static str, &[Type])> {
        [
            ("on", &self.inputs),
            ("reads", &self.reads),
            ("writes", &self.writes),
            ("resources", &self.resources),
            ("resources_mut", &self.resources_mut),
            ("emits", &self.emits),
            ("spawns", &self.spawns),
        ]
        .into_iter()
        .map(|(k, v)| (k, v.as_slice()))
        .filter(|(_, v)| !v.is_empty())
    }
}

#[derive(Default)]
pub struct Options {
    pub listener: Option<bool>,
    pub once: Option<bool>,
}
impl Options {
    pub fn parse(kind: &str, attrs: &[syn::Attribute], span: Span) -> Result<Self> {
        use syn::LitBool;
        let mut listener = None;
        let mut once = None;
        for attr in attrs.iter().filter(|a| a.path().is_ident("sekaio")) {
            attr.parse_nested_meta(|meta| {
                if kind == "Event" && meta.path.is_ident("requires_listener") && listener.is_none()
                {
                    listener = Some(meta.value()?.parse::<LitBool>()?.value);
                } else if kind == "Schedule"
                    && once.is_none()
                    && (meta.path.is_ident("once") || meta.path.is_ident("recurring"))
                {
                    once = Some(meta.path.is_ident("once"));
                } else {
                    return Err(meta.error("unsupported or duplicate Sekaio option"));
                }
                Ok(())
            })?;
        }
        if kind == "Schedule" && once.is_none() {
            return Err(Error::new(
                span,
                "choose #[sekaio(once)] or #[sekaio(recurring)]",
            ));
        }
        if kind == "Event" {
            listener.get_or_insert(true);
        }
        Ok(Self { listener, once })
    }
}
