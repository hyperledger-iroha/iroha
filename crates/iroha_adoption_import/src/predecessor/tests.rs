//! The predecessor decoder's own rules: header and payload check order, the
//! I105 radix and sentinels, and the protocol-key derivations. The re-keying
//! vectors exercise it end to end (`crate::tests`,
//! `tests/account_rekey_vectors.rs`).

use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::account::{AccountController, MultisigMember, MultisigPolicy};

use super::*;
use crate::tests::{bytes, list, nested, retired_multisig, text, vectors};

const SORA: u16 = 0x02F1;
const TEST: u16 = 0x0171;

fn ed25519_key(seed: u8) -> PublicKey {
    KeyPair::from_seed(vec![seed; 32], Algorithm::Ed25519)
        .into_parts()
        .0
}

fn single(seed: u8) -> Vec<u8> {
    predecessor_id_bytes(&AccountController::single(ed25519_key(seed))).expect("encodes")
}

#[test]
fn header_checks_run_in_the_predecessor_order() {
    let mut id = single(1);
    // Extension bit first, even with a bad class and version.
    id[0] = 0xFF;
    assert_eq!(
        predecessor_controller(&id),
        Err(PredecessorAddressError::UnexpectedExtensionFlag)
    );
    // Then the class, before the version.
    id[0] = 0b0011_0010;
    assert_eq!(
        predecessor_controller(&id),
        Err(PredecessorAddressError::UnknownAddressClass(2))
    );
    id[0] = 0b0010_0010;
    assert_eq!(
        predecessor_controller(&id),
        Err(PredecessorAddressError::InvalidHeaderVersion(1))
    );
    // The commitment layout's header: normalization version 2.
    id[0] = 0x04;
    assert_eq!(
        predecessor_controller(&id),
        Err(PredecessorAddressError::InvalidNormVersion(2))
    );
    assert_eq!(
        predecessor_controller(&[]),
        Err(PredecessorAddressError::InvalidLength)
    );
    // A multisig header over a single-key payload.
    id[0] = PREDECESSOR_MULTISIG_HEADER;
    assert_eq!(
        predecessor_controller(&id),
        Err(PredecessorAddressError::UnsupportedAddressFormat)
    );
}

#[test]
fn payload_checks_run_in_the_predecessor_order() {
    let id = single(2);
    // An unknown tag.
    let mut tagged = id.clone();
    tagged[1] = 0x03;
    assert_eq!(
        predecessor_controller(&tagged),
        Err(PredecessorAddressError::UnknownControllerTag(3))
    );
    // The curve byte is checked before the length byte is read.
    assert_eq!(
        predecessor_controller(&[PREDECESSOR_SINGLE_KEY_HEADER, SINGLE_KEY_TAG, 0x06]),
        Err(PredecessorAddressError::UnknownCurve(6))
    );
    assert_eq!(
        predecessor_controller(&[PREDECESSOR_SINGLE_KEY_HEADER, SINGLE_KEY_TAG, 0x01]),
        Err(PredecessorAddressError::InvalidLength)
    );
    // A truncated key and a trailing byte.
    assert_eq!(
        predecessor_controller(&id[..id.len() - 1]),
        Err(PredecessorAddressError::InvalidLength)
    );
    let mut trailing = id.clone();
    trailing.push(0);
    assert_eq!(
        predecessor_controller(&trailing),
        Err(PredecessorAddressError::UnexpectedTrailingBytes)
    );
    // The extended form for a key that fits a one-byte length.
    let mut extended = vec![
        PREDECESSOR_SINGLE_KEY_HEADER,
        SINGLE_KEY_EXTENDED_TAG,
        0x01,
        0,
        32,
    ];
    extended.extend_from_slice(&id[4..]);
    assert_eq!(
        predecessor_controller(&extended),
        Err(PredecessorAddressError::InvalidLength)
    );
}

