//! Norito, JSON, schema and step-W3 tests of the authority witness types
//! (`specs/account_id_commitment.md` sections 5.2, 5.3 and 11 item 10).

use iroha_crypto::{KeyPair, PublicKey};
use norito::codec::{decode_adaptive, encode_adaptive};

use super::*;

/// RFC 8032 section 7.1 TEST 1, TEST 2 and TEST 3 public keys.
const RFC8032_TEST1: &str = "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a";
const RFC8032_TEST2: &str = "3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c";
const RFC8032_TEST3: &str = "fc51cd8e6218a1a38da47ed00230f0580816ed13ba3303ac5deb911548908025";
/// Vector V2's secp256k1 key (`fixtures/account/secp256k1_public_key.hex`).
const V2_SECP256K1: &str = "0312273e8810581e58948d3fb8f9e8ad53aaa21492ebb8703915bbb565a21b7fcc";

fn ed25519(text: &str) -> AuthorityWitnessMember {
    AuthorityWitnessMember::new(Algorithm::Ed25519, hex::decode(text).unwrap(), 1)
}

/// Vector V5: 2-of-3 Ed25519, members in canonical order.
fn v5_witness() -> AuthorityWitness {
    AuthorityWitness::Multisig(AuthorityWitnessPolicy::new(
        1,
        2,
        vec![
            ed25519(RFC8032_TEST2),
            ed25519(RFC8032_TEST1),
            ed25519(RFC8032_TEST3),
        ],
    ))
}

fn v5_controller() -> AccountController {
    let members = [RFC8032_TEST1, RFC8032_TEST2, RFC8032_TEST3].map(|text| {
        MultisigMember::new(
            PublicKey::from_bytes(Algorithm::Ed25519, &hex::decode(text).unwrap()).unwrap(),
            1,
        )
        .unwrap()
    });
    AccountController::multisig(MultisigPolicy::new(2, members.to_vec()).unwrap())
}

// --- Norito layout -------------------------------------------------------

/// A derived field: compact length prefix, then the payload.
fn field(payload: &[u8]) -> Vec<u8> {
    let mut out = varint(payload.len() as u64);
    out.extend_from_slice(payload);
    out
}

fn varint(mut value: u64) -> Vec<u8> {
    let mut out = Vec::new();
    loop {
        let byte = (value & 0x7f) as u8;
        value >>= 7;
        if value == 0 {
            out.push(byte);
            return out;
        }
        out.push(byte | 0x80);
    }
}

/// `Vec<u8>`: fixed `u64` count, then the raw bytes.
fn byte_vec(bytes: &[u8]) -> Vec<u8> {
    let mut out = (bytes.len() as u64).to_le_bytes().to_vec();
    out.extend_from_slice(bytes);
    out
}

/// The section 5.2 record, written from `norito.md` ("Derived Record Layout",
/// "Length Prefixes") in the default minor-0 compact layout: an enum variant is
/// its little-endian `u32` tag and its fields; every field is length-prefixed;
/// a sequence count is a fixed `u64`; an `Algorithm`, a derived fieldless enum,
/// is its wire tag as a little-endian `u32`.
fn expected_payload(witness: &AuthorityWitness) -> Vec<u8> {
    fn member(member: &AuthorityWitnessMember) -> Vec<u8> {
        let mut out = field(&(member.algorithm() as u32).to_le_bytes());
        out.extend(field(&byte_vec(member.key())));
        out.extend(field(&member.weight().to_le_bytes()));
        out
    }
    match witness {
        AuthorityWitness::Single { algorithm, key } => {
            let mut out = 0_u32.to_le_bytes().to_vec();
            out.extend(field(&(*algorithm as u32).to_le_bytes()));
            out.extend(field(&byte_vec(key)));
            out
        }
        AuthorityWitness::Multisig(policy) => {
            let mut members = (policy.members().len() as u64).to_le_bytes().to_vec();
            for entry in policy.members() {
                members.extend(field(&member(entry)));
            }
            let mut record = field(&[policy.version()]);
            record.extend(field(&policy.threshold().to_le_bytes()));
            record.extend(field(&members));
            let mut out = 1_u32.to_le_bytes().to_vec();
            out.extend(field(&record));
            out
        }
    }
}

