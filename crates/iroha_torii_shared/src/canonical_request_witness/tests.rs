//! Captured complete-frame and borrowed-payload contracts for witness signing.

use iroha_crypto::{Algorithm, KeyPair, PublicKey, Signature};
use iroha_data_model::{
    account::{
        MULTISIG_POLICY_MAX_ENCODED_BYTES_V1, MultisigMember, MultisigPolicy, MultisigPolicyError,
    },
    soracloud::{CANONICAL_REQUEST_WITNESS_VERSION_V1, CanonicalRequestSignatureWitnessV1},
};

use super::*;

const SDK_FRAME: &[u8] =
    include_bytes!("../../tests/fixtures/canonical_request_witness_sdk_v1.bin");

fn captured_witness() -> CanonicalRequestWitnessV1 {
    let public_key: PublicKey =
        "ed0120CE7FA46C9DCE7EA4B125E2E36BDB63EA33073E7590AC92816AE1E861B7048B03"
            .parse()
            .expect("captured public test key");
    CanonicalRequestWitnessV1 {
        schema_version: CANONICAL_REQUEST_WITNESS_VERSION_V1,
        subject_account: AccountId::new(public_key),
        timestamp_ms: 42,
        nonce: "borrowed-wire-parity".to_owned(),
        canonical_request_hash: Hash::new(b"borrowed witness payload parity"),
        signatures: Vec::new(),
        policy: MultisigPolicy::new(
            1,
            vec![MultisigMember::new(public_key_clone(), 1).expect("member")],
        )
        .expect("1-of-1 policy"),
    }
}

fn public_key_clone() -> PublicKey {
    "ed0120CE7FA46C9DCE7EA4B125E2E36BDB63EA33073E7590AC92816AE1E861B7048B03"
        .parse()
        .expect("captured public test key")
}

#[derive(norito::derive::Encode, norito::derive::Decode, norito::NoritoSchema)]
#[norito_schema(
    name = "iroha_torii_shared::canonical_request_witness::tests::OwnedPayloadV1",
    frame = "iroha::client::canonical_request_witness_message::CanonicalRequestWitnessPayloadV1"
)]
struct OwnedCanonicalRequestWitnessPayloadV1 {
    schema_version: u16,
    subject_account: AccountId,
    timestamp_ms: u64,
    nonce: String,
    canonical_request_hash: Hash,
}

#[test]
fn shared_signing_message_preserves_captured_sdk_frame_and_fields() {
    let witness = captured_witness();
    let bytes = encode_signing_message(&witness, SDK_FRAME.len()).expect("exact captured bound");
    assert_eq!(bytes, SDK_FRAME);
    let view = norito::core::from_bytes_view(&bytes).expect("validated archive");
    assert_eq!(view.flags(), 0x02);
    assert_eq!(
        hex::encode(view.schema()),
        "ef8788d6a3ac039b7406e5ae7b6c673e"
    );
    assert_eq!(
        view.schema(),
        norito::schema::identity::frame_hash::<CanonicalRequestWitnessPayloadV1<'_>>()
    );
    let decoded = norito::decode_from_bytes::<OwnedCanonicalRequestWitnessPayloadV1>(&bytes)
        .expect("independent owned decoder");
    assert_eq!(decoded.schema_version, witness.schema_version);
    assert_eq!(decoded.subject_account, witness.subject_account);
    assert_eq!(decoded.timestamp_ms, witness.timestamp_ms);
    assert_eq!(decoded.nonce, witness.nonce);
    assert_eq!(
        decoded.canonical_request_hash,
        witness.canonical_request_hash
    );
}

