use super::Error;
const CHECKSUM_WIDTH: usize = 4;
const CRC_POLY: u16 = 0x1021;
const CRC_INIT: u16 = 0xFFFF;
fn crc16(tag: &str, body: &str) -> u16 {
    let mut crc = CRC_INIT;
    for byte in tag
        .as_bytes()
        .iter()
        .copied()
        .chain(Some(b':'))
        .chain(body.as_bytes().iter().copied())
    {
        crc ^= (byte as u16) << 8;
        for _ in 0..8 {
            if (crc & 0x8000) != 0 {
                crc = (crc << 1) ^ CRC_POLY;
            } else {
                crc <<= 1;
            }
        }
    }
    crc
}
/// Format a canonical literal of the form `<tag>:<body>#<crc16>`.
pub fn format(tag: &str, body: &str) -> String {
    let checksum = crc16(tag, body);
    format!("{tag}:{body}#{checksum:04X}")
}
enum ParseError<'a> {
    Tag,
    Colon,
    Delimiter,
    EmptyBody,
    ChecksumWidth,
    LowercaseChecksum,
    InvalidChecksum(&'a str),
    Mismatch(u16),
}

fn parse_inner<'a>(tag: &str, candidate: &'a str) -> Result<&'a str, ParseError<'a>> {
    let rest = candidate.strip_prefix(tag).ok_or(ParseError::Tag)?;
    let rest = rest.strip_prefix(':').ok_or(ParseError::Colon)?;
    let (body, checksum) = rest.rsplit_once('#').ok_or(ParseError::Delimiter)?;
    if body.is_empty() {
        return Err(ParseError::EmptyBody);
    }
    if checksum.len() != CHECKSUM_WIDTH {
        return Err(ParseError::ChecksumWidth);
    }
    let mut parsed = 0u16;
    for byte in checksum.bytes() {
        let nibble = match byte {
            b'0'..=b'9' => byte - b'0',
            b'A'..=b'F' => byte - b'A' + 10,
            b'a'..=b'z' => return Err(ParseError::LowercaseChecksum),
            _ => return Err(ParseError::InvalidChecksum(checksum)),
        };
        parsed = (parsed << 4) | u16::from(nibble);
    }
    let expected = crc16(tag, body);
    if parsed != expected {
        return Err(ParseError::Mismatch(expected));
    }
    Ok(body)
}

/// Parse a canonical literal with four uppercase hexadecimal checksum digits.
pub fn parse<'a>(tag: &str, candidate: &'a str) -> Result<&'a str, Error> {
    parse_inner(tag, candidate).map_err(|error| {
        Error::Message(match error {
            ParseError::Tag => format!("literal `{candidate}` must start with `{tag}:`"),
            ParseError::Colon => {
                format!("literal `{candidate}` missing ':' separator after tag `{tag}`")
            }
            ParseError::Delimiter => {
                format!("literal `{candidate}` missing checksum delimiter '#'")
            }
            ParseError::EmptyBody => format!("literal `{candidate}` has empty body"),
            ParseError::ChecksumWidth => {
                format!("literal `{candidate}` checksum must be {CHECKSUM_WIDTH} hex digits")
            }
            ParseError::LowercaseChecksum => {
                format!("literal `{candidate}` checksum must use uppercase hex digits")
            }
            ParseError::InvalidChecksum(checksum) => {
                format!("literal `{candidate}` checksum `{checksum}` is not valid hex")
            }
            ParseError::Mismatch(expected) => {
                format!("literal `{candidate}` checksum mismatch (expected {expected:04X})")
            }
        })
    })
}

/// Parse a canonical literal without constructing source-sized diagnostics.
///
/// This is the allocation-free counterpart used by bounded decoders that map malformed input to
/// their own fixed error. It accepts exactly the same canonical spelling as [`parse`].
#[doc(hidden)]
pub fn parse_without_diagnostics<'a>(tag: &str, candidate: &'a str) -> Option<&'a str> {
    parse_inner(tag, candidate).ok()
}

#[cfg(test)]
mod tests {
    use super::{CHECKSUM_WIDTH, format, parse, parse_without_diagnostics};
    #[test]
    fn format_and_parse_roundtrip() {
        let literal = format("hash", "ABCDEF");
        let body = parse("hash", &literal).expect("parse literal");
        assert_eq!(body, "ABCDEF");
        assert_eq!(parse_without_diagnostics("hash", &literal), Some(body));
    }
    #[test]
    fn checksum_width_and_alphabet() {
        for (body, literal) in [
            ("6", "x:6#01FE"),
            ("16111", "x:16111#0000"),
            ("243060", "x:243060#FFFF"),
        ] {
            assert_eq!(format("x", body), literal);
            assert_eq!(parse("x", literal).unwrap(), body);
            assert_eq!(parse_without_diagnostics("x", literal), Some(body));
        }
        for suffix in [
            "+1FE", "01fe", "1FE", "001FE", "-1FE", " 1FE", "01FＧ", "01FG", "01FF",
        ] {
            let literal = std::format!("x:6#{suffix}");
            assert!(parse("x", &literal).is_err(), "{literal}");
            assert_eq!(parse_without_diagnostics("x", &literal), None, "{literal}");
        }
    }
    #[test]
    fn parse_rejects_missing_tag() {
        assert!(parse("hash", "deadbeef").is_err());
    }
    #[test]
    fn parse_rejects_bad_checksum() {
        let mut literal = format("hash", "ABCDEF");
        literal.truncate(literal.len() - 4);
        literal.push_str("0000");
        assert!(parse("hash", &literal).is_err());
        assert_eq!(parse_without_diagnostics("hash", &literal), None);
    }
    #[test]
    fn parse_rejects_lowercase_checksum() {
        let literal = format("hash", "ABCDEF");
        let checksum_start = literal.len() - CHECKSUM_WIDTH;
        let lowercase = std::format!(
            "{}{}",
            &literal[..checksum_start],
            literal[checksum_start..].to_ascii_lowercase()
        );
        assert_ne!(lowercase, literal, "fixture checksum must contain A-F");
        assert!(parse("hash", &lowercase).is_err());
    }
}
