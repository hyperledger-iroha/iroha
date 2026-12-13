//! The stored multisig policy bound (R3): its size from the encoder, and its
//! refusal before any member key is compared or decoded.

use super::*;
use crate::account::{AuthorityWitness, AuthorityWitnessRef, CommitmentInputError};
use crate::account::{AuthorityWitnessMember, AuthorityWitnessPolicy, WitnessStructureError};
use iroha_crypto::KeyPair;
use norito::core::DecodeFromSlice;

/// The policy's bare payload as the codec writes it in the default layout.
fn payload(policy: &MultisigPolicy) -> Vec<u8> {
    let _layout = norito::core::DecodeFlagsGuard::enter(norito::core::default_encode_flags());
    let (payload, flags) = norito::codec::encode_with_header_flags(policy);
    assert_eq!(flags, norito::core::default_encode_flags());
    payload
}

fn keys(algorithm: Algorithm, count: usize, seed_base: u8) -> Vec<PublicKey> {
    (0..count)
        .map(|index| {
            let mut seed = vec![seed_base; 32];
            seed[..8].copy_from_slice(&(index as u64).to_le_bytes());
            KeyPair::from_seed(seed, algorithm).public_key().clone()
        })
        .collect()
}

fn members(algorithm: Algorithm, count: usize, seed_base: u8) -> Vec<MultisigMember> {
    keys(algorithm, count, seed_base)
        .into_iter()
        .map(|key| MultisigMember::new(key, 1).expect("member"))
        .collect()
}

/// An `n`-of-`n` policy value built without validation, members sorted as the
/// constructor sorts them.
fn unchecked(mut members: Vec<MultisigMember>) -> MultisigPolicy {
    members.sort_unstable_by(|left, right| {
        policy_key(left.public_key())
            .unwrap()
            .cmp(&policy_key(right.public_key()).unwrap())
    });
    MultisigPolicy {
        version: MultisigPolicy::CURRENT_VERSION,
        threshold: u16::try_from(members.len()).unwrap(),
        members,
    }
}

fn too_large(encoded_bytes: usize) -> MultisigPolicyError {
    MultisigPolicyError::PolicyTooLarge {
        encoded_bytes,
        max_bytes: MULTISIG_POLICY_MAX_ENCODED_BYTES_V1,
    }
}

/// The policy part that does not grow with the members, past the point where
/// the members field's length prefix takes three bytes (16,384 bytes).
const BASE: usize = 16;

