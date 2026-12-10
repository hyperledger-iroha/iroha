//! Known answers for the ML-KEM side of the custody derivation, and the check
//! that the public surface takes no ML-KEM coins.
//!
//! `custody_v1.txt` is a copy of the Makoto data model's
//! `ceremony/runtime/vectors/custody_v1.txt`, computed by `custody_v1.py` there
//! with SHA-256, HMAC and HKDF written in plain Python from FIPS 180-4 and RFCs
//! 2104 and 5869, sharing no code with this crate. `iroha_crypto`'s custody
//! tests check the other values of the same file.

use super::*;
use std::collections::BTreeMap;

const VECTORS: &str = include_str!("custody_v1.txt");

fn unhex(text: &str) -> Vec<u8> {
    assert_eq!(text.len() % 2, 0, "odd hex length");
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).expect("hex digit"))
        .collect()
}

/// Every case as (name, refused, fields).
fn cases() -> Vec<(String, bool, BTreeMap<String, Vec<u8>>)> {
    let mut cases = Vec::new();
    let mut current: Option<(String, bool, BTreeMap<String, Vec<u8>>)> = None;
    for line in VECTORS.lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(name) = line.strip_prefix("case ") {
            assert!(current.is_none(), "case {name} opened inside another");
            current = Some((name.to_owned(), false, BTreeMap::new()));
        } else if line == "end" {
            cases.push(current.take().expect("end without case"));
        } else if line == "refused" {
            current.as_mut().expect("refused outside a case").1 = true;
        } else {
            let (field, value) = line.split_once(' ').expect("field and value");
            let case = current.as_mut().expect("field outside a case");
            case.2.insert(field.to_owned(), unhex(value));
        }
    }
    assert!(current.is_none(), "unterminated case");
    cases
}

#[test]
fn derivation_reproduces_independent_known_answers() {
    let mut derived = 0;
    for (name, refused, fields) in cases() {
        let get = |field: &str| fields.get(field).unwrap_or_else(|| panic!("{name}: no {field}"));
        let root = DkgCustodyRootV1::from_bytes(Zeroizing::new(get("root").as_slice().try_into().unwrap()));
        if refused {
            assert!(matches!(root, Err(CustodyError::InertRoot)), "{name}: zero root");
            continue;
        }
        let seat = u16::from_be_bytes(get("seat").as_slice().try_into().unwrap());
        let key = root.unwrap().session(get("session"), seat).unwrap();
        assert_eq!(key.key.as_slice(), get("session-key").as_slice(), "{name}: D1");
        assert_eq!(key.seat(), seat);
        let mut seed = [0_u8; 64];
        expand(&key.key, &[MLKEM_LABEL_V1, &[0]], &mut seed).unwrap();
        assert_eq!(seed.as_slice(), get("mlkem-seed").as_slice(), "{name}: D4");
        let envelope = key.envelope_key().unwrap();
        assert_eq!(envelope.key.as_slice(), get("envelope-key").as_slice(), "{name}: D5");
        let material = envelope.material(get("aad")).unwrap();
        assert_eq!(material.as_slice(), get("envelope-material").as_slice(), "{name}: D5");
        let (ephemeral, nonce) = envelope.envelope_values(get("aad")).unwrap();
        assert_eq!(ephemeral.as_slice(), &material[..32]);
        assert_eq!(nonce.as_slice(), &material[64..]);
        derived += 1;
    }
    assert_eq!(derived, 4);
}

#[test]
fn refuses_inert_inputs_and_the_ml_kem_labels() {
    assert_eq!(
        DkgCustodyRootV1::from_bytes(Zeroizing::new([0; 32])).err(),
        Some(CustodyError::InertRoot)
    );
    let root = DkgCustodyRootV1::from_bytes(Zeroizing::new([7; 32])).unwrap();
    let session = [1_u8; DKG_CUSTODY_SESSION_BYTES_V1];
    assert_eq!(root.session(&session, 0).err(), Some(CustodyError::Binding));
    assert_eq!(root.session(&session[1..], 1).err(), Some(CustodyError::Binding));
    let key = root.session(&session, 1).unwrap();
    let mut out = [0_u8; 64];
    for label in [MLKEM_LABEL_V1, ENVELOPE_KEY_LABEL_V1] {
        assert_eq!(key.expand(label, &[], &mut out).err(), Some(CustodyError::ReservedLabel));
    }
    assert!(key.expand(b"iroha.global-threshold-beacon.custody-x25519.v1", &[], &mut out[..32]).is_ok());
    let envelope = key.envelope_key().unwrap();
    assert_eq!(envelope.envelope_values(&[]).err(), Some(CustodyError::Binding));
}