#[test]
fn borrowed_witness_signature_payload_preserves_owned_wire_bytes() {
    fn encode_bare<T: SerializePayload>(value: &T) -> Vec<u8> {
        let mut bytes = Vec::new();
        let mut encoder = norito::core::Encoder::for_buffer(&mut bytes);
        norito::core::SerializePayload::serialize(value, &mut encoder)
            .expect("serialize bare witness payload");
        bytes
    }

    let witness = captured_witness();
    let borrowed = CanonicalRequestWitnessPayloadV1 {
        schema_version: witness.schema_version,
        subject_account: BorrowedCanonicalRequestAccountId(&witness.subject_account),
        timestamp_ms: witness.timestamp_ms,
        nonce: Cow::Borrowed(&witness.nonce),
        canonical_request_hash: witness.canonical_request_hash,
    };
    let owned = OwnedCanonicalRequestWitnessPayloadV1 {
        schema_version: witness.schema_version,
        subject_account: witness.subject_account.clone(),
        timestamp_ms: witness.timestamp_ms,
        nonce: witness.nonce.clone(),
        canonical_request_hash: witness.canonical_request_hash,
    };
    let _canonical = DecodeFlagsGuard::enter(norito::core::default_encode_flags());
    assert_eq!(encode_bare(&borrowed), encode_bare(&owned));
    let flags = norito::core::default_encode_flags() ^ norito::core::header_flags::COMPACT_LEN;
    let _flags = DecodeFlagsGuard::enter(flags);
    assert_eq!(encode_bare(&borrowed), encode_bare(&owned));
}

#[test]
fn signing_message_bounds_and_canonical_flags_restore_the_caller_context() {
    let witness = captured_witness();
    for flags in [0, 2, 4, 5, 6, 7, 0x20, 0x22, 0x26, 0x27] {
        let _flags = DecodeFlagsGuard::enter(flags);
        let current_flags = norito::core::effective_decode_flags();
        assert_eq!(
            encode_signing_message(&witness, SDK_FRAME.len()).expect("exact byte limit"),
            SDK_FRAME
        );
        assert_eq!(norito::core::effective_decode_flags(), current_flags);
        for limit in [0, SDK_FRAME.len() - 1] {
            assert!(matches!(
                encode_signing_message(&witness, limit),
                Err(BoundedEncodeError::FrameTooLarge { encoded_bytes, max_bytes })
                    if encoded_bytes == SDK_FRAME.len() && max_bytes == limit
            ));
            assert_eq!(norito::core::effective_decode_flags(), current_flags);
        }
    }
}

#[test]
fn signing_message_excludes_every_signature_entry() {
    let mut witness = captured_witness();
    let entry = CanonicalRequestSignatureWitnessV1 {
        member: 0,
        signature: Signature::from_bytes(&[0x11; 64]),
    };
    for count in [0, 1, 64] {
        witness.signatures = vec![entry.clone(); count];
        assert_eq!(
            encode_signing_message(&witness, SDK_FRAME.len()).expect("signatures are excluded"),
            SDK_FRAME
        );
    }
}

#[test]
fn signing_message_excludes_the_policy() {
    let mut witness = captured_witness();
    let other = KeyPair::from_seed(vec![0x42; 32], Algorithm::Ed25519);
    witness.policy = MultisigPolicy::new(
        2,
        vec![
            MultisigMember::new(public_key_clone(), 1).expect("member"),
            MultisigMember::new(other.public_key().clone(), 1).expect("member"),
        ],
    )
    .expect("2-of-2 policy");
    assert_eq!(
        encode_signing_message(&witness, SDK_FRAME.len()).expect("the policy is excluded"),
        SDK_FRAME
    );
}

/// An SM2 key whose distinguishing identifier has `distid_len` bytes: its
/// raw payload is `67 + distid_len` bytes.
fn sm2_key_with_distid_len(distid_len: usize, seed: &[u8]) -> PublicKey {
    let distid = "x".repeat(distid_len);
    let private = iroha_crypto::Sm2PrivateKey::from_seed(&distid, seed)
        .expect("SM2 distinguishing identifier");
    let payload = iroha_crypto::sm::encode_sm2_public_key_payload(
        &distid,
        &private.public_key().to_sec1_bytes(false),
    )
    .expect("SM2 payload");
    PublicKey::from_bytes(Algorithm::Sm2, &payload).expect("SM2 key")
}

