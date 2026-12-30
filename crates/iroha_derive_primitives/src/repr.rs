//! Parsing utilities for `#[repr(...)]` attributes shared across derive crates.
use darling::{FromAttributes, error::Accumulator, util::SpannedValue};
use proc_macro2::Delimiter;
use syn::{
    Attribute, Meta, Token,
    parse::{Parse, ParseStream},
    punctuated::Punctuated,
    spanned::Spanned as _,
};
// One spelling table defines the enum, formatter and both string conversion traits.
macro_rules! repr_primitives {
    ($($(#[$meta:meta])* $variant:ident => $spelling:literal),* $(,)?) => {
        /// Primitive types accepted by `#[repr(..)]`.
        #[derive(Debug, Copy, Clone, Eq, PartialEq)]
        pub enum ReprPrimitive {
            $($(#[$meta])* $variant),*
        }

        impl std::fmt::Display for ReprPrimitive {
            fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                let spelling = match self {
                    $(Self::$variant => $spelling),*
                };
                std::fmt::Display::fmt(spelling, formatter)
            }
        }

        impl std::str::FromStr for ReprPrimitive {
            type Err = ParseReprPrimitiveError;

            fn from_str(value: &str) -> Result<Self, Self::Err> {
                match value {
                    $($spelling => Ok(Self::$variant)),*,
                    _ => Err(ParseReprPrimitiveError),
                }
            }
        }

        impl TryFrom<&str> for ReprPrimitive {
            type Error = ParseReprPrimitiveError;

            fn try_from(value: &str) -> Result<Self, Self::Error> {
                value.parse()
            }
        }
    };
}

/// The input is not an exact lowercase primitive spelling accepted by `#[repr(..)]`.
#[derive(Debug, Clone, Copy, Eq, PartialEq, Hash)]
pub struct ParseReprPrimitiveError;

impl std::fmt::Display for ParseReprPrimitiveError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Matching variant not found")
    }
}

impl std::error::Error for ParseReprPrimitiveError {}

repr_primitives! {
    /// `u8`
    U8 => "u8",
    /// `u16`
    U16 => "u16",
    /// `u32`
    U32 => "u32",
    /// `u64`
    U64 => "u64",
    /// `u128`
    U128 => "u128",
    /// `usize`
    Usize => "usize",
    /// `i8`
    I8 => "i8",
    /// `i16`
    I16 => "i16",
    /// `i32`
    I32 => "i32",
    /// `i64`
    I64 => "i64",
    /// `i128`
    I128 => "i128",
    /// `isize`
    Isize => "isize",
}
/// Kinds accepted by `#[repr(..)]`.
#[derive(Debug, Copy, Clone, Eq, PartialEq)]
pub enum ReprKind {
    /// `repr(C)`
    C,
    /// `repr(transparent)`
    Transparent,
    /// `repr(<primitive>)`
    Primitive(ReprPrimitive),
}
/// Alignment specifiers accepted by `#[repr(..)]`.
#[derive(Debug, Copy, Clone, Eq, PartialEq)]
pub enum ReprAlignment {
    /// `repr(packed)`
    Packed,
    /// `repr(align(N))`
    Aligned(u32),
}
enum ReprToken {
    Kind(SpannedValue<ReprKind>),
    Alignment(SpannedValue<ReprAlignment>),
}

impl Parse for ReprToken {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        input.step(|cursor| {
            let Some((ident, mut rest)) = cursor.ident() else {
                return Err(cursor.error("Expected repr kind"));
            };
            let span = ident.span();
            let token = match ident.to_string().as_str() {
                "C" => Self::Kind(SpannedValue::new(ReprKind::C, span)),
                "transparent" => Self::Kind(SpannedValue::new(ReprKind::Transparent, span)),
                "packed" => Self::Alignment(SpannedValue::new(ReprAlignment::Packed, span)),
                "align" => {
                    let Some((inner, group, next)) = rest.group(Delimiter::Parenthesis) else {
                        return Err(cursor.error(
                            "Expected a number inside `repr(align(<number>))`, found `repr(align)`",
                        ));
                    };
                    rest = next;
                    let number = syn::parse2::<syn::LitInt>(inner.token_stream())?;
                    let span = span.join(group.span()).unwrap_or(span);
                    Self::Alignment(SpannedValue::new(
                        ReprAlignment::Aligned(number.base10_parse()?),
                        span,
                    ))
                }
                name => {
                    let primitive = name
                        .parse()
                        .map_err(|_| cursor.error("Unrecognized repr kind"))?;
                    Self::Kind(SpannedValue::new(ReprKind::Primitive(primitive), span))
                }
            };
            Ok((token, rest))
        })
    }
}