#[test]
fn derived_ml_kem_repeats_for_the_same_input_and_decapsulates() {
    let suite = MlKemSuite::MlKem768;
    let root = DkgCustodyRootV1::from_bytes(Zeroizing::new([0x2c; 32])).unwrap();
    let session = [3_u8; DKG_CUSTODY_SESSION_BYTES_V1];
    let receiver = root.session(&session, 2).unwrap();
    let mut public = vec![0_u8; suite.public_key_len()];
    let mut secret = vec![0_u8; suite.secret_key_len()];
    receiver.mlkem_keypair_into(suite, &mut public, &mut secret).unwrap();
    let mut again = vec![0_u8; suite.public_key_len()];
    let mut again_secret = vec![0_u8; suite.secret_key_len()];
    root.session(&session, 2)
        .unwrap()
        .mlkem_keypair_into(suite, &mut again, &mut again_secret)
        .unwrap();
    assert_eq!(public, again);
    crate::validate_mlkem_key_pair(suite, &public, &secret).unwrap();
    let envelope = root.session(&session, 1).unwrap().envelope_key().unwrap();
    let encapsulate = |aad: &[u8]| {
        let mut shared = vec![0_u8; suite.shared_secret_len()];
        let mut ciphertext = vec![0_u8; suite.ciphertext_len()];
        envelope
            .mlkem_encapsulate_into(suite, &public, aad, &mut shared, &mut ciphertext)
            .unwrap();
        (shared, ciphertext)
    };
    let (shared, ciphertext) = encapsulate(b"edge 1");
    assert_eq!((shared.clone(), ciphertext.clone()), encapsulate(b"edge 1"));
    assert_ne!(ciphertext, encapsulate(b"edge 2").1);
    let opened = crate::decapsulate_mlkem(suite, &secret, &ciphertext).unwrap();
    assert_eq!(opened.as_bytes(), shared.as_slice());
}

/// The public ML-KEM surface, listed from the sources. A public function that
/// takes coins would have to appear here under a new name; the derandomized
/// ones are the custody methods, which need a root and derive their coins.
/// The `_from_seed` and `HedgedChaCha20Rng` entry points predate the custody:
/// they take a seed that a ChaCha20 stream expands into coins.
#[test]
fn no_public_function_takes_ml_kem_coins() {
    let listed = |source: &str| -> Vec<String> {
        source
            .lines()
            .map(str::trim_start)
            .filter_map(|line| line.strip_prefix("pub fn "))
            .map(|rest| rest.split(['(', '<']).next().unwrap().to_owned())
            .collect()
    };
    let mlkem = listed(include_str!("../mlkem.rs"));
    let expected = [
        "generate_mlkem_keypair",
        "generate_mlkem_keypair_into",
        "generate_mlkem_keypair_from_os",
        "generate_mlkem_keypair_from_rng",
        "generate_mlkem_keypair_from_seed",
        "encapsulate_mlkem",
        "encapsulate_mlkem_into",
        "encapsulate_mlkem_from_os",
        "encapsulate_mlkem_from_rng",
        "encapsulate_mlkem_from_seed",
        "decapsulate_mlkem",
        "decapsulate_mlkem_into",
        "mlkem_parameters",
        "mlkem_metadata",
        "validate_mlkem_public_key",
        "validate_mlkem_secret_key",
        "validate_mlkem_ciphertext",
        "validate_mlkem_key_pair",
    ];
    let free: Vec<&String> = mlkem
        .iter()
        .filter(|name| name.contains("mlkem") || name.contains("encaps") || name.contains("keygen"))
        .collect();
    for name in &free {
        assert!(expected.contains(&name.as_str()), "new public ML-KEM function {name}");
    }
    let custody = listed(include_str!("../custody.rs"));
    assert_eq!(
        custody,
        [
            "from_bytes",
            "session",
            "seat",
            "expand",
            "mlkem_keypair_into",
            "envelope_key",
            "envelope_values",
            "mlkem_encapsulate_into",
        ]
    );
}
