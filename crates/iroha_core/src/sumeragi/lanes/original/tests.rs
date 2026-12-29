//! The lane cut tip, the encoding it selects and the opaque original payload.

use super::*;
use crate::sumeragi::{lanes::record::tests::fixture, schedule::ChainParamsRecord};
use iroha_data_model::{sumeragi_lanes::SumeragiLaneFrontier, transaction::SignedTransaction};
use norito::codec::Encode as _;

fn cut(height: u64) -> LaneCutTip {
    LaneCutTip {
        height,
        block_hash: Hash32([1; 32]),
        result: Hash32([2; 32]),
    }
}

#[test]
fn a_cut_tip_is_exactly_a_nonempty_frontier() {
    let mut frontier = SumeragiLaneFrontier {
        height: 0,
        block_hash: [1; 32],
        result: [2; 32],
    };
    // An incarnation without blocks names its genesis at height 0: nothing is archived.
    assert_eq!(LaneCutTip::from_frontier(&frontier), None);
    frontier.height = 7;
    assert_eq!(LaneCutTip::from_frontier(&frontier), Some(cut(7)));
}

#[test]
fn only_the_height_selects_an_encoding() {
    for (boundary, height, expected) in [
        (None, 1, LaneFrameFormat::Current),
        (Some(cut(2)), 1, LaneFrameFormat::Original),
        (Some(cut(2)), 2, LaneFrameFormat::Original),
        (Some(cut(2)), 3, LaneFrameFormat::Current),
        (Some(cut(u64::MAX)), u64::MAX, LaneFrameFormat::Original),
    ] {
        assert_eq!(LaneFrameFormat::at(boundary, height), expected);
        assert_eq!(
            require_current_batch(boundary, height).is_ok(),
            expected == LaneFrameFormat::Current,
            "only a current lane block is a merge input"
        );
    }
}

#[test]
fn a_cut_tip_joins_its_own_block_and_its_direct_child_only() {
    let (body, qc, ..) = fixture(1025);
    let mut header = body.header().clone();
    let own = LaneCutTip {
        height: header.height,
        block_hash: qc.block_hash,
        result: qc.result,
    };
    own.join(&header, &qc).unwrap();
    for other in [
        LaneCutTip {
            block_hash: Hash32([9; 32]),
            ..own
        },
        LaneCutTip {
            result: Hash32([9; 32]),
            ..own
        },
    ] {
        assert!(
            other.join(&header, &qc).is_err(),
            "a lane block of another branch must not join the lane cut tip"
        );
    }
    header.height += 1;
    header.parent_hash = own.block_hash;
    header.parent_result = own.result;
    own.join(&header, &qc).unwrap();
    for change in [
        |header: &mut BlockHeader| header.parent_hash = Hash32([9; 32]),
        |header: &mut BlockHeader| header.parent_result = Hash32([9; 32]),
    ] {
        let mut other = header.clone();
        change(&mut other);
        assert!(
            own.join(&other, &qc).is_err(),
            "the first current lane block must name the lane cut tip as its parent"
        );
    }
    // A later block is joined by its own parent, not by the archive.
    header.height += 1;
    header.parent_hash = Hash32([9; 32]);
    own.join(&header, &qc).unwrap();
}

fn field(bytes: &[u8]) -> Vec<u8> {
    let mut length = bytes.len();
    let mut out = Vec::new();
    while length >= 128 {
        out.push(u8::try_from(length & 127).unwrap() | 128);
        length >>= 7;
    }
    out.push(u8::try_from(length).unwrap());
    out.extend_from_slice(bytes);
    out
}

/// An original batch written by hand: `fields` per transaction, each of arbitrary bytes that
/// no current type decodes.
fn batch(anchor: u64, tag: u32, transactions: &[Vec<Vec<u8>>]) -> Vec<u8> {
    let mut entries = (transactions.len() as u64).to_le_bytes().to_vec();
    for transaction in transactions {
        let signed = transaction
            .iter()
            .flat_map(|part| field(part))
            .collect::<Vec<_>>();
        let entry = [tag.to_le_bytes().to_vec(), field(&signed)].concat();
        entries.extend(field(&entry));
    }
    [
        field(&anchor.to_le_bytes()),
        field(Hash::prehashed([5; 32]).as_ref()),
        field(&entries),
    ]
    .concat()
}

