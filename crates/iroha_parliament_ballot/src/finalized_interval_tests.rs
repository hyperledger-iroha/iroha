//! Genuine native exact-quorum certificates over a synthetic complete ballot interval.

use super::*;
use crate::{
    corpus::{CorpusAccumulatorV1, build_closure_record_v1},
    test_support::{proposal_content_id, signed_fixture_ballot},
};
use iroha_data_model::{
    block::{
        BlockHeader, SignedBlock, decode_framed_signed_block,
        execution_output::NetworkExecutionOutputV1, output_budget::ExecutionOutputLimits,
    },
    governance::{
        anonymous_ballot::{
            AnonymousBallotCorpusEntryV1, AnonymousBallotRejectionV1, BallotCastingClockV1,
            CastingClockEstablishedV1, CastingOpenedV1, GovernanceBlockStartOutputV1,
            NativeSlotAdvancedV1, ParliamentBallotBoardRecordV1, ParliamentBallotPurposeV1,
            ParliamentCandidateTestingPolicyV1, digests::envelope_digest_v1,
        },
        types::{GovernanceAttemptStatusV1, GovernanceStageV1},
    },
    testing::native_finality::NativeFinalityFixture,
};

fn anchor(height: u64, timestamp_ms: u64) -> GovernanceAnchorV1 {
    GovernanceAnchorV1 {
        height,
        position: 0,
        timestamp_ms,
    }
}

fn positioned(at: GovernanceAnchorV1, event: Event) -> ExecutionOutputV1 {
    ExecutionOutputV1::GovernanceBlockStart(GovernanceBlockStartOutputV1 {
        anchor: Anchor::Pass(at),
        event,
    })
}

fn receipt(
    at: GovernanceAnchorV1,
    item: Item,
    context: &ScopedBallotContextV1,
    record: &ParliamentBallotBoardRecordV1,
) -> ExecutionOutputV1 {
    positioned(
        at,
        Event::LifecycleApplied(LifecycleAppliedV1 {
            governance_attempt_id: context.body_context().governance_attempt_id,
            item,
            status: if record.closure.is_some() {
                GovernanceAttemptStatusV1::Rejected
            } else {
                GovernanceAttemptStatusV1::Active
            },
            stage: GovernanceStageV1::PolicyJury,
            attempt_state_digest: Digest512::new([0x17; 64]),
            board: Some(LifecycleBoardDigestV1 {
                scope: *context.scope(),
                record_digest: board_record_digest_v1(record).unwrap(),
            }),
        }),
    )
}

fn block_at(fixture: &NativeFinalityFixture, at: u64) -> SignedBlock {
    let mut header: BlockHeader = fixture.next_header();
    header.creation_time_ms = at;
    fixture.block_with_submitted_work(header)
}

fn certify(
    fixture: &mut NativeFinalityFixture,
    mut block: SignedBlock,
    mut rows: Vec<ExecutionOutputV1>,
    rejection: Option<AnonymousBallotRejectionV1>,
) -> SumeragiFinalityProof {
    for index in 0..block.network_entrypoint_count() {
        rows.push(ExecutionOutputV1::Network(NetworkExecutionOutputV1 {
            input_index: u32::try_from(index).unwrap(),
            result: TransactionResult::new(match rejection {
                Some(reason) if index == 1 => {
                    Err(TransactionRejectionReason::AnonymousBallot(reason))
                }
                _ => Ok(Vec::new()),
            }),
            completions: Vec::new(),
        }));
    }
    set_outputs(&mut block, rows);
    fixture.certify(block)
}

fn set_outputs(block: &mut SignedBlock, rows: Vec<ExecutionOutputV1>) {
    block
        .set_execution_outputs(
            rows,
            0,
            Default::default(),
            Vec::new(),
            Default::default(),
            Default::default(),
            &ExecutionOutputLimits {
                max_outputs: 6,
                max_output_bytes: 128 * 1024,
                max_total_output_bytes: 256 * 1024,
                max_executed_wire_bytes: 2 * 1024 * 1024,
            },
        )
        .unwrap();
}

