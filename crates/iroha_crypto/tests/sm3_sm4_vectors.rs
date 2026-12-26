//! Regression tests for SM3 and SM4 helpers.
#![cfg(feature = "sm")]
use super::sm4_wycheproof_fixture::{Sm4WycheproofMode, load_sm4_wycheproof_cases};
use hex::decode as hex_decode;
use iroha_crypto::{Sm3Digest, Sm4Key};
fn hex_to_vec(input: &str) -> Vec<u8> {
    if input.is_empty() {
        Vec::new()
    } else {
        hex_decode(input).unwrap_or_else(|err| panic!("invalid hex {input}: {err}"))
    }
}
fn hex_to_array<const N: usize>(input: &str) -> [u8; N] {
    let bytes = hex_to_vec(input);
    bytes
        .as_slice()
        .try_into()
        .unwrap_or_else(|_| panic!("expected {N} bytes"))
}
#[test]
fn sm3_known_hashes() {
    let cases = [
        (
            "",
            "1ab21d8355cfa17f8e61194831e81a8f22bec8c728fefb747ed035eb5082aa2b",
        ),
        (
            "abc",
            "66c7f0f462eeedd9d1f2d46bdc10e4e24167c4875cf2f7a2297da02b8f4ba8e0",
        ),
        (
            "abcdabcdabcdabcdabcdabcdabcdabcdabcdabcdabcdabcdabcdabcdabcdabcd",
            "debe9ff92275b8a138604889c18e5a4d6fdb70e5387e5765293dcba39c0c5732",
        ),
    ];
    for (input, expected_hex) in cases {
        let digest = Sm3Digest::hash(input.as_bytes());
        let expected = hex_to_array::<32>(expected_hex);
        assert_eq!(
            digest.as_bytes(),
            &expected,
            "SM3 digest mismatch for input '{input}'"
        );
    }
}
#[test]
fn sm4_ecb_vectors() {
    let cases = [
        (
            "0123456789abcdeffedcba9876543210",
            "0123456789abcdeffedcba9876543210",
        ),
        (
            "0123456789abcdeffedcba9876543210",
            "000102030405060708090a0b0c0d0e0f",
        ),
        (
            "0123456789abcdeffedcba9876543210",
            "ffeeddccbbaa99887766554433221100",
        ),
    ];
    for (key_hex, pt_hex) in cases {
        let key = Sm4Key::new(hex_to_array::<16>(key_hex));
        let plaintext = hex_to_array::<16>(pt_hex);
        let ciphertext = key.encrypt_block(&plaintext);
        let decrypted = key.decrypt_block(&ciphertext);
        assert_eq!(
            decrypted, plaintext,
            "SM4 round-trip mismatch for plaintext {pt_hex}"
        );
    }
}
#[test]
fn sm4_rfc8998_vectors() {
    let key = Sm4Key::new(hex_to_array::<16>("0123456789abcdeffedcba9876543210"));
    let nonce = hex_to_array::<12>("00001234567800000000abcd");
    let aad = hex_to_vec("feedfacedeadbeeffeedfacedeadbeefabaddad2");
    // RFC 8998 Appendix A.1.
    let plaintext = hex_to_vec(concat!(
        "aaaaaaaaaaaaaaaabbbbbbbbbbbbbbbbccccccccccccccccdddddddddddddddd",
        "eeeeeeeeeeeeeeeeffffffffffffffffeeeeeeeeeeeeeeeeaaaaaaaaaaaaaaaa"
    ));
    let (ciphertext, tag) = key
        .encrypt_gcm(&nonce, &aad, &plaintext)
        .expect("SM4-GCM encrypt");
    assert_eq!(
        ciphertext,
        hex_to_vec(concat!(
            "17f399f08c67d5ee19d0dc9969c4bb7d5fd46fd3756489069157b282bb200735",
            "d82710ca5c22f0ccfa7cbf93d496ac15a56834cbcf98c397b4024a2691233b8d"
        ))
    );
    assert_eq!(tag, hex_to_array::<16>("83de3541e4c2b58177e065a9bf7b62ec"));
    let decrypted = key
        .decrypt_gcm(&nonce, &aad, &ciphertext, &tag)
        .expect("SM4-GCM decrypt");
    assert_eq!(decrypted, plaintext, "SM4-GCM round-trip mismatch");

    // RFC 8998 Appendix A.2 uses the same inputs.
    let (ciphertext, tag) = key.encrypt_ccm(&nonce, &aad, &plaintext, 16).unwrap();
    assert_eq!(
        ciphertext,
        hex_to_vec(concat!(
            "48af93501fa62adbcd414cce6034d895dda1bf8f132f042098661572e7483094",
            "fd12e518ce062c98acee28d95df4416bed31a2f04476c18bb40c84a74b97dc5b"
        ))
    );
    assert_eq!(tag, hex_to_vec("16842d4fa186f56ab33256971fa110f4"));
    assert_eq!(
        key.decrypt_ccm(&nonce, &aad, &ciphertext, &tag).unwrap(),
        plaintext
    );
}

