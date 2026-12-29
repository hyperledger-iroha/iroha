//! Compare typed transaction admission and the borrowed Ed25519 verifier.
//! Reads public key, 32-byte payload prehash and signature as tab-separated hex.

use std::io::{self, BufRead};

use iroha_crypto::{
    Algorithm, PublicKey, Signature, ed25519_public_key_is_valid,
    verify_ed25519_signature_borrowed, verify_signature_for_admission,
};

fn bytes(hex: &str) -> Vec<u8> {
    assert!(hex.is_ascii() && hex.len().is_multiple_of(2));
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).expect("hexadecimal byte"))
        .collect()
}

fn main() {
    for line in io::stdin().lock().lines() {
        let line = line.expect("input");
        let mut fields = line.split('\t').map(bytes);
        let key = fields.next().expect("key");
        let msg = fields.next().expect("message");
        let sig = fields.next().expect("signature");
        assert!(fields.next().is_none() && msg.len() == 32);
        let fixed = <&[u8; 32]>::try_from(key.as_slice()).ok();
        let strict = fixed.is_some_and(ed25519_public_key_is_valid);
        let parsed = PublicKey::from_bytes(Algorithm::Ed25519, &key)
            .ok()
            .filter(|pk| {
                pk.borrowed_parts()
                    .is_ok_and(|(tag, raw)| tag == Algorithm::Ed25519 && raw == key)
            });
        let admitted = parsed.as_ref().is_some_and(|pk| {
            verify_signature_for_admission(&Signature::from_bytes(&sig), pk, &msg).is_ok()
        });
        let borrowed = fixed
            .zip(<&[u8; 64]>::try_from(sig.as_slice()).ok())
            .is_some_and(|(pk, raw)| verify_ed25519_signature_borrowed(pk, raw, &msg).is_ok());
        assert_eq!(borrowed, admitted);
        println!("{strict}\t{}\t{admitted}", parsed.is_some());
    }
}