fn members(algorithm: Algorithm, count: usize, seed_base: u8) -> Vec<MultisigMember> {
    (0..count)
        .map(|index| {
            let mut seed = vec![seed_base; 32];
            seed[..8].copy_from_slice(&(index as u64).to_le_bytes());
            let pair = KeyPair::from_seed(seed, algorithm);
            MultisigMember::new(pair.public_key().clone(), 1).expect("member")
        })
        .collect()
}

fn policy_of(members: Vec<MultisigMember>, threshold: u16) -> MultisigPolicy {
    MultisigPolicy::new(threshold, members).expect("policy")
}

fn n_of_n(algorithm: Algorithm, count: usize) -> MultisigPolicy {
    policy_of(
        members(algorithm, count, 0x5a),
        u16::try_from(count).expect("count"),
    )
}

/// The bare payload of `value` in the canonical layout, encoded for real.
fn canonical_payload<T: SerializePayload>(value: &T) -> Vec<u8> {
    let _flags = DecodeFlagsGuard::enter(norito::core::default_encode_flags());
    let mut bytes = Vec::new();
    let mut encoder = norito::core::Encoder::for_buffer(&mut bytes);
    SerializePayload::serialize(value, &mut encoder).expect("serialize payload");
    bytes
}

/// A field, sequence element or tuple member in the canonical layout: its
/// length prefix, then its payload.
fn framed_len(payload_len: usize) -> usize {
    norito::core::len_prefix_len_with_flags(payload_len, norito::core::default_encode_flags())
        + payload_len
}

/// A witness entry's signature of `algorithm`'s length; its bytes do not
/// affect any length.
fn entry(member: u16, algorithm: Algorithm) -> CanonicalRequestSignatureWitnessV1 {
    CanonicalRequestSignatureWitnessV1 {
        member,
        signature: Signature::from_bytes(&vec![0x5c; algorithm.signature_payload_len()]),
    }
}

/// The quantity the policy bound counts is the policy's canonical payload:
/// `canonical_encoded_len`, the exact-length counter and a real encoding agree.
#[test]
fn policy_bound_counts_the_canonical_policy_payload() {
    let ed25519 = KeyPair::from_seed(vec![1; 32], Algorithm::Ed25519);
    let ml_dsa_65 = KeyPair::from_seed(vec![2; 32], Algorithm::MlDsa);
    let policy = policy_of(
        vec![
            MultisigMember::new(ed25519.public_key().clone(), 1).expect("member"),
            MultisigMember::new(ml_dsa_65.public_key().clone(), 2).expect("member"),
            MultisigMember::new(sm2_key_with_distid_len(10, b"sm2-member"), 3).expect("member"),
        ],
        3,
    );
    let bytes = policy.canonical_encoded_len();
    assert_eq!(bytes, canonical_payload(&policy).len());
    let exact = {
        let _flags = DecodeFlagsGuard::enter(norito::core::default_encode_flags());
        SerializePayload::encoded_len_exact(&policy)
    };
    assert_eq!(exact, Some(bytes));
    // The ambient layout does not change the counted bytes.
    let _flags = DecodeFlagsGuard::enter(0);
    assert_eq!(policy.canonical_encoded_len(), bytes);
}

#[test]
fn policy_bound_quantity_is_the_policy_field_extent_in_the_witness_frame() {
    let mut witness = captured_witness();
    let small = witness.policy.canonical_encoded_len();
    let small_frame = norito::to_bytes(&witness).expect("encode witness").len();
    witness.policy = n_of_n(Algorithm::MlDsa, 3);
    let large = witness.policy.canonical_encoded_len();
    let large_frame = norito::to_bytes(&witness).expect("encode witness").len();
    assert_eq!(
        large_frame - small_frame,
        framed_len(large) - framed_len(small)
    );
}