#[test]
fn sm4_detached_outputs_match_openssl_boundary_vectors() {
    use sha2::{Digest, Sha256};

    let key = Sm4Key::new([0x51; 16]);
    let nonce = [0xa2; 13];
    let aad = vec![0x13; 0xff00];
    let message: Vec<_> = (0..513).map(|i| i as u8).collect();
    let sizes = [
        (0, 0),
        (1, 1),
        (15, 15),
        (16, 16),
        (17, 17),
        (0xfeff, 32),
        (0xff00, 513),
    ];

    // SHA-256 over successive ciphertext || detached tag pairs from OpenSSL
    // EVP SM4-GCM/SM4-CCM, in the nonce, tag, input-size order below.
    let mut gcm = Sha256::new();
    for (aad_len, len) in sizes {
        let nonce = nonce[..12].try_into().unwrap();
        let (ct, tag) = key
            .encrypt_gcm(nonce, &aad[..aad_len], &message[..len])
            .unwrap();
        assert_eq!(
            key.decrypt_gcm(nonce, &aad[..aad_len], &ct, &tag).unwrap(),
            &message[..len]
        );
        gcm.update(ct);
        gcm.update(tag);
    }
    assert_eq!(
        gcm.finalize()[..],
        hex_to_array::<32>("3c819cadb566c148dac6d950a31449504555c376b993f78beb84222bc4167fc9")
    );

    let mut ccm = Sha256::new();
    for nonce_len in 7..=13 {
        let nonce = &nonce[..nonce_len];
        for tag_len in (4..=16).step_by(2) {
            for (aad_len, len) in sizes {
                let (ct, tag) = key
                    .encrypt_ccm(nonce, &aad[..aad_len], &message[..len], tag_len)
                    .unwrap();
                assert_eq!(
                    key.decrypt_ccm(nonce, &aad[..aad_len], &ct, &tag).unwrap(),
                    &message[..len]
                );
                ccm.update(ct);
                ccm.update(tag);
            }
        }
    }
    assert_eq!(
        ccm.finalize()[..],
        hex_to_array::<32>("691c8c9eeec0e0b6ab64d9a3343cc9c9745750a56ca7e92a8d1a2ba5410751bb")
    );
}

