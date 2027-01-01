use super::{api, Tokens};
use proc_macro2::Span;
use proc_macro_crate::{crate_name, FoundCrate};
use quote::{format_ident, quote};
use sekaio_syntax::{Composition, RuntimeSpec};
use syn::{Error, Result};

fn plugin(package: &str) -> Result<Tokens> {
    match crate_name(package) {
        Ok(FoundCrate::Name(name)) => {
            let ident = format_ident!("{name}");
            Ok(quote!(::#ident))
        }
        Ok(FoundCrate::Itself) => Ok(quote!(crate)),
        Err(_) => Err(Error::new(
            Span::call_site(),
            format!("add `{package}` to the composition's dependencies"),
        )),
    }
}

pub(super) fn expand(c: Composition) -> Result<Tokens> {
    let api = api()?;
    let world = format_ident!("__sekaio_world", span = Span::mixed_site());
    let name = &c.name;
    let attrs = &c.docs;
    let docs = super::documentation(attrs);
    let mut fields = Tokens::new();
    let mut start = Tokens::new();
    let mut init = Tokens::new();
    let mut methods = Tokens::new();
    let mut error = quote!(::core::convert::Infallible);
    let mut blocks = Vec::new();
    if let Some(spec) = &c.runtime {
        let rt = plugin("sekaio-runtime")?;
        let ctor = match spec {
            RuntimeSpec::Default => quote!(default()),
            RuntimeSpec::Fixed(rate) => quote!(fixed(#rate)),
        };
        fields.extend(quote!(driver: #rt::FrameDriver,));
        start.extend(quote!(let driver = #rt::Runtime::#ctor.start(&mut #world);));
        init.extend(quote!(driver,));
        methods.extend(quote! {
            pub fn driver_mut(&mut self) -> &mut #rt::FrameDriver { &mut self.driver }
            pub fn run(&mut self) { self.run_until(|| false); }
            pub fn run_until(&mut self, stop: impl Fn() -> bool) {
                self.driver.run_until(&mut self.app, stop);
            }
        });
        for phase in ["Startup", "PreUpdate", "Update", "PostUpdate"] {
            let id = format_ident!("{phase}");
            let systems = c
                .schedules
                .iter()
                .find(|b| b.label.is_ident(phase))
                .map_or(&[][..], |b| b.systems.as_slice());
            blocks.push((quote!(#rt::#id), systems));
        }
    }
    for block in &c.schedules {
        let path = &block.label;
        let label = if block.is_standard() {
            if c.has_runtime() {
                continue;
            }
            let rt = plugin("sekaio-runtime-core").or_else(|_| plugin("sekaio-runtime"))?;
            quote!(#rt::#path)
        } else {
            quote!(#path)
        };
        blocks.push((label, &block.systems));
    }
    if c.async_runtime {
        let rt = plugin("sekaio-async-runtime")?;
        error = quote!(#rt::AsyncRuntimeError);
        // Drop the executor before disconnecting the wake receiver.
        fields = quote!(executor: #rt::AsyncExecutorController, #fields);
        start.extend(quote! {
            assert!(!#world.contains_resource::<#rt::AsyncRuntimeHandle>(), "duplicate async runtime handle");
            let (handle, executor) = #rt::AsyncRuntime::start()?;
            #world.insert_resource(handle);
        });
        init.extend(quote!(executor,));
        methods.extend(quote! {
            pub fn begin_drain(&mut self) { self.executor.begin_drain(); }
            pub fn try_join(&mut self) -> ::core::result::Result<bool,#error> { self.executor.try_join() }
        });
    }
    let resources = &c.resources;
    let schedules = blocks.into_iter().map(|(label, systems)| {
        quote! {{
            #[allow(unused_mut)]
            let mut schedule = #api::Schedule::new(#label);
            #(schedule.add_system(#systems);)*
            schedule
        }}
    });
    Ok(quote! {
        #(#attrs)*
        pub struct #name { #fields app: #api::App }
        impl #name {
            pub const DOCS: &'static str = #docs;
            pub fn build() -> Self { Self::try_build().expect("composition startup failed") }
            pub fn try_build() -> ::core::result::Result<Self,#error> {
                Self::build_with(#api::World::new())
            }
            /// Consume a prepared world without running the first frame.
            #[allow(unused_mut)]
            pub fn build_with(mut #world: #api::World) -> ::core::result::Result<Self,#error> {
                #(#world.insert_resource(#resources);)*
                #start
                let schedules = ::std::vec![#(#schedules),*];
                Ok(Self { #init app: #api::App::from_parts(#world,schedules) })
            }
            #methods
        }
        impl ::core::ops::Deref for #name {
            type Target = #api::App;
            fn deref(&self) -> &Self::Target { &self.app }
        }
        impl ::core::ops::DerefMut for #name {
            fn deref_mut(&mut self) -> &mut Self::Target { &mut self.app }
        }
    })
}
