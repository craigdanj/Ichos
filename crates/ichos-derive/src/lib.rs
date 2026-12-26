//! `#[derive(Params)]` for Ichos. Use it through `ichos::params::Params`.

use proc_macro::TokenStream;
use quote::quote;
use syn::{Data, DeriveInput, Fields, LitInt, LitStr, parse_macro_input};

/// Implements `Params` for a struct of parameters.
///
/// Every field is listed in declaration order. Field attributes:
///
/// - `#[param(skip)]`: not a parameter (a cache, a channel, …).
/// - `#[param(nested)]`: the field implements `Params` itself; its parameters
///   are listed in place, so a struct of shared sections works.
///
/// Container attributes:
///
/// - `#[params(version = 2)]`: which version of the parameters this is
///   (`Params::version`), for one whose units have changed since version 1.
///   The version of a nested struct isn't used: put it on the outermost.
/// - `#[params(crate = "path")]`: where `Params` lives (default
///   `::ichos::params`).
#[proc_macro_derive(Params, attributes(param, params))]
pub fn derive_params(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    match expand(&input) {
        Ok(tokens) => tokens.into(),
        Err(e) => e.to_compile_error().into(),
    }
}

fn expand(input: &DeriveInput) -> syn::Result<proc_macro2::TokenStream> {
    let mut krate: syn::Path = syn::parse_quote!(::ichos::params);
    let mut version = None;
    for attr in input.attrs.iter().filter(|a| a.path().is_ident("params")) {
        attr.parse_nested_meta(|meta| {
            if meta.path.is_ident("crate") {
                krate = meta.value()?.parse::<LitStr>()?.parse()?;
                Ok(())
            } else if meta.path.is_ident("version") {
                version = Some(meta.value()?.parse::<LitInt>()?);
                Ok(())
            } else {
                Err(meta.error("expected `version = 2` or `crate = \"path\"`"))
            }
        })?;
    }

    let Data::Struct(data) = &input.data else {
        return Err(syn::Error::new_spanned(
            &input.ident,
            "Params can only be derived for structs",
        ));
    };
    let Fields::Named(fields) = &data.fields else {
        return Err(syn::Error::new_spanned(
            &input.ident,
            "Params needs a struct with named fields",
        ));
    };

    let mut pushes = Vec::new();
    for field in &fields.named {
        let (mut skip, mut nested) = (false, false);
        for attr in field.attrs.iter().filter(|a| a.path().is_ident("param")) {
            attr.parse_nested_meta(|meta| {
                if meta.path.is_ident("skip") {
                    skip = true;
                } else if meta.path.is_ident("nested") {
                    nested = true;
                } else {
                    return Err(meta.error("expected `skip` or `nested`"));
                }
                Ok(())
            })?;
        }
        let name = field.ident.as_ref().expect("named field");
        if skip {
            continue;
        }
        pushes.push(if nested {
            quote! { list.extend(#krate::Params::list(&self.#name)); }
        } else {
            quote! { list.push(&self.#name as &dyn #krate::Param); }
        });
    }

    let version = version.map(|v| {
        quote! {
            fn version(&self) -> u32 {
                #v
            }
        }
    });
    let ident = &input.ident;
    let (impl_generics, ty_generics, where_clause) = input.generics.split_for_impl();
    Ok(quote! {
        impl #impl_generics #krate::Params for #ident #ty_generics #where_clause {
            fn list(&self) -> ::std::vec::Vec<&dyn #krate::Param> {
                let mut list: ::std::vec::Vec<&dyn #krate::Param> = ::std::vec::Vec::new();
                #(#pushes)*
                list
            }
            #version
        }
    })
}
