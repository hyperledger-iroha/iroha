//! Shared JSON number grammar and conversion. A lexical token borrows its
//! source so the reader can report numbers outside the native numeric range.

use super::{
    Error, JsonDeserialize, JsonObjectKeyOwned, Number, Parser, TapeWalker, Value,
    json_from_value_via_string, pos_from_offset,
};

fn end_of_digits(bytes: &[u8], mut i: usize) -> usize {
    while bytes.get(i).is_some_and(u8::is_ascii_digit) {
        i += 1;
    }
    i
}

fn leading_zero(bytes: &[u8], start: usize) -> bool {
    matches!(bytes.get(start..), Some([b'0', b'0'..=b'9', ..]))
}

fn check_leading_zero(input: &str, start: usize) -> Result<(), Error> {
    if leading_zero(input.as_bytes(), start) {
        return Err(Parser::new(input).err_at(start + 1, Parser::LEADING_ZERO_MSG));
    }
    Ok(())
}

pub(super) enum Syntax {
    LeadingZero,
    Integer,
    Fraction,
    Exponent,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ScanMode {
    Value,
    Token,
}

/// Scan without converting the magnitude. Preflight and the reader can
/// accept numbers outside the native range and need the original offsets.
pub(super) fn scan(
    bytes: &[u8],
    start: usize,
    mode: ScanMode,
) -> Result<(usize, bool), (usize, Syntax)> {
    let integer = start + usize::from(bytes.get(start) == Some(&b'-'));
    if leading_zero(bytes, integer) {
        return Err((integer + 1, Syntax::LeadingZero));
    }
    let integer_end = end_of_digits(bytes, integer);
    // The reader and typed float parser diagnose a malformed suffix first.
    // Values and tape parsing reject a missing integer at its first digit.
    if integer_end == integer && mode == ScanMode::Value {
        return Err((integer, Syntax::Integer));
    }
    let mut end = integer_end;
    if bytes.get(end) == Some(&b'.') {
        let fraction = end + 1;
        end = end_of_digits(bytes, fraction);
        if end == fraction {
            return Err((end, Syntax::Fraction));
        }
    }
    if matches!(bytes.get(end), Some(b'e' | b'E')) {
        end += 1;
        let exponent = end + usize::from(matches!(bytes.get(end), Some(b'+' | b'-')));
        end = end_of_digits(bytes, exponent);
        if end == exponent {
            return Err((end, Syntax::Exponent));
        }
    }
    if integer_end == integer {
        return Err((start, Syntax::Integer));
    }
    Ok((end, end != integer_end))
}

fn scan_text(input: &str, start: usize, mode: ScanMode) -> Result<(&str, bool), Error> {
    let (end, decimal) = scan(input.as_bytes(), start, mode).map_err(|(offset, syntax)| {
        let (byte, line, col) = pos_from_offset(input, offset);
        match syntax {
            Syntax::LeadingZero => Error::WithPos {
                msg: Parser::LEADING_ZERO_MSG,
                byte,
                line,
                col,
            },
            Syntax::Integer => Error::ExpectedDigits { byte, line, col },
            Syntax::Fraction => Error::ExpectedFracDigits { byte, line, col },
            Syntax::Exponent => Error::ExpectedExpDigits { byte, line, col },
        }
    })?;
    Ok((&input[start..end], decimal))
}

pub(super) fn token(input: &str, start: usize) -> Result<&str, Error> {
    scan_text(input, start, ScanMode::Token).map(|(text, _)| text)
}

pub(super) enum Target {
    Value,
    Visitor,
}

/// Parse an exact integer when possible. A signed zero must retain its
/// sign, and integral overflow must never be rounded through a float.
pub(super) fn parse(p: &mut Parser<'_>, target: Target) -> Result<Number, Error> {
    let (text, decimal) = scan_text(p.input(), p.i, ScanMode::Value)?;
    // The complete token has been consumed even on a semantic range error.
    p.i += text.len();
    if decimal || text == "-0" {
        let value = text.parse::<f64>().map_err(|_| match target {
            Target::Value => p.err_at(p.i, "float parse"),
            Target::Visitor => Error::Message("float parse".into()),
        })?;
        return Number::from_f64(value).ok_or_else(|| match target {
            Target::Value => p.err_at(p.i, "NaN/Inf"),
            Target::Visitor => Error::Message("json float out of range".into()),
        });
    }
    if text.starts_with('-') {
        text.parse::<i64>().map(Number::I64)
    } else {
        text.parse::<u64>()
            .map(Number::U64)
            .or_else(|_| text.parse::<u128>().map(Number::U128))
    }
    .map_err(|_| match target {
        Target::Value => p.err_at(p.i, "integer out of range"),
        Target::Visitor => Error::Message("json integer out of range".into()),
    })
}

/// The typed parser reads a prefix. The tape must finish at a value boundary.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Source {
    Parser,
    Tape,
}

