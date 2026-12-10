//! Known answers and determinism of the custody derivation.
//!
//! `custody_v1.txt`, kept beside the root type in `soranet_pq`, is a copy of the
//! Makoto data model's `ceremony/runtime/vectors/custody_v1.txt`. Its outputs
//! are computed by `custody_v1.py` there with SHA-256, HMAC, HKDF and X25519
//! written in plain Python from FIPS 180-4 and RFCs 2104, 5869 and 7748,
//! sharing no code with this crate or OpenSSL. The Makoto host harness and its
//! conformance package check the same file. D1 and the values that feed ML-KEM
//! are checked in `soranet_pq::custody`; these tests check the rest.

use super::*;
use crate::threshold_bls::{
    BeaconPurpose, DasRenDealerCommitment, ThresholdBlsSession, open_das_ren_private_share,
};
use std::collections::BTreeMap;
use x25519_dalek::{PublicKey as X25519PublicKey, StaticSecret};

const VECTORS: &str = include_str!("../../../../soranet_pq/src/custody/custody_v1.txt");

struct Case {
    name: String,
    fields: BTreeMap<String, Vec<u8>>,
    refused: bool,
}

impl Case {
    fn get(&self, field: &str) -> &[u8] {
        self.fields
            .get(field)
            .unwrap_or_else(|| panic!("{}: no field {field}", self.name))
    }
}

fn unhex(text: &str) -> Vec<u8> {
    assert_eq!(text.len() % 2, 0, "odd hex length");
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).expect("hex digit"))
        .collect()
}

fn cases() -> Vec<Case> {
    let mut cases = Vec::new();
    let mut current: Option<Case> = None;
    for line in VECTORS.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(name) = line.strip_prefix("case ") {
            assert!(current.is_none(), "case {name} opened inside another");
            current = Some(Case {
                name: name.to_owned(),
                fields: BTreeMap::new(),
                refused: false,
            });
        } else if line == "end" {
            cases.push(current.take().expect("end without case"));
        } else if line == "refused" {
            current.as_mut().expect("refused outside a case").refused = true;
        } else {
            let (field, value) = line.split_once(' ').expect("field and value");
            current
                .as_mut()
                .expect("field outside a case")
                .fields
                .insert(field.to_owned(), unhex(value));
        }
    }
    assert!(current.is_none(), "unterminated case");
    cases
}

fn array<const N: usize>(bytes: &[u8]) -> [u8; N] {
    bytes.try_into().expect("fixed-length field")
}

