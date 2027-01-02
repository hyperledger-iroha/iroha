//! The rules over real final blocks, and over made-up generations where no chain is needed.

use std::num::NonZeroU64;

use iroha_allocation::AllocationBudget;
use iroha_crypto::{KeyPair, bls::consensus::sign_preimage};

use super::*;
use crate::{
    smartcontracts::isi::sccp::{
        forgery::tests::keys as seat_keys,
        read::native::{SccpNativeReadControl, finality},
        test_support::signed_sccp_chain,
    },
    sumeragi::{
        certified_chain::committed_block,
        test_chain::{CertifiedTestChain, Signers},
    },
};

/// Four BLS voters with an active `X`. Their native certificates are what shares must rebuild.
pub(super) fn bls_chain(heights: u64) -> CertifiedTestChain {
    let mut chain = signed_sccp_chain(NonZeroU64::new(1_000).unwrap(), |_| {});
    for height in 2..=heights {
        chain.commit_at(height * 1_000, Vec::new());
    }
    chain
}

/// The statement of a committed height, without asking whether it needs shares.
pub(super) fn statement(chain: &CertifiedTestChain, height: u64) -> OutboundBlockV1 {
    let view = chain.state().view();
    let receipt = committed_block(&view, height).unwrap();
    OutboundBlockV1::of_receipt(&view, &receipt).unwrap()
}

/// The view of the commit certificate that a node stored: the choice that R2 forbids.
pub(super) fn native_view(receipt: &CommittedBlock) -> u64 {
    let qc: iroha_sumeragi::message::Qc =
        norito::decode_canonical(receipt.block().commit_certificate().unwrap().commit_qc())
            .unwrap();
    qc.view
}

/// A block of a made-up generation; `seed` changes its hash and so its digest.
pub(super) fn made_up(height: u64, seed: u8, keys: &[KeyPair]) -> OutboundBlockV1 {
    let mut keys: Vec<[u8; KEY_LEN]> = keys.iter().map(raw).collect();
    keys.sort_unstable();
    OutboundBlockV1 {
        height,
        instance: Hash32([7; 32]),
        generation: 1,
        qc: QcFixedV1 {
            epoch: 0,
            epoch_context: [3; 32],
            view: 0,
            block_hash: [seed; 32],
            result_body: [5; 32],
            signers: 0,
        },
        header: [0; X_LEN],
        result: Hash32([9; 32]),
        keys,
    }
}

pub(super) fn raw(key: &KeyPair) -> [u8; KEY_LEN] {
    key.public_key()
        .try_to_bytes()
        .unwrap()
        .1
        .try_into()
        .unwrap()
}

fn share(block: &OutboundBlockV1, key: &KeyPair) -> OutboundShareV1 {
    let position = block.keys.iter().position(|known| *known == raw(key));
    OutboundShareV1 {
        height: block.height,
        position: position.unwrap().try_into().unwrap(),
        digest: block.digest(),
        signature: sign_preimage(key.private_key(), &block.preimage()).unwrap(),
    }
}

fn collected(block: &OutboundBlockV1, keys: &[KeyPair]) -> BTreeMap<u8, [u8; SIGNATURE_LEN]> {
    keys.iter()
        .map(|key| {
            let share = share(block, key);
            assert!(block.accepts(&share));
            (share.position, share.signature)
        })
        .collect()
}

#[test]
fn shares_of_a_final_block_rebuild_its_native_bls_certificate_byte_for_byte() {
    let chain = bls_chain(3);
    for height in [2, 3] {
        let block = statement(&chain, height);
        let aggregate = *block
            .aggregate(&collected(&block, &seat_keys()))
            .unwrap()
            .expect("four shares")
            .get();
        let view = chain.state().view();
        let budget = AllocationBudget::new(128 << 20);
        let stop = std::sync::atomic::AtomicBool::new(false);
        let native = finality(
            &view,
            NonZeroU64::new(height),
            &budget,
            SccpNativeReadControl {
                deadline: std::time::Instant::now() + std::time::Duration::from_secs(60),
                stop: &stop,
            },
        )
        .unwrap();
        let native = native.data();
        let qc = QcFixedV1 {
            signers: aggregate.signers,
            ..block.qc
        };
        assert_eq!(native.qc, qc.encode());
        assert_eq!(native.aggregate_signature, aggregate.signature);
        assert_eq!(native.header, block.header);
        assert_eq!(native.committee, block.keys);
    }
}

/// R1: a block that this node does not hold is no source, whoever vouches for it.
#[test]
fn a_block_that_only_a_peer_holds_is_not_signed() {
    let (here, peer) = (bls_chain(2), bls_chain(3));
    assert_eq!(here.network_id(), peer.network_id());
    let receipt = committed_block(&peer.state().view(), 3).unwrap();
    let view = here.state().view();
    assert!(
        matches!(
            require_durable(&view, &receipt),
            Err(OutboundErrorV1::Source("the block is not durable"))
        ),
        "R1 must refuse a block that only a peer holds"
    );
    require_durable(&view, &committed_block(&view, 2).unwrap()).unwrap();
    for (first, last) in [(3, 3), (2, 3), (1, 2), (0, 2), (2, 1)] {
        assert!(matches!(
            read_final(&view, first, last, &|| true),
            Err(OutboundErrorV1::Source("height out of range"))
        ));
    }
}

