//! Fallible post-reconstruction validation for binary derives.

use proc_macro2::TokenStream;
use quote::quote;
use syn::{Ident, Path};

pub(super) fn value(hook: Option<&Path>, value: TokenStream) -> TokenStream {
    hook.map_or_else(|| quote!(Ok(#value)), |path| quote!(#path(#value)))
}

pub(super) fn unit_methods(ident: &Ident, hook: Option<&Path>) -> TokenStream {
    let Some(path) = hook else {
        return quote! {
            fn deserialize(_archived: &'de norito::core::Archived<Self>) -> Self {
                Self
            }
        };
    };
    // A fieldless value has an empty payload in every v1 layout; the canonical
    // field boundary rejects trailing bytes.
    quote! {
        fn deserialize(archived: &'de norito::core::Archived<Self>) -> Self {
            match <Self as norito::core::DeserializePayload<'de>>::try_deserialize(archived) {
                Ok(value) => value,
                Err(err) => panic!(
                    concat!("norito: fallible deserialize failed for ", stringify!(#ident), ": {:?}"),
                    err,
                ),
            }
        }
        fn try_deserialize(
            _archived: &'de norito::core::Archived<Self>,
        ) -> ::core::result::Result<Self, norito::core::Error> {
            #path(Self)
        }
    }
}

#[cfg(test)]
mod tests {
    use syn::DeriveInput;

    #[test]
    fn invalid_hook_paths_emit_diagnostics_from_struct_and_enum_generators() {
        for input in [
            syn::parse_quote! {
                #[norito(validate = "Self::checked()")]
                struct Record;
            },
            syn::parse_quote! {
                #[norito(validate = "Self::checked()")]
                enum Record { Unit }
            },
        ] {
            let input: DeriveInput = input;
            let error = crate::expand_deserialize(&input).unwrap_err();
            assert_eq!(
                error.to_string(),
                "invalid path `Self::checked()`: unexpected token"
            );
        }
    }

    #[test]
    fn validation_codegen_covers_every_reconstruction_without_slice_double_calls() {
        for (input, expected_calls) in [
            (
                syn::parse_quote! {
                    #[norito(validate = "Self::checked", decode_from_slice)]
                    struct Record<T> { value: T }
                },
                1,
            ),
            (
                syn::parse_quote! {
                    #[norito(validate = "Self::checked", decode_from_slice)]
                    struct Record<T>(T);
                },
                1,
            ),
            (
                syn::parse_quote! {
                    #[norito(validate = "Self::checked", decode_from_slice)]
                    struct Record<'__norito_slice, T> {
                        marker: ::core::marker::PhantomData<&'__norito_slice ()>,
                        value: T,
                    }
                },
                1,
            ),
            (
                syn::parse_quote! {
                    #[norito(validate = "Self::checked", decode_from_slice)]
                    struct Record;
                },
                1,
            ),
            (
                syn::parse_quote! {
                    #[norito(validate = "Self::checked", decode_from_slice)]
                    enum Record<T> { Unit, Tuple(T), Named { value: T } }
                },
                1,
            ),
        ] {
            let input: DeriveInput = input;
            let tokens = crate::expand_deserialize(&input).expect("valid derive input");
            syn::parse2::<syn::File>(tokens.clone()).expect("valid generated Rust items");
            let source = tokens.to_string();
            assert_eq!(
                source.matches("Self :: checked (").count(),
                expected_calls,
                "{source}"
            );
            assert!(!source.contains("T : norito :: core :: NoritoSerialize"));
        }
    }
}