pub(super) fn on_tape<T>(
    walker: &mut TapeWalker<'_>,
    parse: impl FnOnce(&mut Parser<'_>, Source) -> Result<T, Error>,
) -> Result<T, Error> {
    walker.skip_ws_raw();
    walker.with_parser(|p| {
        let value = parse(p, Source::Tape)?;
        if !matches!(
            p.peek(),
            None | Some(b' ' | b'\t' | b'\n' | b'\r' | b',' | b']' | b'}')
        ) {
            return Err(p.err_at(p.i, "invalid number"));
        }
        p.skip_ws();
        Ok(value)
    })
}

pub(super) fn float(p: &mut Parser<'_>, source: Source) -> Result<f64, Error> {
    p.skip_ws();
    let text = match source {
        Source::Parser => token(p.input(), p.i)?,
        Source::Tape => {
            if p.eof() {
                let (byte, line, col) = p.pos_meta(p.i.min(p.s.len()));
                return Err(Error::UnexpectedEof { byte, line, col });
            }
            scan_text(p.input(), p.i, ScanMode::Value)?.0
        }
    };
    let value = text
        .parse::<f64>()
        .map_err(|_| p.err_at(p.i, "invalid number"))?;
    if !value.is_finite() {
        return Err(p.err_at(p.i, "non-finite float"));
    }
    p.i += text.len();
    Ok(value)
}

fn require_integer(p: &Parser<'_>, end: usize) -> Result<(), Error> {
    if matches!(p.s.get(end), Some(b'.' | b'e' | b'E')) {
        return Err(p.err_at(end, "expected integer"));
    }
    Ok(())
}

pub(super) fn unsigned(p: &mut Parser<'_>, source: Source) -> Result<u64, Error> {
    p.skip_ws();
    let start = p.i;
    if !p.peek().is_some_and(|b| b.is_ascii_digit()) {
        return Err(match source {
            Source::Parser => p.err_expected_digits(),
            Source::Tape if p.peek() == Some(b'-') => p.err_at(start, "negative not allowed"),
            Source::Tape => {
                let (byte, line, col) = p.pos_meta(start.min(p.s.len()));
                Error::UnexpectedValue { byte, line, col }
            }
        });
    }
    let mut value = 0u64;
    let mut end = start;
    while let Some(&b) = p.s.get(end).filter(|b| b.is_ascii_digit()) {
        value = value
            .checked_mul(10)
            .and_then(|v| v.checked_add(u64::from(b - b'0')))
            .ok_or_else(|| {
                let at = if source == Source::Tape { end } else { start };
                let (byte, line, col) = p.pos_meta(at);
                Error::U64Overflow { byte, line, col }
            })?;
        end += 1;
    }
    // Preserve overflow precedence even for an invalid zero-prefixed value.
    check_leading_zero(p.input(), start)?;
    if source == Source::Tape {
        require_integer(p, end)?;
    }
    p.i = end;
    Ok(value)
}

fn magnitude(p: &Parser<'_>, start: usize, overflow: &'static str) -> Result<(u128, usize), Error> {
    let mut value = 0u128;
    let mut end = start;
    while let Some(&b) = p.s.get(end).filter(|b| b.is_ascii_digit()) {
        value = value
            .checked_mul(10)
            .and_then(|v| v.checked_add(u128::from(b - b'0')))
            .ok_or_else(|| p.err_at(end, overflow))?;
        end += 1;
    }
    Ok((value, end))
}

pub(super) fn unsigned_wide(p: &mut Parser<'_>, source: Source) -> Result<u128, Error> {
    p.skip_ws();
    if p.peek() == Some(b'-') {
        return Err(p.err_at(p.i, "negative not allowed"));
    }
    let (value, end) = magnitude(p, p.i, "u128 overflow")?;
    if p.i == end {
        return Err(p.err_at(end.min(p.s.len()), "expected number"));
    }
    check_leading_zero(p.input(), p.i)?;
    require_integer(p, end)?;
    p.i = end;
    if source == Source::Parser {
        p.skip_ws();
    }
    Ok(value)
}

pub(super) fn signed(p: &mut Parser<'_>, source: Source) -> Result<i64, Error> {
    p.skip_ws();
    let digits = p.i + usize::from(p.peek() == Some(b'-'));
    let end = end_of_digits(p.s, digits);
    if end == digits {
        let (byte, line, col) = p.pos_meta(p.i.min(p.s.len()));
        return Err(match source {
            Source::Tape => Error::UnexpectedValue { byte, line, col },
            Source::Parser if p.eof() => Error::UnexpectedEof { byte, line, col },
            Source::Parser => p.err_at(digits, "expected integer"),
        });
    }
    // On very large magnitudes the tape reports the first overflowing u128
    // digit, before inspecting the suffix. Smaller failures use the token end.
    if source == Source::Tape && end - digits >= super::U128_DECIMAL_DIGITS {
        magnitude(p, digits, "i64 overflow")?;
    }
    check_leading_zero(p.input(), digits)?;
    require_integer(p, end)?;
    let value = p.input()[p.i..end].parse::<i64>().map_err(|_| {
        p.err_at(
            if source == Source::Tape { end } else { p.i },
            "i64 overflow",
        )
    })?;
    p.i = end;
    Ok(value)
}

impl JsonDeserialize for u128 {
    fn json_deserialize(p: &mut Parser<'_>) -> Result<Self, Error> {
        unsigned_wide(p, Source::Parser)
    }

    fn json_from_value(value: &Value) -> Result<Self, Error> {
        value
            .as_u128()
            .map_or_else(|| json_from_value_via_string(value), Ok)
    }
}

impl JsonDeserialize for u64 {
    fn json_deserialize(p: &mut Parser<'_>) -> Result<Self, Error> {
        p.parse_u64()
    }

    fn json_from_value(value: &Value) -> Result<Self, Error> {
        value
            .as_u64()
            .map_or_else(|| json_from_value_via_string(value), Ok)
    }
}

impl JsonDeserialize for i64 {
    fn json_deserialize(p: &mut Parser<'_>) -> Result<Self, Error> {
        signed(p, Source::Parser)
    }
}

impl JsonDeserialize for f64 {
    fn json_deserialize(p: &mut Parser<'_>) -> Result<Self, Error> {
        float(p, Source::Parser)
    }
}

// A quoted key uses the target integer's FromStr grammar. It can have a plus
// sign or leading zeros, unlike an unquoted JSON number.
macro_rules! integer_key {
    ($ty:ty, $message:expr) => {
        impl JsonObjectKeyOwned for $ty {
            fn from_json_key_text(key: &str) -> Result<Self, Error> {
                key.parse().map_err(|_| Error::Message($message.into()))
            }
        }
    };
}

integer_key!(u128, "expected u128");
integer_key!(u64, "expected u64");
integer_key!(i64, "i64 overflow");

// Only the listed native accessors bypass the default, allocation-charged
// conversion from Value. Narrowing occurs before checking for trailing input.
macro_rules! narrow_integer {
    ($ty:ty, $source:ty $(, $accessor:ident)?) => {
        impl JsonDeserialize for $ty {
            fn json_deserialize(p: &mut Parser<'_>) -> Result<Self, Error> {
                Self::try_from(<$source>::json_deserialize(p)?)
                    .map_err(|_| Error::Message(concat!(stringify!($ty), " overflow").into()))
            }
            $(
                fn json_from_value(value: &Value) -> Result<Self, Error> {
                    let Some(n) = value.$accessor() else {
                        return json_from_value_via_string(value);
                    };
                    Self::try_from(n)
                        .map_err(|_| Error::Message(concat!(stringify!($ty), " overflow").into()))
                }
            )?
        }

        integer_key!($ty, concat!(stringify!($ty), " overflow"));
    };
}

narrow_integer!(u8, u64, as_u64);
narrow_integer!(u16, u64);
narrow_integer!(u32, u64, as_u64);
narrow_integer!(usize, u64, as_u64);
narrow_integer!(i8, i64);
narrow_integer!(i16, i64);
narrow_integer!(i32, i64);
narrow_integer!(isize, i64);

macro_rules! nonzero_integer {
    ($ty:ty $(, $from_value:ident)?) => {
        impl JsonDeserialize for core::num::NonZero<$ty> {
            fn json_deserialize(p: &mut Parser<'_>) -> Result<Self, Error> {
                Self::new(<$ty>::json_deserialize(p)?)
                    .ok_or_else(|| Error::Message(concat!("expected non-zero ", stringify!($ty)).into()))
            }
            $(
                fn json_from_value(value: &Value) -> Result<Self, Error> {
                    Self::new(<$ty>::$from_value(value)?)
                        .ok_or_else(|| Error::Message(concat!("expected non-zero ", stringify!($ty)).into()))
                }
            )?
        }

        impl JsonObjectKeyOwned for core::num::NonZero<$ty> {
            fn from_json_key_text(key: &str) -> Result<Self, Error> {
                Self::new(<$ty>::from_json_key_text(key)?)
                    .ok_or_else(|| Error::Message(concat!("expected non-zero ", stringify!($ty)).into()))
            }
        }
    };
}

// NonZeroU16 checks zero while parsing the original decimal prefix, before
// a possible trailing-character error. Keep its default Value conversion.
nonzero_integer!(u16);
nonzero_integer!(u32, json_from_value);
nonzero_integer!(u64, json_from_value);
nonzero_integer!(u128, json_from_value);
nonzero_integer!(usize, json_from_value);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn number_readers_preserve_missing_digit_precedence() {
        use crate::json::{JsonPreflightSyntax, preflight::value_profile_at_depth};

        for (input, offset, syntax) in [
            ("[ -01]", 4, JsonPreflightSyntax::LeadingZero),
            ("[ -.]", 3, JsonPreflightSyntax::InvalidNumber),
            ("[ 1.]", 4, JsonPreflightSyntax::InvalidNumber),
            ("[ 1e+]", 5, JsonPreflightSyntax::InvalidNumber),
        ] {
            let error = value_profile_at_depth(input, 0, 1, &mut [], &mut []).unwrap_err();
            assert_eq!(
                (error.offset(), error.syntax_kind()),
                (offset, Some(syntax))
            );
        }
        let mut parser = Parser::new("-.");
        assert!(matches!(
            parser.parse_f64(),
            Err(Error::ExpectedFracDigits { byte: 2, .. })
        ));
        assert!(matches!(
            parse(&mut parser, Target::Value),
            Err(Error::ExpectedDigits { byte: 1, .. })
        ));
        assert_eq!(parser.position(), 0);
        // The lexical scanner accepts a complete token outside the native range.
        assert_eq!(
            value_profile_at_depth("[1e309]", 0, 1, &mut [], &mut [])
                .unwrap()
                .1,
            7
        );
        assert!(Parser::new("1e309").parse_f64().is_err());
    }

    #[test]
    fn strict_leading_zeros_are_shared_by_number_readers() {
        for input in ["01", "00", "01.5", "00e+1", "-012", "-01.5"] {
            let second = 1 + usize::from(input.starts_with('-'));
            for error in [
                token(input, 0).unwrap_err(),
                parse(&mut Parser::new(input), Target::Value).unwrap_err(),
                parse(&mut Parser::new(input), Target::Visitor).unwrap_err(),
                Parser::new(input).parse_f64().unwrap_err(),
                TapeWalker::new(input).parse_f64_inline().unwrap_err(),
            ] {
                assert!(
                    matches!(error, Error::WithPos { msg: Parser::LEADING_ZERO_MSG, byte, .. } if byte == second)
                );
            }
            if !input.starts_with('-') {
                let mut parser = Parser::new(input);
                assert!(u128::json_deserialize(&mut parser).is_err());
                assert_eq!(parser.position(), 0);
            }
        }
    }

    #[test]
    fn tape_requires_a_whole_number_before_advancing() {
        for input in [" 01,", " 1.25]", " 1e-2,", " 1abc", " 1+2", " 1π"] {
            let mut walker = TapeWalker::new(input);
            assert!(walker.parse_u64_inline().is_err(), "{input}");
            assert!(walker.parse_i64_inline().is_err(), "{input}");
            assert!(walker.parse_u128_inline().is_err(), "{input}");
            assert_eq!((walker.raw_pos(), walker.idx), (1, 0));
        }
        for input in [" 1x", " 1.25.0", " 1e-2x", " 1π"] {
            let mut walker = TapeWalker::new(input);
            assert!(walker.parse_f64_inline().is_err(), "{input}");
            assert_eq!((walker.raw_pos(), walker.idx), (1, 0));
        }
        let mut walker = TapeWalker::new(" 42 \n,");
        assert_eq!(walker.parse_u64_inline().unwrap(), 42);
        assert_eq!(walker.raw_pos(), 5);
    }

    #[test]
    fn token_preserves_text_and_reports_absolute_digit_errors() {
        let input = "é -0.1E+20,";
        let text = token(input, 3).unwrap();
        assert_eq!(text, "-0.1E+20");
        assert_eq!(text.as_ptr(), input[3..].as_ptr());
        assert!(matches!(
            token("\n -", 2),
            Err(Error::ExpectedDigits {
                byte: 2,
                line: 2,
                col: 2
            })
        ));
        assert!(matches!(
            token("\n 1.", 2),
            Err(Error::ExpectedFracDigits {
                byte: 4,
                line: 2,
                col: 4
            })
        ));
        assert!(matches!(
            token("\n 1e+", 2),
            Err(Error::ExpectedExpDigits {
                byte: 5,
                line: 2,
                col: 5
            })
        ));
    }

    #[test]
    fn numeric_boundaries_preserve_kinds_and_range_diagnostics() {
        for target in [Target::Value, Target::Visitor] {
            let Number::F64(value) = parse(&mut Parser::new("-0"), target).unwrap() else {
                panic!("negative zero lost its sign");
            };
            assert_eq!(value.to_bits(), (-0.0f64).to_bits());
        }
        let mut parser = Parser::new("1e309,");
        assert!(matches!(
            parse(&mut parser, Target::Value),
            Err(Error::WithPos {
                msg: "NaN/Inf",
                byte: 5,
                ..
            })
        ));
        assert_eq!(parser.position(), 5);
        let mut parser = Parser::new("1e309,");
        assert!(
            matches!(parse(&mut parser, Target::Visitor), Err(Error::Message(msg)) if msg == "json float out of range")
        );
        assert_eq!(parser.position(), 5);
        assert_eq!(
            TapeWalker::new("-9223372036854775808,")
                .parse_i64_inline()
                .unwrap(),
            i64::MIN
        );
        assert_eq!(
            TapeWalker::new(&u128::MAX.to_string())
                .parse_u128_inline()
                .unwrap(),
            u128::MAX
        );
        assert!(matches!(
            TapeWalker::new("18446744073709551616").parse_u64_inline(),
            Err(Error::U64Overflow { byte: 19, .. })
        ));
        assert!(matches!(
            TapeWalker::new("9223372036854775808").parse_i64_inline(),
            Err(Error::WithPos {
                msg: "i64 overflow",
                byte: 19,
                ..
            })
        ));
        assert!(matches!(
            TapeWalker::new("340282366920938463463374607431768211456").parse_i64_inline(),
            Err(Error::WithPos {
                msg: "i64 overflow",
                byte: 38,
                ..
            })
        ));
    }
}