/// The payload of a framed encoding, after checking the header.
fn framed_payload(frame: &[u8]) -> &[u8] {
    const HEADER: usize = 40;
    assert_eq!(&frame[..4], b"NRT0");
    assert_eq!(frame[HEADER - 1], 0x02, "default frames use COMPACT_LEN");
    let declared = u64::from_le_bytes(frame[23..31].try_into().unwrap());
    assert_eq!(declared as usize, frame.len() - HEADER);
    &frame[HEADER..]
}

#[test]
fn single_key_payload_is_pinned() {
    // V1: tag 0, field(u32 Ed25519 = 0), field(u64 count 32 · key).
    let witness = AuthorityWitness::single(Algorithm::Ed25519, hex::decode(RFC8032_TEST1).unwrap());
    let expected = format!("00000000040000000028{}{RFC8032_TEST1}", "2000000000000000");
    assert_eq!(hex::encode(encode_adaptive(&witness)), expected);
    assert_eq!(encode_adaptive(&witness), expected_payload(&witness));
    // V2: secp256k1 has wire tag 1 and a 33-byte key.
    let witness =
        AuthorityWitness::single(Algorithm::Secp256k1, hex::decode(V2_SECP256K1).unwrap());
    let expected = format!("00000000040100000029{}{V2_SECP256K1}", "2100000000000000");
    assert_eq!(hex::encode(encode_adaptive(&witness)), expected);
}

#[test]
fn repeated_fee_witness_lengths_keep_every_codec_charge_and_refusal() {
    use norito::core::{
        EncodeWorkBudget, EncodeWorkLimits, with_bounded_encode_work, with_cumulative_encode_work,
    };
    let first = AuthorityWitness::single(Algorithm::Ed25519, hex::decode(RFC8032_TEST1).unwrap());
    assert_eq!(
        first.try_encoded_len().unwrap(),
        expected_payload(&first).len()
    );
    for witness in [
        AuthorityWitness::single(Algorithm::Ed25519, hex::decode(RFC8032_TEST2).unwrap()),
        AuthorityWitness::single(Algorithm::Ed25519, vec![0; 32]),
        AuthorityWitness::single(Algorithm::Ed25519, vec![0; 31]),
        AuthorityWitness::single(Algorithm::Ed25519, vec![0; 128]),
        AuthorityWitness::single(Algorithm::Secp256k1, hex::decode(V2_SECP256K1).unwrap()),
        v5_witness(),
    ] {
        let expected = encode_adaptive(&witness).len();
        assert_eq!(witness.try_encoded_len().unwrap(), expected);
        let measure = |fee: bool, operations: usize| {
            let mut budget = EncodeWorkBudget::new(usize::MAX, usize::MAX);
            let result = with_cumulative_encode_work(&mut budget, || {
                with_bounded_encode_work(
                    EncodeWorkLimits {
                        max_frame_bytes: usize::MAX,
                        max_byte_visits: usize::MAX,
                        max_operations: operations,
                        max_depth: 256,
                    },
                    || {
                        if fee {
                            witness.try_encoded_len()
                        } else {
                            let _flags = norito::core::DecodeFlagsGuard::enter(
                                norito::core::default_encode_flags(),
                            );
                            norito::core::encoded_payload_len(&witness)
                        }
                    },
                )
            });
            (
                result.ok().and_then(Result::ok),
                budget.remaining_byte_visits(),
                budget.remaining_operations(),
            )
        };
        let charged = measure(true, usize::MAX);
        assert_eq!(charged.0, Some(expected));
        assert_eq!(charged, measure(false, usize::MAX));
        assert_eq!(measure(true, 0).0, None);
        assert_eq!(measure(true, 0), measure(false, 0));
    }
}

#[test]
fn multisig_payload_is_pinned() {
    // V5: tag 1, then the policy record.
    // A member: field(u32 algorithm) 5 bytes, field(key) 41, field(weight) 3.
    let member = |key: &str| format!("040000000028{}{key}020100", "2000000000000000");
    let members = [RFC8032_TEST2, RFC8032_TEST1, RFC8032_TEST3]
        .map(|key| format!("31{}", member(key)))
        .concat();
    let sequence = format!("{}{members}", "0300000000000000");
    // 8 + 3 · 50 = 158 bytes: the two-byte varint 0x9e 0x01.
    assert_eq!(sequence.len() / 2, 158);
    let record = format!("0101020200{}{sequence}", "9e01");
    // 2 + 3 + 2 + 158 = 165 bytes: 0xa5 0x01.
    assert_eq!(record.len() / 2, 165);
    let expected = format!("01000000{}{record}", "a501");
    let witness = v5_witness();
    assert_eq!(hex::encode(encode_adaptive(&witness)), expected);
    assert_eq!(encode_adaptive(&witness), expected_payload(&witness));
}

