use super::{api, Tokens};
use proc_macro2::Span;
use quote::{format_ident, quote};
use sekaio_syntax::{Composition, RuntimeSpec};
use syn::Result;

pub(super) fn expand(composition: Composition) -> Result<Tokens> {
    let api = api()?;
    let app = format_ident!("__sekaio_app", span = Span::mixed_site());
    let name = &composition.name;
    let attrs = &composition.docs;
    let docs = super::documentation(attrs);
    let runtime = composition.runtime.as_ref().map(|spec| {
        let ctor = match spec {
            RuntimeSpec::Default => quote!(default()),
            RuntimeSpec::Fixed(rate) => quote!(fixed(#rate)),
        };
        quote!(#api::Runtime::#ctor.install(&mut #app);)
    });
    let executor = composition
        .async_runtime
        .then(|| quote!(#api::AsyncRuntime::install(&mut #app);));
    let resources = &composition.resources;
    let schedules = composition.schedules.iter().map(|block| {
        let path = &block.label;
        let label = if block.is_standard() {
            quote!(#api::#path)
        } else {
            quote!(#path)
        };
        let register = (!composition.has_runtime() || !block.is_standard())
            .then(|| quote!(#app.add_schedule(#label);));
        let systems = &block.systems;
        quote! {
            #register
            #(#app.add_system(#label, #systems);)*
        }
    });
    Ok(quote! {
        #(#attrs)*
        pub struct #name;
        impl #name {
            /// Documentation attached to this composition, without building the App.
            pub const DOCS: &'static str = #docs;
            pub fn build() -> #api::App {
                let mut #app = #api::App::new();
                #runtime
                #executor
                #(#app.world_mut().insert_resource(#resources);)*
                #(#schedules)*
                #app
            }
        }
    })
}
