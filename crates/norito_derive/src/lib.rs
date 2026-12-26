//! Derive macros for the `norito` serialization framework.
//!
//! Binary derives implement payload serialization and reconstruction for structs
//! and enums. `NoritoSerialize` also generates an `Archived` type alias. Typed
//! framing requires a separate [`NoritoSchema`] declaration; field codecs do not
//! require frame identities.
//!
//! ```ignore
//! use norito::core::*;
//!
//! #[derive(norito::NoritoSerialize, norito::NoritoDeserialize, norito::NoritoSchema)]
//! #[norito_schema(name = "example::Point")]
//! struct Point { x: u32, y: bool }
//!
//! let bytes = to_bytes(&Point { x: 1, y: false }).unwrap();
//! let archived = from_bytes::<Point>(&bytes).unwrap();
//! let decoded = archived.deserialize();
//! assert_eq!(decoded.x, 1);
//! ```

use norito_derive_syntax::{ContainerAttr, FieldAttr, VariantAttr, enum_variant_indices};
use proc_macro::TokenStream;
use proc_macro2::TokenStream as TokenStream2;
use quote::{ToTokens as _, format_ident, quote};
use syn::{
    Data, DataEnum, DeriveInput, Fields, Generics, Index, Variant, parse_macro_input, parse_quote,
};

mod binary_decode;
mod field_destination;
use binary_decode::{derive_enum_deserialize, derive_struct_deserialize};

mod decode_validation;
mod schema_identity;
mod slice_decode;

#[cfg(test)]
#[path = "../../../scripts/norito_schema_capture/derive_probe.rs"]
mod capture_probe_tests;

/// Declare a canonical schema identity independent of the Rust item location.
#[proc_macro_derive(NoritoSchema, attributes(norito_schema))]
pub fn derive_norito_schema(input: TokenStream) -> TokenStream {
    finish(schema_identity::expand(parse_macro_input!(
        input as DeriveInput
    )))
}

mod json_write_bounded;
use json_write_bounded::{
    bounded_serializer_call, deserialize_from_value, deserializer_call, named_field_writer,
    require_json_deserialize_bound, require_json_serialize_bound,
};

/// Finish a derive: failures become `compile_error!` at the offending syntax.
fn finish(expansion: syn::Result<TokenStream2>) -> TokenStream {
    expansion
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

fn string_literal(value: &str) -> syn::LitStr {
    syn::LitStr::new(value, proc_macro2::Span::call_site())
}

/// Return the length of a direct `[u8; N]`, whose fields carry raw bytes.
fn u8_array_len(ty: &syn::Type) -> Option<&syn::Expr> {
    let syn::Type::Array(array) = ty else {
        return None;
    };
    matches!(&*array.elem, syn::Type::Path(path) if path.path.is_ident("u8")).then_some(&array.len)
}

fn is_option_type(ty: &syn::Type) -> bool {
    // Macro ty fragments introduce invisible groups; parentheses are equally transparent.
    match ty {
        syn::Type::Group(group) => is_option_type(&group.elem),
        syn::Type::Paren(paren) => is_option_type(&paren.elem),
        _ => type_ident(ty).is_some_and(|ident| ident == "Option"),
    }
}

fn token_stream_mentions_generic(tokens: TokenStream2, generic_names: &[syn::Ident]) -> bool {
    tokens.into_iter().any(|token| match token {
        proc_macro2::TokenTree::Ident(ident) => generic_names.contains(&ident),
        proc_macro2::TokenTree::Group(group) => {
            token_stream_mentions_generic(group.stream(), generic_names)
        }
        proc_macro2::TokenTree::Punct(_) | proc_macro2::TokenTree::Literal(_) => false,
    })
}

/// Add a trait bound to the generated `where` clause when the field type
/// depends on one of the container's generic parameters. Construct the
/// bound tokens only when the generated implementation actually needs them.
///
/// Concrete field types are checked directly while compiling the generated
/// implementation, so repeating their trait obligations in a `where` clause
/// is unnecessary. More importantly, such bounds turn a valid concrete
/// recursive type such as `enum Expr { Nested(Box<Expr>) }` into the cyclic
/// obligation `Box<Expr>: Trait -> Expr: Trait -> Box<Expr>: Trait`.
fn add_bound(generics: &mut Generics, ty: &syn::Type, bound: fn() -> TokenStream2) {
    add_bound_for_params(generics, ty, bound, true);
}

/// Like [`add_bound`], but only type and const parameters make a field generic.
///
/// Use this for traits without lifetime parameters, such as `JsonSerialize`:
/// whether a field type implements such a trait does not depend on which
/// lifetime it is instantiated with. A borrowed view with many lifetime-bound
/// fields would otherwise get one `where` predicate per field, and the compiler
/// re-checks that whole parameter environment for every obligation inside the
/// generated implementation.
fn add_type_param_bound(generics: &mut Generics, ty: &syn::Type, bound: fn() -> TokenStream2) {
    add_bound_for_params(generics, ty, bound, false);
}

fn add_bound_for_params(
    generics: &mut Generics,
    ty: &syn::Type,
    bound: fn() -> TokenStream2,
    include_lifetimes: bool,
) {
    if generics.params.is_empty() {
        return;
    }
    let generic_names = generics
        .params
        .iter()
        .filter_map(|parameter| match parameter {
            syn::GenericParam::Type(parameter) => Some(parameter.ident.clone()),
            syn::GenericParam::Lifetime(parameter) => {
                include_lifetimes.then(|| parameter.lifetime.ident.clone())
            }
            syn::GenericParam::Const(parameter) => Some(parameter.ident.clone()),
        })
        .collect::<Vec<_>>();
    if generic_names.is_empty()
        || !token_stream_mentions_generic(ty.to_token_stream(), &generic_names)
    {
        return;
    }
    let where_clause = generics.make_where_clause();
    let bound = bound();
    let pred: syn::WherePredicate = parse_quote!(#ty: #bound);
    where_clause.predicates.push(pred);
}

#[cfg(test)]
mod generic_bound_tests {
    include!("tests/generic_bounds.rs");
}

/// Validate `#[norito(...)]` attributes on fields for common misuse cases.
fn validate_field_attrs(fields: &Fields) -> Result<(), syn::Error> {
    match fields {
        Fields::Named(named) => {
            for f in &named.named {
                let attrs = FieldAttr::parse(&f.attrs)?;
                validate_required_attr(f, &attrs, true)?;
                if attrs.skip && attrs.default {
                    return Err(syn::Error::new_spanned(
                        f,
                        "conflicting attributes: #[norito(skip)] and #[norito(default)]",
                    ));
                }
                if attrs.flatten {
                    if attrs.rename.is_some() {
                        return Err(syn::Error::new_spanned(
                            f,
                            "#[norito(flatten)] cannot be combined with #[norito(rename = ...)]",
                        ));
                    }
                    if attrs.with.is_some() {
                        return Err(syn::Error::new_spanned(
                            f,
                            "#[norito(flatten)] cannot be combined with #[norito(with = ...)]",
                        ));
                    }
                    if attrs.skip_serializing_if.is_some() {
                        return Err(syn::Error::new_spanned(
                            f,
                            "#[norito(flatten)] cannot be combined with #[norito(skip_serializing_if = ...)]",
                        ));
                    }
                }
            }
        }
        Fields::Unnamed(unnamed) => {
            for f in &unnamed.unnamed {
                let attrs = FieldAttr::parse(&f.attrs)?;
                validate_required_attr(f, &attrs, false)?;
                if attrs.rename.is_some() {
                    return Err(syn::Error::new_spanned(
                        f,
                        "#[norito(rename = ...)] is only allowed on named fields",
                    ));
                }
                if attrs.skip && attrs.default {
                    return Err(syn::Error::new_spanned(
                        f,
                        "conflicting attributes: #[norito(skip)] and #[norito(default)]",
                    ));
                }
                if attrs.flatten {
                    return Err(syn::Error::new_spanned(
                        f,
                        "#[norito(flatten)] is only supported on named struct fields",
                    ));
                }
            }
        }
        Fields::Unit => {}
    }
    Ok(())
}

fn validate_required_attr(
    field: &syn::Field,
    attrs: &FieldAttr,
    is_named: bool,
) -> Result<(), syn::Error> {
    if !attrs.required {
        return Ok(());
    }
    let error = if !is_named {
        Some("#[norito(required)] is only supported on named fields")
    } else if !is_option_type(&field.ty) {
        Some("#[norito(required)] can only be used on Option fields")
    } else if attrs.default {
        Some("#[norito(required)] cannot be combined with #[norito(default)]")
    } else if attrs.skip {
        Some("#[norito(required)] cannot be combined with #[norito(skip)]")
    } else if attrs.flatten {
        Some("#[norito(required)] cannot be combined with #[norito(flatten)]")
    } else if attrs.skip_serializing_if.is_some() {
        Some("#[norito(required)] cannot be combined with #[norito(skip_serializing_if = ...)]")
    } else {
        None
    };
    if let Some(message) = error {
        return Err(syn::Error::new_spanned(field, message));
    }
    Ok(())
}

/// Validate field attributes for structs and for every enum-variant shape.
fn validate_data_field_attrs(data: &Data) -> syn::Result<()> {
    match data {
        Data::Struct(data) => validate_field_attrs(&data.fields),
        Data::Enum(data) => {
            for variant in &data.variants {
                validate_field_attrs(&variant.fields)?;
            }
            Ok(())
        }
        Data::Union(data) => Err(unsupported_union(data)),
    }
}

fn unsupported_union(data: &syn::DataUnion) -> syn::Error {
    syn::Error::new_spanned(data.union_token, "Norito derives do not support unions")
}

#[test]
fn byte_array_length_classifier_rejects_other_arrays() {
    let bytes: syn::Type = parse_quote!([u8; 32]);
    let words: syn::Type = parse_quote!([u16; 32]);
    assert!(u8_array_len(&bytes).is_some());
    assert!(u8_array_len(&words).is_none());
}

struct StructField<'a> {
    field: &'a syn::Field,
    attrs: FieldAttr,
    member: syn::Member,
}

fn struct_fields(fields: &Fields) -> syn::Result<Vec<StructField<'_>>> {
    fields
        .iter()
        .zip(fields.members())
        .map(|(field, member)| {
            Ok(StructField {
                field,
                attrs: FieldAttr::parse(&field.attrs)?,
                member,
            })
        })
        .collect()
}