/// R2: two nodes that stored certificates of different views sign the same bytes.
#[test]
fn nodes_with_certificates_of_different_views_sign_one_value() {
    let (first, second) = (bls_chain(2), bls_chain(2));
    let expected = statement(&first, 2).digest();
    let receipt = committed_block(&second.state().view(), 2).unwrap();
    let later =
        second.commit_qc_at_view(2, 1, receipt.core_hash(), receipt.result(), Signers::Quorum);
    second
        .kura()
        .corrupt_commit_certificate_for_testing(
            NonZeroUsize::new(2).unwrap(),
            Some(norito::encode_canonical(&later).unwrap()),
        )
        .unwrap();
    let receipt = committed_block(&second.state().view(), 2).unwrap();
    assert_eq!(native_view(&receipt), 1, "another valid certificate");
    assert_eq!(
        statement(&second, 2).digest(),
        expected,
        "R2 must sign the origin view of the header"
    );
}

/// R4: while the committee votes with BLS, no height asks for a share.
#[test]
fn bls_votes_need_no_shares() {
    let chain = bls_chain(3);
    let heights = read_final(&chain.state().view(), 2, 3, &|| true).unwrap();
    assert!(
        matches!(
            heights[..],
            [OutboundHeightV1::Exempt(2), OutboundHeightV1::Exempt(3)]
        ),
        "R4 must leave heights with BLS votes alone"
    );
}

#[test]
fn a_stopping_node_leaves_the_history_walk() {
    let chain = bls_chain(3);
    assert!(matches!(
        read_final(&chain.state().view(), 2, 3, &|| false),
        Err(OutboundErrorV1::Native(ProofError::Deferred(_)))
    ));
}

/// R5: two shares give nothing; four give exactly the three lowest positions.
#[test]
fn an_aggregate_has_exactly_the_quorum_of_the_lowest_positions() {
    let chain = bls_chain(2);
    let block = statement(&chain, 2);
    let keys = seat_keys();
    for count in 0..3 {
        assert_eq!(
            block.aggregate(&collected(&block, &keys[..count])).unwrap(),
            None
        );
    }
    let all = block
        .aggregate(&collected(&block, &keys))
        .expect("R5 must aggregate exactly the quorum")
        .unwrap();
    assert_eq!(all.get().signers, 0b0111);
    let last = block
        .aggregate(&collected(&block, &keys[1..]))
        .unwrap()
        .unwrap();
    assert_eq!(last.get().signers, 0b1110);
}

/// R5: a wrong share beside three good ones is refused alone.
#[test]
fn only_the_signature_of_its_own_position_over_this_block_is_a_share() {
    let keys = seat_keys();
    let block = made_up(5, 1, &keys);
    let good = share(&block, &keys[0]);
    assert!(block.accepts(&good));
    let other = made_up(5, 2, &keys);
    let moved = made_up(6, 1, &keys);
    for wrong in [
        OutboundShareV1 {
            position: good.position ^ 1,
            ..good
        },
        OutboundShareV1 {
            position: 4,
            ..good
        },
        OutboundShareV1 {
            signature: [0xc0; SIGNATURE_LEN],
            ..good
        },
        OutboundShareV1 {
            signature: share(&other, &keys[0]).signature,
            ..good
        },
        share(&other, &keys[0]),
        share(&moved, &keys[0]),
    ] {
        assert!(
            !block.accepts(&wrong),
            "R5 must refuse a wrong share: {wrong:?}"
        );
    }
}

/// R7: what a destination refuses never becomes a checked aggregate.
#[test]
fn a_forged_aggregate_is_refused() {
    let chain = bls_chain(3);
    let block = statement(&chain, 2);
    let keys = seat_keys();
    let good = *block
        .aggregate(&collected(&block, &keys))
        .unwrap()
        .unwrap()
        .get();
    block.check(good).unwrap();
    let all: Vec<_> = collected(&block, &keys).into_values().collect();
    let following = statement(&chain, 3);
    let foreign = following
        .aggregate(&collected(&following, &keys))
        .unwrap()
        .unwrap()
        .get()
        .signature;
    for forged in [
        OutboundAggregateV1 {
            signers: 0b1011,
            ..good
        },
        OutboundAggregateV1 {
            signers: 0b0011,
            signature: aggregate(&all[..2]).unwrap(),
            ..good
        },
        OutboundAggregateV1 {
            signers: 0b1111,
            signature: aggregate(&all).unwrap(),
            ..good
        },
        OutboundAggregateV1 {
            signature: foreign,
            ..good
        },
        OutboundAggregateV1 { height: 3, ..good },
    ] {
        assert!(
            block.check(forged).is_err(),
            "R7 must refuse what a destination refuses: {forged:?}"
        );
    }
}