/// Section 6.3's numbers, measured (spec rulings S6-Q3, P1 to P9). The
/// witness frame counts the canonical layout, where every key and signature
/// byte costs two bytes.
#[test]
#[allow(clippy::too_many_lines)]
fn witness_size_arithmetic_is_pinned() {
    // P1: the policy payload for N members of weight 1, threshold N, is
    // `base + N * increment`, where `base` steps up by one byte once the
    // members field's compact length prefix needs another byte.
    let policy_len = |algorithm, count| n_of_n(algorithm, count).canonical_encoded_len();
    let increment = |algorithm| policy_len(algorithm, 11) - policy_len(algorithm, 10);
    let ml_dsa_87_increment = increment(Algorithm::MlDsa87);
    let ml_dsa_87_base = policy_len(Algorithm::MlDsa87, 10) - 10 * ml_dsa_87_increment;
    let small_base = policy_len(Algorithm::MlDsa87, 1) - ml_dsa_87_increment;
    let first_large = (1..=10)
        .find(|&count| {
            policy_len(Algorithm::MlDsa87, count) == ml_dsa_87_base + count * ml_dsa_87_increment
        })
        .expect("the base settles by 10 members");
    for count in [first_large, 20, 40] {
        assert_eq!(
            policy_len(Algorithm::MlDsa87, count),
            ml_dsa_87_base + count * ml_dsa_87_increment,
            "the policy grows linearly up to the bound ({count} members)"
        );
    }
    let n_max = (MULTISIG_POLICY_MAX_ENCODED_BYTES_V1 - ml_dsa_87_base) / ml_dsa_87_increment;
    let ml_dsa_65_increment = increment(Algorithm::MlDsa);
    let ed25519_increment = increment(Algorithm::Ed25519);
    let max_policy = n_of_n(Algorithm::MlDsa87, n_max);
    let max_policy_len = max_policy.canonical_encoded_len();
    assert!(max_policy_len <= MULTISIG_POLICY_MAX_ENCODED_BYTES_V1);
    // One more member would pass the bound; the linearity above gives its
    // length without building a policy the bound refuses.
    assert!(
        ml_dsa_87_base + (n_max + 1) * ml_dsa_87_increment > MULTISIG_POLICY_MAX_ENCODED_BYTES_V1
    );

    // P2: one entry `{member, signature}`, as a sequence element.
    let entry_len = |algorithm| framed_len(canonical_payload(&entry(0, algorithm)).len());
    let ml_dsa_87_entry = entry_len(Algorithm::MlDsa87);
    let ml_dsa_65_entry = entry_len(Algorithm::MlDsa);
    let ed25519_entry = entry_len(Algorithm::Ed25519);

    // P3: the frame without `policy` and `signatures` and with a 50-byte
    // subject ID, which a record field frames as `3a` and its 58-byte bare
    // payload (section 2.3). Measured on this tree, whose subject ID still
    // embeds the policy, by replacing the subject field's bytes.
    const POST_FLIP_SUBJECT_FIELD: usize = 1 + 58;
    let witness_with =
        |policy: MultisigPolicy, signatures, nonce: String| CanonicalRequestWitnessV1 {
            schema_version: CANONICAL_REQUEST_WITNESS_VERSION_V1,
            subject_account: AccountId::new_multisig(policy.clone()),
            timestamp_ms: 1_765_432_100_000,
            nonce,
            canonical_request_hash: Hash::new(b"witness size arithmetic"),
            signatures,
            policy,
        };
    let post_flip_frame = |witness: &CanonicalRequestWitnessV1| {
        let step6_frame = norito::to_bytes(witness).expect("encode witness").len();
        let step6_subject = framed_len(canonical_payload(&witness.subject_account).len());
        step6_frame - step6_subject + POST_FLIP_SUBJECT_FIELD
    };
    let fixed_part = |nonce: String| {
        let witness = witness_with(n_of_n(Algorithm::Ed25519, 1), Vec::new(), nonce);
        let policy = framed_len(witness.policy.canonical_encoded_len());
        let signatures = framed_len(canonical_payload(&witness.signatures).len());
        (
            post_flip_frame(&witness) - policy - signatures,
            norito::to_bytes(&witness).expect("encode witness").len(),
        )
    };
    let (fixed_max_nonce, step6_frame_max_nonce) = fixed_part("n".repeat(256));
    let (fixed_client_nonce, step6_frame_client_nonce) = fixed_part("n".repeat(16));

    // P4: every one of the n_max ML-DSA-87 members signs.
    let worst = witness_with(
        max_policy.clone(),
        (0..n_max)
            .map(|member| entry(u16::try_from(member).expect("index"), Algorithm::MlDsa87))
            .collect(),
        "n".repeat(256),
    );
    let worst_frame = post_flip_frame(&worst);
    // The same witness as step 6 frames it, its subject ID still embedding
    // the policy.
    let worst_step6_frame = norito::to_bytes(&worst).expect("encode witness").len();
    let signatures_field = framed_len(canonical_payload(&worst.signatures).len());
    assert_eq!(
        worst_frame,
        fixed_max_nonce + framed_len(max_policy_len) + signatures_field
    );
    assert_eq!(
        signatures_field,
        framed_len(8 + n_max * ml_dsa_87_entry),
        "a sequence writes an 8-byte count before its elements"
    );

    // P4, 64 entries: the largest frame any admissible witness reaches, over
    // every account algorithm. Each entry names a distinct member, so the
    // signing members' keys share the policy bound with the rest of the
    // policy. An upper bound takes the policy at exactly the bound and the
    // largest entries whose members fit it: at most two algorithms `a` and
    // `b` (a linear program with two constraints has such an optimum), the
    // remaining entries from the cheapest member algorithm.
    let algorithms: Vec<(Algorithm, usize, usize)> = Algorithm::ALL
        .iter()
        .copied()
        .filter(|&algorithm| algorithm != Algorithm::Sm2)
        .map(|algorithm| (algorithm, increment(algorithm), entry_len(algorithm)))
        .collect();
    let &(cheapest, cheapest_increment, cheapest_entry) = algorithms
        .iter()
        .min_by_key(|(_, increment, _)| *increment)
        .expect("algorithms");
    // Torii's `CANONICAL_REQUEST_WITNESS_MAX_SIGNATURES_V1` (`app_auth.rs`).
    const MAX_ENTRIES: usize = 64;
    let member_budget = MULTISIG_POLICY_MAX_ENCODED_BYTES_V1 - ml_dsa_87_base;
    let mut worst_entries = (0, (cheapest, 0), (cheapest, 0), 0);
    for &(a, a_increment, a_entry) in &algorithms {
        for &(b, b_increment, b_entry) in &algorithms {
            for a_count in 0..=MAX_ENTRIES {
                for b_count in 0..=(MAX_ENTRIES - a_count) {
                    let used = a_count * a_increment + b_count * b_increment;
                    if used > member_budget {
                        break;
                    }
                    let rest = (MAX_ENTRIES - a_count - b_count)
                        .min((member_budget - used) / cheapest_increment);
                    let bytes = a_count * a_entry + b_count * b_entry + rest * cheapest_entry;
                    if bytes > worst_entries.0 {
                        worst_entries = (bytes, (a, a_count), (b, b_count), rest);
                    }
                }
            }
        }
    }
    let (worst_64_entries, (worst_a, worst_a_count), (worst_b, worst_b_count), worst_rest) =
        worst_entries;
    let worst_64_frame = fixed_max_nonce
        + framed_len(MULTISIG_POLICY_MAX_ENCODED_BYTES_V1)
        + framed_len(8 + worst_64_entries);
    // SM2 is left out above: its signature is 64 bytes, the smallest, so its
    // entries never outweigh the member key its policy entry costs.
    assert_eq!(Algorithm::Sm2.signature_payload_len(), 64);

    // P5: a 2-of-3 ML-DSA-65 witness with two signatures and a client nonce.
    let two_of_three = witness_with(
        policy_of(members(Algorithm::MlDsa, 3, 0x65), 2),
        vec![entry(0, Algorithm::MlDsa), entry(1, Algorithm::MlDsa)],
        "n".repeat(16),
    );
    let two_of_three_frame = post_flip_frame(&two_of_three);

    // P6: two ML-DSA-65 entries alone, as sequence elements.
    let two_ml_dsa_65_entries = 2 * ml_dsa_65_entry;

    // P7: today's (main) entry `{signer, signature}` with an ML-DSA-65 key,
    // through a mirror of main's entry type.
    #[derive(norito::derive::Encode)]
    struct MainEntry {
        signer: PublicKey,
        signature: Signature,
    }
    let main_entry = MainEntry {
        signer: KeyPair::from_seed(vec![7; 32], Algorithm::MlDsa)
            .public_key()
            .clone(),
        signature: entry(0, Algorithm::MlDsa).signature,
    };
    let two_main_entries = 2 * framed_len(canonical_payload(&main_entry).len());

    // P8: the bridge's 1-of-1 policy frame (section 6.7, 4,096 bytes).
    let one_of_one = |key: PublicKey| {
        norito::to_bytes(&policy_of(
            vec![MultisigMember::new(key, 1).expect("member")],
            1,
        ))
        .expect("encode policy frame")
        .len()
    };
    let ed25519_frame = one_of_one(
        KeyPair::from_seed(vec![8; 32], Algorithm::Ed25519)
            .public_key()
            .clone(),
    );
    let sm2_frame = |distid_len| one_of_one(sm2_key_with_distid_len(distid_len, b"bridge-policy"));
    let sm2_base = sm2_frame(0);
    // Each distinguishing-identifier byte costs two frame bytes; find the
    // largest identifier whose frame fits.
    let mut distid_len = (4_096 - sm2_base) / 2;
    while sm2_frame(distid_len) > 4_096 {
        distid_len -= 1;
    }
    assert!(sm2_frame(distid_len + 1) > 4_096);
    let largest_sm2_key = 67 + distid_len;

    // P9: the largest decoded witness whose header field fits nginx's
    // 8 KiB buffer, with the field name and `: `.
    let nginx_base64 = (8_192 - "X-Iroha-Witness: ".len()) / 4 * 4;
    let nginx_decoded = nginx_base64 / 4 * 3;

    let base64_len = |bytes: usize| bytes.div_ceil(3) * 4;
    println!(
        "P1 ML-DSA-87 policy: base {ml_dsa_87_base} from {first_large} members ({small_base} \
         below), +{ml_dsa_87_increment}/member, n_max {n_max} ({max_policy_len} bytes); \
         +{ml_dsa_65_increment}/ML-DSA-65 member, +{ed25519_increment}/Ed25519 member"
    );
    println!(
        "P2 entry: ML-DSA-87 {ml_dsa_87_entry}, ML-DSA-65 {ml_dsa_65_entry}, Ed25519 {ed25519_entry}"
    );
    println!(
        "P3 fixed part (post-flip subject): {fixed_max_nonce} (256-byte nonce), \
         {fixed_client_nonce} (16-byte nonce); step-6 frame with a 1-of-1 Ed25519 policy and \
         no entries: {step6_frame_max_nonce}, {step6_frame_client_nonce}"
    );
    println!(
        "P4 worst case: {worst_frame} bytes of 786432, base64 {}; as step 6 frames it \
         (subject embeds the policy): {worst_step6_frame}",
        base64_len(worst_frame)
    );
    println!(
        "P4 64 entries: {worst_64_frame} bytes of 786432 (entries {worst_64_entries}: \
         {worst_a_count} {worst_a}, {worst_b_count} {worst_b}, {worst_rest} {cheapest}); \
         per algorithm (member increment, entry): {algorithms:?}"
    );
    println!(
        "P5 2-of-3 ML-DSA-65: {two_of_three_frame} bytes, base64 {}",
        base64_len(two_of_three_frame)
    );
    println!(
        "P6 two ML-DSA-65 entries: {two_ml_dsa_65_entries} bytes, base64 {}",
        base64_len(two_ml_dsa_65_entries)
    );
    println!(
        "P7 two main ML-DSA-65 entries: {two_main_entries} bytes, base64 {}",
        base64_len(two_main_entries)
    );
    println!(
        "P8 1-of-1 policy frame: Ed25519 {ed25519_frame}; largest SM2 key {largest_sm2_key} \
         bytes (frame {})",
        sm2_frame(distid_len)
    );
    println!("P9 nginx 8 KiB: {nginx_base64} base64 characters, {nginx_decoded} bytes");

    assert!(
        worst_frame <= 786_432,
        "the worst case fits the decoded cap"
    );
    assert!(base64_len(worst_frame) <= 1_048_576);
    assert!(
        worst_64_frame <= 786_432,
        "every admissible witness fits the decoded cap (invariant (b) of open item 45)"
    );
    assert!(base64_len(worst_64_frame) <= 1_048_576);

    // The pinned values reported for section 6.3 and open item 28.
    assert_eq!(
        (ml_dsa_87_base, first_large, small_base, ml_dsa_87_increment),
        (16, 4, 15, 5_201),
        "P1 ML-DSA-87"
    );
    assert_eq!((n_max, max_policy_len), (50, 260_066), "P1 n_max");
    assert_eq!((ml_dsa_65_increment, ed25519_increment), (3_921, 79), "P1");
    assert_eq!(
        (ml_dsa_87_entry, ml_dsa_65_entry, ed25519_entry),
        (9_269, 6_633, 143),
        "P2"
    );
    assert_eq!(
        (
            fixed_max_nonce,
            fixed_client_nonce,
            step6_frame_max_nonce,
            step6_frame_client_nonce
        ),
        (404, 162, 547, 305),
        "P3"
    );
    assert_eq!(
        (worst_frame, base64_len(worst_frame)),
        (723_934, 965_248),
        "P4"
    );
    assert_eq!(worst_step6_frame, 983_951, "P4 as step 6 frames it");
    assert_eq!(
        (
            worst_64_frame,
            worst_64_entries,
            (worst_a, worst_a_count),
            (worst_b, worst_b_count),
            worst_rest
        ),
        (
            733_586,
            471_024,
            (Algorithm::MlDsa87, 36),
            (Algorithm::AigisSig2Sm3, 28),
            0
        ),
        "P4 with 64 entries"
    );
    assert_eq!(
        (two_of_three_frame, base64_len(two_of_three_frame)),
        (25_218, 33_624),
        "P5"
    );
    assert_eq!(
        (two_ml_dsa_65_entries, base64_len(two_ml_dsa_65_entries)),
        (13_266, 17_688),
        "P6"
    );
    assert_eq!(
        (two_main_entries, base64_len(two_main_entries)),
        (21_092, 28_124),
        "P7"
    );
    assert_eq!(
        (ed25519_frame, largest_sm2_key, sm2_frame(distid_len)),
        (133, 2_012, 4_096),
        "P8"
    );
    assert_eq!((nginx_base64, nginx_decoded), (8_172, 6_129), "P9");
}