/// t6: the per-member increment of each algorithm and the largest member count
/// within the bound, measured on the policy alone with the encoder, pinned, and
/// equal to the length arithmetic the checks use.
#[test]
fn policy_bound_member_counts_are_computed_from_the_encoder() {
    // (algorithm, member increment, largest n-of-n policy within the bound,
    // whether the largest policy is built here). SM2 keys vary in length.
    let pinned = [
        (Algorithm::Ed25519, 79, 3_318, true),
        (Algorithm::Secp256k1, 81, 3_236, false),
        (Algorithm::BlsNormal, 111, 2_361, false),
        (Algorithm::BlsSmall, 209, 1_254, false),
        (Algorithm::MlDsa, 3_921, 66, true),
        (Algorithm::Gost3410_2012_256ParamSetA, 145, 1_807, false),
        (Algorithm::Gost3410_2012_512ParamSetA, 273, 960, false),
        (Algorithm::MlDsa87, 5_201, 50, true),
        (Algorithm::AigisSig2Sm3, 2_641, 99, true),
    ];
    for (algorithm, increment, largest, build) in pinned {
        let small = |count| {
            let policy = unchecked(members(algorithm, count, 0x5a));
            let len = payload(&policy).len();
            assert_eq!(
                policy.canonical_encoded_len(),
                len,
                "{algorithm} arithmetic"
            );
            len
        };
        assert_eq!(
            small(11) - small(10),
            increment,
            "{algorithm} member increment"
        );
        let measured = (MULTISIG_POLICY_MAX_ENCODED_BYTES_V1 - BASE) / increment;
        assert_eq!(measured, largest, "{algorithm} largest member count");
        if !build {
            continue;
        }
        let all = members(algorithm, largest + 1, 0x5a);
        let max = MultisigPolicy::new(u16::try_from(largest).unwrap(), all[..largest].to_vec())
            .expect("the largest policy within the bound");
        let max_len = payload(&max).len();
        assert_eq!(max_len, BASE + largest * increment, "{algorithm}");
        assert!(max_len <= MULTISIG_POLICY_MAX_ENCODED_BYTES_V1);
        assert_eq!(
            max.canonical_encoded_len(),
            max_len,
            "{algorithm} arithmetic"
        );

        let over = BASE + (largest + 1) * increment;
        assert!(over > MULTISIG_POLICY_MAX_ENCODED_BYTES_V1);
        assert_eq!(
            MultisigPolicy::new(u16::try_from(largest + 1).unwrap(), all.clone()),
            Err(too_large(over)),
            "{algorithm}: one more member is refused"
        );
        assert_eq!(unchecked(all).canonical_encoded_len(), over);
    }
    // Below 16,384 bytes of members the prefix is a byte shorter.
    let one = unchecked(members(Algorithm::MlDsa87, 1, 1));
    assert_eq!(payload(&one).len(), BASE - 1 + 5_201);
    assert_eq!(one.canonical_encoded_len(), BASE - 1 + 5_201);
}

/// Members whose policy encodes to exactly `len` bytes:
/// `BASE + 5,201 a + 79 b = len`.
fn mixed(len: usize, seed_base: u8) -> Vec<MultisigMember> {
    let rest = len - BASE;
    let ml_dsa_87 = (0..=rest / 5_201)
        .find(|count| (rest - count * 5_201) % 79 == 0)
        .expect("a mix of the two increments");
    let ed25519 = (rest - ml_dsa_87 * 5_201) / 79;
    let mut all = members(Algorithm::MlDsa87, ml_dsa_87, seed_base);
    all.extend(members(Algorithm::Ed25519, ed25519, seed_base));
    all
}

/// The payload offset of the first member's algorithm tag byte, the first byte
/// a key decoder reads: framed `version` (2) and `threshold` (3), the members
/// field's prefix, the sequence count, the member's prefix, the key field's
/// prefix, the key's byte-sequence count and the tag element's prefix.
fn first_key_tag_offset(policy: &MultisigPolicy) -> usize {
    let flags = norito::core::default_encode_flags();
    let prefix = |len| norito::core::len_prefix_len_with_flags(len, flags);
    let count = |len| norito::core::seq_len_prefix_len_with_flags(len, flags);
    let members_field = payload(policy).len() - 2 - 3;
    let members_prefix = (1..=10)
        .find(|&bytes| prefix(members_field - bytes) == bytes)
        .expect("a members prefix");
    let (_, key) = policy.members()[0].public_key().borrowed_parts().unwrap();
    let tagged = key.len() + 1;
    let key_payload = count(tagged) + tagged * (prefix(1) + 1);
    let member_payload = prefix(key_payload) + key_payload + prefix(2) + 2;
    2 + 3
        + members_prefix
        + count(policy.members().len())
        + prefix(member_payload)
        + prefix(key_payload)
        + count(tagged)
        + prefix(1)
}

