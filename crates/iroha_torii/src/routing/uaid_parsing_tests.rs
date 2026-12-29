use super::*;
use core::str::FromStr;
use iroha_crypto::Hash;
const SAMPLE_UAID_HEX: &str = "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff";
#[test]
fn parses_trimmed_prefixed_literal() {
    let literal = format!("  UAID:{}  ", SAMPLE_UAID_HEX.to_uppercase());
    let parsed = parse_uaid_literal(&literal).unwrap();
    let expected_hash = Hash::from_str(SAMPLE_UAID_HEX).unwrap();
    let expected = UniversalAccountId::from_hash(expected_hash);
    assert_eq!(parsed, expected);
}
#[test]
fn parses_mixed_case_prefix() {
    let literal = format!("  UaId:  {}  ", SAMPLE_UAID_HEX.to_uppercase());
    let parsed = parse_uaid_literal(&literal).unwrap();
    let expected_hash = Hash::from_str(SAMPLE_UAID_HEX).unwrap();
    let expected = UniversalAccountId::from_hash(expected_hash);
    assert_eq!(parsed, expected);
}
#[test]
fn parses_raw_hex_literal_without_prefix() {
    let parsed = parse_uaid_literal(SAMPLE_UAID_HEX).unwrap();
    let expected_hash = Hash::from_str(SAMPLE_UAID_HEX).unwrap();
    let expected = UniversalAccountId::from_hash(expected_hash);
    assert_eq!(parsed, expected);
}
#[test]
fn rejects_invalid_inputs() {
    assert!(parse_uaid_literal("").is_err());
    assert!(parse_uaid_literal("uaid:1234").is_err());
    let invalid_hex = format!("{}g", "0".repeat(63));
    assert!(parse_uaid_literal(&invalid_hex).is_err());
    assert!(parse_uaid_literal(&"0".repeat(64)).is_err());
}
