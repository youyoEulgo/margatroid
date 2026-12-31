use super::*;
use syn::{Member, Path};

// Never derive Debug or Serialize for the whole value. Even the Debug bound
// on a single opt-in field is confined to builds with inspection enabled.
pub(super) fn expand(api: &Tokens, item: &DeriveInput, kind: &str) -> Result<Tokens> {
    let mut generics = item.generics.clone();
    let mut values = Vec::new();
    let fields = match &item.data {
        Data::Struct(s) => &s.fields,
        Data::Enum(e) => {
            for variant in &e.variants {
                for a in variant
                    .attrs
                    .iter()
                    .chain(variant.fields.iter().flat_map(|f| &f.attrs))
                {
                    if a.path().is_ident("sekaio") {
                        return Err(Error::new_spanned(a, "inspection requires struct fields"));
                    }
                }
            }
            return Ok(quote!());
        }
        Data::Union(_) => return Err(Error::new_spanned(&item.ident, "unions are not supported")),
    };
    for (i, field) in fields.iter().enumerate() {
        let member = field
            .ident
            .clone()
            .map(Member::Named)
            .unwrap_or_else(|| Member::Unnamed(i.into()));
        let mut render = None;
        for attr in field.attrs.iter().filter(|a| a.path().is_ident("sekaio")) {
            attr.parse_nested_meta(|meta| {
                if render.is_some() || kind == "Schedule" {
                    return Err(meta.error("invalid or duplicate field option"));
                }
                if meta.path.is_ident("inspect") {
                    let ty = &field.ty;
                    generics
                        .make_where_clause()
                        .predicates
                        .push(parse_quote!(#ty: ::core::fmt::Debug));
                    render = Some(quote!(::std::format!("{:?}", &self.#member)));
                } else if meta.path.is_ident("inspect_with") {
                    let f: Path = meta.value()?.parse()?;
                    render = Some(quote!(#f(&self.#member)));
                } else {
                    return Err(meta.error("expected inspect or inspect_with = path"));
                }
                Ok(())
            })?;
        }
        if let Some(value) = render {
            values.push(quote!((stringify!(#member), #value)));
        }
    }
    if values.is_empty() {
        return Ok(quote!());
    }
    let name = &item.ident;
    let (params, args, bounds) = generics.split_for_impl();
    Ok(quote! {
        #api::__sekaio_inspector! {
            impl #params #api::Inspect for #name #args #bounds {
                fn inspect_fields(&self) -> ::std::vec::Vec<(&'static str, ::std::string::String)> {
                    ::std::vec![#(#values),*]
                }
            }
        }
    })
}
