//! Resolve the wire index of every enum variant.

use std::collections::BTreeMap;

use syn::{DataEnum, Expr, ExprLit, Ident, Lit, LitInt, Token, Variant, meta::ParseNestedMeta};

/// Resolve the canonical `u32` wire index for every enum variant.
///
/// Rust discriminants participate in the usual implicit increment sequence.
/// `#[codec(index = ...)]` may make an implicit Rust variant's wire index
/// explicit, but it must agree when the Rust discriminant is also explicit.
///
/// # Errors
///
/// Rejects discriminants that are not `u32` literals, conflicting explicit
/// values and indices used by more than one variant.
pub fn enum_variant_indices(data: &DataEnum) -> syn::Result<Vec<u32>> {
    let mut next_rust_discriminant = Some(0_u32);
    let mut assigned = BTreeMap::<u32, &Ident>::new();
    let mut indices = Vec::with_capacity(data.variants.len());

    for variant in &data.variants {
        let explicit = explicit_discriminant(variant)?;
        let rust_discriminant = explicit.or(next_rust_discriminant).ok_or_else(|| {
            syn::Error::new_spanned(
                &variant.ident,
                "implicit Norito enum discriminant exceeds u32::MAX",
            )
        })?;
        next_rust_discriminant = rust_discriminant.checked_add(1);

        let codec_index = codec_index(variant)?;
        if let (Some(explicit), Some(codec_index)) = (explicit, codec_index)
            && explicit != codec_index
        {
            return Err(syn::Error::new_spanned(
                variant,
                format!(
                    "`#[codec(index = {codec_index})]` must match explicit Rust discriminant {explicit}"
                ),
            ));
        }
        let index = codec_index.unwrap_or(rust_discriminant);
        if let Some(first) = assigned.insert(index, &variant.ident) {
            return Err(syn::Error::new_spanned(
                variant,
                format!("duplicate Norito enum index {index}; first assigned to variant `{first}`"),
            ));
        }
        indices.push(index);
    }

    Ok(indices)
}

fn explicit_discriminant(variant: &Variant) -> syn::Result<Option<u32>> {
    let Some((_, expression)) = &variant.discriminant else {
        return Ok(None);
    };
    let value = match expression {
        Expr::Lit(ExprLit {
            lit: Lit::Int(literal),
            ..
        }) => literal.base10_parse().ok(),
        _ => None,
    };
    value.map(Some).ok_or_else(|| {
        syn::Error::new_spanned(
            expression,
            "Norito enum discriminants must be integer literals in 0..=u32::MAX",
        )
    })
}

/// Read `#[codec(index = ...)]`, leaving other `codec` options to their owners.
fn codec_index(variant: &Variant) -> syn::Result<Option<u32>> {
    let mut index = None;
    for attr in &variant.attrs {
        if attr.path().is_ident("codec") {
            attr.parse_nested_meta(|meta| {
                if !meta.path.is_ident("index") {
                    return consume_other_option(&meta);
                }
                if index.is_some() {
                    return Err(meta.error("duplicate `codec(index = ...)` attribute"));
                }
                index = Some(meta.value()?.parse::<LitInt>()?.base10_parse()?);
                Ok(())
            })?;
        }
    }
    Ok(index)
}

fn consume_other_option(meta: &ParseNestedMeta<'_>) -> syn::Result<()> {
    if meta.input.peek(syn::token::Paren) {
        meta.parse_nested_meta(|nested| consume_other_option(&nested))
    } else if meta.input.peek(Token![=]) {
        // Read one value only: a token stream would also swallow the options
        // after the next comma, hiding an `index` among them.
        meta.value()?.parse::<Expr>().map(drop)
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use syn::{Data, DeriveInput, parse_quote};

    use super::*;

    fn indices(input: DeriveInput) -> syn::Result<Vec<u32>> {
        let Data::Enum(data) = input.data else {
            panic!("test input must be an enum");
        };
        enum_variant_indices(&data)
    }

    #[test]
    fn explicit_discriminants_drive_implicit_successors() {
        let input = parse_quote! {
            enum Phase {
                Prepare = 4,
                Commit,
                NewView = 9,
                Recovery,
            }
        };
        assert_eq!(indices(input).expect("valid indices"), [4, 5, 9, 10]);
    }

    #[test]
    fn codec_index_can_override_an_implicit_rust_discriminant() {
        let input = parse_quote! {
            enum Message {
                #[codec(index = 42)]
                First,
                Second,
            }
        };
        assert_eq!(indices(input).expect("valid indices"), [42, 1]);
    }

    #[test]
    fn codec_index_is_found_after_options_of_other_derives() {
        let input = parse_quote! {
            enum Message {
                #[codec(skip, other = "a", nested(deep = 1, flag), index = 7)]
                First,
            }
        };
        assert_eq!(indices(input).expect("valid indices"), [7]);
    }

    #[test]
    fn ambiguous_or_unrepresentable_indices_are_rejected() {
        const NOT_A_LITERAL: &str =
            "Norito enum discriminants must be integer literals in 0..=u32::MAX";
        let cases: [(DeriveInput, &str); 7] = [
            (
                parse_quote! { enum E { #[codec(index = 1)] First, Second } },
                "duplicate Norito enum index 1; first assigned to variant `First`",
            ),
            (
                parse_quote! { enum E { #[codec(index = 2)] Prepare = 1 } },
                "`#[codec(index = 2)]` must match explicit Rust discriminant 1",
            ),
            (
                parse_quote! { enum E { #[codec(index = 1, index = 1)] First } },
                "duplicate `codec(index = ...)` attribute",
            ),
            (parse_quote! { enum E { Prepare = 1 << 2 } }, NOT_A_LITERAL),
            (parse_quote! { enum E { Prepare = -1 } }, NOT_A_LITERAL),
            (
                parse_quote! { enum E { Prepare = 4_294_967_296 } },
                NOT_A_LITERAL,
            ),
            (
                parse_quote! { enum E { Last = 4_294_967_295, After } },
                "implicit Norito enum discriminant exceeds u32::MAX",
            ),
        ];
        for (input, expected) in cases {
            assert_eq!(indices(input).unwrap_err().to_string(), expected);
        }
    }
}
