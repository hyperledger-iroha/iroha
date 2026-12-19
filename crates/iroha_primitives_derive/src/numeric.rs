use manyhow::{Result, error_message};
use num_bigint::BigInt;
use proc_macro2::TokenStream;
use quote::quote;
pub fn numeric_impl(input: TokenStream) -> Result<TokenStream> {
    let lit = input.to_string();
    parse_literal(&lit)?;
    let lit_str = lit.trim();
    Ok(quote! {
        <::iroha_primitives::numeric::Numeric as ::core::str::FromStr>::from_str(#lit_str)
            .expect("invalid numeric literal")
    })
}
fn parse_literal(input: &str) -> Result<()> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err(error_message!("failed to parse numeric: empty literal").into());
    }
    let negative = trimmed.starts_with('-');
    let digits = trimmed.strip_prefix(['+', '-']).unwrap_or(trimmed);
    // Numeric::from_str checks the scale and signed width after stripping
    // insignificant fractional zeroes. Integer zeroes must stay in place.
    let digits = if digits.contains('.') {
        digits.trim_end_matches('0')
    } else {
        digits
    };
    let mut scale = 0u32;
    let mut seen_dot = false;
    let mut mantissa_str = String::new();
    for ch in digits.chars() {
        if ch == '.' {
            if seen_dot {
                return Err(error_message!("failed to parse numeric: multiple dots").into());
            }
            seen_dot = true;
            continue;
        }
        if !ch.is_ascii_digit() {
            return Err(error_message!("failed to parse numeric: invalid character `{ch}`").into());
        }
        mantissa_str.push(ch);
        if seen_dot {
            scale = scale
                .checked_add(1)
                .ok_or_else(|| error_message!("failed to parse numeric: scale overflow"))?;
        }
    }
    if scale > 28 {
        return Err(error_message!("failed to parse numeric: scale too large").into());
    }
    let mut mantissa = BigInt::parse_bytes(mantissa_str.as_bytes(), 10)
        .ok_or_else(|| error_message!("failed to parse numeric: mantissa invalid"))?;
    if negative {
        mantissa = -mantissa;
    }
    // The signed 512-bit domain includes -2^511 but excludes +2^511.
    if mantissa.to_signed_bytes_le().len() > 64 {
        return Err(error_message!("failed to parse numeric: mantissa too large").into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_primitives::numeric::{MAX_DECIMAL_SCALE, MAX_MANTISSA_BITS, Numeric};

    #[test]
    fn literal_validation_matches_numeric_at_signed_boundaries() {
        let limit = BigInt::from(1_u8) << (MAX_MANTISSA_BITS - 1);
        for value in [&limit - 1_u8, -&limit, limit.clone(), -&limit - 1_u8] {
            for text in [value.to_string(), format!("{value}.00")] {
                assert_eq!(
                    parse_literal(&text).is_ok(),
                    text.parse::<Numeric>().is_ok(),
                    "{text}"
                );
            }
        }
    }

    #[test]
    fn literal_validation_uses_canonical_scale_and_a_single_sign() {
        let zeroes = "0".repeat(MAX_DECIMAL_SCALE as usize);
        for text in [
            format!("1.2{zeroes}"),
            format!("0.{zeroes}1"),
            format!("0.{zeroes}0"),
        ] {
            assert_eq!(
                parse_literal(&text).is_ok(),
                text.parse::<Numeric>().is_ok(),
                "{text}"
            );
        }
        for text in ["--1", "++1", "+-1", "-+1"] {
            assert!(parse_literal(text).is_err(), "{text}");
        }
    }
}