#[test]
fn derivation_reproduces_independent_known_answers_at_n4_and_n7() {
    let cases = cases();
    assert_eq!(cases.len(), 5);
    let mut derived_cases = 0;
    for case in &cases {
        let root = DkgCustodyRootV1::from_bytes(Zeroizing::new(array(case.get("root"))));
        let session = case.get("session");
        assert_eq!(session.len(), DKG_CUSTODY_SESSION_BYTES_V1, "{}", case.name);
        let seat = u16::from_be_bytes(array(case.get("seat")));
        if case.refused {
            assert!(
                matches!(root, Err(ThresholdBlsError::CustodyDerivation)),
                "{}: the zero root must be refused",
                case.name
            );
            continue;
        }
        let derived = root.unwrap().session(session, seat).unwrap();
        let mut coefficients = 0;
        for (field, want) in &case.fields {
            let Some(index) = field.strip_prefix("coefficient-") else {
                continue;
            };
            let (i, j) = index.split_once('-').unwrap();
            let (i, j): (u8, u8) = (i.parse().unwrap(), j.parse().unwrap());
            if i == 0 && j != 0 {
                assert_eq!(want.as_slice(), [0_u8; 32], "{}: blinders", case.name);
            } else {
                let got = derived.wide(COEFFICIENT_LABEL_V1, &[&[i, j]]).unwrap();
                assert_eq!(got.to_bytes_be().as_slice(), want.as_slice(), "{}: {field}", case.name);
            }
            coefficients += 1;
        }
        assert_eq!(coefficients % 3, 0, "{}: whole triples", case.name);
        // The vector's 64-byte context stands for SHA-256(T) || BE32(a(0,0));
        // production passes those halves as two parts, so it is split the same way.
        let context = case.get("pok-context");
        assert_eq!(context.len(), 64, "{}: D3 context", case.name);
        let nonce = derived
            .wide(POK_NONCE_LABEL_V1, &[&context[..32], &context[32..]])
            .unwrap();
        assert_eq!(nonce.to_bytes_be().as_slice(), case.get("pok-nonce"), "{}: D3", case.name);
        let mut x25519 = [0_u8; 32];
        derived.expand(X25519_LABEL_V1, &[], &mut x25519).unwrap();
        assert_eq!(x25519.as_slice(), case.get("x25519-secret"), "{}: D4", case.name);
        let public = X25519PublicKey::from(&StaticSecret::from(x25519)).to_bytes();
        assert_eq!(public.as_slice(), case.get("x25519-public"), "{}: D4", case.name);
        let pair = derived.receiver_key_pair().unwrap();
        assert_eq!(pair.public().x25519_bytes().as_slice(), case.get("x25519-public"));
        let envelope = derived.envelope_key().unwrap();
        let (secret, nonce) = envelope.key.envelope_values(case.get("aad")).unwrap();
        let material = case.get("envelope-material");
        assert_eq!(secret.as_slice(), &material[..32], "{}: D5", case.name);
        assert_eq!(nonce.as_slice(), &material[64..76], "{}: D5", case.name);
        let ephemeral = X25519PublicKey::from(&StaticSecret::from(*secret));
        assert_eq!(ephemeral.as_bytes().as_slice(), case.get("envelope-public"));
        derived_cases += 1;
    }
    assert_eq!(derived_cases, 4);
}

#[test]
fn refuses_inert_roots_sessions_and_seats() {
    assert!(DkgCustodyRootV1::from_bytes(Zeroizing::new([0; 32])).is_err());
    let root = DkgCustodyRootV1::from_bytes(Zeroizing::new([7; 32])).unwrap();
    let session = [1_u8; DKG_CUSTODY_SESSION_BYTES_V1];
    assert!(root.session(&session, 0).is_err());
    assert!(root.session(&session[1..], 1).is_err());
    assert!(root.session(&[session.as_slice(), &[0]].concat(), 1).is_err());
    assert!(root.session(&session, 1).is_ok());
}

fn parameters(t: u16, n: u16) -> AdaptiveThresholdBlsParameters<BeaconPurpose> {
    let session = ThresholdBlsSession::new([1; 32], [2; 32], [3; 32], n, t).unwrap();
    AdaptiveThresholdBlsParameters::derive(&session).unwrap()
}

fn publication(
    dealer: &ValidatedDealerCommitment<BeaconPurpose>,
) -> (Vec<[u8; THRESHOLD_BLS_PUBLIC_KEY_BYTES]>, [u8; 96], [u8; 32]) {
    (
        dealer.coefficients().iter().map(|c| *c.as_bytes()).collect(),
        *dealer.constant_proof().commitment_bytes(),
        *dealer.constant_proof().response_bytes(),
    )
}

