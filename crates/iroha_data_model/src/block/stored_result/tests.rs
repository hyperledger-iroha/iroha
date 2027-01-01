//! Differential tests against the ordinary typed Norito map and result writers.

use super::*;
use crate::{account::AccountId, fastpq::TransferSmtWitness};
use iroha_crypto::{Algorithm, KeyPair};

std::thread_local! {
    /// Completed template emissions in this synchronous writer only.
    pub(super) static TEMPLATE_WRITES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Exercise the actual result encoder even on a refusal at construction.
fn check_result(stored: &StoredResult<'_>, result: &BlockResult, expected_hits: usize) {
    let expected = result.encode();
    TEMPLATE_WRITES.set(0);
    assert_eq!(stored.encode(), expected);
    assert_eq!(TEMPLATE_WRITES.get(), expected_hits);
}

/// A single transfer with independent hashes and several signed-width boundaries.
fn transfer(seed: u8) -> TransferTranscript {
    let account = |byte| {
        let pair = KeyPair::from_seed(vec![byte; 32], Algorithm::Ed25519);
        AccountId::new(pair.public_key().clone())
    };
    TransferTranscript {
        batch_hash: Hash::new([seed, 0]),
        authority_digest: Hash::new([seed, 1]),
        poseidon_preimage_digest: Some(Hash::new([seed, 2])),
        deltas: vec![TransferDeltaTranscript {
            from_account: account(seed),
            to_account: account(seed + 1),
            asset_definition: "66owaQmAQMuHxPzxUN3bqZ6FJfDa".parse().unwrap(),
            amount: 127_u32.into(),
            from_balance_before: u64::MAX.into(),
            from_balance_after: 128_u32.into(),
            to_balance_before: 0_u32.into(),
            to_balance_after: 1_u32.into(),
            from_smt_witness: TransferSmtWitness::default(),
            to_smt_witness: TransferSmtWitness::default(),
        }],
    }
}

/// Always put the supported row first, even when the next map key is foreign.
fn check_values(first: &[TransferTranscript], other: Vec<TransferTranscript>, hit: bool) {
    let mut keys = [
        Hash::new(b"first key"),
        Hash::new(b"second key"),
        Hash::new(b"last key"),
    ];
    keys.sort();
    let map = BTreeMap::from([
        (keys[0], first.to_vec()),
        (keys[1], other),
        (keys[2], first.to_vec()),
    ]);
    let mut scratch = [0; 1024];
    let template = Template::new(&map[&keys[0]], &mut scratch).expect("ordinary compact value");
    assert_eq!(
        Row::new(&map[&keys[1]]).is_some_and(|row| template.matches(&row)),
        hit
    );
    let expected = map.encode();
    let projected = Transcripts {
        map: &map,
        reuse: true,
    };
    let hits = 2 + usize::from(hit);
    TEMPLATE_WRITES.set(0);
    assert_eq!(projected.encode(), expected);
    assert_eq!(TEMPLATE_WRITES.get(), hits);
    assert_eq!(projected.encoded_len_exact(), map.encoded_len_exact());
    assert_eq!(projected.encoded_len_hint(), map.encoded_len_hint());
    let result = BlockResult {
        fastpq_transcripts: map,
        ..BlockResult::default()
    };
    let stored = StoredResult::new(&result);
    assert!(stored.fastpq_transcripts.reuse);
    check_result(&stored, &result, hits);
}

/// Fixed-width contents can all differ, as can the individual quantity widths.
#[test]
fn replacement_preserves_every_value_and_the_following_entry() {
    let first = vec![transfer(10)];
    let mut other = transfer(40);
    let delta = &mut other.deltas[0];
    delta.amount = 128_u32.into();
    delta.from_balance_after = 127_u32.into();
    delta.from_balance_before = (1_u64 << 63).into();
    delta.to_balance_after = "0.02".parse().unwrap();
    check_values(&first, vec![other], true);
    assert!(Template::new(&first, &mut [0; 32]).is_none());
}

/// Unsupported records and inconsistent call keys keep their own original bytes.
#[test]
fn different_shapes_use_the_typed_value_writer() {
    let first = vec![transfer(20)];
    let other = transfer(30);
    check_values(&first, vec![], false);
    check_values(&first, vec![other.clone(), other.clone()], false);
    for case in 0..8 {
        let mut changed = other.clone();
        match case {
            0 => changed.poseidon_preimage_digest = None,
            1 => changed.deltas.clear(),
            2 => changed.deltas.push(other.deltas[0].clone()),
            3 => changed.deltas[0].amount = 128_u32.into(),
            4 => changed.deltas[0].amount = (u128::from(u64::MAX) + 1).into(),
            5 => changed.deltas[0].from_smt_witness.root_before[0] = 1,
            6 => changed.deltas[0].to_smt_witness.siblings.push([7; 32]),
            _ => {
                let mut uuid = changed.deltas[0].asset_definition.aid_bytes();
                uuid[0] ^= 1;
                changed.deltas[0].asset_definition =
                    crate::asset::AssetDefinitionId::from_uuid_bytes(uuid).unwrap();
            }
        }
        check_values(&first, vec![changed], false);
    }
}

/// Refuse speculation under any codec scope, including a nested default layout.
#[test]
fn stored_projection_respects_codec_scopes_and_unusable_first_values() {
    let mut result = BlockResult::default();
    for seed in [1, 2] {
        let row = transfer(seed);
        result.fastpq_transcripts.insert(row.batch_hash, vec![row]);
    }
    check_result(&StoredResult::new(&result), &result, 2);
    // Retain the refusal across scope exit so even a zero-credit scope can
    // exercise the resulting ordinary writer without exceeding the meter.
    let refused = || {
        let stored = StoredResult::new(&result);
        assert!(!stored.fastpq_transcripts.reuse);
        stored
    };
    let nested = {
        let _layout = ncore::DecodeFlagsGuard::enter(FLAGS);
        refused()
    };
    check_result(&nested, &result, 0);
    let limited =
        norito::with_decode_limits_scope(norito::DecodeLimits::new(0, 0, 0, 0, 0), refused);
    check_result(&limited, &result, 0);
    let metered = ncore::with_bounded_encode_work(
        ncore::EncodeWorkLimits {
            max_frame_bytes: 1,
            max_byte_visits: 1,
            max_operations: 1,
            max_depth: 1,
        },
        || Ok(refused()),
    )
    .unwrap();
    check_result(&metered, &result, 0);
    result
        .fastpq_transcripts
        .first_entry()
        .unwrap()
        .get_mut()
        .clear();
    check_result(&StoredResult::new(&result), &result, 0);
}