fn active_struct_fields<'fields, 'ast>(
    fields: &'fields [StructField<'ast>],
) -> impl Iterator<Item = &'fields StructField<'ast>> {
    fields.iter().filter(|field| !field.attrs.skip)
}

#[cfg(test)]
#[path = "tests/field_attrs.rs"]
mod field_attr_tests;

#[derive(Clone, Copy)]
enum EncodedLenKind {
    Hint,
    Exact,
}

/// The same shorthand binds fields in the encoder and constructs the decoded variant.
fn enum_variant_bindings(variant: &Variant) -> (Vec<syn::Ident>, TokenStream2) {
    let ident = &variant.ident;
    let bindings: Vec<_> = variant
        .fields
        .iter()
        .enumerate()
        .map(|(index, field)| match &field.ident {
            Some(name) => name.clone(),
            None => format_ident!("field{}", index),
        })
        .collect();
    let shape = match &variant.fields {
        Fields::Unit => quote! { Self::#ident },
        Fields::Unnamed(_) => quote! { Self::#ident(#(#bindings),*) },
        Fields::Named(_) => quote! { Self::#ident { #(#bindings),* } },
    };
    (bindings, shape)
}

impl EncodedLenKind {
    fn method(self) -> syn::Ident {
        match self {
            Self::Hint => format_ident!("encoded_len_hint"),
            Self::Exact => format_ident!("encoded_len_exact"),
        }
    }
}

/// Struct members and variant bindings use the same length-prefixed field layout.
/// Raw byte arrays bypass the generic array codec for both length and output.
fn framed_field_len_add(
    value: impl quote::ToTokens,
    ty: &syn::Type,
    method: &syn::Ident,
) -> TokenStream2 {
    let length = if u8_array_len(ty).is_some() {
        quote! { Some(::core::mem::size_of_val(#value)) }
    } else {
        quote! { norito::core::SerializePayload::#method(#value) }
    };
    quote! { __sum = norito::core::add_framed_field_len(__sum, #length)?; }
}

fn serialize_framed_field(value: impl quote::ToTokens, ty: &syn::Type) -> TokenStream2 {
    if u8_array_len(ty).is_some() {
        quote! {
            norito::core::write_len(writer, ::core::mem::size_of_val(#value) as u64)?;
            writer.write_all(#value)?;
        }
    } else {
        quote! {
            norito::core::write_len_prefixed(writer, #value)?;
        }
    }
}

fn derive_struct_len_body(parsed_fields: &[StructField<'_>], kind: EncodedLenKind) -> TokenStream2 {
    let method = kind.method();
    let parts = active_struct_fields(parsed_fields)
        .map(|field| {
            let member = &field.member;
            if field.attrs.flatten {
                return quote! {
                    __sum = __sum.checked_add(norito::core::SerializePayload::#method(&self.#member)?)?;
                };
            }
            framed_field_len_add(quote!(&self.#member), &field.field.ty, &method)
        })
        .collect::<Vec<_>>();
    if parts.is_empty() {
        return quote! { Some(0) };
    }
    quote! {
        let mut __sum: usize = 0;
        #(#parts)*
        Some(__sum)
    }
}

fn archived_alias(
    ident: &syn::Ident,
    generics: &Generics,
    attrs: &ContainerAttr,
    generate_archived: bool,
) -> TokenStream2 {
    if !generate_archived || attrs.reuse_archived {
        return TokenStream2::new();
    }
    let archived = format_ident!("Archived{}", ident);
    let (_, ty_generics, _) = generics.split_for_impl();
    let doc = format!(
        "Archived Norito representation of `{}` generated by `#[derive(NoritoSerialize)]`.",
        ident
    );
    let alias_generics = generic_arguments(generics);
    quote! {
        #[doc = #doc]
        pub type #archived #alias_generics = norito::core::Archived<#ident #ty_generics>;
    }
}

fn generic_arguments(generics: &Generics) -> TokenStream2 {
    let params = generics.params.iter().map(|param| match param {
        syn::GenericParam::Type(ty) => ty.ident.to_token_stream(),
        syn::GenericParam::Lifetime(lifetime) => lifetime.lifetime.to_token_stream(),
        syn::GenericParam::Const(constant) => constant.ident.to_token_stream(),
    });
    if generics.params.is_empty() {
        TokenStream2::new()
    } else {
        quote! { < #( #params ),* > }
    }
}

fn struct_serialize_calls(
    fields: &[StructField<'_>],
    generics: &mut Generics,
) -> Vec<TokenStream2> {
    active_struct_fields(fields)
        .map(|field| {
            let member = &field.member;
            add_bound(generics, &field.field.ty, || {
                quote!(norito::core::SerializePayload)
            });
            if field.attrs.flatten {
                quote! {
                    norito::core::SerializePayload::serialize(&self.#member, writer)?;
                }
            } else {
                serialize_framed_field(quote!(&self.#member), &field.field.ty)
            }
        })
        .collect()
}

/// The codec view of a record whose complete payload is one framed `[u8; N]`.
fn byte_record_hook(fields: &[StructField<'_>]) -> Option<TokenStream2> {
    let mut active = active_struct_fields(fields);
    let field = active.next().filter(|field| !field.attrs.flatten)?;
    let len = u8_array_len(&field.field.ty).filter(|_| active.next().is_none())?;
    let member = &field.member;
    Some(quote! {
        #[inline]
        fn __norito_byte_record() -> ::core::option::Option<norito::core::ByteRecord<Self>> {
            ::core::option::Option::Some(norito::core::ByteRecord {
                len: #len,
                bytes: |record| &record.#member,
            })
        }
    })
}

/// Generate payload serialization and, when requested, an archived alias.
///
/// Each field is serialized in definition order and the resulting
/// implementation is bounded by that field's own `SerializePayload` trait.
fn derive_struct_serialize(
    ident: &syn::Ident,
    generics: &Generics,
    fields: &Fields,
    container_attrs: &ContainerAttr,
    generate_archived: bool,
) -> syn::Result<TokenStream2> {
    let parsed_fields = struct_fields(fields)?;
    let mut r#gen = generics.clone();
    let serialize_calls = struct_serialize_calls(&parsed_fields, &mut r#gen);
    let len_hint_body = derive_struct_len_body(&parsed_fields, EncodedLenKind::Hint);
    let len_exact_body = derive_struct_len_body(&parsed_fields, EncodedLenKind::Exact);
    let byte_record = byte_record_hook(&parsed_fields);

    let (impl_generics, ty_generics, where_clause) = r#gen.split_for_impl();
    let alias_decl = archived_alias(ident, generics, container_attrs, generate_archived);
    Ok(quote! {
        #alias_decl
        impl #impl_generics norito::core::SerializePayload for #ident #ty_generics #where_clause {
            fn encoded_len_hint(&self) -> Option<usize> {
                let _norito_depth = norito::core::EncodeValueDepthGuard::enter().ok()?;
                #len_hint_body
            }
            fn encoded_len_exact(&self) -> Option<usize> {
                let _norito_depth = norito::core::EncodeValueDepthGuard::enter().ok()?;
                #len_exact_body
            }
            fn serialize(&self, writer: &mut norito::core::Encoder<'_>) -> ::core::result::Result<(), norito::core::Error> {
                let _norito_depth = norito::core::EncodeValueDepthGuard::enter()?;
                // Count each field before streaming it into its declared frame.
                #(#serialize_calls)*
                Ok(())
            }
            #byte_record
        }
    })
}

/// Generate enum payload serialization and, when requested, an archived alias.
///
/// Each variant is preceded by a `u32` discriminant followed by its fields.
fn derive_enum_serialize(
    ident: &syn::Ident,
    generics: &Generics,
    data: &DataEnum,
    container_attrs: &ContainerAttr,
    generate_archived: bool,
) -> syn::Result<TokenStream2> {
    let mut r#gen = generics.clone();
    let mut arms = Vec::new();
    let mut hint_arms = Vec::new();
    let mut exact_arms = Vec::new();
    let discriminants = enum_variant_indices(data)?;

    let (impl_generics, ty_generics, where_clause) = generics.split_for_impl();
    let alias_decl = archived_alias(ident, generics, container_attrs, generate_archived);
    if !data.variants.is_empty()
        && data
            .variants
            .iter()
            .all(|v| matches!(v.fields, Fields::Unit))
    {
        let variants = data.variants.iter().map(|v| &v.ident);
        let tag = quote! { match self { #(Self::#variants => #discriminants),* } };
        return Ok(quote! {
            #alias_decl
            impl #impl_generics norito::core::SerializePayload for #ident #ty_generics #where_clause {
                fn encoded_len_hint(&self) -> Option<usize> {
                    <Self as norito::core::SerializePayload>::encoded_len_exact(self)
                }
                fn encoded_len_exact(&self) -> Option<usize> {
                    let _norito_depth = norito::core::EncodeValueDepthGuard::enter().ok()?;
                    Some(norito::core::enum_tag_len(#tag))
                }
                fn serialize(&self, writer: &mut norito::core::Encoder<'_>) -> ::core::result::Result<(), norito::core::Error> {
                    let _norito_depth = norito::core::EncodeValueDepthGuard::enter()?;
                    norito::core::write_enum_tag(writer, #tag)
                }
            }
        });
    }

    for (variant, disc) in data.variants.iter().zip(discriminants) {
        let (bindings, pattern) = enum_variant_bindings(variant);
        let mut skipped = Vec::new();
        let mut active = Vec::new();
        for (field, binding) in variant.fields.iter().zip(&bindings) {
            if FieldAttr::parse(&field.attrs)?.skip {
                skipped.push(binding);
            } else {
                add_bound(&mut r#gen, &field.ty, || {
                    quote!(norito::core::SerializePayload)
                });
                active.push((binding, &field.ty));
            }
        }

        let serialize_calls = active
            .iter()
            .map(|&(binding, ty)| serialize_framed_field(binding, ty));
        arms.push(quote! {
            #pattern => {
                norito::core::write_enum_tag(writer, #disc as u32)?;
                #(let _ = #skipped;)*
                #(#serialize_calls)*
            }
        });
        if matches!(variant.fields, Fields::Unit) {
            let len = quote! { #pattern => Some(norito::core::enum_tag_len(#disc as u32)) };
            hint_arms.push(len.clone());
            exact_arms.push(len);
            continue;
        }
        for (kind, length_arms) in [
            (EncodedLenKind::Hint, &mut hint_arms),
            (EncodedLenKind::Exact, &mut exact_arms),
        ] {
            let method = kind.method();
            let adds = active
                .iter()
                .map(|&(binding, ty)| framed_field_len_add(binding, ty, &method));
            length_arms.push(quote! {
                #pattern => {
                    let mut __sum: usize = norito::core::enum_tag_len(#disc as u32);
                    #(let _ = #skipped;)*
                    #(#adds)*
                    Some(__sum)
                }
            });
        }
    }

    let (impl_generics, ty_generics, where_clause) = r#gen.split_for_impl();
    Ok(quote! {
        #alias_decl
        impl #impl_generics norito::core::SerializePayload for #ident #ty_generics #where_clause {
            fn encoded_len_hint(&self) -> Option<usize> {
                let _norito_depth = norito::core::EncodeValueDepthGuard::enter().ok()?;
                match self { #( #hint_arms ),* }
            }
            fn encoded_len_exact(&self) -> Option<usize> {
                let _norito_depth = norito::core::EncodeValueDepthGuard::enter().ok()?;
                match self { #( #exact_arms ),* }
            }
            fn serialize(&self, writer: &mut norito::core::Encoder<'_>) -> ::core::result::Result<(), norito::core::Error> {
                let _norito_depth = norito::core::EncodeValueDepthGuard::enter()?;
                match self {
                    #(#arms),*
                }
                Ok(())
            }
        }
    })
}

#[cfg(test)]
mod deserialize_codegen_tests {
    include!("tests/deserialize_codegen.rs");
}

#[proc_macro_derive(NoritoSerialize, attributes(codec, norito))]
/// Derive payload serialization and an archived alias.
///
/// Typed framing is supplied by the blanket `NoritoSerialize` implementation
/// when this type also has a separate `NoritoSchema` declaration.
/// A payload implementation alone does not grant typed frame ownership.
///
/// ```compile_fail
/// #[derive(norito::NoritoSerialize)]
/// struct Field(u32);
/// let _ = norito::to_bytes(&Field(7));
/// ```
pub fn derive_norito_serialize(input: TokenStream) -> TokenStream {
    finish(expand_serialize(
        &parse_macro_input!(input as DeriveInput),
        true,
    ))
}

/// Derive only object-safe bare payload serialization, without a frame identity.
#[proc_macro_derive(SerializePayload, attributes(codec, norito))]
pub fn derive_serialize_payload(input: TokenStream) -> TokenStream {
    finish(expand_serialize(
        &parse_macro_input!(input as DeriveInput),
        false,
    ))
}

fn expand_serialize(input: &DeriveInput, generate_archived: bool) -> syn::Result<TokenStream2> {
    validate_data_field_attrs(&input.data)?;
    let attrs = ContainerAttr::parse(&input.attrs)?;
    let (ident, generics) = (&input.ident, &input.generics);
    match &input.data {
        Data::Struct(data) => {
            derive_struct_serialize(ident, generics, &data.fields, &attrs, generate_archived)
        }
        Data::Enum(data) => derive_enum_serialize(ident, generics, data, &attrs, generate_archived),
        Data::Union(data) => Err(unsupported_union(data)),
    }
}

#[proc_macro_derive(NoritoDeserialize, attributes(codec, norito))]
/// Derive payload reconstruction.
///
/// Typed framing is supplied by the blanket `NoritoDeserialize` implementation
/// when this type also has a separate `NoritoSchema` declaration.
///
/// `#[norito(validate = "Self::validate_decoded")]` calls the supplied function
/// once after successful binary reconstruction. The function consumes `Self`
/// and returns `Result<Self, norito::Error>`; errors propagate unchanged. It must
/// preserve the decoded canonical fields rather than normalize external input.
/// The hook also runs for generated slice decoders. It does not run during
/// serialization or JSON decoding.
/// A payload implementation alone does not grant typed frame ownership.
///
/// ```compile_fail
/// #[derive(norito::NoritoSerialize, norito::NoritoDeserialize)]
/// struct Field(u32);
/// let _ = norito::from_bytes::<Field>(&[]);
/// ```
pub fn derive_norito_deserialize(input: TokenStream) -> TokenStream {
    finish(expand_deserialize(&parse_macro_input!(
        input as DeriveInput
    )))
}

/// Derive payload reconstruction without a typed frame identity.
///
/// Validation and exact field-consumption checks are shared with the typed
/// decoder. Frame identities belong exclusively to `NoritoSchema`.
///
/// ```compile_fail
/// #[derive(norito::DeserializePayload)]
/// #[norito(schema_name = "not.a.payload.property")]
/// struct Field(u32);
/// ```
#[proc_macro_derive(DeserializePayload, attributes(codec, norito))]
pub fn derive_deserialize_payload(input: TokenStream) -> TokenStream {
    finish(expand_deserialize(&parse_macro_input!(
        input as DeriveInput
    )))
}

fn expand_deserialize(input: &DeriveInput) -> syn::Result<TokenStream2> {
    validate_data_field_attrs(&input.data)?;
    let attrs = ContainerAttr::parse(&input.attrs)?;
    let (ident, generics) = (&input.ident, &input.generics);
    match &input.data {
        Data::Struct(data) => derive_struct_deserialize(ident, generics, &data.fields, &attrs),
        Data::Enum(data) => derive_enum_deserialize(ident, generics, data, &attrs),
        Data::Union(data) => Err(unsupported_union(data)),
    }
}

// ===== FastJson (prototype) =====

struct JsonFlattenParts {
    generics: Generics,
    inits: Vec<TokenStream2>,
    parses: Vec<TokenStream2>,
    flattens: Vec<TokenStream2>,
    finals: Vec<TokenStream2>,
}

fn json_flatten_parts(
    generics: &Generics,
    named: &syn::FieldsNamed,
    container_attrs: &ContainerAttr,
    fast: bool,
) -> syn::Result<JsonFlattenParts> {
    let mut generics = generics.clone();
    let mut inits = Vec::new();
    let mut parses = Vec::new();
    let mut flattens = Vec::new();
    let mut finals = Vec::new();
    let error = if fast {
        quote!(norito::Error)
    } else {
        quote!(norito::json::Error)
    };
    for field in &named.named {
        let attrs = FieldAttr::parse(&field.attrs)?;
        let field_ident = field.ident.as_ref().unwrap();
        let ty = &field.ty;
        if attrs.skip {
            add_bound(&mut generics, ty, || quote!(::core::default::Default));
            finals.push(quote! { #field_ident: ::core::default::Default::default() });
            continue;
        }
        require_json_deserialize_bound(&attrs, &mut generics, ty);
        if fast && attrs.flatten {
            require_json_serialize_bound(&attrs, &mut generics, ty);
        }
        let variable = format_ident!("__norito_field_{}", field_ident);
        let key = string_literal(&container_attrs.rename(field_ident, attrs.rename.as_deref()));
        inits.push(quote! {
            let mut #variable: ::core::option::Option<#ty> =
                ::core::option::Option::None;
        });
        if attrs.flatten {
            let parse = deserialize_from_value(
                &attrs,
                ty,
                quote!(norito::json::Value::Object(__map.clone())),
            );
            flattens.push(quote! {
                let parsed = #parse;
                let __used = norito::json::to_value(&parsed)?;
                if let norito::json::Value::Object(__used_map) = __used {
                    for __key in __used_map.keys() {
                        __map.remove(__key);
                    }
                } else {
                    return Err(#error::Message(
                        "#[norito(flatten)] field must deserialize to an object".into(),
                    ));
                }
                #variable = ::core::option::Option::Some(parsed);
            });
        } else {
            let parse = deserialize_from_value(&attrs, ty, quote!(value));
            parses.push(quote! {
                if let ::core::option::Option::Some(value) = __map.remove(#key) {
                    let parsed = #parse;
                    #variable = ::core::option::Option::Some(parsed);
                }
            });
        }
        let default = if let Some(path) = &attrs.default_fn {
            Some(quote! { (#path)() })
        } else if attrs.default {
            add_bound(&mut generics, ty, || quote!(::core::default::Default));
            Some(quote! { ::core::default::Default::default() })
        } else {
            None
        };
        let value = if is_option_type(ty) && !attrs.required {
            default.map_or_else(
                || quote! { #variable.unwrap_or(::core::option::Option::None) },
                |default| quote! { #variable.unwrap_or_else(|| #default) },
            )
        } else if let Some(default) = default {
            quote! { #variable.unwrap_or_else(|| #default) }
        } else {
            quote! { norito::json::required_field(#variable, #key)? }
        };
        finals.push(quote! { #field_ident: #value });
    }
    Ok(JsonFlattenParts {
        generics,
        inits,
        parses,
        flattens,
        finals,
    })
}

fn derive_fast_json_struct_flatten(
    ident: &syn::Ident,
    generics: &Generics,
    named: &syn::FieldsNamed,
    container_attrs: &ContainerAttr,
) -> syn::Result<TokenStream2> {
    let JsonFlattenParts {
        generics: r#gen,
        inits: init_stmts,
        parses: parse_stmts,
        flattens: flatten_stmts,
        finals,
    } = json_flatten_parts(generics, named, container_attrs, true)?;

    let (impl_generics, ty_generics, where_clause) = r#gen.split_for_impl();
    let reject_unknown_fields = if container_attrs.deny_unknown_fields {
        quote! {
            if let ::core::option::Option::Some(__key) = __map.keys().next() {
                return Err(norito::json::Error::unknown_field(__key.clone()).into());
            }
        }
    } else {
        TokenStream2::new()
    };
    Ok(quote! {
        impl<'a> #impl_generics norito::json::FastFromJson<'a> for #ident #ty_generics #where_clause {
            fn parse<'arena>(
                w: &mut norito::json::TapeWalker<'a>,
                _arena: &'arena mut norito::json::Arena,
            ) -> ::core::result::Result<Self, norito::Error> {
                w.ensure_document_depth()?;
                let mut __map = match w.deserialize_value::<norito::json::Value>()? {
                    norito::json::Value::Object(map) => map,
                    _ => {
                        return Err(norito::Error::Message("expected JSON object".into()));
                    }
                };
                #(#init_stmts)*
                #(#parse_stmts)*
                #(#flatten_stmts)*
                #reject_unknown_fields
                Ok(Self { #(#finals),* })
            }
        }
    })
}

fn type_ident(ty: &syn::Type) -> Option<&syn::Ident> {
    match ty {
        // Macro-forwarded type fragments and parentheses preserve the inner type.
        syn::Type::Group(group) => type_ident(&group.elem),
        syn::Type::Paren(paren) => type_ident(&paren.elem),
        syn::Type::Path(path) => path.path.segments.last().map(|segment| &segment.ident),
        _ => None,
    }
}

fn single_type_argument(path: &syn::TypePath) -> Option<&syn::Type> {
    let arguments = &path.path.segments.last()?.arguments;
    let syn::PathArguments::AngleBracketed(arguments) = arguments else {
        return None;
    };
    if arguments.args.len() != 1 {
        return None;
    }
    match arguments.args.first()? {
        syn::GenericArgument::Type(ty) => Some(ty),
        _ => None,
    }
}

/// Emit the inline primitive reader shared by scalar and container fields.
fn fast_json_scalar(ty: &syn::Type) -> Option<TokenStream2> {
    Some(match type_ident(ty)?.to_string().as_str() {
        "u64" => quote! { w.parse_u64_inline()? },
        "u32" => quote! {{
            let value = w.parse_u64_inline()?;
            u32::try_from(value)
                .map_err(|_| norito::Error::Message("u32 overflow".into()))?
        }},
        "u128" => quote! { w.parse_u128_inline()? },
        "i64" => quote! { w.parse_i64_inline()? },
        "f64" => quote! { w.parse_f64_inline()? },
        "bool" => quote! { w.parse_bool_inline()? },
        "String" => quote! { w.parse_string_ref_inline(arena)?.to_string() },
        _ => return None,
    })
}

fn fast_json_vec_field(inner: &syn::Type) -> TokenStream2 {
    let value = fast_json_scalar(inner)
        .unwrap_or_else(|| quote! { <#inner as norito::json::FastFromJson>::parse(w, arena)? });
    quote! {{
        w.skip_ws();
        if w.input().as_bytes().get(w.raw_pos()) != Some(&b'[') {
            return Err(norito::Error::Message("expected array".into()));
        }
        w.expect_array_start()?;
        let mut values = ::std::vec::Vec::<#inner>::new();
        loop {
            w.skip_ws();
            if w.input().as_bytes().get(w.raw_pos()) == Some(&b']') {
                w.expect_array_end()?;
                break;
            }
            values.push(#value);
            w.finish_array_item()?;
        }
        values
    }}
}

fn fast_json_option_field(inner: &syn::Type) -> Option<TokenStream2> {
    let value = fast_json_scalar(inner)?;
    Some(quote! {{
        if w.try_consume_null()? {
            ::core::option::Option::None
        } else {
            ::core::option::Option::Some(#value)
        }
    }})
}

fn fast_json_field_parser(ty: &syn::Type) -> TokenStream2 {
    let typed = || quote! { w.deserialize_value::<#ty>()? };
    match ty {
        syn::Type::Path(path) => match type_ident(ty).map(ToString::to_string).as_deref() {
            Some("Vec") => single_type_argument(path).map_or_else(typed, fast_json_vec_field),
            Some("Option") => single_type_argument(path)
                .and_then(fast_json_option_field)
                .unwrap_or_else(typed),
            Some("StrRef") => quote! { w.parse_string_ref_inline(arena)? },
            // Keep typed diagnostics for plain signed, wide and floating-point fields.
            Some("String" | "bool" | "u64" | "u32") => fast_json_scalar(ty).unwrap_or_else(typed),
            _ => typed(),
        },
        syn::Type::Reference(reference) if matches!(&*reference.elem, syn::Type::Path(path) if path.path.is_ident("str")) =>
        {
            quote! {{
                match w.parse_string_ref_inline(arena)? {
                    norito::json::StrRef::Borrowed(value) => value,
                    norito::json::StrRef::Owned(value) => value,
                }
            }}
        }
        _ => typed(),
    }
}

fn derive_fast_json_struct(
    ident: &syn::Ident,
    named: &syn::FieldsNamed,
    container_attrs: &ContainerAttr,
) -> syn::Result<TokenStream2> {
    let mut inits = Vec::new();
    let mut cases = Vec::new();
    let mut finals = Vec::new();
    let reject_unknown_field = if container_attrs.deny_unknown_fields {
        quote! { return Err(norito::json::Error::unknown_field(w.last_key()).into()); }
    } else {
        quote! { w.skip_value()?; }
    };

    for (idx, field) in named.named.iter().enumerate() {
        let name = field.ident.as_ref().expect("named field");
        let slot = format_ident!("__norito_field_{idx}");
        let attrs = FieldAttr::parse(&field.attrs)?;
        let key = container_attrs.rename(name, attrs.rename.as_deref());
        let key = syn::LitStr::new(&key, name.span());
        let value = fast_json_field_parser(&field.ty);

        // Each field's outer Option already records presence, even when the
        // decoded value is None. The record size is independent of word width.
        inits.push(quote! { let mut #slot = ::core::option::Option::None; });
        // Include the decoded key in the guard so a hash collision continues
        // to the next candidate, including keys written with JSON escapes.
        cases.push(quote! {
            hash if hash == const { norito::json::key_hash_const(#key) }
                && w.last_key_matches(#key) => {
                if #slot.replace(#value).is_some() {
                    return Err(norito::Error::Message(
                        concat!("duplicate field `", #key, "`").into(),
                    ));
                }
            }
        });

        let result = if let Some(path) = &attrs.default_fn {
            quote! { #slot.unwrap_or_else(|| #path()) }
        } else if attrs.default {
            quote! { #slot.unwrap_or_default() }
        } else if is_option_type(&field.ty) && !attrs.required {
            quote! { #slot.unwrap_or(::core::option::Option::None) }
        } else {
            quote! { norito::json::required_field(#slot, #key)? }
        };
        finals.push(quote! { #name: #result });
    }

    Ok(quote! {
        impl<'a> norito::json::FastFromJson<'a> for #ident {
            fn parse<'arena>(
                w: &mut norito::json::TapeWalker<'a>,
                arena: &'arena mut norito::json::Arena,
            ) -> ::core::result::Result<Self, norito::Error> {
                w.ensure_document_depth()?;
                w.expect_object_start()?;
                #(#inits)*
                while !w.peek_object_end()? {
                    match w.read_field_hash()? {
                        #(#cases,)*
                        _ => { #reject_unknown_field }
                    }
                    w.finish_object_field()?;
                }
                w.expect_object_end()?;
                Ok(Self { #(#finals),* })
            }
        }
    })
}

#[test]
fn fast_json_expands_records_larger_than_one_presence_word() {
    let fields = (0..129).map(|index| format_ident!("f{index}"));
    let named: syn::FieldsNamed = parse_quote! { { #( #fields: u64 ),* } };
    let tokens = derive_fast_json_struct(&format_ident!("Wide"), &named, &ContainerAttr::default())
        .expect("fields without attributes");
    // In particular, expanding the 129th field must not overflow a shift.
    syn::parse2::<syn::ItemImpl>(tokens).expect("valid FastFromJson implementation");
}

/// Derive an inline tape reader for a struct with named fields.
///
/// Every other shape, including tagged enums, gets its `FastFromJson` reader
/// from `JsonDeserialize`.
#[proc_macro_derive(FastJson, attributes(norito))]
pub fn derive_fast_json(input: TokenStream) -> TokenStream {
    finish(expand_fast_json(&parse_macro_input!(input as DeriveInput)))
}

fn expand_fast_json(input: &DeriveInput) -> syn::Result<TokenStream2> {
    validate_data_field_attrs(&input.data)?;
    let container_attrs = ContainerAttr::parse(&input.attrs)?;
    let (ident, generics) = (&input.ident, &input.generics);
    let Data::Struct(syn::DataStruct {
        fields: Fields::Named(named),
        ..
    }) = &input.data
    else {
        return Err(syn::Error::new_spanned(
            ident,
            "FastJson only supports structs with named fields; derive JsonDeserialize instead",
        ));
    };
    for field in &named.named {
        if FieldAttr::parse(&field.attrs)?.flatten {
            return derive_fast_json_struct_flatten(ident, generics, named, &container_attrs);
        }
    }
    derive_fast_json_struct(ident, named, &container_attrs)
}

#[proc_macro_derive(FastJsonWrite, attributes(norito))]
pub fn derive_fast_json_write(input: TokenStream) -> TokenStream {
    finish(expand_fast_json_write(&parse_macro_input!(
        input as DeriveInput
    )))
}

#[proc_macro_derive(JsonSerialize, attributes(norito))]
pub fn derive_json_serialize(input: TokenStream) -> TokenStream {
    derive_fast_json_write(input)
}

fn expand_fast_json_write(input: &DeriveInput) -> syn::Result<TokenStream2> {
    validate_data_field_attrs(&input.data)?;
    let container_attrs = ContainerAttr::parse(&input.attrs)?;
    let ident = &input.ident;
    let mut generics = input.generics.clone();
    let mut field_order = None;
    let body = match &input.data {
        Data::Struct(data) => match &data.fields {
            Fields::Named(named) => {
                let (order, body) = named_struct_writer(named, &container_attrs, &mut generics)?;
                field_order = Some(order);
                body
            }
            Fields::Unnamed(unnamed) => tuple_struct_writer(unnamed, &mut generics)?,
            Fields::Unit => quote! { out.push_str("null") },
        },
        Data::Enum(data) => enum_writer(ident, data, &container_attrs, &mut generics)?,
        Data::Union(_) => {
            return Err(syn::Error::new_spanned(
                ident,
                "FastJsonWrite only supports structs and enums",
            ));
        }
    };
    let (impl_generics, ty_generics, where_clause) = generics.split_for_impl();
    Ok(quote! {
        #[automatically_derived]
        impl #impl_generics norito::json::FastJsonWrite for #ident #ty_generics #where_clause {
            #field_order

            // Keep the bounded writer concrete. Only callers of the String adapter
            // need its per-type specialization of write_json_unbounded.
            #[inline]
            fn write_json(&self, out: &mut ::std::string::String) {
                norito::json::write_json_unbounded(self, out);
            }

            fn write_json_to(
                &self,
                out: &mut dyn norito::json::JsonWriteSink,
            ) -> ::core::result::Result<(), norito::json::BoundedJsonError> {
                #body
            }
        }
    })
}

/// Build the declared key order and the object writer of a struct.
fn named_struct_writer(
    named: &syn::FieldsNamed,
    container_attrs: &ContainerAttr,
    generics: &mut Generics,
) -> syn::Result<(TokenStream2, TokenStream2)> {
    let mut writers = Vec::new();
    let mut fixed_keys = Vec::new();
    let mut has_dynamic_fields = false;
    for field in &named.named {
        let attrs = FieldAttr::parse(&field.attrs)?;
        if attrs.skip {
            continue;
        }
        require_json_serialize_bound(&attrs, generics, &field.ty);
        let name = field.ident.as_ref().unwrap();
        has_dynamic_fields |= attrs.flatten || attrs.skip_serializing_if.is_some();
        if attrs.flatten {
            writers.push(flattened_field_writer(name, &attrs));
            continue;
        }

        let key = string_literal(&container_attrs.rename(name, attrs.rename.as_deref()));
        let write_field = named_field_writer(&attrs, &key, quote!(&self.#name));
        writers.push(match &attrs.skip_serializing_if {
            Some(predicate) => quote! { if !(#predicate)(&self.#name) { #write_field } },
            None => write_field,
        });
        fixed_keys.push(key);
    }
    let order = if has_dynamic_fields {
        quote! { ::core::option::Option::None }
    } else {
        quote! { ::core::option::Option::Some(&[#(#fixed_keys),*]) }
    };
    let order = quote! {
        fn json_object_field_order() -> ::core::option::Option<&'static [&'static str]> {
            #order
        }
    };
    let body = quote! {
        norito::json::write_json_container(out, '{', '}', |out| {
            let mut __norito_first = true;
            #(#writers)*
            ::core::result::Result::Ok(())
        })
    };
    Ok((order, body))
}

fn flattened_field_writer(name: &syn::Ident, attrs: &FieldAttr) -> TokenStream2 {
    let bounded = if let Some(path) = &attrs.bounded_with {
        quote! { #path(&self.#name, out, &mut __norito_first) }
    } else {
        quote! {
            ::core::result::Result::Err(norito::json::BoundedJsonError::Unsupported)
        }
    };
    quote! {
        (if let ::core::option::Option::Some(out) =
            norito::json::JsonWriteSink::unbounded_output(out)
        {
            let __value = norito::json::to_value(&self.#name)
                .expect("flatten field must serialize to JSON value");
            if let norito::json::Value::Object(__map) = __value {
                for (__key, __val) in __map.into_iter() {
                    if !__norito_first {
                        out.push(',');
                    } else {
                        __norito_first = false;
                    }
                    out.push('"');
                    out.push_str(&__key);
                    out.push_str("\":");
                    norito::json::JsonSerialize::json_serialize(&__val, out);
                }
                ::core::result::Result::Ok(())
            } else {
                panic!("#[norito(flatten)] field must serialize to an object");
            }
        } else {
            #bounded
        })?;
    }
}

fn tuple_struct_writer(
    unnamed: &syn::FieldsUnnamed,
    generics: &mut Generics,
) -> syn::Result<TokenStream2> {
    let mut writers = Vec::new();
    for (index, field) in unnamed.unnamed.iter().enumerate() {
        let attrs = FieldAttr::parse(&field.attrs)?;
        if attrs.skip {
            continue;
        }
        require_json_serialize_bound(&attrs, generics, &field.ty);
        let index = Index::from(index);
        let serialize_call = bounded_serializer_call(&attrs, quote!(&self.#index), quote!(out));
        let write_field = quote! {
            if !__norito_first {
                out.push(',')?;
            } else {
                __norito_first = false;
            }
            #serialize_call?;
        };
        writers.push(match &attrs.skip_serializing_if {
            Some(predicate) => quote! { if !(#predicate)(&self.#index) { #write_field } },
            None => write_field,
        });
    }
    Ok(quote! {
        norito::json::write_json_container(out, '[', ']', |out| {
            let mut __norito_first = true;
            #(#writers)*
            ::core::result::Result::Ok(())
        })
    })
}

/// Return the tag and content keys that every JSON enum must declare.
fn enum_envelope(
    ident: &syn::Ident,
    attrs: &ContainerAttr,
    derive: &str,
) -> syn::Result<(syn::LitStr, syn::LitStr)> {
    let key = |name: &str, value: &Option<String>| {
        value.as_deref().map(string_literal).ok_or_else(|| {
            syn::Error::new_spanned(
                ident,
                format!("enum {derive} requires #[norito({name} = ...)]"),
            )
        })
    };
    Ok((key("tag", &attrs.tag)?, key("content", &attrs.content)?))
}

/// Parse a variant field, which JSON cannot leave out.
fn enum_field_attrs(field: &syn::Field, shape: &str) -> syn::Result<FieldAttr> {
    let attrs = FieldAttr::parse(&field.attrs)?;
    if attrs.skip {
        return Err(syn::Error::new_spanned(
            field,
            format!("#[norito(skip)] is not supported on enum {shape} variants"),
        ));
    }
    Ok(attrs)
}

fn enum_writer(
    ident: &syn::Ident,
    data: &DataEnum,
    container_attrs: &ContainerAttr,
    generics: &mut Generics,
) -> syn::Result<TokenStream2> {
    let (tag, content) = enum_envelope(ident, container_attrs, "JsonSerialize")?;
    let mut variants = Vec::new();
    for variant in &data.variants {
        let name = &variant.ident;
        let rename = VariantAttr::parse(&variant.attrs)?.rename;
        let wire_name = string_literal(&container_attrs.rename(name, rename.as_deref()));
        // All variants share the outer object and its cleanup. A payload
        // arm owns only the child container it enters.
        let (pattern, payload) = match &variant.fields {
            Fields::Unit => (quote!(Self::#name), None),
            Fields::Unnamed(fields) if fields.unnamed.is_empty() => (quote!(Self::#name()), None),
            Fields::Unnamed(fields) => {
                let mut bindings = Vec::new();
                let mut serializers = Vec::new();
                for (index, field) in fields.unnamed.iter().enumerate() {
                    let attrs = enum_field_attrs(field, "tuple")?;
                    require_json_serialize_bound(&attrs, generics, &field.ty);
                    let binding = format_ident!("__norito_v{index}");
                    let call = bounded_serializer_call(&attrs, quote!(#binding), quote!(out));
                    bindings.push(binding);
                    if index != 0 {
                        serializers.push(quote! { out.push(',')?; });
                    }
                    serializers.push(quote! { #call?; });
                }
                let payload = if fields.unnamed.len() == 1 {
                    quote!(#(#serializers)*)
                } else {
                    quote! {
                        norito::json::write_json_container(out, '[', ']', |out| {
                            #(#serializers)*
                            ::core::result::Result::Ok(())
                        })?;
                    }
                };
                (quote!(Self::#name(#(#bindings),*)), Some(payload))
            }
            Fields::Named(fields) => {
                let mut patterns = Vec::new();
                let mut writers = Vec::new();
                for (index, field) in fields.named.iter().enumerate() {
                    let attrs = enum_field_attrs(field, "struct")?;
                    require_json_serialize_bound(&attrs, generics, &field.ty);
                    let field_name = field.ident.as_ref().unwrap();
                    let binding = format_ident!("__norito_v{index}");
                    patterns.push(quote!(#field_name: #binding));
                    let key = string_literal(&attrs.variant_field_name(field_name));
                    writers.push(named_field_writer(&attrs, &key, quote!(#binding)));
                }
                let payload = quote! {
                    norito::json::write_json_container(out, '{', '}', |out| {
                        let mut __norito_first = true;
                        #(#writers)*
                        ::core::result::Result::Ok(())
                    })?;
                };
                (quote!(Self::#name { #(#patterns),* }), Some(payload))
            }
        };
        variants.push((pattern, wire_name, payload));
    }

    if variants.iter().all(|(_, _, payload)| payload.is_none()) {
        let names = variants
            .iter()
            .map(|(pattern, name, _)| quote!(#pattern => #name));
        return Ok(quote! {
            let variant = match *self { #(#names),* };
            norito::json::write_json_unit_variant(out, #tag, variant, #content)
        });
    }
    let arms = variants.iter().map(|(pattern, name, payload)| {
        let null_payload = payload.is_none();
        quote! {
            #pattern => {
                norito::json::write_json_variant_header(
                    out, #tag, #name, #content, #null_payload,
                )?;
                #payload
            }
        }
    });
    Ok(quote! {
        norito::json::write_json_container(out, '{', '}', |out| {
            match self { #(#arms),* }
            ::core::result::Result::Ok(())
        })
    })
}

fn derive_struct_json_deserialize(
    ident: &syn::Ident,
    generics: &Generics,
    data: &syn::DataStruct,
    container_attrs: &ContainerAttr,
) -> syn::Result<TokenStream2> {
    if container_attrs.deny_unknown_fields && !matches!(&data.fields, Fields::Named(_)) {
        return Err(syn::Error::new_spanned(
            ident,
            "#[norito(deny_unknown_fields)] requires a struct with named fields",
        ));
    }
    let mut r#gen = generics.clone();
    match &data.fields {
        Fields::Named(named) => {
            let mut fields = Vec::with_capacity(named.named.len());
            for field in &named.named {
                let attrs = FieldAttr::parse(&field.attrs)?;
                if attrs.flatten {
                    return derive_struct_json_deserialize_flatten(
                        ident,
                        generics,
                        named,
                        container_attrs,
                    );
                }
                let key =
                    container_attrs.rename(field.ident.as_ref().unwrap(), attrs.rename.as_deref());
                fields.push((field, attrs, key));
            }
            let unknown_field_arm = if container_attrs.deny_unknown_fields {
                quote! {
                    _ => {
                        Err(norito::json::Error::unknown_field(key.as_str()))
                    }
                }
            } else {
                quote! {
                    _ => {
                        parser.skip_value_lexical()
                    }
                }
            };
            let decoded_fields = fields.iter().filter(|(_, attrs, _)| !attrs.skip);
            let field_count = decoded_fields.clone().count();
            let name_bytes: usize = decoded_fields.map(|(_, _, key)| key.len()).sum();
            let indexed = (2..=usize::from(u16::MAX)).contains(&field_count)
                && name_bytes <= usize::from(u16::MAX);
            let mut inits = Vec::new();
            let mut arms = Vec::new();
            let mut finals = Vec::new();
            for (f, attrs, key) in fields {
                let field_ident = f.ident.as_ref().unwrap();
                let key_lit = string_literal(&key);
                let var_ident = format_ident!("__norito_field_{}", field_ident);
                if attrs.skip {
                    // Skipped fields are filled from Default
                    add_bound(&mut r#gen, &f.ty, || quote!(::core::default::Default));
                    finals.push(quote! { #field_ident: ::core::default::Default::default() });
                    continue;
                }
                require_json_deserialize_bound(&attrs, &mut r#gen, &f.ty);
                let ty = &f.ty;
                inits.push(quote! { let mut #var_ident: ::core::option::Option<#ty> = ::core::option::Option::None; });
                let read_field = if attrs.with.is_some() {
                    let deserialize_call = deserializer_call(&attrs, ty, quote!(parser));
                    let duplicate_check = (!indexed).then(|| {
                        quote! {
                            if #var_ident.is_some() {
                                return Err(norito::json::Error::duplicate_field(key.as_str()));
                            }
                        }
                    });
                    quote! {
                        #duplicate_check
                        let value = #deserialize_call;
                        #var_ident = ::core::option::Option::Some(value);
                        Ok(())
                    }
                } else if indexed {
                    quote! { parser.parse_field_value(&mut #var_ident) }
                } else {
                    quote! { parser.parse_named_field(&mut #var_ident, key.as_str()) }
                };
                arms.push((key, read_field));
                let value = if let Some(path) = &attrs.default_fn {
                    quote! { #var_ident.unwrap_or_else(|| (#path)()) }
                } else if attrs.default {
                    add_bound(&mut r#gen, &f.ty, || quote!(::core::default::Default));
                    quote! { #var_ident.unwrap_or_default() }
                } else if is_option_type(&f.ty) && !attrs.required {
                    quote! { #var_ident.unwrap_or(::core::option::Option::None) }
                } else {
                    quote! { norito::json::required_field(#var_ident, #key_lit)? }
                };
                finals.push(quote! { #field_ident: #value });
            }
            let field_loop = if arms.is_empty() && container_attrs.deny_unknown_fields {
                quote! {
                    parser.visit_object_fields(&mut |_, key| {
                        Err(norito::json::Error::unknown_field(key.as_str()))
                    })?;
                }
            } else if indexed {
                let mut by_name = std::collections::BTreeMap::new();
                let mut names = String::with_capacity(name_bytes);
                let mut ends = Vec::with_capacity(arms.len());
                let mut cases = Vec::with_capacity(arms.len());
                for (key, read) in &arms {
                    // As in a string match, the first field with a given wire name wins.
                    if let std::collections::btree_map::Entry::Vacant(entry) = by_name.entry(key) {
                        let index = ends.len() as u16;
                        entry.insert(index);
                        names.push_str(key);
                        ends.push(names.len() as u16);
                        cases.push(quote!(#index => { #read }));
                    }
                }
                let seen_words = ends.len().div_ceil(64);
                let entries = ends
                    .into_iter()
                    .zip(by_name.into_values())
                    .map(|(end, index)| quote!((#end, #index)));
                let deny_unknown_fields = container_attrs.deny_unknown_fields;
                quote! {
                    parser.visit_indexed_object_fields(#names, &[#(#entries),*], #deny_unknown_fields, &mut [0; #seen_words], &mut |parser, key| {
                        match key {
                            #(#cases,)*
                            _ => ::core::unreachable!("invalid derived JSON field index"),
                        }
                    })?;
                }
            } else {
                let cases = arms.iter().map(|(key, read)| quote!(#key => { #read }));
                quote! {
                    parser.visit_object_fields(&mut |parser, key| {
                        match key.as_str() { #(#cases,)* #unknown_field_arm }
                    })?;
                }
            };
            let (impl_generics, ty_generics, where_clause) = r#gen.split_for_impl();
            Ok(quote! {
                #[automatically_derived]
                impl #impl_generics norito::json::JsonDeserialize for #ident #ty_generics #where_clause {
                    #[allow(clippy::useless_let_if_seq)]
                    fn json_deserialize(parser: &mut norito::json::Parser<'_>) -> ::core::result::Result<Self, norito::json::Error> {
                        #(#inits)*
                        #field_loop
                        Ok(Self { #( #finals ),* })
                    }
                }
            })
        }
        Fields::Unnamed(unnamed) => {
            let mut inits = Vec::new();
            let mut match_arms = Vec::new();
            let mut finals = Vec::new();
            let mut gen_local = r#gen.clone();
            for (idx, f) in unnamed.unnamed.iter().enumerate() {
                let attrs = FieldAttr::parse(&f.attrs)?;
                let var_ident = format_ident!("__norito_tuple_{idx}");
                if attrs.skip {
                    add_bound(&mut gen_local, &f.ty, || quote!(::core::default::Default));
                    finals.push(quote! { ::core::default::Default::default() });
                    match_arms.push(quote! {
                        #idx => {
                            parser.skip_value_lexical()?;
                        }
                    });
                    continue;
                }
                require_json_deserialize_bound(&attrs, &mut gen_local, &f.ty);
                let ty = &f.ty;
                inits.push(quote! { let mut #var_ident: ::core::option::Option<#ty> = ::core::option::Option::None; });
                let deserialize_call = deserializer_call(&attrs, ty, quote!(parser));
                match_arms.push(quote! {
                    #idx => {
                        let value = #deserialize_call;
                        #var_ident = ::core::option::Option::Some(value);
                    }
                });
                let missing_msg = string_literal(&format!("missing tuple index {idx}"));
                let default_expr = if let Some(path) = &attrs.default_fn {
                    Some(quote! { (#path)() })
                } else if attrs.default {
                    add_bound(&mut gen_local, &f.ty, || quote!(::core::default::Default));
                    Some(quote! { ::core::default::Default::default() })
                } else {
                    None
                };
                if let Some(expr) = default_expr {
                    finals.push(quote! { #var_ident.unwrap_or_else(|| #expr) });
                } else if is_option_type(&f.ty) {
                    finals.push(quote! { #var_ident.unwrap_or(::core::option::Option::None) });
                } else {
                    finals.push(quote! {
                        #var_ident.ok_or_else(|| norito::json::Error::Message(#missing_msg.into()))?
                    });
                }
            }
            let (impl_generics, ty_generics, where_clause) = gen_local.split_for_impl();
            Ok(quote! {
                #[automatically_derived]
                impl #impl_generics norito::json::JsonDeserialize for #ident #ty_generics #where_clause {
                    #[allow(clippy::useless_let_if_seq)]
                    fn json_deserialize(parser: &mut norito::json::Parser<'_>) -> ::core::result::Result<Self, norito::json::Error> {
                        parser.skip_ws();
                        parser.expect(b'[')?;
                        parser.skip_ws();
                        #(#inits)*
                        let mut __norito_index: usize = 0;
                        if !parser.try_consume_char(b']')? {
                            let mut __first = true;
                            loop {
                                if !__first {
                                    parser.expect(b',')?;
                                }
                                __first = false;
                                match __norito_index {
                                    #( #match_arms ),*,
                                    _ => {
                                        parser.skip_value_lexical()?;
                                        return Err(norito::json::Error::Message(format!("too many elements for tuple struct `{}`", stringify!(#ident)).into()));
                                    }
                                }
                                __norito_index += 1;
                                parser.skip_ws();
                                if parser.try_consume_char(b']')? {
                                    break;
                                }
                            }
                        }
                        Ok(Self( #( #finals ),* ))
                    }
                }
            })
        }
        Fields::Unit => {
            let (impl_generics, ty_generics, where_clause) = r#gen.split_for_impl();
            Ok(quote! {
                #[automatically_derived]
                impl #impl_generics norito::json::JsonDeserialize for #ident #ty_generics #where_clause {
                    #[allow(clippy::useless_let_if_seq)]
                    fn json_deserialize(parser: &mut norito::json::Parser<'_>) -> ::core::result::Result<Self, norito::json::Error> {
                        parser.parse_null()?;
                        Ok(Self)
                    }
                }
            })
        }
    }
}

fn derive_struct_json_deserialize_flatten(
    ident: &syn::Ident,
    generics: &Generics,
    named: &syn::FieldsNamed,
    container_attrs: &ContainerAttr,
) -> syn::Result<TokenStream2> {
    let JsonFlattenParts {
        generics: r#gen,
        inits: init_stmts,
        parses: parse_stmts,
        flattens: flatten_stmts,
        finals,
    } = json_flatten_parts(generics, named, container_attrs, false)?;

    let (impl_generics, ty_generics, where_clause) = r#gen.split_for_impl();
    let reject_unknown_fields = if container_attrs.deny_unknown_fields {
        quote! {
            if let ::core::option::Option::Some(__key) = __map.keys().next() {
                return Err(norito::json::Error::unknown_field(__key.clone()));
            }
        }
    } else {
        TokenStream2::new()
    };
    Ok(quote! {
        #[automatically_derived]
        impl #impl_generics norito::json::JsonDeserialize for #ident #ty_generics #where_clause {
            #[allow(clippy::useless_let_if_seq)]
            fn json_deserialize(parser: &mut norito::json::Parser<'_>) -> ::core::result::Result<Self, norito::json::Error> {
                let value = norito::json::Value::json_deserialize(parser)?;
                let mut __map = match value {
                    norito::json::Value::Object(map) => map,
                    _ => {
                        return Err(norito::json::Error::Message(
                            "expected JSON object".into(),
                        ));
                    }
                };
                #(#init_stmts)*
                #(#parse_stmts)*
                #(#flatten_stmts)*
                #reject_unknown_fields
                Ok(Self { #(#finals),* })
            }
        }
    })
}

fn derive_enum_json_deserialize(
    ident: &syn::Ident,
    generics: &Generics,
    data: &DataEnum,
    container_attrs: &ContainerAttr,
) -> syn::Result<TokenStream2> {
    let (tag_lit, content_lit) = enum_envelope(ident, container_attrs, "JsonDeserialize")?;
    let unknown_variant_field = if container_attrs.deny_unknown_fields {
        quote! {
            _ => {
                return Err(norito::json::Error::unknown_field(key.as_str()));
            }
        }
    } else {
        quote! {
            _ => {
                __parser.skip_value_lexical()?;
            }
        }
    };

    let mut r#gen = generics.clone();
    let mut arms = Vec::new();
    let mut unit_constructors = Vec::new();

    let unit_only = !data.variants.is_empty()
        && data
            .variants
            .iter()
            .all(|variant| matches!(variant.fields, Fields::Unit));
    for variant in data.variants.iter() {
        let v_ident = &variant.ident;
        let v_attr = VariantAttr::parse(&variant.attrs)?;
        let variant_name = container_attrs.rename(v_ident, v_attr.rename.as_deref());
        let variant_lit = string_literal(&variant_name);
        match &variant.fields {
            Fields::Unit if unit_only => {
                let index = arms.len();
                arms.push(quote!(#variant_lit => #index));
                // Every accepted tag has a declaration index. The last arm
                // covers the sole remaining index without a panic path.
                if index + 1 == data.variants.len() {
                    unit_constructors.push(quote!(_ => Self::#v_ident));
                } else {
                    unit_constructors.push(quote!(#index => Self::#v_ident));
                }
            }
            Fields::Unit => {
                arms.push(quote! {
                    #variant_lit => {
                        norito::json::Parser::parse_unit_variant(__norito_content_str, #variant_lit)?;
                        Ok(Self::#v_ident)
                    }
                });
            }
            Fields::Unnamed(fields) => {
                let count = fields.unnamed.len();
                if count == 1 {
                    let field = &fields.unnamed[0];
                    let attrs = enum_field_attrs(field, "tuple")?;
                    require_json_deserialize_bound(&attrs, &mut r#gen, &field.ty);
                    let ty = &field.ty;
                    let deserialize_call = deserializer_call(&attrs, ty, quote!(&mut __parser));
                    arms.push(quote! {
                        #variant_lit => {
                            let mut __parser = norito::json::Parser::new(__norito_content_str);
                            let value = #deserialize_call;
                            __parser.skip_ws();
                            if !__parser.eof() {
                                return Err(norito::json::Error::Message(format!(
                                    "unexpected trailing data for variant `{}`", #variant_lit
                                ).into()));
                            }
                            Ok(Self::#v_ident(value))
                        }
                    });
                } else {
                    let mut gen_local = r#gen.clone();
                    let mut inits = Vec::new();
                    let mut match_tokens = Vec::new();
                    let mut finals = Vec::new();
                    for (idx, field) in fields.unnamed.iter().enumerate() {
                        let attrs = enum_field_attrs(field, "tuple")?;
                        let ty = &field.ty;
                        require_json_deserialize_bound(&attrs, &mut gen_local, ty);
                        let binding = format_ident!("__norito_variant_{idx}");
                        inits.push(quote! {
                            let mut #binding: ::core::option::Option<#ty> = ::core::option::Option::None;
                        });
                        let missing_text =
                            format!("missing tuple index {idx} for variant `{variant_name}`");
                        let missing_msg = string_literal(&missing_text);
                        let deserialize_call = deserializer_call(&attrs, ty, quote!(&mut __parser));
                        match_tokens.push(quote! {
                            #idx => {
                                let value = #deserialize_call;
                                #binding = ::core::option::Option::Some(value);
                            }
                        });
                        finals.push(quote! {
                            #binding.ok_or_else(|| norito::json::Error::Message(#missing_msg.into()))?
                        });
                    }
                    let constructor = quote! { Self::#v_ident( #( #finals ),* ) };
                    arms.push(quote! {
                        #variant_lit => {
                            let mut __parser = norito::json::Parser::new(__norito_content_str);
                            __parser.skip_ws();
                            __parser.expect(b'[')?;
                            __parser.skip_ws();
                            #(#inits)*
                            let mut __idx = 0usize;
                            if !__parser.try_consume_char(b']')? {
                                let mut __first = true;
                                loop {
                                    if !__first {
                                        __parser.expect(b',')?;
                                    }
                                    __first = false;
                                    match __idx {
                                        #( #match_tokens ),*,
                                        _ => {
                                            __parser.skip_value_lexical()?;
                                            return Err(norito::json::Error::Message(format!(
                                                "too many elements for variant `{}`", #variant_lit
                                            ).into()));
                                        }
                                    }
                                    __idx += 1;
                                    __parser.skip_ws();
                                    if __parser.try_consume_char(b']')? {
                                        break;
                                    }
                                }
                            }
                            __parser.skip_ws();
                            if !__parser.eof() {
                                return Err(norito::json::Error::Message(format!(
                                    "unexpected trailing data for variant `{}`", #variant_lit
                                ).into()));
                            }
                            Ok(#constructor)
                        }
                    });
                    r#gen = gen_local;
                }
            }
            Fields::Named(fields) => {
                let mut inits = Vec::new();
                let mut match_tokens = Vec::new();
                let mut finals = Vec::new();
                let mut gen_local = r#gen.clone();
                for field in fields.named.iter() {
                    let attrs = enum_field_attrs(field, "struct")?;
                    let field_ident = field.ident.as_ref().unwrap();
                    let key = attrs.variant_field_name(field_ident);
                    let key_lit = string_literal(&key);
                    require_json_deserialize_bound(&attrs, &mut gen_local, &field.ty);
                    let var_ident = format_ident!("__norito_variant_field_{}", field_ident);
                    let ty = &field.ty;
                    inits.push(quote! { let mut #var_ident: ::core::option::Option<#ty> = ::core::option::Option::None; });
                    let duplicate_text =
                        format!("duplicate field `{key}` in variant `{variant_name}`");
                    let duplicate_msg = string_literal(&duplicate_text);
                    let deserialize_call = deserializer_call(&attrs, ty, quote!(&mut __parser));
                    match_tokens.push(quote! {
                        #key_lit => {
                            if #var_ident.is_some() {
                                return Err(norito::json::Error::Message(#duplicate_msg.into()));
                            }
                            let value = #deserialize_call;
                            #var_ident = ::core::option::Option::Some(value);
                        }
                    });
                    finals.push(quote! {
                        #field_ident: norito::json::required_field(#var_ident, #key_lit)?
                    });
                }
                arms.push(quote! {
                    #variant_lit => {
                        let mut __parser = norito::json::Parser::new(__norito_content_str);
                        __parser.skip_ws();
                        __parser.preflight_object_entries()?;
                        if !__parser.try_consume_char(b'{')? {
                            return Err(norito::json::Error::Message(format!(
                                "expected object for variant `{}`", #variant_lit
                            ).into()));
                        }
                        #(#inits)*
                        __parser.skip_ws();
                        if !__parser.try_consume_char(b'}')? {
                            loop {
                                __parser.skip_ws();
                                let key = __parser.parse_key()?;
                                match key.as_str() {
                                    #( #match_tokens ),*,
                                    #unknown_variant_field
                                }
                                __parser.skip_ws();
                                if __parser.try_consume_char(b',')? {
                                    continue;
                                }
                                __parser.expect(b'}')?;
                                break;
                            }
                        }
                        __parser.skip_ws();
                        if !__parser.eof() {
                            return Err(norito::json::Error::Message(format!(
                                "unexpected trailing data for variant `{}`", #variant_lit
                            ).into()));
                        }
                        Ok(Self::#v_ident { #( #finals ),* })
                    }
                });
                r#gen = gen_local;
            }
        }
    }

    let (impl_generics, ty_generics, where_clause) = r#gen.split_for_impl();
    let deny_unknown_fields = container_attrs.deny_unknown_fields;
    let unknown = quote!(norito::json::Error::Message(
        "unknown JSON enum variant".into()
    ));
    let dispatch = if unit_only {
        quote! {
            let tag = (match tag.as_str() {
                #(#arms,)*
                _ => return Err(#unknown),
            }, tag.as_str());
            norito::json::Parser::parse_unit_variant(__norito_content_str, tag.1)?;
            Ok(match tag.0 { #(#unit_constructors,)* })
        }
    } else {
        quote! { match tag.as_str() { #(#arms,)* _ => Err(#unknown) } }
    };
    Ok(quote! {
        #[automatically_derived]
        impl #impl_generics norito::json::JsonDeserialize for #ident #ty_generics #where_clause {
            #[allow(clippy::useless_let_if_seq)]
            fn json_deserialize(parser: &mut norito::json::Parser<'_>) -> ::core::result::Result<Self, norito::json::Error> {
                let (tag, __norito_content_str) =
                    parser.parse_tagged_fields(#tag_lit, #content_lit, #deny_unknown_fields)?;
                #dispatch
            }
        }
    })
}
fn derive_fast_from_json_fallback(input: &DeriveInput) -> TokenStream2 {
    let ident = &input.ident;
    let mut implementation = input.generics.clone();
    // Reuse the actual derived obligation, including skipped/default and custom-helper fields.
    implementation
        .make_where_clause()
        .predicates
        .push(parse_quote!(Self: norito::json::JsonDeserialize));
    let (impl_generics, _, where_clause) = implementation.split_for_impl();
    let (_, ty_generics, _) = input.generics.split_for_impl();
    quote! {
        impl #impl_generics norito::json::FastFromJson<'_> for #ident #ty_generics #where_clause {
            // A forwarding adapter. Let callers instantiate the typed tape
            // reader only for types actually decoded through this entry point.
            #[inline]
            fn parse(
                w: &mut norito::json::TapeWalker<'_>,
                _: &mut norito::json::Arena,
            ) -> ::core::result::Result<Self, norito::Error> {
                w.deserialize_value()
            }
        }
    }
}

#[proc_macro_derive(JsonDeserialize, attributes(norito))]
/// Derive Norito JSON deserialization.
///
/// Named structs and tagged enums may opt into closed object schemas with
/// `#[norito(deny_unknown_fields)]`. The option rejects unknown object keys;
/// nested types remain responsible for selecting the same policy when their
/// schemas are also closed.
pub fn derive_json_deserialize(input: TokenStream) -> TokenStream {
    finish(expand_json_deserialize(&parse_macro_input!(
        input as DeriveInput
    )))
}

fn expand_json_deserialize(input: &DeriveInput) -> syn::Result<TokenStream2> {
    validate_data_field_attrs(&input.data)?;
    let container_attrs = ContainerAttr::parse(&input.attrs)?;
    let (ident, generics) = (&input.ident, &input.generics);
    let deserialize = match &input.data {
        Data::Struct(data) => {
            derive_struct_json_deserialize(ident, generics, data, &container_attrs)?
        }
        Data::Enum(data) => derive_enum_json_deserialize(ident, generics, data, &container_attrs)?,
        Data::Union(_) => {
            return Err(syn::Error::new_spanned(
                ident,
                "JsonDeserialize only supports structs and enums",
            ));
        }
    };
    let fast = (!container_attrs.no_fast_from_json).then(|| derive_fast_from_json_fallback(input));
    Ok(quote! { #fast #deserialize })
}

#[proc_macro_derive(Encode, attributes(codec, norito))]
/// Derive `norito::codec::Encode` for structs.
pub fn derive_encode(input: TokenStream) -> TokenStream {
    derive_norito_serialize(input)
}

#[proc_macro_derive(Decode, attributes(codec, norito))]
/// Derive `norito::codec::Decode` for structs.
pub fn derive_decode(input: TokenStream) -> TokenStream {
    derive_norito_deserialize(input)
}
