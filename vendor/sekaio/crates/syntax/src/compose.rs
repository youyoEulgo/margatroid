use proc_macro2::Span;
use std::collections::HashSet;
use syn::{
    braced,
    ext::IdentExt,
    parenthesized,
    parse::{Parse, ParseStream},
    token::Brace,
    Error, Expr, Ident, LitInt, Path, Result, Token,
};

mod kw {
    syn::custom_keyword!(runtime);
    syn::custom_keyword!(resources);
    syn::custom_keyword!(schedules);
}

/// A composition as written, without implicit runtime schedules.
pub struct Composition {
    pub docs: Vec<syn::Attribute>,
    pub name: Ident,
    pub runtime: Option<RuntimeSpec>,
    pub async_runtime: bool,
    pub resources: Vec<Expr>,
    /// Keyword and delimiters, including explicitly empty sections.
    pub runtime_section: Option<(Span, Brace)>,
    pub resources_section: Option<(Span, Brace)>,
    pub schedules_keyword: Span,
    pub schedules_brace: Brace,
    pub schedules: Vec<ScheduleBlock>,
}

pub enum RuntimeSpec {
    Default,
    Fixed(LitInt),
}

pub struct ScheduleBlock {
    pub label: Path,
    pub systems: Vec<Path>,
    pub brace: Brace,
    standard: bool,
}

impl ScheduleBlock {
    pub fn is_standard(&self) -> bool {
        self.standard
    }
}

impl Composition {
    /// Use with `Parser::parse_str` to validate exactly one resource entry.
    pub fn parse_resource(input: ParseStream) -> Result<Expr> {
        let expr = input.parse()?;
        if !constructor(&expr) {
            return Err(Error::new_spanned(
                expr,
                "expected a resource path, constructor call or struct literal with simple arguments",
            ));
        }
        Ok(expr)
    }

    /// Only the frame driver installs standard schedules.
    pub fn has_runtime(&self) -> bool {
        self.runtime.is_some()
    }
}

impl Parse for Composition {
    fn parse(input: ParseStream) -> Result<Self> {
        let docs = input.call(syn::Attribute::parse_outer)?;
        for attr in &docs {
            if !attr.path().is_ident("doc") || crate::literal(attr).is_none() {
                return Err(Error::new_spanned(
                    attr,
                    "expected a literal doc comment before the composition name",
                ));
            }
        }
        input.parse::<Token![pub]>()?;
        let name = input.parse()?;
        let body;
        braced!(body in input);
        let mut runtime = None;
        let mut async_runtime = false;
        let mut runtime_section = None;
        if body.peek(kw::runtime) {
            let keyword = body.parse::<kw::runtime>()?.span;
            let entries;
            let brace = braced!(entries in body);
            runtime_section = Some((keyword, brace));
            while !entries.is_empty() {
                let id: Ident = entries.parse()?;
                match id.to_string().as_str() {
                    "Runtime" if runtime.is_none() => runtime = Some(entries.parse()?),
                    "AsyncRuntime" if !async_runtime => async_runtime = true,
                    "Runtime" | "AsyncRuntime" => {
                        return Err(Error::new(id.span(), "duplicate runtime"))
                    }
                    _ => return Err(Error::new(id.span(), "expected Runtime or AsyncRuntime")),
                }
                if !entries.is_empty() {
                    entries.parse::<Token![,]>()?;
                }
            }
        }
        let mut resources = Vec::new();
        let mut resources_section = None;
        if body.peek(kw::resources) {
            let keyword = body.parse::<kw::resources>()?.span;
            let entries;
            let brace = braced!(entries in body);
            resources_section = Some((keyword, brace));
            resources.extend(entries.parse_terminated(Self::parse_resource, Token![,])?);
        }
        let schedules_keyword = body.parse::<kw::schedules>()?.span;
        let entries;
        let schedules_brace = braced!(entries in body);
        let schedules = parse_schedules(&entries, runtime.is_some())?;
        if !body.is_empty() {
            return Err(body.error("unexpected section after schedules"));
        }
        Ok(Self {
            docs,
            name,
            runtime,
            async_runtime,
            resources,
            runtime_section,
            resources_section,
            schedules_keyword,
            schedules_brace,
            schedules,
        })
    }
}