#[test]
fn norito_round_trips_every_variant_and_algorithm() {
    // The decoder validates no key and no policy shape, so bytes that are no
    // key, an empty policy and an unknown version all round-trip.
    let mut witnesses: Vec<AuthorityWitness> = Algorithm::ALL
        .iter()
        .enumerate()
        .map(|(index, algorithm)| {
            AuthorityWitness::single(*algorithm, vec![index as u8; index * 7])
        })
        .collect();
    witnesses.push(v5_witness());
    witnesses.push(AuthorityWitness::Multisig(AuthorityWitnessPolicy::new(
        1,
        3,
        Algorithm::ALL
            .iter()
            .map(|algorithm| AuthorityWitnessMember::new(*algorithm, vec![0xA5; 3], 1))
            .collect(),
    )));
    witnesses.push(AuthorityWitness::Multisig(AuthorityWitnessPolicy::new(
        0,
        0,
        Vec::new(),
    )));
    for witness in witnesses {
        let payload = encode_adaptive(&witness);
        assert_eq!(payload, expected_payload(&witness));
        norito::codec::verify_exact_payload(&witness, &payload).expect("exact payload");
        let frame = norito::to_bytes(&witness).unwrap();
        assert_eq!(framed_payload(&frame), payload.as_slice());
        assert_eq!(
            norito::core::decode_from_bytes::<AuthorityWitness>(&frame).unwrap(),
            witness
        );
        let canonical = norito::encode_canonical(&witness).unwrap();
        assert_eq!(
            norito::decode_canonical::<AuthorityWitness>(&canonical).unwrap(),
            witness
        );
        if let AuthorityWitness::Multisig(policy) = &witness {
            let frame = norito::to_bytes(policy).unwrap();
            assert_eq!(
                &norito::core::decode_from_bytes::<AuthorityWitnessPolicy>(&frame).unwrap(),
                policy
            );
            for member in policy.members() {
                let frame = norito::to_bytes(member).unwrap();
                assert_eq!(
                    &norito::core::decode_from_bytes::<AuthorityWitnessMember>(&frame).unwrap(),
                    member
                );
            }
        }
    }
}

#[test]
fn decoding_checks_the_framing_and_the_algorithm_tag() {
    let valid = encode_adaptive(&AuthorityWitness::single(
        Algorithm::Ed25519,
        vec![0x11; 31],
    ));
    // Thirty-one bytes are no Ed25519 key, and decoding does not care.
    assert!(decode_adaptive::<AuthorityWitness>(&valid).is_ok());

    // Every Algorithm wire tag past the last one is refused (bytes 5..9 are
    // the little-endian tag).
    for tag in [Algorithm::ALL.len() as u32, 0x7f, 0xff, 0x100, u32::MAX] {
        let mut bytes = valid.clone();
        bytes[5..9].copy_from_slice(&tag.to_le_bytes());
        assert!(
            decode_adaptive::<AuthorityWitness>(&bytes).is_err(),
            "algorithm tag {tag}"
        );
    }
    // A variant tag other than 0 and 1.
    let mut bytes = valid.clone();
    bytes[0] = 2;
    assert!(decode_adaptive::<AuthorityWitness>(&bytes).is_err());
    // A key count (bytes 10..18) that disagrees with its field length.
    let mut bytes = valid.clone();
    bytes[10] = 32;
    assert!(decode_adaptive::<AuthorityWitness>(&bytes).is_err());
    // Truncated.
    assert!(decode_adaptive::<AuthorityWitness>(&valid[..valid.len() - 1]).is_err());
    // A trailing byte breaks the exact frame.
    let mut frame = norito::encode_canonical(&AuthorityWitness::single(
        Algorithm::Ed25519,
        vec![0x11; 31],
    ))
    .unwrap();
    frame.push(0);
    assert!(norito::decode_canonical::<AuthorityWitness>(&frame).is_err());
}

// --- JSON ----------------------------------------------------------------