/// The member layout is checked for every member before any key is admitted,
/// and a zero weight is refused before the next member is read.
#[test]
fn multisig_members_are_preflighted_then_admitted() {
    let mut policy_members = vec![
        MultisigMember::new(ed25519_key(3), 1).expect("member"),
        MultisigMember::new(ed25519_key(4), 1).expect("member"),
    ];
    policy_members.sort_by(|left, right| {
        left.public_key()
            .to_bytes()
            .1
            .cmp(right.public_key().to_bytes().1)
    });
    let policy = MultisigPolicy::from_serialized(1, 2, policy_members).expect("policy");
    let id = predecessor_id_bytes(&AccountController::multisig(policy.clone())).expect("encodes");
    assert_eq!(
        predecessor_controller(&id),
        Ok(AccountController::multisig(policy))
    );
    // Header, tag, version, threshold (2), count (2), then the members.
    let first_member = 7;
    let second_member = first_member + 5 + 32;

    // An invalid first key and an unknown second curve: the curve wins.
    let mut both = id.clone();
    both[first_member + 5..first_member + 37].fill(0);
    both[second_member] = 0x06;
    assert_eq!(
        predecessor_controller(&both),
        Err(PredecessorAddressError::UnknownCurve(6))
    );
    // A zero first weight and an invalid second key: the weight wins.
    let mut weight = id.clone();
    weight[first_member + 1..first_member + 3].fill(0);
    weight[second_member + 5..second_member + 37].fill(0);
    assert_eq!(
        predecessor_controller(&weight),
        Err(PredecessorAddressError::InvalidMultisigPolicy(
            MultisigPolicyError::MemberWeightZero
        ))
    );
    // A threshold above the total weight fails the policy rules.
    let mut threshold = id.clone();
    threshold[3..5].copy_from_slice(&3_u16.to_be_bytes());
    assert!(matches!(
        predecessor_controller(&threshold),
        Err(PredecessorAddressError::InvalidMultisigPolicy(
            MultisigPolicyError::ThresholdExceedsTotal { .. }
        ))
    ));
    // A truncated last member.
    assert_eq!(
        predecessor_controller(&id[..id.len() - 1]),
        Err(PredecessorAddressError::InvalidLength)
    );
}

#[test]
fn id_bytes_round_trip_and_use_the_extended_form_only_for_long_keys() {
    let root = vectors();
    let mut extended = 0;
    for entry in list(&root, "positive") {
        let case = text(entry, "case_id");
        let retired = bytes(entry, "retired_id_hex");
        let controller = predecessor_controller(&retired).expect(case);
        assert_eq!(
            predecessor_id_bytes(&controller),
            Ok(retired.clone()),
            "{case}"
        );
        if retired[0] == PREDECESSOR_SINGLE_KEY_HEADER && retired[1] == SINGLE_KEY_EXTENDED_TAG {
            extended += 1;
            let AccountController::Single(key) = &controller else {
                panic!("{case}: a single key");
            };
            assert!(key.to_bytes().1.len() > usize::from(u8::MAX), "{case}");
        }
    }
    assert!(extended >= 3, "the vectors have long keys");
}

#[test]
fn literals_round_trip_under_every_sentinel() {
    let root = vectors();
    for entry in list(&root, "positive") {
        let case = text(entry, "case_id");
        let retired = bytes(entry, "retired_id_hex");
        let literal = predecessor_i105(&retired, SORA);
        assert_eq!(literal, nested(entry, "retired_i105", "sora"), "{case}");
        assert_eq!(
            predecessor_decode_i105(&literal, Some(SORA)),
            Ok((SORA, retired.clone())),
            "{case}"
        );
        for chain in [TEST, 0, 42, 9_999, u16::MAX] {
            let literal = predecessor_i105(&retired, chain);
            assert_eq!(
                predecessor_decode_i105(&literal, None),
                Ok((chain, retired.clone())),
                "{case}: {literal}"
            );
            assert_eq!(
                predecessor_decode_i105(&literal, Some(SORA)),
                Err(PredecessorAddressError::UnexpectedNetworkPrefix {
                    expected: SORA,
                    found: chain
                }),
                "{case}"
            );
        }
    }
    assert!(predecessor_i105(&single(5), 42).starts_with("n42"));
}