/// Parsed representation of a `#[repr(..)]` attribute.
#[derive(Debug, Default, Clone, Copy)]
pub struct Repr {
    /// Repr kind (None means `repr(Rust)`).
    pub kind: Option<SpannedValue<ReprKind>>,
    /// Repr alignment.
    pub alignment: Option<SpannedValue<ReprAlignment>>,
}
impl FromAttributes for Repr {
    fn from_attributes(attrs: &[Attribute]) -> darling::Result<Self> {
        let mut result = Repr::default();
        let mut accumulator = Accumulator::default();
        for attr in attrs.iter().filter(|attr| attr.path().is_ident("repr")) {
            let Meta::List(list) = &attr.meta else {
                accumulator.push(
                    darling::Error::custom("Unsupported repr shape, expected parenthesized list")
                        .with_span(attr),
                );
                continue;
            };
            // A malformed list contributes no partial specifiers to later attributes.
            let parsed = list.parse_args_with(Punctuated::<ReprToken, Token![,]>::parse_terminated);
            let Some(tokens) = accumulator.handle(parsed.map_err(Into::into)) else {
                continue;
            };
            for token in tokens {
                let duplicate = match token {
                    ReprToken::Kind(kind) => result
                        .kind
                        .replace(kind)
                        .map(|_| ("Duplicate repr kind", kind.span())),
                    ReprToken::Alignment(alignment) => result
                        .alignment
                        .replace(alignment)
                        .map(|_| ("Duplicate repr alignment", alignment.span())),
                };
                if let Some((message, span)) = duplicate {
                    accumulator.push(darling::Error::custom(message).with_span(&span));
                }
            }
        }
        accumulator.finish_with(result)
    }
}
#[cfg(test)]
mod tests {
    use super::{ParseReprPrimitiveError, Repr, ReprAlignment, ReprKind, ReprPrimitive};
    use darling::FromAttributes as _;
    use proc_macro2::TokenStream;
    use quote::quote;
    use syn::parse::Parser;

    #[test]
    fn primitive_spellings_round_trip_and_preserve_discriminants() {
        for (index, (primitive, spelling)) in [
            (ReprPrimitive::U8, "u8"),
            (ReprPrimitive::U16, "u16"),
            (ReprPrimitive::U32, "u32"),
            (ReprPrimitive::U64, "u64"),
            (ReprPrimitive::U128, "u128"),
            (ReprPrimitive::Usize, "usize"),
            (ReprPrimitive::I8, "i8"),
            (ReprPrimitive::I16, "i16"),
            (ReprPrimitive::I32, "i32"),
            (ReprPrimitive::I64, "i64"),
            (ReprPrimitive::I128, "i128"),
            (ReprPrimitive::Isize, "isize"),
        ]
        .into_iter()
        .enumerate()
        {
            assert_eq!(primitive as usize, index);
            assert_eq!(primitive.to_string(), spelling);
            assert_eq!(spelling.parse::<ReprPrimitive>(), Ok(primitive));
            assert_eq!(ReprPrimitive::try_from(spelling), Ok(primitive));
            assert_eq!(format!("{primitive:>6.2}"), format!("{spelling:>6.2}"));
            assert_eq!(format!("{primitive:*^8}"), format!("{spelling:*^8}"));
        }
    }