fn json_witnesses() -> Vec<(AuthorityWitness, AccountController)> {
    let single = |pair: KeyPair| {
        let key = pair.public_key().clone();
        let (algorithm, payload) = key.to_bytes();
        (
            AuthorityWitness::single(algorithm, payload.to_vec()),
            AccountController::single(key),
        )
    };
    vec![
        single(KeyPair::from_seed(vec![1; 32], Algorithm::Ed25519)),
        single(KeyPair::from_seed(vec![2; 32], Algorithm::Secp256k1)),
        single(KeyPair::from_seed(vec![3; 32], Algorithm::MlDsa)),
        (v5_witness(), v5_controller()),
    ]
}

#[test]
fn json_is_the_account_controller_form() {
    for (witness, controller) in json_witnesses() {
        let json = norito::json::to_json(&witness).unwrap();
        assert_eq!(json, norito::json::to_json(&controller).unwrap());
        assert_eq!(
            norito::json::from_str::<AuthorityWitness>(&json).unwrap(),
            witness
        );
        let value: norito::json::Value = norito::json::from_str(&json).unwrap();
        assert_eq!(
            <AuthorityWitness as norito::json::JsonDeserialize>::json_from_value(&value).unwrap(),
            witness
        );
        let bounded = norito::json::to_json_bounded(&witness, json.len()).unwrap();
        assert_eq!(bounded, json);
        assert!(norito::json::to_json_bounded(&witness, json.len() - 1).is_err());
    }
    let json = norito::json::to_json(&v5_witness()).unwrap();
    assert!(json.starts_with(
        "{\"kind\":\"Multisig\",\"payload\":{\"version\":1,\"threshold\":2,\"members\":[{\"public_key\":\"ed0120"
    ));
    let single = AuthorityWitness::single(Algorithm::Ed25519, hex::decode(RFC8032_TEST1).unwrap());
    assert_eq!(
        norito::json::to_json(&single).unwrap(),
        format!(
            "{{\"kind\":\"Single\",\"payload\":\"ed0120{}\"}}",
            RFC8032_TEST1.to_ascii_uppercase()
        )
    );
}

#[test]
fn json_decodes_no_key() {
    // Thirty-one bytes are no Ed25519 key: the controller decoder refuses
    // them, the witness decoder reads them.
    let json = format!(
        "{{\"kind\":\"Single\",\"payload\":\"ed011f{}\"}}",
        "11".repeat(31)
    );
    assert!(norito::json::from_str::<AccountController>(&json).is_err());
    assert_eq!(
        norito::json::from_str::<AuthorityWitness>(&json).unwrap(),
        AuthorityWitness::single(Algorithm::Ed25519, vec![0x11; 31])
    );
    // Nor does it validate the policy: members out of order, zero weight.
    let json = format!(
        "{{\"kind\":\"Multisig\",\"payload\":{{\"version\":1,\"threshold\":9,\"members\":[\
         {{\"public_key\":\"ed0120{t3}\",\"weight\":0}},{{\"public_key\":\"ed0120{t1}\",\"weight\":1}}]}}}}",
        t3 = RFC8032_TEST3.to_ascii_uppercase(),
        t1 = RFC8032_TEST1.to_ascii_uppercase(),
    );
    let witness = norito::json::from_str::<AuthorityWitness>(&json).unwrap();
    assert!(matches!(
        witness.check_structure(),
        Err(WitnessStructureError::Policy(_))
    ));
}

#[test]
fn json_refuses_malformed_forms() {
    let key = format!("ed0120{}", RFC8032_TEST1.to_ascii_uppercase());
    for json in [
        // Unknown kind.
        format!("{{\"kind\":\"Protocol\",\"payload\":\"{key}\"}}"),
        // Missing payload.
        "{\"kind\":\"Single\"}".to_owned(),
        // A key that is not canonical multihash text.
        format!("{{\"kind\":\"Single\",\"payload\":\"ed0120{RFC8032_TEST1}\"}}"),
        format!("{{\"kind\":\"Single\",\"payload\":\"ed25519:{key}\"}}"),
        "{\"kind\":\"Single\",\"payload\":\"ff0101AA\"}".to_owned(),
        "{\"kind\":\"Single\",\"payload\":7}".to_owned(),
        // An unknown member field, a missing weight, a missing field.
        format!(
            "{{\"kind\":\"Multisig\",\"payload\":{{\"version\":1,\"threshold\":1,\"members\":[\
             {{\"public_key\":\"{key}\",\"weight\":1,\"extra\":0}}]}}}}"
        ),
        format!(
            "{{\"kind\":\"Multisig\",\"payload\":{{\"version\":1,\"threshold\":1,\"members\":[\
             {{\"public_key\":\"{key}\"}}]}}}}"
        ),
        format!(
            "{{\"kind\":\"Multisig\",\"payload\":{{\"version\":1,\"members\":[\
             {{\"public_key\":\"{key}\",\"weight\":1}}]}}}}"
        ),
        // A member key spelled as the witness's own field names.
        format!(
            "{{\"kind\":\"Multisig\",\"payload\":{{\"version\":1,\"threshold\":1,\"members\":[\
             {{\"algorithm\":\"ed25519\",\"key\":\"{RFC8032_TEST1}\",\"weight\":1}}]}}}}"
        ),
    ] {
        assert!(
            norito::json::from_str::<AuthorityWitness>(&json).is_err(),
            "{json}"
        );
    }
}