/// t5 at the decoders: a policy one byte over the bound is refused from its
/// frame with `PolicyTooLarge`, before any member key is decoded. A corrupted
/// first key shows it: at the bound the same corruption fails as a key.
#[test]
fn a_policy_one_byte_over_the_bound_is_refused_before_any_key_is_decoded() {
    let at = MultisigPolicy::new(1, mixed(MULTISIG_POLICY_MAX_ENCODED_BYTES_V1, 1)).expect("at");
    assert_eq!(payload(&at).len(), MULTISIG_POLICY_MAX_ENCODED_BYTES_V1);
    let over = unchecked(mixed(MULTISIG_POLICY_MAX_ENCODED_BYTES_V1 + 1, 2));
    assert_eq!(
        payload(&over).len(),
        MULTISIG_POLICY_MAX_ENCODED_BYTES_V1 + 1
    );
    let expected = too_large(MULTISIG_POLICY_MAX_ENCODED_BYTES_V1 + 1).to_string();

    for (policy, refused) in [(&at, false), (&over, true)] {
        let mut bytes = payload(policy);
        let tag = first_key_tag_offset(policy);
        let algorithm = policy.members()[0].algorithm();
        assert_eq!(bytes[tag], algorithm as u8, "the offset names the tag");
        bytes[tag] = 0xff;
        let framed = norito::core::frame_bare_with_header_flags::<MultisigPolicy>(
            &bytes,
            norito::core::default_encode_flags(),
        )
        .unwrap();
        let owned = norito::decode_from_bytes::<MultisigPolicy>(&framed).unwrap_err();
        let slice = {
            let _layout =
                norito::core::DecodeFlagsGuard::enter(norito::core::default_encode_flags());
            MultisigPolicy::decode_from_slice(&bytes).unwrap_err()
        };
        for error in [owned, slice] {
            let is_bound =
                matches!(&error, norito::Error::Message(message) if *message == expected);
            assert_eq!(is_bound, refused, "{error:?}");
        }
    }
    // The uncorrupted policy at the bound decodes.
    let framed = norito::to_bytes(&at).unwrap();
    assert_eq!(
        norito::decode_from_bytes::<MultisigPolicy>(&framed).unwrap(),
        at
    );
}

/// t5 at step W3: a witness one byte over is refused before its members are
/// compared, and every construction refuses it before sorting.
#[test]
fn a_witness_one_byte_over_the_bound_fails_its_structure_before_any_member_rule() {
    // Every member repeats one key: only the size rule can pass or fail first.
    let witness = |len: usize| {
        let members = mixed(len, 3);
        let repeated: Vec<_> = members
            .iter()
            .map(|member| {
                let (algorithm, key) = member.public_key().borrowed_parts().unwrap();
                let key = if algorithm == Algorithm::Ed25519 {
                    vec![0; key.len()]
                } else {
                    vec![1; key.len()]
                };
                AuthorityWitnessMember::new(algorithm, key, 1)
            })
            .collect();
        AuthorityWitness::Multisig(AuthorityWitnessPolicy::new(1, 1, repeated))
    };
    let at = witness(MULTISIG_POLICY_MAX_ENCODED_BYTES_V1);
    assert_eq!(
        at.check_structure(),
        Err(WitnessStructureError::Policy(
            CommitmentInputError::NonCanonicalMemberOrder
        ))
    );
    let over = witness(MULTISIG_POLICY_MAX_ENCODED_BYTES_V1 + 1);
    assert_eq!(
        over.check_structure(),
        Err(WitnessStructureError::Policy(
            CommitmentInputError::PolicyTooLarge
        ))
    );
    // The witness refusal's text names the one constant.
    assert_eq!(MULTISIG_POLICY_MAX_ENCODED_BYTES_V1, 262_144);
    assert_eq!(
        CommitmentInputError::PolicyTooLarge.to_string(),
        "multisig policy encodes to more than 262,144 bytes"
    );
    // The witness of a valid policy measures as the policy does.
    let policy = MultisigPolicy::new(1, mixed(MULTISIG_POLICY_MAX_ENCODED_BYTES_V1, 4)).unwrap();
    let controller = AccountController::Multisig(policy);
    let view = AuthorityWitnessRef::try_from_controller(&controller).unwrap();
    assert_eq!(view.check_structure(), Ok(()));

    // Construction: the size is refused before members are sorted or compared,
    // here a repeated member and a zero threshold.
    let mut repeated = mixed(MULTISIG_POLICY_MAX_ENCODED_BYTES_V1 + 1, 5);
    repeated[1] = repeated[0].clone();
    let over = too_large(MULTISIG_POLICY_MAX_ENCODED_BYTES_V1 + 1);
    assert_eq!(MultisigPolicy::new(0, repeated.clone()), Err(over));
    assert_eq!(
        MultisigPolicy::from_serialized(1, 0, repeated.clone()),
        Err(over)
    );
    // The version still precedes the size.
    assert_eq!(
        MultisigPolicy::from_serialized(2, 1, repeated),
        Err(MultisigPolicyError::UnsupportedVersion(2))
    );
}

