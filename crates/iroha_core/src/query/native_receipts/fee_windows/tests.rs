use super::{super::fee_evidence_window_proof_bounded, *};
use crate::{
    state::World,
    sumeragi::{
        finality::{build_checkpoint, build_proof},
        test_chain::{CertifiedTestChain, TestChainConfig},
    },
};

/// Seven certified blocks and the period from height 2 to 7.
fn chain() -> (CertifiedTestChain, FeeEvidenceTrustAnchorV1) {
    let mut chain = CertifiedTestChain::start(TestChainConfig::new(World::new(), 1_000)).unwrap();
    while chain.height() < 7 {
        chain.commit(Vec::new());
    }
    let view = chain.state().view();
    let anchor = FeeEvidenceTrustAnchorV1 {
        network_id: chain.network_id(),
        opening_checkpoint: build_checkpoint(&view, 2).unwrap(),
        closing_height: 7,
        closing_block_hash: chain.committed(7).block_hash(),
    };
    drop(view);
    (chain, anchor)
}

fn frame_len(blocks: &[FeeEvidenceFinalizedBlockV1]) -> usize {
    norito::canonical_frame_len(&FeeEvidenceWindowProofV1 {
        version: 1,
        blocks: blocks.to_vec(),
    })
    .unwrap()
}

#[test]
fn a_period_splits_into_bounded_windows_that_verify_as_one_chain() {
    let (chain, anchor) = chain();
    let view = chain.state().view();
    let single = fee_evidence_window_proof_bounded(&view, &anchor, usize::MAX).unwrap();
    single.verify(&anchor).unwrap();
    assert_eq!(single.blocks.len(), 6);

    let complete = frame_len(&single.blocks);
    let largest_pair = single.blocks.windows(2).map(frame_len).max().unwrap();
    let largest_triple = single.blocks.windows(3).map(frame_len).max().unwrap();
    for (maximum, expected) in [
        (usize::MAX, 1..=1),
        (complete, 1..=1),
        (complete - 1, 2..=2),
        (largest_triple, 2..=5),
        (largest_pair, 2..=5),
    ] {
        let mut windows = Vec::new();
        fee_evidence_windows(&view, &anchor, maximum, |window| {
            windows.push(window);
            Ok(())
        })
        .unwrap();
        assert!(expected.contains(&windows.len()), "{maximum}");

        // The windows are the single window, with every boundary block repeated.
        let mut joined = vec![windows[0].blocks[0].clone()];
        let mut verifier = FeeEvidenceChainVerifierV1::new(&anchor).unwrap();
        for window in &windows {
            assert!(window.blocks.len() >= 2);
            assert!(frame_len(&window.blocks) <= maximum);
            assert_eq!(joined.last(), window.blocks.first());
            joined.extend_from_slice(&window.blocks[1..]);
            verifier.verify_window(window, |_, _| Ok(())).unwrap();
        }
        verifier.finish().unwrap();
        assert_eq!(joined, single.blocks);
    }

    // One window never returns a part of the period.
    let refusal = fee_evidence_window_proof_bounded(&view, &anchor, complete - 1).unwrap_err();
    assert!(refusal.contains("needs more than one window"), "{refusal}");
}

#[test]
fn windows_refuse_an_impossible_bound_a_foreign_anchor_and_a_refused_handover() {
    let (chain, anchor) = chain();
    let view = chain.state().view();
    let single = fee_evidence_window_proof_bounded(&view, &anchor, usize::MAX).unwrap();
    let smallest_pair = single.blocks.windows(2).map(frame_len).min().unwrap();
    for maximum in [0, 1, smallest_pair - 1] {
        let mut published = 0;
        assert!(
            fee_evidence_windows(&view, &anchor, maximum, |_| {
                published += 1;
                Ok(())
            })
            .is_err()
        );
        assert_eq!(published, 0);
    }

    let mut wrong_closing = anchor.clone();
    wrong_closing.closing_block_hash = chain.committed(6).block_hash();
    let mut beyond_tip = anchor.clone();
    beyond_tip.closing_height = 8;
    let mut empty = anchor.clone();
    empty.closing_height = 2;
    for wrong in [wrong_closing, beyond_tip, empty] {
        assert!(fee_evidence_windows(&view, &wrong, usize::MAX, |_| Ok(())).is_err());
    }

    let mut handed_over = 0;
    let refusal = fee_evidence_windows(
        &view,
        &anchor,
        single.blocks.windows(2).map(frame_len).max().unwrap(),
        |_| {
            handed_over += 1;
            Err("storage is full".into())
        },
    )
    .unwrap_err();
    assert_eq!((handed_over, refusal.as_str()), (1, "storage is full"));
}

#[test]
fn batched_finality_equals_each_standalone_proof_and_resumes_its_prefix() {
    let (chain, _) = chain();
    let view = chain.state().view();
    let mut proofs = CertifiedProofs::new(&view, 7).unwrap();
    proofs.batch = 2;
    for height in 2..=7 {
        assert_eq!(
            proofs.read(height).unwrap(),
            build_proof(&view, height).unwrap()
        );
    }
    // The batches 2..=3 and 4..=7 each retained their completed prefix.
    assert_eq!(proofs.checkpoints.heights(), [3, 7]);
    assert!(proofs.read(8).is_err(), "no proof past the pinned closing");
}