#[test]
fn full_native_interval_authenticates_the_seal_physical_inputs_clock_and_closure() {
    let mut native = NativeFinalityFixture::start_at("parliament-selective", 1000);
    let reader = || NativeFinalityFixture::start_at("parliament-selective", 1000).verifier();
    let (context, ballot) = signed_fixture_ballot(native.network_id());
    let h2 = native.next_header().creation_time_ms;
    let h3 = h2 + context.policy().binding.vote_notice_ms + 1;
    let h4 = h3 + 1;
    let h5 = h4 + context.policy().binding.casting_window_ms;
    let sealed_at = anchor(2, h2);
    let anchors = ClosureAnchorsV1 {
        opening: GovernanceAnchorV1 {
            position: 1,
            ..anchor(3, h3)
        },
        casting_clock_height: 4,
        casting_clock_timestamp_ms: h4,
        closure: anchor(5, h5),
    };
    let seal = SealedCredentialListPublishedV1 {
        body_context: *context.body_context(),
        body_instance_id: *context.body_instance_id(),
        roster_root: Digest512::new([0x0a; 64]),
        list_digest: *context.list_digest(),
        registration_mapping_digest: Digest512::new([0x12; 64]),
        sealed_list_bytes: SealedCredentialListBytesV1::from_list(
            &context.context().sealed_list().unwrap(),
        )
        .unwrap(),
    };
    let entry = AnonymousBallotCorpusEntryV1::from_envelope(
        &ballot.envelope().unwrap(),
        envelope_digest_v1(ballot.as_bytes()).unwrap(),
        3,
        1,
    )
    .unwrap();
    let mut corpus = CorpusAccumulatorV1::new(&context).unwrap();
    corpus.append(&entry).unwrap();
    let closure = build_closure_record_v1(
        &context,
        proposal_content_id(),
        seal.registration_mapping_digest,
        &anchors,
        &corpus,
    )
    .unwrap();
    let mut record = ParliamentBallotBoardRecordV1 {
        purpose: ParliamentBallotPurposeV1::CandidateTesting(
            ParliamentCandidateTestingPolicyV1::CANDIDATE_V1,
        ),
        context: context.context().clone(),
        body_instance_id: seal.body_instance_id,
        proposal_content_id: proposal_content_id(),
        roster_root: seal.roster_root,
        registration_mapping_digest: seal.registration_mapping_digest,
        sealed_timestamp_ms: h2,
        opening_at_ms: None,
        opening: None,
        casting_clock: None,
        entries: Vec::new(),
        closure: None,
    };
    let body = context.body_context().body_role;
    let mut proofs = vec![native.genesis_proof().clone()];
    let block = block_at(&native, h2);
    let publication = positioned(sealed_at, Event::SealedCredentialListPublished(seal));
    let ticket = positioned(
        sealed_at,
        Event::NativeSlotAdvanced(NativeSlotAdvancedV1 {
            target_height: 2,
            cursor_height: 1,
            ticket_height: 2,
        }),
    );
    let wrong_receipt = certify(
        &mut native.clone(),
        block.clone(),
        vec![ticket, publication.clone()],
        None,
    );
    let sealing = receipt(
        sealed_at,
        Item::CloseInvitations {
            body,
            election: context.body_context().election_attempt_id,
        },
        &context,
        &record,
    );
    proofs.push(certify(
        &mut native,
        block,
        vec![sealing, publication],
        None,
    ));
    let with_ballot = |fixture: &NativeFinalityFixture, time| {
        let mut block = block_at(fixture, time);
        let mut inputs = block.external_entrypoints_slice().to_vec();
        inputs.push(TransactionEntrypoint::AnonymousBallot(ballot.clone()));
        block.set_external_entrypoints(inputs);
        block
    };
    let block = with_ballot(&native, h3);
    record.opening_at_ms = Some(h3);
    let reflection = receipt(
        anchor(3, h3),
        Item::AdvancePhase {
            body,
            phase: DeliberationPhaseV1::Deliberation,
        },
        &context,
        &record,
    );
    record.opening = Some(anchors.opening);
    let opened = CastingOpenedV1 {
        body_context: *context.body_context(),
        body_instance_id: *context.body_instance_id(),
        scope: *context.scope(),
        policy_hash: *context.policy_hash(),
        opening_at_ms: h3,
    };
    let opening = receipt(
        anchors.opening,
        Item::OpenBallot { body },
        &context,
        &record,
    );
    let mut early = opened.clone();
    early.opening_at_ms -= 1; // Still reaches the notice deadline, but predates Reflection.
    let early_opening = certify(
        &mut native.clone(),
        block.clone(),
        vec![
            reflection.clone(),
            opening.clone(),
            positioned(anchors.opening, Event::CastingOpened(early)),
        ],
        None,
    );
    let published_opening = positioned(anchors.opening, Event::CastingOpened(opened));
    let missing_reflection = certify(
        &mut native.clone(),
        block.clone(),
        vec![opening.clone(), published_opening.clone()],
        None,
    );
    let mut substituted = record.clone();
    substituted.entries.push(entry.clone());
    let after_vote = receipt(
        anchors.opening,
        Item::OpenBallot { body },
        &context,
        &substituted,
    );
    let wrong_projection = certify(
        &mut native.clone(),
        block.clone(),
        vec![reflection.clone(), after_vote, published_opening.clone()],
        None,
    );
    proofs.push(certify(
        &mut native,
        block,
        vec![reflection, opening, published_opening],
        None,
    ));
    record.entries.push(entry);
    record.casting_clock = Some(BallotCastingClockV1 {
        height: 4,
        timestamp_ms: h4,
    });
    let clock = ExecutionOutputV1::GovernanceBlockStart(GovernanceBlockStartOutputV1 {
        anchor: Anchor::CastingClockPrelude {
            height: 4,
            timestamp_ms: h4,
        },
        event: Event::CastingClockEstablished(CastingClockEstablishedV1 {
            scope: *context.scope(),
            casting_window_ms: context.policy().binding.casting_window_ms,
            closing_ms: h5,
        }),
    });
    let block = with_ballot(&native, h4);
    let accepted_twice = certify(
        &mut native.clone(),
        block.clone(),
        vec![clock.clone()],
        None,
    );
    proofs.push(certify(
        &mut native,
        block,
        vec![clock],
        Some(AnonymousBallotRejectionV1::DuplicateNullifier),
    ));
    let block = with_ballot(&native, h5);
    record.closure = Some(closure);
    proofs.push(certify(
        &mut native,
        block,
        vec![
            receipt(
                anchors.closure,
                Item::CloseBallot { body },
                &context,
                &record,
            ),
            positioned(anchors.closure, Event::BallotClosed(closure)),
        ],
        Some(AnonymousBallotRejectionV1::OutsideCastingWindow),
    ));
    let board = BallotBoardV1::restore(record.clone()).unwrap();
    let expected = Some(closure.result_root().unwrap());
    let fetch = |height: u64| Ok(proofs[usize::try_from(height - 1).unwrap()].clone());
    let verdict =
        verify_finalized_ballot_interval_v1(reader(), &board, sealed_at, vec![], expected, fetch)
            .unwrap();
    let FullVerificationV1::IndependentFullVerification(report) = verdict else {
        panic!("unexpected verdict: {verdict:?}")
    };
    assert_eq!(report.blocks, 3);
    assert_eq!(report.accepted, 1);
    assert_eq!(report.ballots_verified, 3);
    assert_eq!(report.rejected_duplicate, 1);
    assert_eq!(report.rejected_outside_window, 1);
    let wrong = NativeFinalityFixture::start("other-ballot-chain").verifier();
    assert!(matches!(
        verify_finalized_ballot_interval_v1(
            wrong,
            &board,
            sealed_at,
            vec![],
            expected,
            |_| panic!("foreign root must refuse before retrieval")
        ),
        Err(FinalizedIntervalErrorV1::Evidence { .. })
    ));
    let missing = verify_finalized_ballot_interval_v1(
        reader(),
        &board,
        sealed_at,
        vec![],
        expected,
        |height| {
            if height == 4 {
                Err(ReplaySourceErrorV1::Missing { height })
            } else {
                fetch(height)
            }
        },
    );
    assert!(matches!(
        missing,
        Err(FinalizedIntervalErrorV1::Source(
            ReplaySourceErrorV1::Missing { height: 4 }
        ))
    ));
    let skipped = verify_finalized_ballot_interval_v1(
        reader(),
        &board,
        sealed_at,
        vec![],
        expected,
        |height| fetch(if height == 4 { 5 } else { height }),
    );
    assert!(matches!(
        skipped,
        Err(FinalizedIntervalErrorV1::Finality(_))
    ));
    // Replace the actual physical ballot output with another structurally valid Network
    // row while keeping the genuine original certificate, input commitment and header.
    let mut forged = proofs[2].clone();
    let mut altered = decode_framed_signed_block(&forged.block_wire).unwrap();
    let mut rows = altered.execution_outputs().to_vec();
    let Some(ExecutionOutputV1::Network(ballot_row)) = rows.last_mut() else {
        panic!("expected the ballot's Network output");
    };
    assert_eq!(ballot_row.input_index, 1);
    ballot_row.result = TransactionResult::new(Err(TransactionRejectionReason::AnonymousBallot(
        AnonymousBallotRejectionV1::DuplicateNullifier,
    )));
    set_outputs(&mut altered, rows);
    forged.block_wire = altered.encode_wire().unwrap();
    let alternate_at = |at, alternate: &SumeragiFinalityProof| {
        verify_finalized_ballot_interval_v1(
            reader(),
            &board,
            sealed_at,
            vec![],
            expected,
            |height| {
                if height == at {
                    Ok(alternate.clone())
                } else {
                    fetch(height)
                }
            },
        )
    };
    assert!(matches!(
        alternate_at(3, &forged),
        Err(FinalizedIntervalErrorV1::Finality(_))
    ));
    // Each of these is genuinely signed. Consensus authentication cannot replace
    // independent verification of the specific claimed board and its ballot decisions.
    for (at, alternate) in [
        (2, wrong_receipt),
        (3, early_opening),
        (3, missing_reflection),
        (3, wrong_projection),
    ] {
        assert!(matches!(
            alternate_at(at, &alternate),
            Err(FinalizedIntervalErrorV1::Evidence { height, .. }) if height == at
        ));
    }
    assert!(matches!(
        alternate_at(4, &accepted_twice),
        Ok(FullVerificationV1::InvalidEvidence(
            crate::replay::InvalidEvidenceV1::RecordedResult { height: 4, .. }
        ))
    ));
    assert!(matches!(
        verify_finalized_ballot_interval_v1(
            reader(),
            &board,
            sealed_at,
            vec![],
            Some(Digest512::new([0x22; 64])),
            fetch
        ),
        Ok(FullVerificationV1::InvalidEvidence(
            crate::replay::InvalidEvidenceV1::ResultRoot
        ))
    ));
    let wrong_height = GovernanceAnchorV1 {
        height: 3,
        ..sealed_at
    };
    assert!(matches!(
        verify_finalized_ballot_interval_v1(
            reader(),
            &board,
            wrong_height,
            vec![],
            expected,
            |_| panic!("the seal must precede the opening block")
        ),
        Err(FinalizedIntervalErrorV1::Evidence { height: 3, .. })
    ));
    let mut changed = record.clone();
    let mut root = *changed.roster_root.as_bytes();
    root[63] ^= 1;
    changed.roster_root = Digest512::new(root);
    assert!(matches!(
        verify_finalized_ballot_interval_v1(
            reader(),
            &BallotBoardV1::restore(changed).unwrap(),
            sealed_at,
            vec![],
            expected,
            |_| panic!("roster must be checked before retrieval")
        ),
        Err(FinalizedIntervalErrorV1::Evidence { height: 2, .. })
    ));
    let mut changed = record;
    changed.opening_at_ms = Some(h3 - 1);
    assert!(matches!(
        verify_finalized_ballot_interval_v1(
            reader(),
            &BallotBoardV1::restore(changed).unwrap(),
            sealed_at,
            vec![],
            expected,
            fetch
        ),
        Err(FinalizedIntervalErrorV1::Evidence { height: 3, .. })
    ));
    let wrong_anchor = GovernanceAnchorV1 {
        position: 1,
        ..sealed_at
    };
    assert!(matches!(
        verify_finalized_ballot_interval_v1(
            reader(),
            &board,
            wrong_anchor,
            vec![],
            expected,
            fetch
        ),
        Err(FinalizedIntervalErrorV1::Evidence { height: 2, .. })
    ));
}