#[test]
fn derived_dealer_repeats_and_verifies_at_n4_and_n7() {
    let root = DkgCustodyRootV1::from_bytes(Zeroizing::new([0x2a; 32])).unwrap();
    for (n, t) in [(4_u16, 2_u16), (7, 3)] {
        let parameters = parameters(t, n);
        let session = [n as u8; DKG_CUSTODY_SESSION_BYTES_V1];
        let mut seen = Vec::new();
        for seat in 1..=n {
            let derived = root.session(&session, seat).unwrap();
            let (_, first) = derived.dealer(&parameters).unwrap();
            let (_, again) = root.session(&session, seat).unwrap().dealer(&parameters).unwrap();
            let published = publication(&first);
            assert_eq!(published, publication(&again), "n={n} seat {seat}");
            assert_eq!(published.0.len(), usize::from(t));
            // An unmodified verifier accepts the derived publication.
            DasRenDealerCommitment::verify(
                &parameters,
                seat,
                &published.0,
                published.1,
                published.2,
            )
            .unwrap();
            assert!(!seen.contains(&published), "n={n}: two seats share a polynomial");
            seen.push(published);
        }
        let other = [n as u8 ^ 1; DKG_CUSTODY_SESSION_BYTES_V1];
        let (_, moved) = root.session(&other, 1).unwrap().dealer(&parameters).unwrap();
        assert_ne!(publication(&moved), seen[0], "n={n}: S must enter the polynomial");
    }
}

#[test]
fn derived_envelopes_repeat_for_the_same_aad_and_open_with_the_unmodified_receiver() {
    let root = DkgCustodyRootV1::from_bytes(Zeroizing::new([0x2b; 32])).unwrap();
    for (n, t) in [(4_u16, 2_u16), (7, 3)] {
        let parameters = parameters(t, n);
        let session = [0x40 | n as u8; DKG_CUSTODY_SESSION_BYTES_V1];
        let dealer = root.session(&session, 1).unwrap();
        let (secret, commitment) = dealer.dealer(&parameters).unwrap();
        let envelope = dealer.envelope_key().unwrap();
        for recipient in 1..=n {
            let receiver = root.session(&session, recipient).unwrap().receiver_key_pair().unwrap();
            let share = secret.private_share(&parameters, &commitment, recipient).unwrap();
            let aad = [b"edge".as_slice(), &recipient.to_be_bytes(), &[1]].concat();
            let later = [b"edge".as_slice(), &recipient.to_be_bytes(), &[2]].concat();
            let (kem, sealed) =
                seal_das_ren_private_share_derived(&share, receiver.public(), &aad, &envelope)
                    .unwrap();
            let (kem_again, sealed_again) =
                seal_das_ren_private_share_derived(&share, receiver.public(), &aad, &envelope)
                    .unwrap();
            assert_eq!(kem.ephemeral_public(), kem_again.ephemeral_public());
            assert_eq!(kem.kyber_ciphertext(), kem_again.kyber_ciphertext());
            assert_eq!(sealed, sealed_again, "n={n} recipient {recipient}");
            let (kem_later, sealed_later) =
                seal_das_ren_private_share_derived(&share, receiver.public(), &later, &envelope)
                    .unwrap();
            assert_ne!(kem.ephemeral_public(), kem_later.ephemeral_public());
            assert_ne!(kem.kyber_ciphertext(), kem_later.kyber_ciphertext());
            assert_ne!(sealed, sealed_later);
            for (kem, sealed, aad) in [(&kem, &sealed, &aad), (&kem_later, &sealed_later, &later)] {
                let opened = open_das_ren_private_share(
                    &parameters,
                    &commitment,
                    recipient,
                    receiver.secret(),
                    kem,
                    sealed,
                    aad,
                )
                .unwrap();
                assert_eq!(
                    *opened.components_for_authenticated_encryption(),
                    *share.components_for_authenticated_encryption()
                );
            }
            assert!(
                open_das_ren_private_share(
                    &parameters,
                    &commitment,
                    recipient,
                    receiver.secret(),
                    &kem,
                    &sealed,
                    &later,
                )
                .is_err()
            );
        }
        assert!(
            seal_das_ren_private_share_derived(
                &secret.private_share(&parameters, &commitment, 1).unwrap(),
                root.session(&session, 1).unwrap().receiver_key_pair().unwrap().public(),
                &[],
                &envelope,
            )
            .is_err()
        );
    }
}