impl Parse for RuntimeSpec {
    fn parse(input: ParseStream) -> Result<Self> {
        input.parse::<Token![::]>()?;
        let method: Ident = input.parse()?;
        let args;
        parenthesized!(args in input);
        match method.to_string().as_str() {
            "default" if args.is_empty() => Ok(Self::Default),
            "fixed" => {
                let rate: LitInt = args.parse()?;
                if !args.is_empty()
                    || !matches!(rate.suffix(), "" | "u64")
                    || rate.base10_parse::<u64>()? == 0
                {
                    return Err(Error::new_spanned(
                        rate,
                        "expected one positive u64 frame rate",
                    ));
                }
                Ok(Self::Fixed(rate))
            }
            _ => Err(Error::new(
                method.span(),
                "expected Runtime::default() or Runtime::fixed(integer)",
            )),
        }
    }
}

fn simple(path: &Path) -> bool {
    path.segments.iter().all(|s| s.arguments.is_none())
}

fn constructor(expr: &Expr) -> bool {
    let value = |e: &Expr| matches!(e, Expr::Lit(l) if l.attrs.is_empty()) || constructor(e);
    match expr {
        Expr::Path(p) => p.attrs.is_empty() && p.qself.is_none() && simple(&p.path),
        Expr::Call(c) => {
            c.attrs.is_empty()
                && matches!(&*c.func, Expr::Path(_))
                && constructor(&c.func)
                && c.args.iter().all(value)
        }
        Expr::Struct(s) => {
            s.attrs.is_empty()
                && s.qself.is_none()
                && simple(&s.path)
                && s.fields
                    .iter()
                    .all(|f| f.attrs.is_empty() && value(&f.expr))
                && s.rest.as_deref().is_none_or(constructor)
        }
        _ => false,
    }
}

fn unique(path: &Path, seen: &mut HashSet<String>, kind: &str) -> Result<()> {
    let mut key = String::new();
    if path.leading_colon.is_some() {
        key.push_str("::");
    }
    for segment in &path.segments {
        key.push_str(&segment.ident.unraw().to_string());
        key.push_str("::");
    }
    if !seen.insert(key) {
        return Err(Error::new_spanned(path, format!("duplicate {kind} path")));
    }
    Ok(())
}

fn parse_schedules(input: ParseStream, runtime: bool) -> Result<Vec<ScheduleBlock>> {
    const STANDARD: [&str; 4] = ["Startup", "PreUpdate", "Update", "PostUpdate"];
    let mut labels = HashSet::new();
    let mut seen = HashSet::new();
    let mut schedules = Vec::new();
    let mut next = 0;
    while !input.is_empty() {
        let label = Path::parse_mod_style(input)?;
        unique(&label, &mut labels, "schedule")?;
        let name = label.segments.last().unwrap().ident.unraw();
        let rank = STANDARD.iter().position(|s| name == *s);
        if rank.is_some() && label.get_ident().is_none() {
            return Err(Error::new_spanned(
                label,
                "standard schedule names are reserved; use an unqualified label",
            ));
        }
        if runtime {
            let index = rank.unwrap_or(STANDARD.len());
            if index < next {
                return Err(Error::new_spanned(
                    label,
                    "expected Startup, PreUpdate, Update, PostUpdate in order before custom schedules",
                ));
            }
            next = (index + 1).min(STANDARD.len());
        }
        let content;
        let brace = braced!(content in input);
        let systems = content.parse_terminated(Path::parse_mod_style, Token![,])?;
        for path in &systems {
            unique(path, &mut seen, "system")?;
        }
        schedules.push(ScheduleBlock {
            label,
            systems: systems.into_iter().collect(),
            brace,
            standard: rank.is_some(),
        });
    }
    Ok(schedules)
}

#[cfg(test)]
mod tests {
    use super::*;
    use quote::quote;