#[test]
fn literal_refusals_keep_the_predecessor_codes() {
    let literal = predecessor_i105(&single(6), SORA);
    assert_eq!(
        predecessor_decode_i105("", Some(SORA)),
        Err(PredecessorAddressError::MissingI105Sentinel)
    );
    assert_eq!(
        predecessor_decode_i105("0x02", Some(SORA)),
        Err(PredecessorAddressError::MissingI105Sentinel)
    );
    assert_eq!(
        predecessor_decode_i105("soraABCDEF", Some(SORA)),
        Err(PredecessorAddressError::I105TooShort)
    );
    assert_eq!(
        predecessor_decode_i105(&format!("{literal}0"), Some(SORA)),
        Err(PredecessorAddressError::InvalidI105Char('0'))
    );
    let mut changed: Vec<char> = literal.chars().collect();
    let last = changed.len() - 1;
    changed[last] = if changed[last] == '2' { '3' } else { '2' };
    let changed: String = changed.into_iter().collect();
    assert_eq!(
        predecessor_decode_i105(&changed, Some(SORA)),
        Err(PredecessorAddressError::ChecksumMismatch)
    );
    // Minamoto's chain under a numeric sentinel is no sentinel of it: `n7`
    // and `n75` are tried, and their payloads fail the checksum.
    let respelled = format!("n753{}", literal.strip_prefix("sora").expect("sora"));
    assert_eq!(
        predecessor_decode_i105(&respelled, Some(SORA)),
        Err(PredecessorAddressError::ChecksumMismatch)
    );
    // A numeric sentinel with a leading zero is not a sentinel.
    let padded = format!(
        "n042{}",
        predecessor_i105(&single(6), 42)
            .strip_prefix("n42")
            .expect("n42")
    );
    assert!(predecessor_decode_i105(&padded, None).is_err());
    // An overlong payload is a resource refusal before any symbol is read.
    let overlong = format!(
        "sora{}",
        "0".repeat(PREDECESSOR_MAX_DECODED_I105_SYMBOLS + 1)
    );
    let refused = predecessor_decode_i105(&overlong, Some(SORA)).expect_err("too long");
    assert_eq!(refused, PredecessorAddressError::DecodeResourceLimit);
    assert!(refused.is_resource_limit());
}

/// The predecessor registers an account with any policy of up to 65,535 members. The literals of
/// the largest policies that this release holds are longer than the bound of a claim.
#[test]
fn the_literal_of_every_policy_that_this_release_holds_decodes() {
    for (algorithm, members, encoded) in [
        // One more ML-DSA-87 member is above the limit of a policy.
        (Algorithm::MlDsa87, 50, 260_066),
        (Algorithm::Ed25519, 200, 15_815),
    ] {
        let mut keys: Vec<_> = (1..=members)
            .map(|seed| {
                let pair = KeyPair::from_seed(vec![seed; 32], algorithm);
                pair.public_key().to_bytes().1.to_vec()
            })
            .collect();
        keys.sort_unstable();
        let curve = CurveId::from_algorithm(algorithm).as_u8();
        let keys: Vec<_> = keys.iter().map(|key| (curve, 1, key.as_slice())).collect();
        let id = retired_multisig(1, 1, &keys);
        let literal = predecessor_i105(&id, TEST);
        let symbols = literal.strip_prefix("test").expect("test").chars().count();
        assert_eq!(
            predecessor_decode_i105(&literal, Some(TEST)),
            Ok((TEST, id.clone()))
        );
        let controller = predecessor_controller(&id).expect("a policy of this release");
        let policy = controller.multisig_policy().expect("a multisig account");
        assert_eq!(policy.canonical_encoded_len(), encoded);
        // The rule behind the bound: less than 0.62 symbols for each encoded byte.
        assert!(symbols * 100 < encoded * 62, "{algorithm:?}: {symbols}");
        assert_eq!(
            symbols > PREDECESSOR_MAX_I105_PAYLOAD_SYMBOLS,
            algorithm == Algorithm::MlDsa87
        );
    }
}

#[test]
fn the_radix_keeps_leading_zeros_and_round_trips() {
    for value in [
        vec![],
        vec![0],
        vec![0, 0, 0],
        vec![1],
        vec![0, 0, 255, 1],
        vec![104],
        vec![105],
        (0..=255).collect::<Vec<u8>>(),
        vec![0xFF; 97],
    ] {
        let digits = bytes_to_digits(&value);
        assert!(digits.iter().all(|&digit| u64::from(digit) < I105_BASE));
        let expected = if value.is_empty() { vec![0] } else { value };
        assert_eq!(digits_to_bytes(&digits), expected);
    }
    assert_eq!(bytes_to_digits(&[105]), vec![1, 0]);
    assert_eq!(digits_to_bytes(&[0, 1, 0]), vec![0, 105]);
    assert_eq!(digit_group(), (105_u64.pow(9), 9));
}

