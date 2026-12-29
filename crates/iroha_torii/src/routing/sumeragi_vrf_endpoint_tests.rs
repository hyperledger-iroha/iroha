use super::*;
#[test]
fn vrf_signature_hex_parser_accepts_prefixed_payloads() {
    let parsed = parse_hex_bytes(" 0x0a0B ", "bls_sig_hex").unwrap();
    assert_eq!(parsed, vec![0x0a, 0x0b]);
}
#[test]
fn vrf_signature_hex_parser_rejects_empty_payloads() {
    assert!(parse_hex_bytes("", "bls_sig_hex").is_err());
    assert!(parse_hex_bytes("0x", "bls_sig_hex").is_err());
}