/// The batch that the original release built from these transactions, and their hashes. That
/// release had no authority witness, which is the last field of a current transaction.
pub(in crate::sumeragi::lanes) fn original_batch(
    transactions: &[SignedTransaction],
) -> (Vec<u8>, Vec<HashOf<TransactionEntrypoint>>) {
    let fields = transactions
        .iter()
        .map(|transaction| {
            let current = transaction.encode();
            let _flags = ncore::DecodeFlagsGuard::enter(ncore::default_encode_flags());
            let mut offset = 0;
            let mut fields = Vec::new();
            while offset != current.len() {
                fields.push(current[field_range(&current, &mut offset).unwrap()].to_vec());
            }
            assert_eq!(fields.len(), 4, "a current transaction has another layout");
            fields.pop();
            fields
        })
        .collect::<Vec<_>>();
    let hashes = transactions
        .iter()
        .map(SignedTransaction::hash_as_entrypoint)
        .collect();
    (batch(9, 0, &fields), hashes)
}

fn transaction(seed: u8, payload: usize) -> Vec<Vec<u8>> {
    vec![vec![seed; 65], vec![seed ^ 0x5a; payload], vec![0]]
}

/// The certified result of a batch that [`batch`] anchored at global height 9.
pub(in crate::sumeragi::lanes) fn result_of(
    config: &HeightConfig,
    payload: &[u8],
    tx_hashes: Vec<HashOf<TransactionEntrypoint>>,
) -> Hash32 {
    LaneResult {
        anchor_height: 9,
        anchor_hash: HashOf::from_untyped_unchecked(Hash::prehashed([5; 32])),
        tx_hashes,
        payload_bytes: payload.len() as u64,
        next_committee_digest: chain_hash(&committee_digest_preimage(&config.committee)).0,
        next_params: ChainParamsRecord::from_core(&config.params),
    }
    .hash()
}

#[test]
fn an_original_payload_yields_only_what_its_certified_result_binds() {
    let (_, _, source, ..) = fixture(1025);
    let config = source.config();
    // One and two byte length prefixes: the prefix is part of the hashed bytes.
    let transactions = [transaction(1, 100), transaction(2, 300)];
    let payload = batch(9, 0, &transactions);
    let hashes = transactions
        .iter()
        .map(|parts| {
            let preimage = [0u32.to_le_bytes().to_vec(), field(&parts[1])].concat();
            HashOf::from_untyped_unchecked(Hash::new(preimage))
        })
        .collect::<Vec<_>>();
    let result = result_of(config, &payload, hashes.clone());
    assert_eq!(
        OriginalBatch::read(&payload, config, result).unwrap(),
        OriginalBatch {
            anchor_height: 9,
            anchor_hash: HashOf::from_untyped_unchecked(Hash::prehashed([5; 32])),
            tx_hashes: hashes.clone(),
        }
    );
    // Another signed payload, another order, another anchor: none has this result.
    for other in [
        batch(9, 0, &[transaction(1, 100), transaction(3, 300)]),
        batch(9, 0, &[transaction(2, 300), transaction(1, 100)]),
        batch(8, 0, &transactions),
        batch(9, 0, &transactions[..1]),
    ] {
        assert!(
            OriginalBatch::read(&other, config, result).is_err(),
            "an original payload must reproduce its certified result"
        );
    }
    assert!(OriginalBatch::read(&payload, config, Hash32([0; 32])).is_err());
    // Malformed bytes refuse before any result is compared.
    let malformed = |payload: &[u8]| {
        let error = OriginalBatch::read(payload, config, result).unwrap_err();
        assert!(
            error.to_string().contains("original lane payload:"),
            "{error}"
        );
    };
    malformed(&payload[..payload.len() - 1]);
    malformed(&[payload.clone(), vec![0]].concat());
    malformed(&batch(9, 1, &transactions));
    malformed(&batch(9, 0, &[vec![vec![1; 65], vec![2; 10]]]));
    malformed(&batch(
        9,
        0,
        &[vec![vec![1; 65], vec![2; 10], vec![0], vec![0]]],
    ));
    let mut claimed = 1_000_000u64.to_le_bytes().to_vec();
    claimed.extend([0; 8]);
    malformed(&[field(&9u64.to_le_bytes()), field(&[5; 32]), field(&claimed)].concat());
}