    #[test]
    fn primitive_parser_rejects_noncanonical_and_unknown_spellings() {
        for value in [
            "", "U8", "Usize", "u8 ", " u8", "u08", "u256", "i256", "f32", "C", "Ｕ８", "u8\0",
        ] {
            assert_eq!(
                value.parse::<ReprPrimitive>(),
                Err(ParseReprPrimitiveError),
                "{value:?}"
            );
            assert_eq!(
                ReprPrimitive::try_from(value),
                Err(ParseReprPrimitiveError),
                "{value:?}"
            );
        }
        assert_eq!(
            ParseReprPrimitiveError.to_string(),
            "Matching variant not found"
        );
        assert!(std::error::Error::source(&ParseReprPrimitiveError).is_none());
    }
    fn parse_repr(tokens: TokenStream) -> darling::Result<Repr> {
        let attrs = syn::Attribute::parse_outer.parse2(tokens).unwrap();
        Repr::from_attributes(&attrs)
    }
    fn assert_repr(tokens: TokenStream, kind: Option<ReprKind>, alignment: Option<ReprAlignment>) {
        let repr = parse_repr(tokens).unwrap();
        assert_eq!(repr.kind.as_deref(), kind.as_ref());
        assert_eq!(repr.alignment.as_deref(), alignment.as_ref());
    }
    #[test]
    fn parse_empty_repr() {
        assert_repr(quote!(#[repr()]), None, None);
    }
    #[test]
    fn parse_repr_c() {
        assert_repr(quote!(#[repr(C)]), Some(ReprKind::C), None);
    }
    #[test]
    fn parse_repr_aligned() {
        assert_repr(
            quote!(#[repr(align(4))]),
            None,
            Some(ReprAlignment::Aligned(4)),
        );
    }
    #[test]
    fn parse_repr_primitive() {
        assert_repr(
            quote!(#[repr(u8)]),
            Some(ReprKind::Primitive(ReprPrimitive::U8)),
            None,
        );
    }
    #[test]
    fn parse_repr_combined() {
        assert_repr(
            quote!(#[repr(C, align(8))]),
            Some(ReprKind::C),
            Some(ReprAlignment::Aligned(8)),
        );
    }
    #[test]
    fn combines_separate_attributes_and_ignores_other_paths() {
        assert_repr(
            quote! {
                #[repr(transparent,)]
                #[other::repr(C)]
                #[repr(packed)]
            },
            Some(ReprKind::Transparent),
            Some(ReprAlignment::Packed),
        );
    }
    #[test]
    fn rejects_entire_malformed_lists_and_reports_later_duplicates_in_order() {
        let errors = parse_repr(quote! {
            #[repr]
            #[repr = "C"]
            #[repr(C, unknown)]
            #[repr(7)]
            #[repr(align)]
            #[repr(u16, packed)]
            #[repr(C, align(4))]
        })
        .unwrap_err()
        .flatten()
        .into_iter()
        .map(|error| error.to_string())
        .collect::<Vec<_>>();
        assert_eq!(
            errors,
            [
                "Unsupported repr shape, expected parenthesized list",
                "Unsupported repr shape, expected parenthesized list",
                "Unrecognized repr kind",
                "Expected repr kind",
                "Expected a number inside `repr(align(<number>))`, found `repr(align)`",
                "Duplicate repr kind",
                "Duplicate repr alignment",
            ]
        );
    }
    #[test]
    fn alignment_requires_one_integer_that_fits_u32() {
        for tokens in [quote!(), quote!(1, 2), quote!("4"), quote!(4294967296)] {
            assert!(parse_repr(quote!(#[repr(align(#tokens))])).is_err());
        }
    }
}
