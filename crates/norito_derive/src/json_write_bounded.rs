//! Field-level JSON code generation shared by the readers and writers.
use norito_derive_syntax::FieldAttr;
use proc_macro2::TokenStream as TokenStream2;
use quote::quote;
use syn::{Generics, LitStr};

use super::{add_bound, add_type_param_bound};

pub(super) fn require_json_serialize_bound(
    attrs: &FieldAttr,
    generics: &mut Generics,
    ty: &syn::Type,
) {
    if attrs.with.is_none() {
        add_type_param_bound(generics, ty, || quote!(norito::json::JsonSerialize));
    }
}

pub(super) fn require_json_deserialize_bound(
    attrs: &FieldAttr,
    generics: &mut Generics,
    ty: &syn::Type,
) {
    if attrs.with.is_none() {
        add_bound(generics, ty, || quote!(norito::json::JsonDeserialize));
    }
}

pub(super) fn deserializer_call(
    attrs: &FieldAttr,
    ty: &syn::Type,
    parser: TokenStream2,
) -> TokenStream2 {
    if let Some(path) = &attrs.with {
        quote! { #path::deserialize(#parser)? }
    } else {
        quote! { <#ty as norito::json::JsonDeserialize>::json_deserialize(#parser)? }
    }
}

pub(super) fn deserialize_from_value(
    attrs: &FieldAttr,
    ty: &syn::Type,
    value: TokenStream2,
) -> TokenStream2 {
    let call = deserializer_call(attrs, ty, quote!(&mut __parser));
    quote! {{
        let __json = norito::json::to_json(&#value)?;
        let mut __parser = norito::json::Parser::new(&__json);
        #call
    }}
}

pub(super) fn named_field_writer(
    attrs: &FieldAttr,
    key: &LitStr,
    value: TokenStream2,
) -> TokenStream2 {
    if attrs.with.is_none() && attrs.bounded_with.is_none() {
        return quote! {
            norito::json::write_json_named_field(out, &mut __norito_first, #key, #value)?;
        };
    }
    let call = bounded_serializer_call(attrs, value, quote!(out));
    quote! {
        norito::json::write_json_field_prefix(out, &mut __norito_first, #key)?;
        #call?;
    }
}

pub(super) fn bounded_serializer_call(
    attrs: &FieldAttr,
    value: TokenStream2,
    out: TokenStream2,
) -> TokenStream2 {
    if attrs.with.is_none() && attrs.bounded_with.is_none() {
        return quote! { norito::json::write_json_field_value(#value, #out) };
    }
    let ordinary = if let Some(path) = &attrs.with {
        quote! { #path::serialize(#value, __norito_unbounded_output); }
    } else {
        quote! {
            norito::json::JsonSerialize::json_serialize(
                #value,
                __norito_unbounded_output,
            );
        }
    };
    let bounded = if let Some(path) = &attrs.bounded_with {
        quote! { #path(#value, #out) }
    } else {
        quote! {
            ::core::result::Result::Err(norito::json::BoundedJsonError::Unsupported)
        }
    };
    quote! {{
        if let ::core::option::Option::Some(__norito_unbounded_output) =
            norito::json::JsonWriteSink::unbounded_output(#out)
        {
            #ordinary
            ::core::result::Result::Ok(())
        } else {
            #bounded
        }
    }}
}