// --- Step W3 -------------------------------------------------------------

fn malformed_key(algorithm: Algorithm) -> impl Fn(Result<(), WitnessStructureError>) -> bool {
    move |result| matches!(result, Err(WitnessStructureError::MalformedKey { algorithm: found, .. }) if found == algorithm)
}

#[test]
fn well_formed_witnesses_pass_step_w3() {
    let single = AuthorityWitness::single(Algorithm::Ed25519, hex::decode(RFC8032_TEST1).unwrap());
    assert_eq!(single.check_structure(), Ok(()));
    assert_eq!(single.view().check_structure(), Ok(()));
    assert_eq!(v5_witness().check_structure(), Ok(()));
    // A view built from a controller passes the same check.
    let controller = v5_controller();
    let view = AuthorityWitnessRef::try_from_controller(&controller).unwrap();
    assert_eq!(view.check_structure(), Ok(()));
    let secp = AuthorityWitness::single(Algorithm::Secp256k1, hex::decode(V2_SECP256K1).unwrap());
    assert_eq!(secp.check_structure(), Ok(()));
}

#[test]
fn single_key_structure_failures() {
    let check =
        |algorithm, key: Vec<u8>| AuthorityWitness::single(algorithm, key).check_structure();
    let test1 = hex::decode(RFC8032_TEST1).unwrap();
    // Length.
    assert!(malformed_key(Algorithm::Ed25519)(check(
        Algorithm::Ed25519,
        test1[..31].to_vec()
    )));
    assert!(malformed_key(Algorithm::Ed25519)(check(
        Algorithm::Ed25519,
        [test1.as_slice(), &[0]].concat()
    )));
    // All-zero material.
    assert!(malformed_key(Algorithm::Ed25519)(check(
        Algorithm::Ed25519,
        vec![0; 32]
    )));
    // secp256k1 compression prefix.
    let mut secp = hex::decode(V2_SECP256K1).unwrap();
    secp[0] = 0x04;
    assert!(malformed_key(Algorithm::Secp256k1)(check(
        Algorithm::Secp256k1,
        secp
    )));
    // SM2: identifier length that disagrees with the payload, and a SEC1 tag
    // other than 0x04.
    let mut sm2 = vec![0x00, 0x02, b'i', b'd', 0x04];
    sm2.extend([0x5a; 64]);
    assert_eq!(check(Algorithm::Sm2, sm2.clone()), Ok(()));
    let mut long_identifier = sm2.clone();
    long_identifier[1] = 0x03;
    assert!(malformed_key(Algorithm::Sm2)(check(
        Algorithm::Sm2,
        long_identifier
    )));
    let mut tag = sm2;
    tag[4] = 0x02;
    assert!(malformed_key(Algorithm::Sm2)(check(Algorithm::Sm2, tag)));
}