#[test]
fn sm4_ccm_payload_must_fit_the_nonce_selected_length_field() {
    let key = Sm4Key::new([0x11; 16]);
    let nonce = [0x80; 13]; // L=2 permits payloads through 65,535 bytes.
    let message = vec![0xa4; 65_536];
    let (ct, tag) = key.encrypt_ccm(&nonce, &[], &message[..65_535], 8).unwrap();
    assert_eq!(
        key.decrypt_ccm(&nonce, &[], &ct, &tag).unwrap(),
        &message[..65_535]
    );
    assert!(key.encrypt_ccm(&nonce, &[], &message, 8).is_err());
    assert!(key.decrypt_ccm(&nonce, &[], &message, &tag).is_err());
}
#[test]
fn sm4_gcm_rejects_modified_tag() {
    let key = Sm4Key::new(hex_to_array::<16>("0123456789abcdeffedcba9876543210"));
    let nonce = hex_to_array::<12>("00001234567800000000abcd");
    let aad = hex_to_vec("feedfacedeadbeeffeedfacedeadbeefabaddad2");
    let plaintext = hex_to_vec("d9313225f88406e5a55909c5aff5269a");
    let (ciphertext, mut tag) = key
        .encrypt_gcm(&nonce, &aad, &plaintext)
        .expect("SM4-GCM encrypt");
    tag[0] ^= 0xFF;
    let result = key.decrypt_gcm(&nonce, &aad, &ciphertext, &tag);
    assert!(
        result.is_err(),
        "modified tag must cause decryption failure"
    );
}
#[test]
fn sm4_gcm_wycheproof_invalid_cases() {
    for case in load_sm4_wycheproof_cases()
        .into_iter()
        .filter(|case| case.mode == Sm4WycheproofMode::Gcm)
    {
        let key = Sm4Key::new(case.key);
        let nonce: [u8; 12] = case
            .nonce
            .as_slice()
            .try_into()
            .unwrap_or_else(|_| panic!("GCM test {} must use 12-byte nonce", case.tc_id));
        let tag: [u8; 16] = case
            .tag
            .as_slice()
            .try_into()
            .unwrap_or_else(|_| panic!("GCM test {} must use 16-byte tag", case.tc_id));
        let result = key.decrypt_gcm(&nonce, &case.aad, &case.ciphertext, &tag);
        assert!(
            result.is_err(),
            "Wycheproof SM4-GCM case {} ({}) unexpectedly succeeded",
            case.tc_id,
            case.comment
        );
    }
}
#[test]
fn sm4_ccm_wycheproof_invalid_cases() {
    for case in load_sm4_wycheproof_cases()
        .into_iter()
        .filter(|case| case.mode == Sm4WycheproofMode::Ccm)
    {
        let key = Sm4Key::new(case.key);
        let result = key.decrypt_ccm(&case.nonce, &case.aad, &case.ciphertext, &case.tag);
        assert!(
            result.is_err(),
            "Wycheproof SM4-CCM case {} ({}) unexpectedly succeeded",
            case.tc_id,
            case.comment
        );
    }
}
#[test]
fn sm4_ccm_vector() {
    let key = Sm4Key::new(hex_to_array::<16>("404142434445464748494a4b4c4d4e4f"));
    let nonce = hex_to_vec("10111213141516");
    let aad = hex_to_vec("000102030405060708090a0b0c0d0e0f");
    let plaintext = hex_to_vec("202122232425262728292a2b2c2d2e2f");
    let (ciphertext, tag) = key
        .encrypt_ccm(&nonce, &aad, &plaintext, 4)
        .expect("SM4-CCM encryption should succeed");
    let decrypted = key
        .decrypt_ccm(&nonce, &aad, &ciphertext, &tag)
        .expect("SM4-CCM decryption should succeed");
    assert_eq!(decrypted, plaintext);
    assert_eq!(ciphertext, hex_to_vec("a9550cebab5f227d9590e8979caafd1f"));
    assert_eq!(tag, hex_to_vec("03a1f305"));
}
#[test]
fn sm4_ccm_rejects_bad_tag() {
    let key = Sm4Key::new(hex_to_array::<16>("404142434445464748494a4b4c4d4e4f"));
    let nonce = hex_to_vec("10111213141516");
    let aad = hex_to_vec("000102030405060708090a0b0c0d0e0f");
    let plaintext = hex_to_vec("202122232425262728292a2b2c2d2e2f");
    let (ciphertext, mut tag) = key
        .encrypt_ccm(&nonce, &aad, &plaintext, 4)
        .expect("SM4-CCM encryption should succeed");
    tag[0] ^= 0x01;
    assert!(
        key.decrypt_ccm(&nonce, &aad, &ciphertext, &tag).is_err(),
        "SM4-CCM must reject altered tag"
    );
}
mod deterministic_tamper_tests {
    use super::*;
    fn array16(seed: u8) -> [u8; 16] {
        let mut out = [0u8; 16];
        for (idx, byte) in out.iter_mut().enumerate() {
            let idx = u8::try_from(idx).expect("array16 index fits in u8");
            *byte = seed.wrapping_add(idx.wrapping_mul(17));
        }
        out
    }
    fn array12(seed: u8) -> [u8; 12] {
        let mut out = [0u8; 12];
        for (idx, byte) in out.iter_mut().enumerate() {
            let idx = u8::try_from(idx).expect("array12 index fits in u8");
            *byte = seed.wrapping_add(idx.wrapping_mul(23));
        }
        out
    }
    fn bytes(seed: u8, len: usize) -> Vec<u8> {
        (0..len)
            .map(|idx| {
                let idx = u8::try_from(idx).expect("test vector length fits in u8");
                seed.wrapping_mul(31).wrapping_add(idx)
            })
            .collect()
    }
    #[test]
    fn sm4_gcm_rejects_tampered_ciphertext() {
        for seed in [0_u8, 1, 7, 31, 127, 255] {
            let key_bytes = array16(seed);
            let nonce_bytes = array12(seed);
            let aad = bytes(seed.wrapping_add(1), seed as usize % 32);
            let plaintext = bytes(seed.wrapping_add(2), (seed as usize % 64) + 1);
            let key = Sm4Key::new(key_bytes);
            let (ciphertext, tag) = key
                .encrypt_gcm(&nonce_bytes, &aad, &plaintext)
                .expect("SM4-GCM encrypt");
            let mut tampered = ciphertext.clone();
            let idx = seed as usize % tampered.len();
            tampered[idx] ^= 0x01;
            assert!(
                key.decrypt_gcm(&nonce_bytes, &aad, &tampered, &tag)
                    .is_err()
            );
        }
    }
    #[test]
    fn sm4_gcm_rejects_tampered_tag() {
        for seed in [0_u8, 1, 7, 31, 127, 255] {
            let key_bytes = array16(seed);
            let nonce_bytes = array12(seed);
            let aad = bytes(seed.wrapping_add(1), seed as usize % 32);
            let plaintext = bytes(seed.wrapping_add(2), (seed as usize % 64) + 1);
            let key = Sm4Key::new(key_bytes);
            let (ciphertext, mut tag) = key
                .encrypt_gcm(&nonce_bytes, &aad, &plaintext)
                .expect("SM4-GCM encrypt");
            let idx = seed as usize % tag.len();
            tag[idx] ^= 0x80;
            assert!(
                key.decrypt_gcm(&nonce_bytes, &aad, &ciphertext, &tag)
                    .is_err()
            );
        }
    }
    #[test]
    fn sm4_ccm_rejects_tampered_tag() {
        for seed in [0_u8, 1, 7, 31, 127, 255] {
            let key_bytes = array16(seed);
            let nonce_bytes = array12(seed);
            let aad = bytes(seed.wrapping_add(1), seed as usize % 32);
            let plaintext = bytes(seed.wrapping_add(2), (seed as usize % 48) + 1);
            let key = Sm4Key::new(key_bytes);
            let (ciphertext, mut tag) = key
                .encrypt_ccm(&nonce_bytes, &aad, &plaintext, 10)
                .expect("SM4-CCM encrypt");
            let idx = seed as usize % tag.len();
            tag[idx] ^= 0x01;
            assert!(
                key.decrypt_ccm(&nonce_bytes, &aad, &ciphertext, &tag)
                    .is_err()
            );
        }
    }
}
