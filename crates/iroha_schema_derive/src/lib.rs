//! Derive schema registrations and stable type names for `iroha_schema`.

mod attributes;
mod rename;
mod trait_bounds;

use attributes::{NoritoContainerAttrs, field_rename, variant_rename};
use darling::{FromAttributes, FromDeriveInput, FromField, FromMeta, FromVariant, ast::Style};
use proc_macro2::{Span, TokenStream};
use quote::quote;
use rename::RenameRule;
use syn::parse_quote;

fn emit_schema_error(errors: &mut TokenStream, message: impl std::fmt::Display) {
    errors.extend(syn::Error::new(Span::call_site(), message).into_compile_error());
}

fn override_where_clause(
    errors: &mut TokenStream,
    where_clause: Option<&syn::WhereClause>,
    bounds: Option<&str>,
) -> Option<syn::WhereClause> {
    if let Some(bounds) = bounds {
        match syn::parse_str(&format!("where {bounds}")) {
            Ok(parsed) => return Some(parsed),
            Err(error) => errors.extend(error.into_compile_error()),
        }
    }
    where_clause.cloned()
}

/// Derive `iroha_schema::TypeId` from the declaration name and its type arguments.
#[proc_macro_derive(TypeId, attributes(type_id))]
pub fn type_id_derive(input: proc_macro::TokenStream) -> proc_macro::TokenStream {
    let mut input = syn::parse_macro_input!(input as syn::DeriveInput);
    impl_type_id(&mut input).into()
}

fn impl_type_id(input: &mut syn::DeriveInput) -> TokenStream {
    let name = &input.ident;
    // TypeId names the parameters without inspecting their field schemas.
    trait_bounds::add_parameters(&mut input.generics, quote!(iroha_schema::TypeId));
    let (impl_generics, ty_generics, where_clause) = input.generics.split_for_impl();
    let type_id_body = trait_body(name, &input.generics, true);
    quote! {
        impl #impl_generics iroha_schema::TypeId for #name #ty_generics #where_clause {
            fn id() -> String {
                #type_id_body
            }
        }
    }
}

#[derive(Debug)]
struct Transparent {
    inner: Option<syn::Type>,
}

impl FromMeta for Transparent {
    fn from_word() -> darling::Result<Self> {
        Ok(Self { inner: None })
    }
    fn from_string(value: &str) -> darling::Result<Self> {
        Ok(Self {
            inner: Some(syn::parse_str(value)?),
        })
    }
}

#[derive(Debug, FromAttributes)]
#[darling(attributes(schema))]
struct SchemaAttributes {
    transparent: Option<Transparent>,
    bounds: Option<String>,
}

#[derive(Debug, FromAttributes)]
#[darling(attributes(codec))]
struct CodecAttributes {
    #[darling(default)]
    skip: bool,
    #[darling(default)]
    compact: bool,
    index: Option<u32>,
}

type IntoSchemaData = darling::ast::Data<IntoSchemaVariant, IntoSchemaField>;

#[derive(Debug)]
struct IntoSchemaInput {
    ident: syn::Ident,
    generics: syn::Generics,
    data: IntoSchemaData,
    schema_attrs: SchemaAttributes,
    norito_attrs: NoritoContainerAttrs,
}

impl FromDeriveInput for IntoSchemaInput {
    fn from_derive_input(input: &syn::DeriveInput) -> darling::Result<Self> {
        Ok(Self {
            ident: input.ident.clone(),
            generics: input.generics.clone(),
            data: IntoSchemaData::try_from(&input.data)?,
            schema_attrs: SchemaAttributes::from_attributes(&input.attrs)?,
            norito_attrs: NoritoContainerAttrs::from_attributes(&input.attrs)?,
        })
    }
}

#[derive(Debug)]
struct IntoSchemaVariant {
    ident: syn::Ident,
    discriminant: Option<syn::Expr>,
    fields: IntoSchemaFields,
    codec_attrs: CodecAttributes,
    rename: Option<String>,
}

impl FromVariant for IntoSchemaVariant {
    fn from_variant(variant: &syn::Variant) -> darling::Result<Self> {
        Ok(Self {
            ident: variant.ident.clone(),
            discriminant: variant.discriminant.as_ref().map(|(_, expr)| expr.clone()),
            fields: IntoSchemaFields::try_from(&variant.fields)?,
            codec_attrs: CodecAttributes::from_attributes(&variant.attrs)?,
            rename: variant_rename(&variant.attrs)?,
        })
    }
}

