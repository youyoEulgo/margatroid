//! Definition macros. Expansion does not register anything globally.
use proc_macro::TokenStream;
use proc_macro2::TokenStream as Tokens;
use proc_macro_crate::{crate_name, FoundCrate};
use quote::{format_ident, quote, quote_spanned};
use syn::{
    parse_macro_input, parse_quote, Attribute, Data, DeriveInput, Error, Fields, Ident, ItemFn,
    Result,
};

use sekaio_syntax::Contract;
mod behavior;
mod compose;
mod inspect;

fn api() -> Result<Tokens> {
    match crate_name("sekaio") {
        Ok(FoundCrate::Itself) => Ok(quote!(::sekaio)),
        Ok(FoundCrate::Name(name)) => {
            let id = format_ident!("{}", name);
            Ok(quote!(::#id))
        }
        Err(e) => Err(Error::new(proc_macro2::Span::call_site(), e)),
    }
}

fn finish(result: Result<Tokens>) -> TokenStream {
    result.unwrap_or_else(Error::into_compile_error).into()
}

fn documentation(attrs: &[Attribute]) -> Tokens {
    let docs = attrs.iter().filter_map(|a| {
        if !a.path().is_ident("doc") {
            return None;
        }
        let syn::Meta::NameValue(n) = &a.meta else {
            return None;
        };
        Some(&n.value)
    });
    quote!(concat!(#(#docs, "\n",)*))
}

fn descriptor(api: &Tokens, kind: &Ident, attrs: &[Attribute], outputs: &Contract) -> Tokens {
    let docs = documentation(attrs);
    let none = quote!(::core::option::Option::None);
    let mut listener = none.clone();
    let mut once = none.clone();
    let mut always = none;
    match kind.to_string().as_str() {
        "Event" => {
            listener =
                quote!(::core::option::Option::Some(<Self as #api::Event>::REQUIRES_LISTENER))
        }
        "Schedule" => {
            once = quote!(::core::option::Option::Some(<Self as #api::ScheduleLabel>::once(&Self)))
        }
        "System" => {
            let flag = outputs.always;
            always = quote!(::core::option::Option::Some(#flag));
        }
        _ => {}
    }
    let inputs = &outputs.inputs;
    let reads = &outputs.reads;
    let writes = &outputs.writes;
    let resources = &outputs.resources;
    let resources_mut = &outputs.resources_mut;
    let emits = &outputs.emits;
    let spawns = &outputs.spawns;
    let location = quote_spanned!(kind.span()=> #api::Source {
        package: env!("CARGO_PKG_NAME"), module: module_path!(), file: file!(), line: line!(), column: column!(),
    });
    quote! {
        fn definition() -> #api::Descriptor {
            fn component_name<T: #api::Component>() -> &'static str { ::core::any::type_name::<T>() }
            fn resource_name<T: #api::Resource>() -> &'static str { ::core::any::type_name::<T>() }
            fn event_name<T: #api::Event>() -> &'static str { ::core::any::type_name::<T>() }
            fn task_name<T: #api::TaskDefinition>() -> &'static str { ::core::any::type_name::<T>() }
            #api::Descriptor {
                kind: #api::Kind::#kind, name: ::core::any::type_name::<Self>(),
                requires_listener: #listener, once: #once, always: #always,
                source: #location, docs: #docs,
                inputs: ::std::vec![#(event_name::<#inputs>()),*],
                reads: ::std::vec![#(component_name::<#reads>()),*],
                writes: ::std::vec![#(component_name::<#writes>()),*],
                resources: ::std::vec![#(resource_name::<#resources>()),*],
                resources_mut: ::std::vec![#(resource_name::<#resources_mut>()),*],
                emits: ::std::vec![#(event_name::<#emits>()),*],
                spawns: ::std::vec![#(task_name::<#spawns>()),*],
            }
        }
    }
}

fn derive(mut item: DeriveInput, kind: &str) -> Result<Tokens> {
    let api = api()?;
    let name = &item.ident;
    let kind_ident = Ident::new(kind, name.span());
    let sekaio_syntax::Options { listener, once } =
        sekaio_syntax::Options::parse(kind, &item.attrs, name.span())?;
    if kind == "Schedule" {
        if !matches!(&item.data, Data::Struct(s) if matches!(s.fields, Fields::Unit))
            || !item.generics.params.is_empty()
        {
            return Err(Error::new_spanned(
                name,
                "a schedule must be a non-generic unit struct",
            ));
        }
    } else {
        item.generics
            .make_where_clause()
            .predicates
            .push(parse_quote!(Self: ::core::marker::Send + ::core::marker::Sync + 'static));
    }
    let (params, args, bounds) = item.generics.split_for_impl();
    let inspect = inspect::expand(&api, &item, kind)?;
    // Generic Inspect impls can have stronger bounds than ECS storage. Do not
    // impose them on all instantiations; World::inspect_type opts those in.
    let render = (!inspect.is_empty() && item.generics.params.is_empty()).then(|| {
        quote! {
            #api::__sekaio_inspector! {
                fn __sekaio_fields(&self) -> #api::Fields {
                    <Self as #api::Inspect>::inspect_fields(self)
                }
            }
        }
    });
    let implementation = match kind {
        "Schedule" => {
            let once = once.ok_or_else(|| {
                Error::new_spanned(name, "choose #[sekaio(once)] or #[sekaio(recurring)]")
            })?;
            quote! { #api::ScheduleLabel for #name {
                fn name(&self) -> &str { ::core::any::type_name::<Self>() }
                fn once(&self) -> bool { #once }
                fn definition_info(&self) -> ::core::option::Option<#api::Descriptor> { ::core::option::Option::Some(<Self as #api::Definition>::definition()) }
            } }
        }
        _ => {
            let flag = listener.map(|v| quote!(const REQUIRES_LISTENER: bool = #v;));
            quote!(#api::#kind_ident for #name #args #bounds { #flag #render })
        }
    };
    let def = descriptor(&api, &kind_ident, &item.attrs, &Default::default());
    Ok(quote! {
        #inspect
        impl #params #implementation
        impl #params #api::Definition for #name #args #bounds { #def }
    })
}

macro_rules! marker {
    ($name:ident, $kind:ident) => {
        #[proc_macro_derive($kind, attributes(sekaio))]
        pub fn $name(input: TokenStream) -> TokenStream {
            finish(derive(
                parse_macro_input!(input as DeriveInput),
                stringify!($kind),
            ))
        }
    };
}
marker!(component, Component);
marker!(event, Event);
marker!(resource, Resource);
marker!(schedule, Schedule);

#[proc_macro_attribute]
pub fn system(attr: TokenStream, input: TokenStream) -> TokenStream {
    finish(behavior::expand(
        attr.into(),
        parse_macro_input!(input as ItemFn),
        false,
    ))
}
/// Declare an async function or a zero-variant task contract for an inline future.
#[proc_macro_attribute]
pub fn async_task(attr: TokenStream, input: TokenStream) -> TokenStream {
    match parse_macro_input!(input as syn::Item) {
        syn::Item::Fn(item) => finish(behavior::expand(attr.into(), item, true)),
        syn::Item::Enum(item) => finish(behavior::task_marker(attr.into(), item)),
        item => finish(Err(Error::new_spanned(
            item,
            "expected async fn or empty task enum",
        ))),
    }
}

/// Define an application builder from runtime, resource and schedule declarations.
/// Only `schedules` is required. With `Runtime`, list standard schedules in
/// execution order before any custom schedules. Building does not tick the app.
#[proc_macro]
pub fn compose(input: TokenStream) -> TokenStream {
    finish(compose::expand(parse_macro_input!(
        input as sekaio_syntax::Composition
    )))
}
