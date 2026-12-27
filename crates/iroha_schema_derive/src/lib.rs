//! Derive schema registrations and stable type names for `iroha_schema`.

mod trait_bounds;

use darling::{FromAttributes, FromDeriveInput, FromField, FromMeta, FromVariant, ast::Style};
use norito_derive_syntax::{ContainerAttr, FieldAttr, VariantAttr, enum_variant_indices};
use proc_macro2::{Span, TokenStream};
use quote::quote;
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
    /// Accepted here and read by `enum_variant_indices`.
    #[darling(rename = "index")]
    _index: Option<u32>,
}

type IntoSchemaData = darling::ast::Data<IntoSchemaVariant, IntoSchemaField>;

struct IntoSchemaInput {
    ident: syn::Ident,
    generics: syn::Generics,
    data: IntoSchemaData,
    /// Wire index of each variant, unless the enum takes the schema of its payload.
    indices: Vec<u32>,
    schema_attrs: SchemaAttributes,
    norito_attrs: ContainerAttr,
}

impl FromDeriveInput for IntoSchemaInput {
    fn from_derive_input(input: &syn::DeriveInput) -> darling::Result<Self> {
        let schema_attrs = SchemaAttributes::from_attributes(&input.attrs)?;
        let indices = match &input.data {
            syn::Data::Enum(data) if schema_attrs.transparent.is_none() => {
                enum_variant_indices(data)?
            }
            _ => Vec::new(),
        };
        Ok(Self {
            ident: input.ident.clone(),
            generics: input.generics.clone(),
            data: IntoSchemaData::try_from(&input.data)?,
            indices,
            schema_attrs,
            norito_attrs: ContainerAttr::parse(&input.attrs)?,
        })
    }
}

#[derive(Debug)]
struct IntoSchemaVariant {
    ident: syn::Ident,
    fields: IntoSchemaFields,
    codec_attrs: CodecAttributes,
    rename: Option<String>,
}

impl FromVariant for IntoSchemaVariant {
    fn from_variant(variant: &syn::Variant) -> darling::Result<Self> {
        Ok(Self {
            ident: variant.ident.clone(),
            fields: IntoSchemaFields::try_from(&variant.fields)?,
            codec_attrs: CodecAttributes::from_attributes(&variant.attrs)?,
            rename: VariantAttr::parse(&variant.attrs)?.rename,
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
        let name = FieldAttr::parse(&field.attrs)?
            .rename
            .or_else(|| field.ident.as_ref().map(ToString::to_string));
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
                IntoSchemaData::Enum(variants) => register_enum(input, variants, &mut payloads),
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
    input: &IntoSchemaInput,
    variants: &[IntoSchemaVariant],
    payloads: &mut Vec<(u32, TokenStream)>,
) -> TokenStream {
    let mut children = Vec::new();
    let mut entries = Vec::new();
    for (variant, &index) in variants.iter().zip(&input.indices) {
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
        let tag = input
            .norito_attrs
            .rename(&variant.ident, variant.rename.as_deref());
        entries.push(quote!((#tag, #index, #id)));
    }
    let metadata = quote! {
        iroha_schema::Metadata::enum_variants(const { &[#(#entries),*] })
    };
    register(&quote!(Self), metadata, &children)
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
    fn codec_and_json_options_do_not_change_the_schema() {
        let plain: syn::DeriveInput = parse_quote! { struct Record { value: Option<u64> } };
        let configured: syn::DeriveInput = parse_quote! {
            #[norito(decode_fields, no_fast_from_json, validate = "Self::checked")]
            struct Record {
                #[norito(required, json = "helpers::checked")]
                value: Option<u64>,
            }
        };
        let generated = |declaration: &syn::DeriveInput| {
            let input = IntoSchemaInput::from_derive_input(declaration).unwrap();
            let mut errors = TokenStream::new();
            impl_into_schema(&mut errors, &input).to_string()
        };
        assert_eq!(generated(&plain), generated(&configured));
    }

    #[test]
    fn invalid_norito_options_are_rejected_on_containers_variants_and_fields() {
        let cases: [(syn::DeriveInput, &str); 5] = [
            (
                parse_quote! { #[norito(schema_name = "unused")] struct Record; },
                "schema_name is unsupported",
            ),
            (
                parse_quote! { enum Choice { #[norito(other)] Only } },
                "unknown `norito` variant attribute",
            ),
            (
                parse_quote! { struct Record { #[norito(needs_size)] value: u32 } },
                "unknown `norito` field attribute",
            ),
            (
                parse_quote! { enum Choice { Only(#[norito(with = "bad::")] u32) } },
                "invalid path `bad::`",
            ),
            (
                parse_quote! { enum Choice { #[codec(index = 1)] First, Second } },
                "duplicate Norito enum index 1; first assigned to variant `First`",
            ),
        ];
        for (declaration, expected) in cases {
            let Err(error) = IntoSchemaInput::from_derive_input(&declaration) else {
                panic!("invalid options must be rejected: {expected}");
            };
            assert!(error.to_string().contains(expected), "{error}");
        }
    }

    #[test]
    fn transparent_enum_ignores_wire_indices() {
        let declaration = parse_quote! {
            #[schema(transparent)]
            enum Wrapper { Only(u32) = 1 << 3 }
        };
        let input = IntoSchemaInput::from_derive_input(&declaration).unwrap();
        assert!(input.indices.is_empty());
    }
}