/// A mirror of `MultisigPolicy`'s canonical layout that, unlike the policy,
/// can hold any members: the only way to write a policy over the bound.
#[derive(norito::derive::Encode)]
struct PolicyLayout {
    version: u8,
    threshold: u16,
    members: Vec<MultisigMember>,
}

/// A mirror of `CanonicalRequestWitnessV1`'s layout whose policy is a
/// [`PolicyLayout`].
#[derive(norito::derive::Encode)]
struct WitnessLayout {
    schema_version: u16,
    subject_account: AccountId,
    timestamp_ms: u64,
    nonce: String,
    canonical_request_hash: Hash,
    signatures: Vec<CanonicalRequestSignatureWitnessV1>,
    policy: PolicyLayout,
}

impl PolicyLayout {
    /// Threshold 1 over `members` in the policy's member order (algorithm
    /// name, then key bytes).
    fn threshold_one(mut members: Vec<MultisigMember>) -> Self {
        members.sort_by(|left, right| {
            let key = |member: &MultisigMember| {
                let (algorithm, bytes) = member.public_key().borrowed_parts().expect("key");
                (algorithm.as_static_str(), bytes.to_vec())
            };
            key(left).cmp(&key(right))
        });
        Self {
            version: MultisigPolicy::CURRENT_VERSION,
            threshold: 1,
            members,
        }
    }
}