    #[test]
    fn exposes_only_written_blocks_for_source_analysis() {
        let parsed: Composition = syn::parse2(quote! {
            pub Client {
                runtime { Runtime::default(), AsyncRuntime }
                resources { Config { size: 2, mode: Mode::new(true) }, Marker }
                schedules { Update { crate::player::tick, ::other::draw } }
            }
        })
        .unwrap();
        assert_eq!(parsed.name, "Client");
        assert!(parsed.has_runtime());
        assert_eq!(parsed.schedules.len(), 1);
        let block = &parsed.schedules[0];
        assert!(block.label.is_ident("Update"));
        assert_eq!(block.systems.len(), 2);
        assert!(block.systems[1].leading_colon.is_some());
        let _: &Brace = &parsed.schedules_brace;
        let _: &Brace = &block.brace;
    }

    #[test]
    fn distinguishes_empty_sections_and_parses_single_resources() {
        use syn::parse::Parser;
        let parsed: Composition =
            syn::parse_str("pub A { runtime {} resources {} schedules {} }").unwrap();
        assert!(parsed.runtime_section.is_some() && parsed.resources_section.is_some());
        assert!(!parsed.has_runtime());
        let absent: Composition = syn::parse_str("pub A { schedules {} }").unwrap();
        assert!(absent.runtime_section.is_none() && absent.resources_section.is_none());
        assert!(Composition::parse_resource
            .parse_str("Config { size: Size(2) }")
            .is_ok());
        for bad in ["", "A, B", "A,", "A() + B", "A { x: m!() }"] {
            assert!(Composition::parse_resource.parse_str(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn composition_attributes_only_accept_literal_docs() {
        for attr in [
            "#[cfg(test)]",
            "#[doc(hidden)]",
            "#[doc = include_str!(\"file\")]",
            "#[doc = 1]",
        ] {
            assert!(syn::parse_str::<Composition>(&format!(
                "{attr} pub Demo {{ schedules {{}} }}"
            ))
            .is_err());
        }
    }

    #[test]
    fn rejects_invalid_sections_and_runtime_options() {
        for body in [
            "runtime { Runtime::default() }",
            "unknown {} schedules {}",
            "resources {} resources {} schedules {}",
            "schedules {} schedules {}",
            "runtime { Runtime::fixed(rate) } schedules {}",
            "runtime { Runtime::fixed(0) } schedules {}",
            "runtime { Runtime::fixed(60.0) } schedules {}",
            "runtime { Runtime::fixed(1 + 2) } schedules {}",
            "runtime { Runtime::new() } schedules {}",
            "runtime { AsyncRuntime() } schedules {}",
            "runtime { Runtime::default(), Runtime::fixed(60) } schedules {}",
            "runtime { AsyncRuntime, AsyncRuntime } schedules {}",
        ] {
            assert!(
                syn::parse_str::<Composition>(&format!("pub Client {{ {body} }}")).is_err(),
                "{body}"
            );
        }
    }

    #[test]
    fn rejects_non_constructor_resources_even_inside_arguments() {
        for expr in [
            "if cond { A } else { B }",
            "{ loop {} }",
            "make!()",
            "Config::new(return)",
            "Config { field: { side_effect(); 1 } }",
            "build().finish()",
            "Config(|| foo())",
        ] {
            let text = format!("pub Client {{ resources {{ {expr} }} schedules {{}} }}");
            assert!(syn::parse_str::<Composition>(&text).is_err(), "{expr}");
        }
    }

    #[test]
    fn rejects_conflicts_order_violations_and_non_path_systems() {
        for blocks in [
            "Update {} PreUpdate {}",
            "Extra {} PostUpdate {}",
            "custom::Startup {}",
            "Extra {} Extra {}",
            "Update { foo, foo }",
            "Update { foo } Extra { foo }",
            "Update { foo() }",
            "Update { foo::<T> }",
            "Update { <T as Trait>::foo }",
            "Update { || foo() }",
            "Extra::<T> {}",
        ] {
            let text = format!(
                "pub Client {{ runtime {{ Runtime::default() }} schedules {{ {blocks} }} }}"
            );
            assert!(syn::parse_str::<Composition>(&text).is_err(), "{blocks}");
        }
    }
}
