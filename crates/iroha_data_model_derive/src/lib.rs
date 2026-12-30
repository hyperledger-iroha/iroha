//! A crate containing various derive macros for `iroha_data_model`
// darling-generated code triggers this lint
#![allow(clippy::needless_continue)]
iroha_derive::define_emitter_ext!();
mod enum_ref;
mod event_set;
mod has_origin;
mod id;
mod model;
mod registrable_builder;
mod utils;
use crate::utils::darling_error;
use darling::{FromMeta, ast::NestedMeta};
use manyhow::{Emitter, Result, emit, manyhow};
use proc_macro::TokenStream as MacroTokenStream;
use proc_macro2::TokenStream;
use quote::quote;
use syn::Item;
#[doc = include_str!("lib_docs/enum_ref.md")]
#[manyhow]
#[proc_macro_derive(EnumRef, attributes(enum_ref))]
pub fn enum_ref(input: TokenStream) -> Result<TokenStream> {
    let input = syn::parse2(input)?;
    enum_ref::impl_enum_ref(&input)
}
#[doc = include_str!("lib_docs/model.md")]
#[proc_macro_attribute]
pub fn model(attr: MacroTokenStream, input: MacroTokenStream) -> MacroTokenStream {
    let mut emitter = Emitter::new();
    if !attr.is_empty() {
        emit!(
            emitter,
            TokenStream::from(attr),
            "This attribute does not take any arguments"
        );
    }
    let Some(input) = emitter.handle(syn::parse(input)) else {
        return emitter.finish_token_stream().into();
    };
    let result = model::impl_model(&mut emitter, input);
    emitter.finish_token_stream_with(result).into()
}
/// Same as [`model()`] macro, but only processes a single item.
///
/// You should prefer using [`model()`] macro over this one.
#[proc_macro]
pub fn model_single(input: MacroTokenStream) -> MacroTokenStream {
    let mut emitter = Emitter::new();
    let Some(input) = emitter.handle(syn::parse(input)) else {
        return emitter.finish_token_stream().into();
    };
    emitter
        .finish_token_stream_with(model::process_item(input))
        .into()
}
#[doc = include_str!("lib_docs/instruction.md")]
#[manyhow]
#[proc_macro_attribute]
pub fn instruction(attr: TokenStream, input: TokenStream) -> Result<TokenStream> {
    #[derive(FromMeta)]
    struct Args {
        id: String,
    }
    let metas = NestedMeta::parse_meta_list(attr)?;
    let args = Args::from_list(&metas).map_err(darling_error)?;
    let item: Item = syn::parse2(input)?;
    let (ident, generics) = instruction_target(&item)?;
    let (impl_generics, ty_generics, where_clause) = generics.split_for_impl();
    let wire_id_lit = syn::LitStr::new(&args.id, proc_macro2::Span::call_site());
    let expanded = quote! {
        #item
        impl #impl_generics #ident #ty_generics #where_clause {
            /// Stable wire identifier for instruction encoding
            pub const WIRE_ID: &'static str = #wire_id_lit;
        }
    };
    Ok(expanded)
}

fn instruction_target(item: &Item) -> syn::Result<(&syn::Ident, &syn::Generics)> {
    match item {
        Item::Struct(s) => Ok((&s.ident, &s.generics)),
        Item::Enum(e) => Ok((&e.ident, &e.generics)),
        _ => Err(syn::Error::new_spanned(
            item,
            "#[instruction] requires a struct or enum",
        )),
    }
}

#[doc = include_str!("lib_docs/id_eq_ord_hash.md")]
#[proc_macro_derive(IdEqOrdHash, attributes(id))]
pub fn id_eq_ord_hash(input: MacroTokenStream) -> MacroTokenStream {
    let mut emitter = Emitter::new();
    let Some(input) = emitter.handle(syn::parse(input)) else {
        return emitter.finish_token_stream().into();
    };
    let result = id::impl_id_eq_ord_hash(&mut emitter, &input);
    emitter.finish_token_stream_with(result).into()
}
#[doc = include_str!("lib_docs/has_origin.md")]
#[proc_macro_derive(HasOrigin, attributes(has_origin))]
pub fn has_origin_derive(input: MacroTokenStream) -> MacroTokenStream {
    let mut emitter = Emitter::new();
    let Some(input) = emitter.handle(syn::parse(input)) else {
        return emitter.finish_token_stream().into();
    };
    let result = has_origin::impl_has_origin(&mut emitter, &input);
    emitter.finish_token_stream_with(result).into()
}
#[doc = include_str!("lib_docs/event_set.md")]
#[proc_macro_derive(EventSet, attributes(event_set))]
pub fn event_set_derive(input: MacroTokenStream) -> MacroTokenStream {
    let mut emitter = Emitter::new();
    let Some(input) = emitter.handle(syn::parse(input)) else {
        return emitter.finish_token_stream().into();
    };
    let result = event_set::impl_event_set_derive(&mut emitter, &input);
    emitter.finish_token_stream_with(result).into()
}
/// Derive macro generating registration builders for data model structs.
///
/// Each parent must declare its generated child's captured nominal identity with
/// `#[registrable_builder(schema_name = "captured child identity")]`. The identity
/// belongs only to the generated `New*` type; it is never inferred from the parent.
/// Use `default = expression` to supply a builder field's initial value.
/// Use `skip, init = expression` together to omit a field from the builder and
/// initialize it at registration. Each field option may occur only once.
#[manyhow]
#[proc_macro_derive(RegistrableBuilder, attributes(registrable_builder))]
pub fn registrable_builder(input: TokenStream) -> Result<TokenStream> {
    let input = syn::parse2(input)?;
    let mut emitter = Emitter::new();
    let result = registrable_builder::impl_registrable_builder(&mut emitter, &input);
    Ok(emitter.finish_token_stream_with(result))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn instruction_rejects_unsupported_items() {
        for source in [
            "fn misplaced() {}",
            "type Amount = u64;",
            "union Word { value: u64 }",
        ] {
            let item = syn::parse_str(source).expect("valid Rust item");
            let error = instruction_target(&item).expect_err("invalid instruction target");
            assert_eq!(
                error.to_string(),
                "#[instruction] requires a struct or enum"
            );
        }
    }
}