/// `MULTISIG_POLICY_MAX_ENCODED_BYTES_V1` is the witness's only policy bound
/// (open item 45): a witness whose policy is exactly the bound decodes, and
/// the same witness one policy byte longer is refused by the policy's own
/// decode with `PolicyTooLarge`. No policy over the bound can be built.
#[test]
fn witness_policy_at_the_bound_decodes_and_one_byte_over_is_refused_by_the_policy_decode() {
    // 49 ML-DSA-87 members, then Ed25519 members and one SM2 member whose
    // distinguishing identifier fills the rest: each identifier byte costs
    // two payload bytes, and the Ed25519 count sets the parity.
    let members_with = |ed25519: usize, distid_len: usize| {
        let mut all = members(Algorithm::MlDsa87, 49, 0x87);
        all.extend(members(Algorithm::Ed25519, ed25519, 0x25));
        all.push(
            MultisigMember::new(sm2_key_with_distid_len(distid_len, b"bound"), 1).expect("member"),
        );
        all
    };
    let layout_len = |members: Vec<MultisigMember>| {
        canonical_payload(&PolicyLayout::threshold_one(members)).len()
    };
    let members_of_exactly = |target: usize| {
        (0..4)
            .find_map(|ed25519| {
                let start = 1_000;
                let delta = target.checked_sub(layout_len(members_with(ed25519, start)))?;
                if delta % 2 != 0 {
                    return None;
                }
                let candidate = members_with(ed25519, start + delta / 2);
                (layout_len(candidate.clone()) == target).then_some(candidate)
            })
            .expect("a composition of exactly the target length")
    };
    let bound = MULTISIG_POLICY_MAX_ENCODED_BYTES_V1;
    assert_eq!(bound, 262_144);

    let at = MultisigPolicy::new(1, members_of_exactly(bound)).expect("a policy at the bound");
    assert_eq!(at.canonical_encoded_len(), bound);
    let over = members_of_exactly(bound + 1);
    let too_large = MultisigPolicyError::PolicyTooLarge {
        encoded_bytes: bound + 1,
        max_bytes: bound,
    };
    assert_eq!(MultisigPolicy::new(1, over.clone()), Err(too_large));

    let witness = CanonicalRequestWitnessV1 {
        schema_version: CANONICAL_REQUEST_WITNESS_VERSION_V1,
        subject_account: AccountId::new(public_key_clone()),
        timestamp_ms: 1_765_432_100_000,
        nonce: "policy-bound".to_owned(),
        canonical_request_hash: Hash::new(b"policy bound"),
        signatures: vec![entry(0, Algorithm::MlDsa87)],
        policy: at.clone(),
    };
    let frame_of = |policy: PolicyLayout| {
        let layout = WitnessLayout {
            schema_version: witness.schema_version,
            subject_account: witness.subject_account.clone(),
            timestamp_ms: witness.timestamp_ms,
            nonce: witness.nonce.clone(),
            canonical_request_hash: witness.canonical_request_hash,
            signatures: witness.signatures.clone(),
            policy,
        };
        norito::core::frame_bare_with_header_flags::<CanonicalRequestWitnessV1>(
            &canonical_payload(&layout),
            norito::core::default_encode_flags(),
        )
        .expect("frame")
    };
    // The mirror writes the witness's own bytes.
    let at_frame = frame_of(PolicyLayout::threshold_one(at.members().to_vec()));
    assert_eq!(
        at_frame,
        norito::to_bytes(&witness).expect("encode witness")
    );
    assert_eq!(
        norito::decode_from_bytes::<CanonicalRequestWitnessV1>(&at_frame).expect("at the bound"),
        witness
    );

    let error = norito::decode_from_bytes::<CanonicalRequestWitnessV1>(&frame_of(
        PolicyLayout::threshold_one(over),
    ))
    .expect_err("one byte over");
    assert!(
        matches!(&error, norito::Error::Message(message) if *message == too_large.to_string()),
        "{error:?}"
    );
}
