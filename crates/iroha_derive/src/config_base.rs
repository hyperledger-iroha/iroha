//! Derive macros for `iroha_config_base`.
//!
//! `ReadConfig` reads named struct fields from environment variables, defaults,
//! or nested namespaces. Supported field attributes are:
//!
//! - `env = "VAR"` to read from an environment variable.
//! - `default` or `default = "expr"` to provide a fallback.
//! - `nested` to read a nested struct under the field-name namespace.

use iroha_derive_primitives::Emitter;
use manyhow::emit;
use proc_macro2::TokenStream;
use quote::quote;

/// Derive `iroha_config_base::read::ReadConfig`.
///
/// ```text
/// use iroha_derive::ReadConfig;
///
/// #[derive(ReadConfig)]
/// struct Config {
///     #[config(default, env = "FOO")]
///     foo: bool,
///     #[config(nested)]
///     nested: Nested,
/// }
///
/// #[derive(ReadConfig)]
/// struct Nested {
///     #[config(default = "42")]
///     foo: u64,
/// }
/// ```
///
/// Supported field shapes for parameters are `T`, `WithOrigin<T>`,
/// `Option<T>`, and `Option<WithOrigin<T>>`. The macro recognizes bare wrapper
/// names as well as `std::option::Option`, `core::option::Option`, and
/// `iroha_config_base::WithOrigin`.
pub fn derive_read_config_impl(input: TokenStream) -> TokenStream {
    let mut emitter = Emitter::new();
    let Some(input): Option<syn::DeriveInput> = emitter.handle(syn::parse2(input)) else {
        return emitter.finish_token_stream();
    };
    let syn::DeriveInput {
        attrs,
        ident,
        generics,
        data,
        ..
    } = input;
    for attr in attrs {
        if attr.path().is_ident("config") {
            emit!(
                emitter,
                attr,
                "struct-level `#[config]` attributes are not supported"
            );
        }
    }
    if let Some(parameter) = generics.params.first() {
        emit!(
            emitter,
            parameter,
            "[derive(ReadConfig)]: generics are not supported"
        );
    } else if let Some(where_clause) = generics.where_clause {
        emit!(
            emitter,
            where_clause,
            "[derive(ReadConfig)]: generics are not supported"
        );
    }
    let syn::Data::Struct(syn::DataStruct {
        fields: syn::Fields::Named(fields),
        ..
    }) = data
    else {
        emit!(
            emitter,
            ident,
            "[derive(ReadConfig)]: expected a struct with named fields"
        );
        return emitter.finish_token_stream();
    };

    let mut reads = TokenStream::new();
    let mut unwraps = TokenStream::new();
    for (index, field) in fields.named.iter().enumerate() {
        if let Some((read, unwrap)) = field::expand(field, index, &mut emitter) {
            reads.extend(read);
            unwraps.extend(unwrap);
        }
    }
    // Report every invalid field without generating a partial implementation.
    let errors = emitter.finish_token_stream();
    if !errors.is_empty() {
        return errors;
    }
    quote! {
        impl ::iroha_config_base::read::ReadConfig for #ident {
            fn read(
                __reader: &mut ::iroha_config_base::read::ConfigReader
            ) -> ::iroha_config_base::read::FinalWrap<Self> {
                #reads
                ::iroha_config_base::read::FinalWrap::value_fn(|| Self {
                    #unwraps
                })
            }
        }
    }
}

mod field {
    use iroha_derive_primitives::Emitter;
    use manyhow::emit;
    use proc_macro2::{Span, TokenStream};
    use quote::{format_ident, quote};
    use syn::{Ident, Token, parse::ParseStream, spanned::Spanned as _};

    fn parse_config_attrs(attrs: &[syn::Attribute]) -> syn::Result<ConfigAttrs> {
        let mut config = attrs.iter().filter(|attr| attr.path().is_ident("config"));
        let Some(attr) = config.next() else {
            return Ok(ConfigAttrs::default());
        };
        let mut duplicates =
            config.map(|attr| syn::Error::new(attr.span(), "only one #[config(...)] is allowed"));
        if let Some(mut error) = duplicates.next() {
            error.extend(duplicates);
            return Err(error);
        }
        if !matches!(&attr.meta, syn::Meta::List(_)) {
            return Err(syn::Error::new(attr.span(), "expected #[config(...)]"));
        }
        attr.parse_args()
    }