#[test]
fn every_symbol_has_its_digit() {
    for (digit, symbol) in I105_SYMBOLS.iter().enumerate() {
        let mut chars = symbol.chars();
        let character = chars.next().expect("one character");
        assert!(chars.next().is_none());
        assert_eq!(digit_of(character), u8::try_from(digit).ok());
    }
    assert_eq!(digit_of('0'), None);
    assert_eq!(digit_of('l'), None);
}

#[test]
fn sentinels_name_their_chains() {
    assert_eq!(sentinel(SORA), "sora");
    assert_eq!(sentinel(TEST), "test");
    assert_eq!(sentinel(0), "dev");
    assert_eq!(sentinel(753 + 1), "n754");
    assert_eq!(numeric_candidate("42rest", 2), Some((42, "rest")));
    assert_eq!(numeric_candidate("42rest", 3), None);
    assert_eq!(numeric_candidate("753x", 3), None, "753 is `sora`");
    assert_eq!(numeric_candidate("042x", 3), None, "a leading zero");
    assert_eq!(numeric_candidate("", 1), None);
}

#[test]
fn error_codes_and_key_admission_refusals() {
    for (error, code) in [
        (PredecessorAddressError::InvalidLength, "ERR_INVALID_LENGTH"),
        (
            PredecessorAddressError::UnknownControllerTag(3),
            "ERR_UNKNOWN_CONTROLLER_TAG",
        ),
        (
            PredecessorAddressError::UnexpectedTrailingBytes,
            "ERR_UNEXPECTED_TRAILING_BYTES",
        ),
        (
            PredecessorAddressError::KeyPayloadTooLong,
            "ERR_KEY_PAYLOAD_TOO_LONG",
        ),
        (
            PredecessorAddressError::MultisigMemberOverflow,
            "ERR_MULTISIG_MEMBER_OVERFLOW",
        ),
        (
            PredecessorAddressError::DecodeResourceLimit,
            "ERR_DECODE_RESOURCE_LIMIT",
        ),
    ] {
        assert_eq!(error.code_str(), code);
        assert_eq!(
            error.is_resource_limit(),
            code == "ERR_DECODE_RESOURCE_LIMIT"
        );
    }
    assert_eq!(
        PredecessorAddressError::of_key_admission(&AccountAddressError::InvalidPublicKey),
        PredecessorAddressError::InvalidPublicKey
    );
    assert_eq!(
        PredecessorAddressError::of_key_admission(&AccountAddressError::UnknownCurve(9)),
        PredecessorAddressError::UnknownCurve(9)
    );
    assert_eq!(
        PredecessorAddressError::of_key_admission(&AccountAddressError::DecodeResourceLimit),
        PredecessorAddressError::DecodeResourceLimit
    );
}

/// `iroha_crypto`'s pinned vector for the non-signing key before the cutover.
#[test]
fn non_signing_protocol_key_is_stable_and_framed() {
    let derived =
        predecessor_non_signing_key(b"iroha:test:protocol-account:v1", &[b"alpha", b"beta"]);
    assert_eq!(
        derived,
        predecessor_non_signing_key(b"iroha:test:protocol-account:v1", &[b"alpha", b"beta"])
    );
    assert_eq!(
        derived,
        [
            0xd6, 0xb6, 0xad, 0xe8, 0x95, 0x59, 0xb7, 0xd0, 0x84, 0x39, 0x88, 0xf5, 0xe0, 0x75,
            0x12, 0x78, 0x5d, 0x2d, 0x36, 0x37, 0xba, 0x7a, 0xf9, 0x9e, 0xba, 0x93, 0xf8, 0xc3,
            0x6c, 0x7a, 0x36, 0xa1,
        ]
    );
    assert_ne!(
        derived,
        predecessor_non_signing_key(b"iroha:test:protocol-account:v1", &[b"alph", b"abeta"])
    );
    assert_ne!(
        derived,
        predecessor_non_signing_key(
            b"iroha:test:other-protocol-account:v1",
            &[b"alpha", b"beta"]
        )
    );
    assert!(PublicKey::from_bytes(Algorithm::Ed25519, &derived).is_ok());
}

#[test]
fn non_signing_protocol_key_is_not_seeded_key_generation() {
    let fields: &[&[u8]] = &[b"public", b"inputs"];
    let derived = predecessor_non_signing_key(b"iroha:test:protocol-account:v1", fields);
    let seeded = KeyPair::try_from_seed(fields.concat(), Algorithm::Ed25519)
        .expect("non-zero fixture seed derives");
    assert_ne!(derived.as_slice(), seeded.public_key().to_bytes().1);
}