#[test]
fn multisig_structure_failures() {
    let policy = |version, threshold, members| {
        AuthorityWitness::Multisig(AuthorityWitnessPolicy::new(version, threshold, members))
            .check_structure()
    };
    let canonical = || {
        vec![
            ed25519(RFC8032_TEST2),
            ed25519(RFC8032_TEST1),
            ed25519(RFC8032_TEST3),
        ]
    };
    let refused = |error| Err(WitnessStructureError::Policy(error));
    assert_eq!(policy(1, 2, canonical()), Ok(()));
    for version in [0, 2] {
        assert_eq!(
            policy(version, 2, canonical()),
            refused(CommitmentInputError::UnsupportedPolicyVersion(version))
        );
    }
    assert_eq!(
        policy(1, 1, Vec::new()),
        refused(CommitmentInputError::MemberCount)
    );
    assert_eq!(
        policy(
            1,
            1,
            vec![ed25519(RFC8032_TEST1); usize::from(u16::MAX) + 1]
        ),
        refused(CommitmentInputError::MemberCount)
    );
    // Order: swapped, and a repeated key.
    let mut swapped = canonical();
    swapped.swap(0, 1);
    assert_eq!(
        policy(1, 2, swapped),
        refused(CommitmentInputError::NonCanonicalMemberOrder)
    );
    let repeated = vec![ed25519(RFC8032_TEST1), ed25519(RFC8032_TEST1)];
    assert_eq!(
        policy(1, 1, repeated),
        refused(CommitmentInputError::NonCanonicalMemberOrder)
    );
    // Weights and threshold.
    let mut zero_weight = canonical();
    zero_weight[1] =
        AuthorityWitnessMember::new(Algorithm::Ed25519, hex::decode(RFC8032_TEST1).unwrap(), 0);
    assert_eq!(
        policy(1, 1, zero_weight),
        refused(CommitmentInputError::ZeroWeight)
    );
    assert_eq!(
        policy(1, 0, canonical()),
        refused(CommitmentInputError::ZeroThreshold)
    );
    assert_eq!(
        policy(1, 4, canonical()),
        refused(CommitmentInputError::ThresholdAboveTotalWeight)
    );
    // A member key that is not structurally a key of its algorithm, in its
    // canonical place (algorithm name "ed25519" < "secp256k1").
    let mut members = canonical();
    members.push(AuthorityWitnessMember::new(
        Algorithm::Secp256k1,
        vec![0x04; 33],
        1,
    ));
    assert!(malformed_key(Algorithm::Secp256k1)(policy(1, 2, members)));
}

#[test]
fn a_witness_that_passes_step_w3_has_a_commitment() {
    // W3 runs the commitment's own shape rules (section 3.2), so W4 never
    // meets a witness it cannot hash.
    for witness in [
        AuthorityWitness::single(Algorithm::Ed25519, hex::decode(RFC8032_TEST1).unwrap()),
        v5_witness(),
    ] {
        assert_eq!(witness.check_structure(), Ok(()));
        assert!(witness.commitment_id_bytes().is_ok());
    }
}

// --- Schema --------------------------------------------------------------

#[test]
fn schema_names_and_layout() {
    use iroha_schema::{IntoSchema, Metadata};
    assert_eq!(
        <AuthorityWitness as norito::NoritoSchema>::nominal_name(),
        "iroha_data_model::account::witness::AuthorityWitness"
    );
    assert_eq!(
        <AuthorityWitnessPolicy as norito::NoritoSchema>::nominal_name(),
        "iroha_data_model::account::witness::AuthorityWitnessPolicy"
    );
    assert_eq!(
        <AuthorityWitnessMember as norito::NoritoSchema>::nominal_name(),
        "iroha_data_model::account::witness::AuthorityWitnessMember"
    );
    let frame = norito::encode_canonical(&v5_witness()).unwrap();
    assert_eq!(
        frame[6..22],
        norito::schema::identity::frame_hash::<AuthorityWitness>()
    );

    let schema = AuthorityWitness::schema();
    let Some(Metadata::Enum(witness)) = schema.get::<AuthorityWitness>() else {
        panic!("AuthorityWitness is an enum");
    };
    let variants: Vec<(&str, u32)> = witness
        .variants
        .iter()
        .map(|variant| (variant.tag.as_str(), variant.discriminant))
        .collect();
    assert_eq!(variants, [("Single", 0), ("Multisig", 1)]);
    let fields = |metadata: Option<&Metadata>| -> Vec<String> {
        let Some(Metadata::Struct(fields)) = metadata else {
            panic!("a struct with named fields");
        };
        fields
            .declarations
            .iter()
            .map(|field| field.name.clone())
            .collect()
    };
    assert_eq!(
        fields(schema.get::<AuthorityWitnessPolicy>()),
        ["version", "threshold", "members"]
    );
    assert_eq!(
        fields(schema.get::<AuthorityWitnessMember>()),
        ["algorithm", "key", "weight"]
    );
}