type IntoSchemaFields = darling::ast::Fields<IntoSchemaField>;

#[derive(Debug)]
struct IntoSchemaField {
    name: Option<String>,
    ty: syn::Type,
    codec_attrs: CodecAttributes,
}

impl FromField for IntoSchemaField {
    fn from_field(field: &syn::Field) -> darling::Result<Self> {
        // An explicit JSON key can contain spaces, punctuation or even be empty.
        let name =
            field_rename(&field.attrs)?.or_else(|| field.ident.as_ref().map(ToString::to_string));
        Ok(Self {
            name,
            ty: field.ty.clone(),
            codec_attrs: CodecAttributes::from_attributes(&field.attrs)?,
        })
    }
}

impl IntoSchemaField {
    fn schema_type(&self) -> Option<TokenStream> {
        let ty = &self.ty;
        if self.codec_attrs.skip {
            None
        } else if self.codec_attrs.compact {
            Some(quote!(iroha_schema::Compact<#ty>))
        } else {
            Some(quote!(#ty))
        }
    }
}

/// Derive `iroha_schema::IntoSchema` and `iroha_schema::TypeId`.
///
/// Named fields retain their Rust name or the literal key given by
/// `#[norito(rename = "...")]`. Enum tags also honor `rename_all`.
#[proc_macro_derive(IntoSchema, attributes(schema, codec, norito))]
pub fn schema_derive(input: proc_macro::TokenStream) -> proc_macro::TokenStream {
    let mut declaration = syn::parse_macro_input!(input as syn::DeriveInput);
    let mut input = match IntoSchemaInput::from_derive_input(&declaration) {
        Ok(input) => input,
        Err(error) => return error.write_errors().into(),
    };
    let mut errors = TokenStream::new();
    trait_bounds::add_schema_bounds(&mut input);
    let impl_type_id = impl_type_id(&mut declaration);
    let impl_schema = impl_into_schema(&mut errors, &input);
    quote! {
        #impl_type_id
        #impl_schema
        #errors
    }
    .into()
}

fn impl_into_schema(errors: &mut TokenStream, input: &IntoSchemaInput) -> TokenStream {
    let name = &input.ident;
    let (impl_generics, ty_generics, where_clause) = input.generics.split_for_impl();
    let mut payloads = Vec::new();
    let (type_name, update_map) = match &input.schema_attrs.transparent {
        Some(Transparent { inner }) => {
            let inner = inner
                .clone()
                .unwrap_or_else(|| infer_transparent_type(&input.data, errors));
            (
                quote!(<#inner as iroha_schema::IntoSchema>::type_name()),
                quote!(map.register_transparent::<Self, #inner>();),
            )
        }
        None => {
            let update_map = match &input.data {
                IntoSchemaData::Struct(fields) => register_fields(&quote!(Self), fields),
                IntoSchemaData::Enum(variants) => register_enum(
                    errors,
                    variants,
                    input.norito_attrs.rename_all,
                    &mut payloads,
                ),
            };
            (trait_body(name, &input.generics, false), update_map)
        }
    };
    let where_clause =
        override_where_clause(errors, where_clause, input.schema_attrs.bounds.as_deref());
    let payload_impls = payloads.into_iter().map(|(index, body)| quote! {
        impl #impl_generics iroha_schema::EnumPayload<#index> for #name #ty_generics #where_clause {
            #body
        }
    });
    quote! {
        #(#payload_impls)*
        impl #impl_generics iroha_schema::IntoSchema for #name #ty_generics #where_clause {
            fn type_name() -> String {
                #type_name
            }
            fn update_schema_map(map: &mut iroha_schema::MetaMap) {
                #update_map
            }
        }
    }
}

fn infer_transparent_type(input: &IntoSchemaData, errors: &mut TokenStream) -> syn::Type {
    const TRY_MESSAGE: &str =
        "try to specify it explicitly using #[schema(transparent = \"Type\")]";
    let mut reject = |reason: &str| {
        emit_schema_error(errors, format_args!("{reason}, {TRY_MESSAGE}"));
        parse_quote!(())
    };
    match input {
        IntoSchemaData::Enum(variants) => {
            let [variant] = variants.as_slice() else {
                return reject("Enums with only one variant support transparent type inference");
            };
            if variant.fields.style != Style::Tuple {
                return reject("Only unnamed fields are supported for transparent type inference");
            }
            let [field] = variant.fields.fields.as_slice() else {
                return reject(
                    "Enums with only one unnamed field support transparent type inference",
                );
            };
            field.ty.clone()
        }
        IntoSchemaData::Struct(fields) => match (fields.style, fields.fields.as_slice()) {
            (Style::Unit, _) => {
                reject("Transparent attribute type inference is not supported for unit structs")
            }
            (_, [field]) => field.ty.clone(),
            (Style::Struct, _) => {
                reject("Structs with only one named field support transparent type inference")
            }
            (Style::Tuple, _) => {
                reject("Structs with only one unnamed field support transparent type inference")
            }
        },
    }
}

/// Both names include type arguments in declaration order, omitting lifetimes and consts.
fn trait_body(name: &syn::Ident, generics: &syn::Generics, is_type_id_trait: bool) -> TokenStream {
    let params: Vec<_> = generics.type_params().map(|param| &param.ident).collect();
    let name = name.to_string();
    if params.is_empty() {
        return quote! { ::std::string::String::from(#name) };
    }
    let template = format!("{name}<{}>", vec!["{}"; params.len()].join(", "));
    let arguments = if is_type_id_trait {
        quote!(#(<#params as iroha_schema::TypeId>::id()),*)
    } else {
        quote!(#(<#params as iroha_schema::IntoSchema>::type_name()),*)
    };
    quote!(format!(#template, #arguments))
}

/// Insert the owner before its children so recursive paths stop at the existing entry.
fn register(owner: &TokenStream, metadata: TokenStream, children: &[TokenStream]) -> TokenStream {
    quote! {
        if !map.contains_key::<#owner>() {
            map.insert::<#owner>(#metadata);
            #(<#children as iroha_schema::IntoSchema>::update_schema_map(map);)*
        }
    }
}

/// Structs and composite variant payloads share the same field layout.
fn register_fields(owner: &TokenStream, fields: &IntoSchemaFields) -> TokenStream {
    let mut names = Vec::new();
    let mut types = Vec::new();
    for field in fields.iter() {
        if let Some(ty) = field.schema_type() {
            if let Some(name) = &field.name {
                names.push(name);
            }
            types.push(ty);
        }
    }
    let metadata = match fields.style {
        Style::Struct => quote! {
            iroha_schema::Metadata::named_fields(const { &[#((#names, core::any::TypeId::of::<#types>())),*] })
        },
        Style::Tuple | Style::Unit => quote! {
            iroha_schema::Metadata::Tuple(iroha_schema::UnnamedFieldsMeta {
                types: const { &[#(core::any::TypeId::of::<#types>()),*] }.to_vec(),
            })
        },
    };
    register(owner, metadata, &types)
}

/// Resolve each tag, payload identity and optional payload implementation together.
/// `Self` in field types and trait bounds always denotes the original enum.
fn register_enum(
    errors: &mut TokenStream,
    variants: &[IntoSchemaVariant],
    rename_all: Option<RenameRule>,
    payloads: &mut Vec<(u32, TokenStream)>,
) -> TokenStream {
    let indices = enum_variant_indices(errors, variants);
    let mut children = Vec::new();
    let mut entries = Vec::new();
    for (variant, index) in variants.iter().zip(indices) {
        if variant.codec_attrs.skip {
            continue;
        }
        let variant_name = variant.ident.to_string();
        let fields = &variant.fields;
        let ty = match (fields.style, fields.fields.as_slice()) {
            (Style::Unit, _) => None,
            (Style::Tuple, [field]) => field.schema_type(),
            (Style::Tuple | Style::Struct, _) => {
                let owner = quote!(iroha_schema::EnumVariantPayload<Self, #index>);
                let update = register_fields(&owner, fields);
                payloads.push((
                    index,
                    quote! {
                        fn variant_name() -> &'static str { #variant_name }
                        fn update_payload_schema(map: &mut iroha_schema::MetaMap) {
                            #update
                        }
                    },
                ));
                Some(owner)
            }
        };
        let id = if let Some(ty) = ty {
            let id = quote!(Some(core::any::TypeId::of::<#ty>()));
            children.push(ty);
            id
        } else {
            quote!(None)
        };
        let tag = match (&variant.rename, rename_all) {
            (Some(rename), _) => rename.clone(),
            (None, Some(rule)) => rule.apply(&variant_name),
            (None, None) => variant_name,
        };
        entries.push(quote!((#tag, #index, #id)));
    }
    let metadata = quote! {
        iroha_schema::Metadata::enum_variants(const { &[#(#entries),*] })
    };
    register(&quote!(Self), metadata, &children)
}

fn explicit_variant_discriminant(
    errors: &mut TokenStream,
    variant: &IntoSchemaVariant,
) -> Option<u32> {
    let expression = variant.discriminant.as_ref()?;
    let syn::Expr::Lit(syn::ExprLit {
        lit: syn::Lit::Int(literal),
        ..
    }) = expression
    else {
        emit_schema_error(
            errors,
            "Norito enum discriminants must be integer literals in 0..=u32::MAX",
        );
        return None;
    };
    if let Ok(value) = literal.base10_parse::<u32>() {
        Some(value)
    } else {
        emit_schema_error(
            errors,
            "Norito enum discriminants must be integer literals in 0..=u32::MAX",
        );
        None
    }
}

/// Resolve the same canonical `u32` indices used by the Norito codec derives.
fn enum_variant_indices(errors: &mut TokenStream, variants: &[IntoSchemaVariant]) -> Vec<u32> {
    let mut next_rust_discriminant = Some(0_u32);
    let mut assigned = std::collections::BTreeMap::<u32, &syn::Ident>::new();
    let mut indices = Vec::with_capacity(variants.len());
    for variant in variants {
        let has_explicit = variant.discriminant.is_some();
        let explicit = explicit_variant_discriminant(errors, variant);
        let rust_discriminant = if has_explicit {
            explicit.unwrap_or_default()
        } else if let Some(discriminant) = next_rust_discriminant {
            discriminant
        } else {
            emit_schema_error(errors, "implicit Norito enum discriminant exceeds u32::MAX");
            0
        };
        next_rust_discriminant = rust_discriminant.checked_add(1);
        if let (Some(explicit), Some(codec_index)) = (explicit, variant.codec_attrs.index)
            && explicit != codec_index
        {
            emit_schema_error(
                errors,
                format_args!(
                    "`#[codec(index = {codec_index})]` must match explicit Rust discriminant {explicit}"
                ),
            );
        }
        let index = variant.codec_attrs.index.unwrap_or(rust_discriminant);
        if let Some(first) = assigned.insert(index, &variant.ident) {
            emit_schema_error(
                errors,
                format_args!(
                    "duplicate Norito enum index {index}; first assigned to variant `{first}`"
                ),
            );
        }
        indices.push(index);
    }
    indices
}

#[cfg(test)]
mod tests {
    use super::*;
    use syn::parse_quote;
    #[test]
    fn invalid_bound_override_emits_a_diagnostic_and_keeps_original_bounds() {
        let original: syn::WhereClause = parse_quote!(where T: Clone);
        let replacement: syn::WhereClause = parse_quote!(where T: Copy);
        let mut errors = TokenStream::new();
        for (bounds, expected) in [
            (None, &original),
            (Some("T: Copy".to_owned()), &replacement),
        ] {
            assert_eq!(
                override_where_clause(&mut errors, Some(&original), bounds.as_deref()).as_ref(),
                Some(expected)
            );
            assert!(errors.is_empty());
        }
        let invalid = "T: [".to_owned();
        let expected = syn::parse_str::<syn::WhereClause>(&format!("where {invalid}"))
            .unwrap_err()
            .into_compile_error();
        assert_eq!(
            override_where_clause(&mut errors, Some(&original), Some(&invalid)),
            Some(original)
        );
        assert_eq!(errors.to_string(), expected.to_string());
    }

    #[test]
    fn multiple_schema_diagnostics_keep_their_order() {
        let mut errors = TokenStream::new();
        emit_schema_error(&mut errors, "first");
        emit_schema_error(&mut errors, format_args!("second {}", 2));
        let expected = quote! {
            ::core::compile_error! { "first" }
            ::core::compile_error! { "second 2" }
        };
        assert_eq!(errors.to_string(), expected.to_string());
    }

    #[test]
    fn concrete_schema_names_use_the_identifier_verbatim() {
        let declaration: syn::DeriveInput = parse_quote!(
            struct r#type;
        );
        for is_type_id in [false, true] {
            let body = trait_body(&declaration.ident, &declaration.generics, is_type_id);
            let call: syn::ExprCall = syn::parse2(body).unwrap();
            assert_eq!(call.args.first(), Some(&parse_quote!("r#type")));
        }
    }
    #[test]
    fn composite_variant_codegen_uses_the_resolved_discriminant() {
        let declaration = parse_quote! {
            enum Report<T> {
                #[codec(index = 17)]
                Pair(T, u32),
                Named { value: T, reason: u8 },
                #[codec(skip)]
                Skipped(T, T),
            }
        };
        let input = IntoSchemaInput::from_derive_input(&declaration).unwrap();
        let mut errors = TokenStream::new();
        let generated = impl_into_schema(&mut errors, &input);
        syn::parse2::<syn::File>(generated.clone()).expect("valid generated implementations");
        let text = generated.to_string();
        assert!(text.contains("EnumPayload < 17u32 >"), "{text}");
        assert!(text.contains("EnumPayload < 1u32 >"), "{text}");
        assert!(!text.contains("EnumPayload < 2u32 >"), "{text}");
        assert!(text.contains("Metadata :: Tuple"), "{text}");
        assert!(text.contains("Metadata :: named_fields"), "{text}");
    }
    #[test]
    fn shared_container_flags_are_accepted() {
        let attrs = vec![parse_quote!(
            #[norito(no_fast_from_json, reuse_archived, decode_from_slice, validate = "Self::checked")]
        )];
        NoritoContainerAttrs::from_attributes(&attrs).expect("known shared flags should parse");
    }
    #[test]
    fn prepared_field_decode_flag_is_checked_without_changing_schema_attributes() {
        let attrs =
            NoritoContainerAttrs::from_attributes(&[parse_quote!(#[norito(decode_fields)])])
                .unwrap();
        assert!(attrs.rename_all.is_none());
        assert!(attrs.tag.is_none());
        assert!(attrs.content.is_none());
        for (attr, expected) in [
            (
                parse_quote!(#[norito(decode_fields, decode_fields)]),
                "duplicate decode_fields attribute",
            ),
            (
                parse_quote!(#[norito(decode_fields = true)]),
                "decode_fields does not take a value",
            ),
            (
                parse_quote!(#[norito(decode_fields(true))]),
                "decode_fields does not take a value",
            ),
        ] {
            let error = NoritoContainerAttrs::from_attributes(&[attr]).unwrap_err();
            assert!(error.to_string().contains(expected), "{error}");
        }
    }
    #[test]
    fn field_decode_flag_preserves_schema_and_rejects_malformed_flags() {
        let plain: syn::DeriveInput = parse_quote! { struct Record { value: u64 } };
        let flagged: syn::DeriveInput = parse_quote! {
            #[norito(decode_fields)]
            struct Record { value: u64 }
        };
        let generated = |declaration: &syn::DeriveInput| {
            let input = IntoSchemaInput::from_derive_input(declaration).unwrap();
            let mut errors = TokenStream::new();
            impl_into_schema(&mut errors, &input).to_string()
        };
        assert_eq!(generated(&plain), generated(&flagged));
        for (attr, expected) in [
            (
                parse_quote!(#[norito(decode_fields, decode_fields)]),
                "duplicate decode_fields attribute",
            ),
            (
                parse_quote!(#[norito(decode_fields = true)]),
                "decode_fields does not take a value",
            ),
            (
                parse_quote!(#[norito(decode_fields())]),
                "decode_fields does not take a value",
            ),
        ] {
            let error = NoritoContainerAttrs::from_attributes(&[attr]).unwrap_err();
            assert!(error.to_string().contains(expected), "{error}");
        }
    }
    #[test]
    fn binary_validation_paths_are_checked_without_changing_schema_attributes() {
        let valid = vec![parse_quote!(#[norito(validate = "Self::checked")])];
        let attrs = NoritoContainerAttrs::from_attributes(&valid).unwrap();
        assert!(attrs.rename_all.is_none());
        assert!(attrs.tag.is_none());
        assert!(attrs.content.is_none());
        for (attr, expected) in [
            (
                parse_quote!(#[norito(validate = "Self::first", validate = "Self::second")]),
                "duplicate `validate` attribute",
            ),
            (parse_quote!(#[norito(validate)]), "expected `=`"),
            (
                parse_quote!(#[norito(validate = 1)]),
                "expected string literal",
            ),
            (parse_quote!(#[norito(validate = "")]), "invalid path ``"),
            (
                parse_quote!(#[norito(validate = "Self::checked()")]),
                "invalid path `Self::checked()`",
            ),
        ] {
            let error = NoritoContainerAttrs::from_attributes(&[attr]).unwrap_err();
            assert!(error.to_string().contains(expected), "{error}");
        }
    }
    #[test]
    fn unknown_container_meta_is_rejected() {
        let attrs = vec![parse_quote!(#[norito(transparent)])];
        let error =
            NoritoContainerAttrs::from_attributes(&attrs).expect_err("unknown meta must reject");
        assert!(
            error
                .to_string()
                .contains("unknown `norito` container attribute")
        );
    }
    #[test]
    fn unknown_variant_and_field_meta_are_rejected() {
        let variant: syn::Variant = parse_quote! {
            #[norito(other)]
            Unknown
        };
        let variant_error =
            variant_rename(&variant.attrs).expect_err("unknown variant key must reject");
        assert!(
            variant_error
                .to_string()
                .contains("unknown `norito` variant attribute")
        );
        let field: syn::Field = parse_quote! {
            #[norito(transparant)]
            value: u32
        };
        let field_error = field_rename(&field.attrs).expect_err("unknown field key must reject");
        assert!(
            field_error
                .to_string()
                .contains("unknown `norito` field attribute")
        );
    }
    #[test]
    fn retired_needs_size_field_meta_is_rejected() {
        let field: syn::Field = parse_quote! {
            #[norito(needs_size)]
            value: u32
        };
        let error = field_rename(&field.attrs).expect_err("retired packed-layout hint must reject");
        assert!(
            error
                .to_string()
                .contains("unknown `norito` field attribute")
        );
    }
    #[test]
    fn bounded_field_helper_is_accepted_and_validated() {
        let field: syn::Field = parse_quote! {
            #[norito(
                with = "helpers",
                bounded_with = "helpers::serialize_bounded"
            )]
            value: u32
        };
        field_rename(&field.attrs)
            .expect("schema parsing must accept Norito's bounded writer helper");
        let duplicate: syn::Field = parse_quote! {
            #[norito(bounded_with = "helpers::first", bounded_with = "helpers::second")]
            value: u32
        };
        let error =
            field_rename(&duplicate.attrs).expect_err("duplicate bounded helper must reject");
        assert!(
            error
                .to_string()
                .contains("duplicate `bounded_with` attribute")
        );
    }
    #[test]
    fn combined_json_field_helper_is_accepted_and_exclusive() {
        let field: syn::Field = parse_quote! {
            #[norito(json = "helpers::checked")]
            value: u32
        };
        field_rename(&field.attrs)
            .expect("schema parsing must accept Norito's combined JSON helper");
        let exclusive_cases: [syn::Field; 2] = [
            parse_quote! {
                #[norito(json = "helpers::checked", with = "helpers")]
                value: u32
            },
            parse_quote! {
                #[norito(bounded_with = "helpers::bounded", json = "helpers::checked")]
                value: u32
            },
        ];
        for field in exclusive_cases {
            let error =
                field_rename(&field.attrs).expect_err("combined JSON helper must remain exclusive");
            assert!(
                error
                    .to_string()
                    .contains("`json` cannot be combined with `with` or `bounded_with`")
            );
        }
    }
    #[test]
    fn malformed_and_duplicate_shared_meta_are_rejected() {
        let malformed_field: syn::Field = parse_quote! {
            #[norito(with = "bad::")]
            value: u32
        };
        field_rename(&malformed_field.attrs).expect_err("malformed helper path must reject");
        let attrs = vec![parse_quote!(
            #[norito(reuse_archived, reuse_archived)]
        )];
        let error = NoritoContainerAttrs::from_attributes(&attrs)
            .expect_err("duplicate shared flag must reject");
        assert!(
            error
                .to_string()
                .contains("duplicate reuse_archived attribute")
        );
    }
    #[test]
    fn required_json_field_marker_is_accepted_and_validated() {
        let field: syn::Field = parse_quote! {
            #[norito(required)]
            value: Option<u32>
        };
        field_rename(&field.attrs).expect("schema derive accepts the JSON-only required marker");
        let duplicate: syn::Field = parse_quote! {
            #[norito(required, required)]
            value: Option<u32>
        };
        let error =
            field_rename(&duplicate.attrs).expect_err("duplicate required marker must reject");
        assert!(error.to_string().contains("duplicate `required` attribute"));
    }
}
