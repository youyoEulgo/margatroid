use super::*;
use syn::ReturnType;

pub(super) fn expand(attr: Tokens, item: ItemFn, task: bool) -> Result<Tokens> {
    let api = api()?;
    let contract = Contract::parse(attr, task, item.sig.ident.span())?;
    let sig = &item.sig;
    let name = &sig.ident;
    let vis = &item.vis;
    let attrs = &item.attrs;
    let cfg: Vec<_> = attrs.iter().filter(|a| a.path().is_ident("cfg")).collect();
    if !sig.generics.params.is_empty()
        || sig.generics.where_clause.is_some()
        || sig.unsafety.is_some()
        || sig.abi.is_some()
        || sig.constness.is_some()
        || sig.variadic.is_some()
    {
        return Err(Error::new_spanned(
            sig,
            "expected a concrete, safe Rust function",
        ));
    }
    let kind = Ident::new(if task { "AsyncTask" } else { "System" }, name.span());
    let def = descriptor(&api, &kind, attrs, &contract);
    let descriptor_impl = quote! { #(#cfg)* impl #api::Definition for #name { #def } };
    if task {
        if sig.asyncness.is_none() {
            return Err(Error::new_spanned(sig, "async_task requires async fn"));
        }
        // A marker in the type namespace preserves ordinary calls in the value namespace.
        return Ok(quote! {
            #item
            #(#cfg)* #[allow(non_camel_case_types)] #vis enum #name {}
            #descriptor_impl
            #(#cfg)* impl #api::TaskDefinition for #name {}
        });
    }
    if sig.asyncness.is_some()
        || sig.inputs.len() != 1
        || !matches!(sig.output, ReturnType::Default)
        || sig.receiver().is_some()
    {
        return Err(Error::new_spanned(
            sig,
            "expected fn name(world: &mut World)",
        ));
    }
    let inputs = &contract.inputs;
    let trigger = if contract.always {
        quote!(input.always();)
    } else {
        quote!(#(input.on::<#inputs>();)*)
    };
    let arg = &sig.inputs[0];
    let block = &item.block;
    Ok(quote! {
        #(#attrs)* #[allow(non_camel_case_types)] #vis struct #name;
        #descriptor_impl
        #(#cfg)* impl #api::System for #name {
            fn input(&self, input: &mut #api::SystemInput) { #trigger }
            fn definition_info(&self) -> ::core::option::Option<#api::Descriptor> { ::core::option::Option::Some(<Self as #api::Definition>::definition()) }
            fn run(&mut self, #arg) #block
        }
    })
}

/// A marker has no callable implementation. It describes work submitted as a
/// closure, without inventing a stub async function or changing its captures.
pub(super) fn task_marker(attr: Tokens, item: syn::ItemEnum) -> Result<Tokens> {
    if !item.variants.is_empty()
        || !item.generics.params.is_empty()
        || item.generics.where_clause.is_some()
    {
        return Err(Error::new_spanned(
            item,
            "expected a non-generic empty task enum",
        ));
    }
    let api = api()?;
    let name = &item.ident;
    let contract = Contract::parse(attr, true, name.span())?;
    let def = descriptor(
        &api,
        &Ident::new("AsyncTask", name.span()),
        &item.attrs,
        &contract,
    );
    let cfg: Vec<_> = item
        .attrs
        .iter()
        .filter(|a| a.path().is_ident("cfg"))
        .collect();
    Ok(quote! {
        #item
        #(#cfg)* impl #api::Definition for #name { #def }
        #(#cfg)* impl #api::TaskDefinition for #name {}
    })
}