    pub(super) fn expand(
        field: &syn::Field,
        index: usize,
        emitter: &mut Emitter,
    ) -> Option<(TokenStream, TokenStream)> {
        let Some(ident) = &field.ident else {
            emit!(
                emitter,
                field,
                "[derive(ReadConfig)]: expected a named field"
            );
            return None;
        };
        let attrs = emitter.handle(parse_config_attrs(&field.attrs))?;
        let binding = format_ident!("__iroha_config_field_{index}", span = ident.span());
        let read = if attrs.nested.is_some() {
            quote!(__reader.read_nested(stringify!(#ident)))
        } else {
            let shape = ParameterTypeShape::analyze(&field.ty);
            let env = attrs.env.map(|variable| quote!(.env(#variable)));
            let evaluation = match (shape.option, attrs.default) {
                (false, None) => quote!(.value_required()),
                (false, Some(AttrDefault::Value(expression))) => {
                    quote!(.value_or_else(|| #expression))
                }
                (false, Some(AttrDefault::Flag)) => quote!(.value_or_default()),
                (true, None) => quote!(.value_optional()),
                (true, Some(_)) => {
                    emit!(
                        emitter,
                        ident,
                        "parameter of type `Option<..>` conflicts with `config(default)` attribute"
                    );
                    return None;
                }
            };
            let finish = if shape.with_origin {
                quote!(.finish_with_origin())
            } else {
                quote!(.finish())
            };
            quote!(__reader.read_parameter([stringify!(#ident)]) #env #evaluation #finish)
        };
        Some((
            quote!(let #binding = #read;),
            quote!(#ident: #binding.unwrap(),),
        ))
    }

    #[derive(Default)]
    struct ConfigAttrs {
        default: Option<AttrDefault>,
        env: Option<syn::LitStr>,
        nested: Option<Span>,
    }

    enum AttrDefault {
        Flag,
        Value(Box<syn::Expr>),
    }

    impl syn::parse::Parse for ConfigAttrs {
        fn parse(input: ParseStream) -> syn::Result<Self> {
            fn reject_duplicate<T>(
                target: &mut Option<T>,
                span: Span,
                value: T,
            ) -> syn::Result<()> {
                if target.is_some() {
                    Err(syn::Error::new(span, "duplicate attribute"))
                } else {
                    *target = Some(value);
                    Ok(())
                }
            }

            fn parse_lit_str(input: ParseStream) -> syn::Result<syn::LitStr> {
                input.parse().map_err(|_| {
                    syn::Error::new(input.span(), r#"expected a string literal, e.g. "...""#)
                })
            }

            let mut attrs = Self::default();
            while !input.is_empty() {
                const EXPECTED: &str = "unexpected token; expected `default`, `env`, or `nested`";
                let ident: Ident = input
                    .parse()
                    .map_err(|_| syn::Error::new(input.span(), EXPECTED))?;
                let span = ident.span();

                if ident == "default" {
                    let value = if input.peek(Token![=]) {
                        input.parse::<Token![=]>()?;
                        let literal = parse_lit_str(input)?;
                        let expression = literal.parse().map_err(|error| {
                            syn::Error::new(
                                literal.span(),
                                format!(r#"expected a valid expression within `default = "<expr>"`, but couldn't parse it: {error}"#),
                            )
                        })?;
                        AttrDefault::Value(Box::new(expression))
                    } else {
                        AttrDefault::Flag
                    };
                    reject_duplicate(&mut attrs.default, span, value)?;
                } else if ident == "env" {
                    if !input.peek(Token![=]) {
                        return Err(syn::Error::new(
                            span,
                            r#"expected `env` to be set as `env = "VARIABLE_NAME"`"#,
                        ));
                    }
                    input.parse::<Token![=]>()?;
                    let value = parse_lit_str(input)?;
                    reject_duplicate(&mut attrs.env, span, value)?;
                } else if ident == "nested" {
                    reject_duplicate(&mut attrs.nested, span, span)?;
                } else {
                    return Err(syn::Error::new(span, EXPECTED));
                }

                if input.is_empty() {
                    break;
                }
                input.parse::<Token![,]>()?;
            }

            if let Some(span) = attrs.nested
                && (attrs.default.is_some() || attrs.env.is_some())
            {
                return Err(syn::Error::new(
                    span,
                    "attributes conflict: `nested` cannot be set with `default` or `env`",
                ));
            }
            Ok(attrs)
        }
    }

    #[derive(Debug, PartialEq)]
    struct ParameterTypeShape {
        option: bool,
        with_origin: bool,
    }

    impl ParameterTypeShape {
        fn analyze(ty: &syn::Type) -> Self {
            fn single_type_argument<'a>(
                ty: &'a syn::Type,
                paths: &[&[&str]],
            ) -> Option<&'a syn::Type> {
                let syn::Type::Path(type_path) = ty else {
                    return None;
                };
                let segments = &type_path.path.segments;
                if type_path.qself.is_some()
                    || !paths.iter().any(|path| {
                        segments.len() == path.len()
                            && segments
                                .iter()
                                .zip(*path)
                                .all(|(segment, name)| segment.ident == *name)
                    })
                {
                    return None;
                }
                let segment = segments.last()?;
                let syn::PathArguments::AngleBracketed(arguments) = &segment.arguments else {
                    return None;
                };
                let mut arguments = arguments.args.iter();
                let syn::GenericArgument::Type(inner) = arguments.next()? else {
                    return None;
                };
                arguments.next().is_none().then_some(inner)
            }

            let optional_inner = single_type_argument(
                ty,
                &[
                    &["Option"],
                    &["std", "option", "Option"],
                    &["core", "option", "Option"],
                ],
            );
            Self {
                option: optional_inner.is_some(),
                with_origin: single_type_argument(
                    optional_inner.unwrap_or(ty),
                    &[&["WithOrigin"], &["iroha_config_base", "WithOrigin"]],
                )
                .is_some(),
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use expect_test::expect;

        #[test]
        fn parses_defaults_and_environment() {
            let flag: ConfigAttrs = syn::parse_quote!(default);
            assert!(matches!(flag.default, Some(AttrDefault::Flag)));

            let expression: ConfigAttrs = syn::parse_quote!(default = "42 + 411");
            assert!(matches!(expression.default, Some(AttrDefault::Value(_))));

            let environment: ConfigAttrs = syn::parse_quote!(default, env = "$!@#");
            assert!(matches!(environment.default, Some(AttrDefault::Flag)));
            assert_eq!(
                environment.env.as_ref().map(syn::LitStr::value),
                Some("$!@#".to_owned())
            );
        }

        #[test]
        fn parses_nested() {
            let attrs: ConfigAttrs = syn::parse_quote!(nested);
            assert!(attrs.nested.is_some());
            assert!(attrs.default.is_none());
            assert!(attrs.env.is_none());
        }

        #[test]
        fn rejects_conflicts_duplicates_and_unknown_attributes() {
            for tokens in [
                quote::quote!(nested, default),
                quote::quote!(default, default),
                quote::quote!(env),
                quote::quote!(key = "legacy"),
            ] {
                assert!(syn::parse2::<ConfigAttrs>(tokens).is_err());
            }
        }

        #[test]
        fn determines_only_supported_shapes() {
            macro_rules! case {
                ($input:ty, $option:literal, $with_origin:literal) => {
                    let ty: syn::Type = syn::parse_quote!($input);
                    assert_eq!(
                        ParameterTypeShape::analyze(&ty),
                        ParameterTypeShape {
                            option: $option,
                            with_origin: $with_origin,
                        }
                    );
                };
            }

            case!(Something, false, false);
            case!(Option<Something>, true, false);
            case!(Option<WithOrigin<Something>>, true, true);
            case!(WithOrigin<Something>, false, true);
            case!(WithOrigin<Option<Something>>, false, true);
            case!(Option<Option<WithOrigin<Something>>>, true, false);
            case!(Option<First, Second>, false, false);
            case!(Option<WithOrigin<'a>>, true, false);
            case!(<Something as Trait>::Option<Something>, false, false);
            case!(std::option::Option<WithOrigin<Something>>, true, true);
            case!(
                core::option::Option<iroha_config_base::WithOrigin<Something>>,
                true,
                true
            );
            case!(
                whatever::Option<whatever::WithOrigin<Something>>,
                false,
                false
            );
        }

        #[test]
        fn rejects_duplicate_config_attributes() {
            let field: syn::Field = syn::parse_quote! {
                #[config(default)]
                #[config(env = "VALUE")]
                value: u64
            };
            assert!(parse_config_attrs(&field.attrs).is_err());
        }

        fn read_at(index: usize, field: syn::Field) -> String {
            let mut emitter = Emitter::new();
            let expanded = expand(&field, index, &mut emitter);
            assert!(emitter.finish_token_stream().is_empty());
            expanded.unwrap().0.to_string()
        }

        #[test]
        fn entry_with_environment_reading() {
            let actual = read_at(
                2,
                syn::parse_quote!(#[config(env = "TEST_ENV")] test: String),
            );
            expect![[r#"let __iroha_config_field_2 = __reader . read_parameter ([stringify ! (test)]) . env ("TEST_ENV") . value_required () . finish () ;"#]].assert_eq(&actual);
        }

        #[test]
        fn nested_entry_uses_field_name() {
            let actual = read_at(3, syn::parse_quote!(#[config(nested)] service: Service));
            expect![[
                r"let __iroha_config_field_3 = __reader . read_nested (stringify ! (service)) ;"
            ]]
            .assert_eq(&actual);
        }

        #[test]
        fn optional_entry_uses_field_name() {
            let actual = read_at(4, syn::parse_quote!(test: Option<u64>));
            expect![[r"let __iroha_config_field_4 = __reader . read_parameter ([stringify ! (test)]) . value_optional () . finish () ;"]].assert_eq(&actual);
        }

        #[test]
        fn errors_from_different_fields_suppress_the_entire_impl() {
            let output = super::super::derive_read_config_impl(quote! {
                struct Config {
                    valid: bool,
                    #[config(default)]
                    invalid: Option<u32>,
                    #[config(default)]
                    #[config(env = "FIRST")]
                    #[config(env = "SECOND")]
                    duplicate: String,
                }
            })
            .to_string();
            assert_eq!(output.matches("compile_error").count(), 3);
            assert_eq!(
                output.matches("only one #[config(...)] is allowed").count(),
                2
            );
            assert!(output.contains("conflicts with `config(default)`"));
            assert!(!output.contains("impl"));
        }
    }
}