/// t2 (R3, `specs/account_id_commitment.md` section 7.1): the largest policy within
/// the bound, threshold N, with every member's signature in its bundle, fits a
/// transaction under the `max_tx_bytes` floor and passes steps L, W1 to W4, A and
/// S of section 5.3. Measured for ML-DSA-87 (the largest key), Aigis-Sig2-SM3 (the
/// largest signature-to-key ratio) and BLS normal (the largest policy plus bundle
/// when the entry count is uncapped). Before the flip the authority ID also embeds
/// the policy's keys. The direct-bundle entry cap (`max_signatures`) is a separate,
/// governed limit that Core applies at step L. The flip lane re-runs this post-flip.
#[test]
fn a_maximal_policy_signed_by_every_member_fits_the_transaction_floor() {
    use crate::{
        Level,
        isi::Log,
        parameter::system::MAX_TX_BYTES_FLOOR_V1,
        transaction::{FeePaymentIntent, TransactionBuilder},
    };
    let network = crate::NetworkId::from_genesis_hash(iroha_crypto::HashOf::<
        crate::block::BlockHeader,
    >::from_untyped_unchecked(
        iroha_crypto::Hash::prehashed([0x45; iroha_crypto::Hash::LENGTH]),
    ));
    for (algorithm, largest) in [
        (Algorithm::MlDsa87, 50),
        (Algorithm::AigisSig2Sm3, 99),
        (Algorithm::BlsNormal, 2_361),
    ] {
        let pairs: Vec<KeyPair> = (0..largest)
            .map(|index: usize| {
                let mut seed = vec![0x2b; 32];
                seed[..8].copy_from_slice(&(index as u64).to_le_bytes());
                KeyPair::from_seed(seed, algorithm)
            })
            .collect();
        let policy = MultisigPolicy::new(
            u16::try_from(largest).unwrap(),
            pairs
                .iter()
                .map(|pair| MultisigMember::new(pair.public_key().clone(), 1).unwrap())
                .collect(),
        )
        .expect("the largest policy within the bound");
        assert!(policy.canonical_encoded_len() <= MULTISIG_POLICY_MAX_ENCODED_BYTES_V1);
        let signed = TransactionBuilder::new(
            network,
            AccountId::new_multisig(policy.clone()),
            FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, "maximal policy".into())])
        .sign_multisig_with_policy(&policy, pairs.iter().map(KeyPair::private_key));
        // L: the frame the transaction cap measures, and every entry is present.
        let frame = signed.canonical_frame_len().expect("measured frame");
        assert!(
            u64::try_from(frame).unwrap() <= MAX_TX_BYTES_FLOOR_V1,
            "{algorithm}: {frame} bytes"
        );
        assert_eq!(signed.signature_count(), largest, "{algorithm}");
        // W1 to W4: the carried policy binds the authority and has a valid structure.
        let bound = signed
            .bound_authority_witness()
            .unwrap_or_else(|error| panic!("{algorithm}: the witness binds: {error}"));
        assert_eq!(bound.view().check_structure(), Ok(()), "{algorithm}");
        // A and S: every member key decodes and every signature verifies.
        signed
            .verify_signature()
            .unwrap_or_else(|error| panic!("{algorithm}: the bundle verifies: {error}"));
    }
}
