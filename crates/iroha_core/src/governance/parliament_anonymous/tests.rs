//! Tests of the anonymous attempt reducer's spine: purpose isolation, the result pipeline,
//! certification, execution and the restore check. Every attempt is run through its real
//! lifecycle by the [`super::test_driver::Driver`].

use std::collections::BTreeSet;

use iroha_data_model::governance::{
    anonymous_ballot::{
        BallotClosureErrorV1, Digest512, PARLIAMENT_BALLOT_QUALIFICATION_V1,
        ParliamentLifecycleParametersV1, anonymous_body_instance_id_v1,
        anonymous_governance_attempt_id_v1,
    },
    types::{
        ContractLifecycleGovernanceActionV1, ContractLifecycleGovernanceProposalV1,
        FIRST_RELEASE_MAX_EXACT_JSON_U64, GovernanceExpectedHeadAbsentV1,
        GovernanceExpectedHeadPresentV1, ProposalContentId,
    },
};

use super::{
    test_driver::{
        Answer, Driver, assert_restores, attempt, candidate, content, head, network, pipeline,
        policy, proposal, proposal_digest, public_bodies, subject,
    },
    *,
};

/// A certified attempt whose Policy Jury approved clearly.
fn certified() -> Driver {
    let mut driver = Driver::at_policy_reflection(RiskTierV1::Standard);
    assert_eq!(
        driver.close_ballot(ParliamentBody::PolicyJury, (20, 5, 0)),
        Ok(AnonymousBallotDecisionV1::Certified)
    );
    driver
}

#[test]
fn runtime_proposal_binding_refusal_retains_local_authority_and_no_outcome() {
    use iroha_data_model::{
        governance::types::RuntimeUpgradeProposal,
        runtime::lifecycle::{ChangeSetId, RuntimeNoticeV1, RuntimeUpgradeActionV1},
    };

    let payload = ProposalKind::RuntimeUpgrade(RuntimeUpgradeProposal {
        proposal_operator: iroha_test_samples::ALICE_ID.clone(),
        action: RuntimeUpgradeActionV1::Cancel(ChangeSetId([0x67; 32])),
        notice: RuntimeNoticeV1 {
            blocks: 2,
            ms: 30_000,
            approval_cushion_ms: 0,
        },
        proposed_ms: test_driver::CREATED_MS,
    });
    let driver = Driver::for_proposal(payload, RiskTierV1::Standard);
    let original = driver.state.clone();
    let limits = norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, 64);
    let streamed = norito::core::with_decode_limits_scope(limits, || {
        ProposalContentId::derive_checked_v1(driver.state.proposal())
    });
    assert_eq!(
        streamed.unwrap(),
        driver.state.attempt().proposal_content_id
    );
    let frame_len = norito::canonical_frame_len(driver.state.proposal()).unwrap();
    let refused = norito::core::with_decode_limits_scope(limits, || {
        driver.state.validate_proposal_bindings()
    });
    let Err(AnonymousParliamentErrorV1::ProposalFrame(
        AnonymousBallotCodecErrorV1::DecodeUnavailable(original_refusal),
    )) = refused
    else {
        panic!("a local proposal codec refusal must remain retryable");
    };
    assert_eq!(
        original_refusal.kind(),
        norito::core::DecodeLocalRefusalKind::EnclosingLimit
    );
    assert_eq!(
        original_refusal.resource_error(),
        norito::core::DecodeResourceError::TotalAllocationExceeded {
            attempted: frame_len as u64,
            limit: 0,
        }
    );
    assert_eq!(driver.state, original);
    assert_eq!(driver.state.execution(), None);
    assert_eq!(driver.state.validate_proposal_bindings(), Ok(()));
    assert_eq!(PARLIAMENT_BALLOT_QUALIFICATION_V1, None);
}

#[test]
fn checked_identity_error_conversion_retains_the_exact_original_refusal() {
    // A heap's canonical encoding is deterministic but sorts through serializer scratch.
    let payload = std::collections::BinaryHeap::from([(3_u64, 7_u64), (1, 9)]);
    let error = norito::core::with_decode_limits_scope(
        norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, 64),
        || iroha_data_model::governance::checked_fingerprint(b"test.identity", &payload),
    )
    .unwrap_err();
    let original = error.local_refusal().unwrap();
    assert_eq!(
        AnonymousParliamentErrorV1::from(error),
        AnonymousParliamentErrorV1::ProposalFrame(AnonymousBallotCodecErrorV1::DecodeUnavailable(
            original
        ))
    );
}

#[test]
fn restore_height_bounds_every_realized_lifecycle_fact() {
    let driver = certified();
    let height = driver.height;
    assert_eq!(driver.state.validate_restored_height_v1(height), Ok(()));
    assert_eq!(
        driver.state.validate_restored_height_v1(height - 1),
        Err(AnonymousParliamentErrorV1::Restore { field: "height" })
    );
    // A single forged future fact must be caught even if another copy of the fact, such
    // as the certificate's result, still names the original height.
    macro_rules! future {
        ($state:ident, $field:expr) => {{
            let mut $state = driver.state.clone();
            $field = height + 1;
            assert_eq!(
                $state.validate_restored_height_v1(height),
                Err(AnonymousParliamentErrorV1::Restore { field: "height" }),
                stringify!($field),
            );
            assert_eq!($state.validate_restored_height_v1(height + 1), Ok(()));
        }};
    }
    future!(state, state.qualification.started.as_mut().unwrap().height);
    future!(state, state.qualification.ended.as_mut().unwrap().height);
    future!(state, state.generations[0].request_height);
    future!(state, state.generations[0].slot);
    let mut future_draw = driver.state.clone();
    let election::AnonymousGenerationStatusV1::Drawn(draw) = &mut future_draw.generations[0].status
    else {
        panic!("certified generation was drawn")
    };
    draw.at.height = height + 1;
    assert_eq!(
        future_draw.validate_restored_height_v1(height),
        Err(AnonymousParliamentErrorV1::Restore { field: "height" })
    );
    future!(
        state,
        state.generations[0].elections[0].request.request_height
    );
    future!(
        state,
        state.generations[0].elections[0].request.pulse_height
    );
    future!(
        state,
        state.generations[0].elections[0]
            .closed
            .as_mut()
            .unwrap()
            .at
            .height
    );
    future!(
        state,
        state
            .bodies
            .get_mut(&ParliamentBody::RulesCommittee)
            .unwrap()
            .sealed_at
            .height
    );
    future!(
        state,
        state
            .bodies
            .get_mut(&ParliamentBody::RulesCommittee)
            .unwrap()
            .sealed
            .sortition_request
            .request_height
    );
    future!(
        state,
        state
            .bodies
            .get_mut(&ParliamentBody::RulesCommittee)
            .unwrap()
            .sealed
            .sortition_request
            .pulse_height
    );
    future!(
        state,
        state
            .bodies
            .get_mut(&ParliamentBody::RulesCommittee)
            .unwrap()
            .phases[0]
            .entered_at
            .height
    );
    future!(
        state,
        state
            .bodies
            .get_mut(&ParliamentBody::RulesCommittee)
            .unwrap()
            .finding
            .as_mut()
            .unwrap()
            .concluded_at
            .as_mut()
            .unwrap()
            .height
    );
    future!(
        state,
        state
            .results
            .get_mut(&ParliamentBody::RulesCommittee)
            .unwrap()
            .result_height
    );
    future!(
        state,
        state
            .results
            .get_mut(&ParliamentBody::RulesCommittee)
            .unwrap()
            .sealed
            .sortition_request
            .request_height
    );
    future!(
        state,
        state
            .results
            .get_mut(&ParliamentBody::RulesCommittee)
            .unwrap()
            .sealed
            .sortition_request
            .pulse_height
    );
    future!(
        state,
        state.certificate.as_mut().unwrap().body_bindings[0].result_height
    );

    let original = driver.state.results[&ParliamentBody::PolicyJury]
        .ballot()
        .unwrap()
        .closure;
    for field in ["opening", "casting", "closure"] {
        let mut closure = original;
        match field {
            "opening" => closure.opening_anchor.height = height + 1,
            "casting" => closure.casting_clock_height = height + 1,
            _ => closure.closure_anchor.height = height + 1,
        }
        for owner in ["result", "certificate", "rejection", "confirmation"] {
            let mut state = driver.state.clone();
            match owner {
                "result" => {
                    let binding = state.results.get_mut(&ParliamentBody::PolicyJury).unwrap();
                    let AnonymousBodyResultV1::Ballot(ballot) = &mut binding.result else {
                        panic!("binding jury has a ballot")
                    };
                    ballot.closure = closure;
                }
                "certificate" => {
                    let binding = state
                        .certificate
                        .as_mut()
                        .unwrap()
                        .body_bindings
                        .iter_mut()
                        .find(|binding| binding.sealed.body == ParliamentBody::PolicyJury)
                        .unwrap();
                    let AnonymousBodyResultV1::Ballot(ballot) = &mut binding.result else {
                        panic!("binding jury has a ballot")
                    };
                    ballot.closure = closure;
                }
                "rejection" => {
                    state.rejection = Some(AnonymousAttemptRejectionV1::Ballot(Box::new(closure)))
                }
                _ => {
                    state.rejection = Some(
                        AnonymousAttemptRejectionV1::ConfirmationCapacityUnavailable(Box::new(
                            closure,
                        )),
                    )
                }
            }
            assert_eq!(
                state.validate_restored_height_v1(height),
                Err(AnonymousParliamentErrorV1::Restore { field: "height" }),
                "{owner} {field}"
            );
        }
    }
    for rejection in [
        AnonymousAttemptRejectionV1::PublicFinding(AnonymousPublicFindingFailureV1 {
            body: ParliamentBody::RulesCommittee,
            kind: AnonymousPublicFindingFailureKindV1::WindowExpired,
            at: test_driver::anchor(height + 1, 0, driver.now_ms),
        }),
        AnonymousAttemptRejectionV1::SortitionExhausted(AnonymousSortitionExhaustionV1 {
            body: ParliamentBody::PolicyJury,
            kind: election::AnonymousNoRosterKindV1::InsufficientRoster,
            at: test_driver::anchor(height + 1, 0, driver.now_ms),
        }),
    ] {
        let mut state = driver.state.clone();
        state.rejection = Some(rejection);
        assert_eq!(
            state.validate_restored_height_v1(height),
            Err(AnonymousParliamentErrorV1::Restore { field: "height" })
        );
    }
    let mut state = driver.state.clone();
    state.execution = Some(AnonymousExecutionV1 {
        at: test_driver::anchor(height + 1, 0, driver.now_ms),
        outcome: AnonymousExecutionOutcomeV1::Enacted,
    });
    assert_eq!(
        state.validate_restored_height_v1(height),
        Err(AnonymousParliamentErrorV1::Restore { field: "height" })
    );
}

#[test]
fn restore_height_allows_pending_slots_and_deadlines() {
    let mut driver = Driver::new(RiskTierV1::Standard, 40);
    driver.block(1);
    assert!(driver.state.end_qualification_due_ms().unwrap() > driver.now_ms);
    assert_eq!(
        driver.state.validate_restored_height_v1(driver.height),
        Ok(())
    );
    driver.step();
    driver.register_initial();
    assert!(driver.state.generations[0].slot > driver.height);
    assert_eq!(
        driver.state.validate_restored_height_v1(driver.height),
        Ok(())
    );
    let registered_height = driver.height;
    driver.advance_to_slot();
    assert_eq!(
        driver.state.validate_restored_height_v1(registered_height),
        Err(AnonymousParliamentErrorV1::Restore { field: "height" })
    );
    assert_eq!(
        driver.state.validate_restored_height_v1(driver.height),
        Ok(())
    );
}

/// An attempt whose narrowly approving Policy Jury admitted a Confirmation Jury, now
/// sealed and in Reflection.
fn at_confirmation_reflection() -> Driver {
    let mut driver = Driver::at_policy_reflection(RiskTierV1::Standard);
    assert_eq!(
        driver.close_ballot(ParliamentBody::PolicyJury, (13, 12, 0)),
        Ok(AnonymousBallotDecisionV1::ConfirmationRequired)
    );
    assert_eq!(
        driver.state.attempt().stage,
        GovernanceStageV1::ConfirmationJury
    );
    driver.assert_restores();
    driver.advance_to_slot();
    driver.answer(ParliamentBody::ConfirmationJury, Answer::Primaries);
    assert_eq!(
        test_driver::names(&driver.step()),
        vec![("CloseInvitations", Some(ParliamentBody::ConfirmationJury))]
    );
    driver.deliberate(ParliamentBody::ConfirmationJury);
    driver.assert_restores();
    driver
}

#[test]
fn a_clear_approval_certifies_the_attempt_from_its_recorded_results() {
    let driver = certified();
    let state = &driver.state;
    assert_eq!(state.attempt().status, GovernanceAttemptStatusV1::Certified);
    assert_eq!(state.attempt().stage, GovernanceStageV1::Enactment);
    assert!(!state.confirmation_required());
    driver.assert_restores();

    let certificate = state.certificate().expect("certificate");
    assert_eq!(certificate.validate(), Ok(()));
    assert_eq!(certificate.purpose, candidate());
    assert_eq!(certificate.policy, policy());
    assert_eq!(
        certificate.certified_at(),
        state
            .result(ParliamentBody::PolicyJury)
            .and_then(AnonymousParliamentBodyBindingV1::ballot)
            .map(|ballot| ballot.closure.closure_anchor)
    );
    // One binding per public body and the Policy Jury; no Confirmation Jury.
    let bound: Vec<_> = certificate
        .body_bindings
        .iter()
        .map(|binding| binding.sealed.body)
        .collect();
    let mut expected = public_bodies();
    expected.push(ParliamentBody::PolicyJury);
    assert_eq!(bound, expected);
    for binding in &certificate.body_bindings {
        assert_eq!(state.result(binding.sealed.body), Some(binding));
        assert_eq!(
            state.sealed_body(binding.sealed.body),
            Some(&binding.sealed)
        );
    }
    // A certified candidate attempt has no lifecycle item left.
    assert_eq!(state.lifecycle_items(), Ok(Vec::new()));
}

#[test]
fn a_candidate_certificate_is_never_executed() {
    let driver = certified();
    let mut state = driver.state.clone();
    let attempt = driver.id();
    let certified = state.clone();
    // Long after the enactment delay.
    let late = test_driver::anchor(900_000, 0, u64::MAX / 2);
    let refused =
        AnonymousParliamentErrorV1::Purpose(ParliamentBallotPurposeErrorV1::CandidateTesting);

    assert_eq!(state.mark_enacted(attempt, late), Err(refused.clone()));
    assert_eq!(
        state.mark_superseded(
            attempt,
            late,
            GovernanceExpectedHeadV1::Present(GovernanceExpectedHeadPresentV1 {
                subject_id: subject(),
                version: 1,
                head_root: [0xe1; 32],
            }),
        ),
        Err(refused.clone())
    );
    assert_eq!(
        state.mark_execution_failed(attempt, late),
        Err(refused.clone())
    );
    assert_eq!(state, certified, "a refused execution changes nothing");

    // The certificate is the end of a candidate attempt.
    assert!(state.is_terminal());
    assert_eq!(state.enactment_due_ms(), None);
    assert_eq!(state.execution(), None);
    assert_eq!(PARLIAMENT_BALLOT_QUALIFICATION_V1, None);

    // A State that claims an execution is not one this reducer produces.
    for status in [
        GovernanceAttemptStatusV1::Enacted,
        GovernanceAttemptStatusV1::Superseded,
        GovernanceAttemptStatusV1::ExecutionFailed,
    ] {
        let mut forged = certified.clone();
        forged.attempt.status = status;
        forged.execution = Some(AnonymousExecutionV1 {
            at: late,
            outcome: AnonymousExecutionOutcomeV1::Enacted,
        });
        assert_eq!(
            forged.validate(&network()),
            Err(refused.clone()),
            "{status:?}"
        );
    }
    // Relabelling the purpose does not help: this release names no qualification.
    let mut relabelled = certified;
    relabelled.purpose = ParliamentBallotPurposeV1::Qualified(Digest512::new([0x42; 64]));
    assert_eq!(
        relabelled.validate(&network()),
        Err(AnonymousParliamentErrorV1::Purpose(
            ParliamentBallotPurposeErrorV1::Unqualified
        ))
    );
}

#[test]
fn execution_is_due_on_the_governance_clock_and_superseded_only_by_another_head() {
    let driver = certified();
    let certificate = driver.state.certificate().expect("certificate");
    let closed = certificate.certified_at().expect("certified");
    let due_ms = certificate.enact_at_ms().expect("due time");
    assert_eq!(
        due_ms,
        closed.timestamp_ms + policy().lifecycle_policy.enactment_delay_ms
    );
    let anchor = test_driver::anchor;

    assert_eq!(
        execution_is_due(certificate, anchor(closed.height + 1, 0, due_ms - 1)),
        Err(AnonymousParliamentErrorV1::EnactmentNotDue {
            due_ms,
            now_ms: due_ms - 1
        })
    );
    assert_eq!(
        execution_is_due(certificate, anchor(closed.height + 1, 0, due_ms)),
        Ok(())
    );
    // An item follows the certifying closure: never an earlier block, whatever its time
    // claims, and in the certifying block only later in the same pass at the block's time.
    for not_after in [
        anchor(closed.height - 1, 0, due_ms),
        closed,
        anchor(closed.height, closed.position + 1, due_ms),
    ] {
        assert_eq!(
            execution_is_due(certificate, not_after),
            Err(AnonymousParliamentErrorV1::ExecutionAnchor),
            "{not_after:?}"
        );
    }
    assert_eq!(
        execution_is_due(
            certificate,
            anchor(closed.height, closed.position + 1, closed.timestamp_ms)
        ),
        Err(AnonymousParliamentErrorV1::EnactmentNotDue {
            due_ms,
            now_ms: closed.timestamp_ms
        })
    );

    assert_eq!(
        head_supersedes(certificate, head()),
        Err(AnonymousParliamentErrorV1::ExpectedHeadUnchanged)
    );
    let present = |subject_id, version, head_root| {
        GovernanceExpectedHeadV1::Present(GovernanceExpectedHeadPresentV1 {
            subject_id,
            version,
            head_root,
        })
    };
    assert_eq!(
        head_supersedes(certificate, present(subject(), 1, [0xe1; 32])),
        Ok(())
    );
    for invalid in [
        present([0xe9; 32], 1, [0xe1; 32]),
        present(subject(), 0, [0xe1; 32]),
        present(subject(), 1, [0; 32]),
    ] {
        assert_eq!(
            head_supersedes(certificate, invalid),
            Err(AnonymousParliamentErrorV1::InvalidSupersedingHead)
        );
    }
}

#[test]
fn a_narrow_policy_approval_needs_its_confirmation_jury() {
    let mut driver = at_confirmation_reflection();
    assert!(driver.state.confirmation_required());
    assert_eq!(
        driver.state.attempt().status,
        GovernanceAttemptStatusV1::Active
    );
    assert_eq!(driver.state.certificate(), None);
    // The Confirmation Jury's generation was registered by the Policy closure's block.
    let policy_result = driver
        .state
        .result(ParliamentBody::PolicyJury)
        .expect("Policy result")
        .result_height;
    let confirmation = *driver
        .state
        .sealed_body(ParliamentBody::ConfirmationJury)
        .expect("sealed");
    assert_eq!(confirmation.sortition_request.request_height, policy_result);
    assert_ne!(
        confirmation.beacon_pulse_id,
        driver
            .state
            .sealed_body(ParliamentBody::PolicyJury)
            .expect("sealed")
            .beacon_pulse_id
    );

    let mut rejected = Driver {
        state: driver.state.clone(),
        height: driver.height,
        now_ms: driver.now_ms,
        citizens: driver.citizens.clone(),
    };
    assert_eq!(
        driver.close_ballot(ParliamentBody::ConfirmationJury, (12, 2, 0)),
        Ok(AnonymousBallotDecisionV1::Certified)
    );
    driver.assert_restores();
    let certificate = driver.state.certificate().expect("certificate");
    assert!(certificate.body(ParliamentBody::ConfirmationJury).is_some());
    assert_eq!(
        certificate.certified_at(),
        driver
            .state
            .result(ParliamentBody::ConfirmationJury)
            .and_then(AnonymousParliamentBodyBindingV1::ballot)
            .map(|ballot| ballot.closure.closure_anchor)
    );

    // A Confirmation Jury that does not approve rejects the attempt.
    assert_eq!(
        rejected.close_ballot(ParliamentBody::ConfirmationJury, (2, 12, 0)),
        Ok(AnonymousBallotDecisionV1::Rejected(
            BallotOutcomeV1::Rejected
        ))
    );
    assert!(matches!(
        rejected.state.rejection(),
        Some(AnonymousAttemptRejectionV1::Ballot(record))
            if record.body_role == ParliamentBody::ConfirmationJury
    ));
    assert!(rejected.state.is_terminal());
    rejected.assert_restores();
}

#[test]
fn a_confirmation_jury_is_the_fresh_draw_the_narrow_approval_admitted() {
    let driver = at_confirmation_reflection();
    let state = &driver.state;
    let mismatch = AnonymousParliamentErrorV1::Certificate(
        AnonymousGovernanceCertificateErrorV1::ConfirmationJuryMismatch,
    );
    let fresh = *state
        .sealed_body(ParliamentBody::ConfirmationJury)
        .expect("sealed");
    // The jury's snapshot excluded every sealed Policy Jury member.
    let policy_members: BTreeSet<_> = state
        .body(ParliamentBody::PolicyJury)
        .expect("sealed")
        .seats()
        .iter()
        .map(|seat| seat.member.clone())
        .collect();
    let (generation, _) = state
        .active_election(ParliamentBody::ConfirmationJury)
        .expect("election");
    assert!(
        state.generations()[generation]
            .candidates()
            .iter()
            .all(|candidate| !policy_members.contains(candidate))
    );

    // A seal that reuses the Policy Jury's pulse is not the fresh draw.
    let mut same_pulse = fresh;
    same_pulse.beacon_pulse_id = state
        .sealed_body(ParliamentBody::PolicyJury)
        .expect("sealed")
        .beacon_pulse_id;
    assert_eq!(state.check_seal(&same_pulse), Err(mismatch.clone()));
    // Nor one requested before the Policy closure's block.
    let mut stale = fresh;
    stale.sortition_request.request_height -= 1;
    stale.sortition_request.id = stale.sortition_request.canonical_id();
    assert_eq!(state.check_seal(&stale), Err(mismatch));
    assert_eq!(state.check_seal(&fresh), Ok(()));

    // A restored Confirmation Jury is held to the same rule.
    let mut restored = state.clone();
    restored
        .bodies
        .get_mut(&ParliamentBody::ConfirmationJury)
        .expect("sealed")
        .sealed
        .beacon_pulse_id = same_pulse.beacon_pulse_id;
    assert!(restored.validate(&network()).is_err());
}

#[test]
fn a_narrow_approval_without_fresh_capacity_ends_the_attempt_atomically() {
    // Twenty-six citizens: the Policy Jury seats twenty-five of them, leaving one for the
    // Confirmation Jury, below the anonymity floor.
    let mut driver = Driver::new(RiskTierV1::Standard, 26);
    driver.qualify();
    driver.register_initial();
    driver.advance_to_slot();
    for body in pipeline() {
        if body != ParliamentBody::ConfirmationJury {
            driver.answer(body, Answer::Primaries);
        }
    }
    driver.step();
    for body in public_bodies() {
        driver.conclude_public(body);
    }
    driver.deliberate(ParliamentBody::PolicyJury);
    let generations = driver.state.generations().len();
    assert_eq!(
        driver.close_ballot(ParliamentBody::PolicyJury, (13, 12, 0)),
        Ok(AnonymousBallotDecisionV1::ConfirmationCapacityUnavailable)
    );
    let state = &driver.state;
    assert_eq!(state.attempt().status, GovernanceAttemptStatusV1::Rejected);
    assert_eq!(state.attempt().stage, GovernanceStageV1::PolicyJury);
    // No partial certificate: no Policy result, no Confirmation generation.
    assert_eq!(state.result(ParliamentBody::PolicyJury), None);
    assert_eq!(state.generations().len(), generations);
    assert_eq!(state.certificate(), None);
    assert!(matches!(
        state.rejection(),
        Some(AnonymousAttemptRejectionV1::ConfirmationCapacityUnavailable(record))
            if record.narrow
    ));
    assert!(state.is_terminal());
    driver.assert_restores();
}

#[test]
fn confirmation_snapshot_refusals_leave_the_narrow_approval_retryable() {
    use norito::core::{EncodeWorkLimits, with_bounded_encode_work};

    let mut driver = Driver::at_policy_reflection(RiskTierV1::Standard);
    let record = driver.close_record(ParliamentBody::PolicyJury, (13, 12, 0));
    let original = driver.state.clone();
    let id = driver.id();
    // A bad snapshot source is not evidence of insufficient disjoint capacity.
    let mut reversed = driver.citizens.clone();
    reversed.reverse();
    assert_eq!(
        driver
            .state
            .close_ballot(id, record, &network(), || reversed),
        Err(AnonymousParliamentErrorV1::CandidateSnapshot)
    );
    assert_eq!(driver.state, original);

    // Refuse measurement of the first candidate at the encoder. The sticky outer
    // work refusal and the inner codec error must both survive the capacity check.
    let mut result = None;
    let limits = EncodeWorkLimits {
        max_frame_bytes: usize::MAX,
        max_byte_visits: usize::MAX,
        max_operations: 0,
        max_depth: 64,
    };
    let refused = with_bounded_encode_work(limits, || {
        result = Some(driver.state.register_confirmation(
            &network(),
            record.closure_anchor,
            driver.citizens.clone(),
        ));
        Ok(())
    });
    assert!(refused.is_err());
    assert!(matches!(
        result,
        Some(Err(AnonymousParliamentErrorV1::ProposalFrame(_)))
    ));
    assert_eq!(driver.state, original);
    assert_eq!(
        driver
            .state
            .close_ballot(id, record, &network(), || driver.citizens.clone()),
        Ok(AnonymousBallotDecisionV1::ConfirmationRequired)
    );
}

#[test]
fn any_other_closure_rejects_the_attempt_for_good() {
    for (counts, outcome) in [
        ((5, 20, 0), BallotOutcomeV1::Rejected),
        ((12, 12, 0), BallotOutcomeV1::Rejected),
        ((10, 0, 0), BallotOutcomeV1::NoQuorum),
    ] {
        let mut driver = Driver::at_policy_reflection(RiskTierV1::Standard);
        assert_eq!(
            driver.close_ballot(ParliamentBody::PolicyJury, counts),
            Ok(AnonymousBallotDecisionV1::Rejected(outcome)),
            "{counts:?}"
        );
        let state = &driver.state;
        assert_eq!(state.attempt().status, GovernanceAttemptStatusV1::Rejected);
        assert_eq!(state.attempt().stage, GovernanceStageV1::PolicyJury);
        assert!(matches!(
            state.rejection(),
            Some(AnonymousAttemptRejectionV1::Ballot(record)) if record.outcome == outcome
        ));
        assert_eq!(state.result(ParliamentBody::PolicyJury), None);
        assert_eq!(state.certificate(), None);
        assert!(state.is_terminal());
        assert_eq!(state.lifecycle_items(), Ok(Vec::new()));
        driver.assert_restores();

        // A binding jury has exactly one ballot: nothing follows a rejection.
        let attempt = driver.id();
        let inactive = AnonymousParliamentErrorV1::NotActive {
            status: GovernanceAttemptStatusV1::Rejected,
        };
        let mut again = driver.state.clone();
        assert_eq!(
            again.escalate_risk(attempt, RiskTierV1::Emergency),
            Err(inactive.clone())
        );
        assert_eq!(
            again.mark_enacted(attempt, test_driver::anchor(900_000, 0, u64::MAX / 2)),
            Err(AnonymousParliamentErrorV1::NotCertified)
        );
        assert_eq!(
            again.register_sortition_retry(
                attempt,
                &network(),
                driver.height,
                driver.now_ms,
                Vec::new()
            ),
            Err(inactive)
        );
    }
}

#[test]
fn a_closure_is_the_record_of_the_sealed_jury_under_the_locked_policy() {
    use AnonymousParliamentErrorV1 as Error;

    let mut driver = Driver::at_policy_reflection(RiskTierV1::Standard);
    let record = driver.close_record(ParliamentBody::PolicyJury, (20, 5, 0));
    let state = driver.state.clone();
    let attempt = driver.id();
    let jury = *state
        .sealed_body(ParliamentBody::PolicyJury)
        .expect("sealed");
    let refused = |edit: &dyn Fn(&mut BallotClosureRecordV1)| {
        let mut changed = state.clone();
        let mut record = record;
        edit(&mut record);
        let result = changed.close_ballot(attempt, record, &network(), Vec::new);
        assert_eq!(changed, state, "a refused closure changes nothing");
        result.expect_err("refused closure")
    };
    let context =
        |field| Error::Certificate(AnonymousGovernanceCertificateErrorV1::BallotContext { field });

    assert_eq!(
        refused(&|record| record.proposal_content_id = ProposalContentId::new([0x02; 32])),
        context("proposal_content_id")
    );
    assert_eq!(
        refused(&|record| record.governance_attempt_id =
            anonymous_governance_attempt_id_v1(content(), 1)),
        context("governance_attempt_id")
    );
    assert_eq!(
        refused(&|record| record.body_instance_id =
            anonymous_body_instance_id_v1(jury.election_attempt_id, &Digest512::new([0x13; 64]))),
        context("body_instance_id")
    );
    assert_eq!(refused(&|record| record.seats -= 1), context("seats"));
    // Casting cannot open before the jury's Reflection, whatever the outcome.
    let reflection = state
        .body(ParliamentBody::PolicyJury)
        .and_then(|body| body.current_phase())
        .expect("Reflection")
        .entered_at;
    for (aye, nay) in [(20, 5), (5, 20)] {
        let early = |record: &mut BallotClosureRecordV1| {
            record.aye = aye;
            record.nay = nay;
            record.outcome = if aye > nay {
                BallotOutcomeV1::Approved
            } else {
                BallotOutcomeV1::Rejected
            };
            record.opening_anchor = reflection;
            record.casting_clock_height = reflection.height + 1;
        };
        assert_eq!(refused(&early), Error::BallotChronology);
    }
    // An outcome the counts do not give, and a window the policy did not freeze.
    assert!(matches!(
        refused(&|record| record.outcome = BallotOutcomeV1::Rejected),
        Error::Ballot(AnonymousBallotBindingErrorV1::Closure(
            BallotClosureErrorV1::Outcome { .. }
        ))
    ));
    assert!(matches!(
        refused(&|record| {
            record.casting_window_ms += 1;
            record.closing_ms += 1;
        }),
        Error::Ballot(AnonymousBallotBindingErrorV1::Closure(
            BallotClosureErrorV1::PolicyMismatch {
                field: "casting_window_ms"
            }
        ))
    ));
    // The Confirmation Jury's stage has not come.
    assert_eq!(
        refused(&|record| record.body_role = ParliamentBody::ConfirmationJury),
        Error::Stage {
            expected: GovernanceStageV1::ConfirmationJury,
            actual: GovernanceStageV1::PolicyJury,
        }
    );
    // A jury never decides by a public finding, nor a public body by a ballot.
    assert_eq!(
        refused(&|record| record.body_role = ParliamentBody::RulesCommittee),
        Error::DecisionMode {
            body: ParliamentBody::RulesCommittee
        }
    );
}

#[test]
fn the_risk_tier_rises_until_the_initial_registration_locks_it() {
    use AnonymousParliamentErrorV1 as Error;

    let mut driver = Driver::new(RiskTierV1::Standard, 40);
    let attempt = driver.id();
    assert_eq!(
        driver.state.escalate_risk(attempt, RiskTierV1::Standard),
        Err(Error::RiskEscalationReplay)
    );
    assert_eq!(
        driver.state.escalate_risk(attempt, RiskTierV1::Routine),
        Err(Error::RiskDowngrade)
    );
    driver
        .state
        .escalate_risk(attempt, RiskTierV1::Constitutional)
        .expect("escalated");
    assert_eq!(driver.state.attempt().risk_tier, RiskTierV1::Constitutional);
    driver.qualify();
    assert!(!driver.state.risk_locked());
    driver.register_initial();
    assert!(driver.state.risk_locked());
    assert_eq!(
        driver.state.escalate_risk(attempt, RiskTierV1::Emergency),
        Err(Error::RiskTierLocked)
    );
    driver.assert_restores();

    // An emergency Policy Jury needs two thirds of its seats in favour: the same counts
    // that approve a standard attempt reject an emergency one.
    let counts = (15, 9, 0);
    let mut standard = Driver::at_policy_reflection(RiskTierV1::Standard);
    assert_eq!(
        standard.close_ballot(ParliamentBody::PolicyJury, counts),
        Ok(AnonymousBallotDecisionV1::Certified)
    );
    let mut emergency = Driver::at_policy_reflection(RiskTierV1::Emergency);
    assert_eq!(
        emergency.close_ballot(ParliamentBody::PolicyJury, counts),
        Ok(AnonymousBallotDecisionV1::Rejected(
            BallotOutcomeV1::Rejected
        ))
    );
    // A record decided under another tier than the locked one is not this attempt's: the
    // counts approve under the standard tier, which the emergency attempt did not lock.
    let mut locked_as_emergency = Driver::at_policy_reflection(RiskTierV1::Emergency);
    let mut record = locked_as_emergency.close_record(ParliamentBody::PolicyJury, (20, 5, 0));
    record.aye = counts.0;
    record.nay = counts.1;
    record.accepted_ballots = counts.0 + counts.1;
    record.outcome = BallotOutcomeV1::Approved;
    record.narrow = false;
    let attempt = locked_as_emergency.id();
    assert!(matches!(
        locked_as_emergency
            .state
            .close_ballot(attempt, record, &network(), Vec::new),
        Err(Error::Ballot(AnonymousBallotBindingErrorV1::Closure(
            BallotClosureErrorV1::Outcome { .. }
        )))
    ));
}

#[test]
fn creation_takes_only_the_family_identifier_a_recognized_purpose_and_a_binding_policy() {
    use AnonymousParliamentErrorV1 as Error;

    let origin = AnonymousAttemptOriginV1 {
        created_at_ms: test_driver::CREATED_MS,
        randomness_redraws_before_attempt: 0,
    };
    let create = |purpose, attempt, policy, head, origin| {
        AnonymousParliamentAttemptStateV1::try_new(
            purpose,
            attempt,
            policy,
            proposal(),
            head,
            origin,
        )
    };
    let valid = attempt(0, RiskTierV1::Standard);
    let created = create(candidate(), valid, policy(), head(), origin).expect("valid");
    assert_restores(&created);
    assert_eq!(created.randomness_redraws_before_attempt(), 0);
    assert_eq!(
        created.qualification().created_at_ms(),
        test_driver::CREATED_MS
    );

    // The baseline derivation of the identifier is another attempt's.
    let mut baseline = valid;
    baseline.id = GovernanceAttemptId::derive_v1(content(), 0);
    assert_eq!(
        create(candidate(), baseline, policy(), head(), origin),
        Err(Error::ImmutableBinding)
    );
    // The digest and the effect hash are derived from the stored proposal, never supplied
    // (`a_restored_state_whose_proposal_or_derivation_was_altered_is_refused` covers inert
    // and altered ones).
    assert_eq!(created.proposal_digest(), &proposal_digest());
    assert_eq!(
        created.effect_preimage_hash(),
        proposal().effect_preimage_hash_v1()
    );
    assert_eq!(
        create(
            candidate(),
            valid,
            policy(),
            GovernanceExpectedHeadV1::Absent(GovernanceExpectedHeadAbsentV1 {
                subject_id: [0; 32]
            }),
            origin
        ),
        Err(Error::ImmutableBinding)
    );

    // No release qualification exists, so no production attempt can be created.
    assert_eq!(
        create(
            ParliamentBallotPurposeV1::Qualified(Digest512::new([0x42; 64])),
            valid,
            policy(),
            head(),
            origin
        ),
        Err(Error::Purpose(ParliamentBallotPurposeErrorV1::Unqualified))
    );

    let over_limit = attempt(u32::MAX, RiskTierV1::Standard);
    assert_eq!(
        create(candidate(), over_limit, policy(), head(), origin),
        Err(Error::RetryLimitExceeded)
    );

    let mut started = valid;
    started.stage = GovernanceStageV1::Rules;
    assert_eq!(
        create(candidate(), started, policy(), head(), origin),
        Err(Error::NotInitial)
    );

    // The redraw prefix: a first attempt inherits nothing; a successor inherits less than
    // the ceiling, so it can still draw once.
    let ceiling = policy().sortition_policy.max_randomness_redraws;
    let inherited = |count| AnonymousAttemptOriginV1 {
        created_at_ms: test_driver::CREATED_MS,
        randomness_redraws_before_attempt: count,
    };
    assert_eq!(
        create(candidate(), valid, policy(), head(), inherited(1)),
        Err(Error::RedrawLineage)
    );
    let successor = attempt(1, RiskTierV1::Standard);
    assert!(
        create(
            candidate(),
            successor,
            policy(),
            head(),
            inherited(ceiling - 1)
        )
        .is_ok()
    );
    assert_eq!(
        create(candidate(), successor, policy(), head(), inherited(ceiling)),
        Err(Error::RedrawLineage)
    );

    // A pipeline without binding juries is not an attempt of this family.
    let public_only = FrozenParliamentAttemptPolicyV1::freeze_v1(
        &public_bodies(),
        &ParliamentLifecycleParametersV1::default(),
        None,
        1_000,
        3_600,
    )
    .expect("public pipeline");
    assert_eq!(
        create(candidate(), valid, public_only, head(), origin),
        Err(Error::Policy(
            FrozenBallotPolicyErrorV1::MissingBindingPolicy
        ))
    );
}

#[test]
fn a_network_bootstrap_attempt_decides_runtime_upgrades_only_and_is_production() {
    use AnonymousParliamentErrorV1 as Error;
    use iroha_data_model::{
        governance::{
            anonymous_ballot::ParliamentNetworkBootstrapV1, types::RuntimeUpgradeProposal,
        },
        runtime::lifecycle::{ChangeSetId, RuntimeNoticeV1, RuntimeUpgradeActionV1},
    };

    let bootstrap = ParliamentBallotPurposeV1::NetworkBootstrap(
        ParliamentNetworkBootstrapV1::taira_v1([0x61; 32]),
    );
    let origin = AnonymousAttemptOriginV1 {
        created_at_ms: test_driver::CREATED_MS,
        randomness_redraws_before_attempt: 0,
    };
    // Another proposal kind is refused at creation, before any State exists.
    assert_eq!(
        AnonymousParliamentAttemptStateV1::try_new(
            bootstrap,
            attempt(0, RiskTierV1::Standard),
            policy(),
            proposal(),
            head(),
            origin,
        ),
        Err(Error::Purpose(
            ParliamentBallotPurposeErrorV1::RuntimeUpgradeOnly
        ))
    );
    // Relabelling a stored attempt about another proposal is refused at restore.
    let mut relabelled = Driver::new(RiskTierV1::Standard, 40).state;
    relabelled.purpose = bootstrap;
    assert_eq!(
        relabelled.validate(&network()),
        Err(Error::Purpose(
            ParliamentBallotPurposeErrorV1::RuntimeUpgradeOnly
        ))
    );
    // A runtime upgrade under the bootstrap authority is production: its certificate stays
    // nonterminal and becomes due for G3 execution.
    let runtime = ProposalKind::RuntimeUpgrade(RuntimeUpgradeProposal {
        proposal_operator: test_driver::operator(),
        action: RuntimeUpgradeActionV1::Cancel(ChangeSetId([0x68; 32])),
        notice: RuntimeNoticeV1 {
            blocks: 2,
            ms: 30_000,
            approval_cushion_ms: 0,
        },
        proposed_ms: test_driver::CREATED_MS,
    });
    let mut driver = Driver::for_purpose_and_proposal(bootstrap, runtime, RiskTierV1::Standard)
        .drive_to_policy_reflection();
    assert_eq!(
        driver.close_ballot(ParliamentBody::PolicyJury, (20, 5, 0)),
        Ok(AnonymousBallotDecisionV1::Certified)
    );
    driver.assert_restores();
    assert!(driver.state.purpose().is_production());
    assert!(!driver.state.is_terminal());
    let certificate = driver.state.certificate().expect("certificate");
    assert_eq!(certificate.purpose, bootstrap);
    assert_eq!(certificate.require_production(), Ok(()));
    assert_eq!(
        driver.state.enactment_due_ms(),
        certificate.enact_at_ms(),
        "the bootstrap certificate is due on the governance clock"
    );
    assert!(driver.state.enactment_due_ms().is_some());
    // A forged authorization is refused at restore.
    let mut forged = driver.state.clone();
    forged.purpose = ParliamentBallotPurposeV1::NetworkBootstrap(ParliamentNetworkBootstrapV1 {
        authorization_digest: [0x5a; 32],
        plan: [0x61; 32],
    });
    assert_eq!(
        forged.validate(&network()),
        Err(Error::Purpose(
            ParliamentBallotPurposeErrorV1::UnauthorizedNetworkBootstrap
        ))
    );
}

#[test]
fn the_driver_runs_the_pipeline_and_the_head_of_its_proposal() {
    // The driver's proposal is a real one: the pipeline, the tier and the subject the tests
    // run are the ones the creation interface derives for it.
    let (risk_tier, required) =
        crate::governance::parliament::parliament_attempt_policy_v1(&proposal());
    let mut bodies: Vec<_> = required.iter().map(|required| required.body).collect();
    bodies.push(ParliamentBody::ConfirmationJury);
    assert_eq!(bodies, pipeline());
    assert_eq!(risk_tier, RiskTierV1::Standard);
    assert_eq!(
        proposal().first_release_exact_json_u64_invariant_error(),
        None
    );
    assert_eq!(expected_head_subject(head()), subject());
    assert_eq!(content(), ProposalContentId::derive_v1(&proposal()));
}

#[test]
fn the_stored_proposal_is_the_source_of_every_binding_fixed_at_creation() {
    use AnonymousParliamentErrorV1 as Error;

    let origin = AnonymousAttemptOriginV1 {
        created_at_ms: test_driver::CREATED_MS,
        randomness_redraws_before_attempt: 0,
    };
    let create = |proposal, attempt, head| {
        AnonymousParliamentAttemptStateV1::try_new(
            candidate(),
            attempt,
            policy(),
            proposal,
            head,
            origin,
        )
    };
    let binding = |field| Error::ProposalBinding { field };
    let valid = attempt(0, RiskTierV1::Standard);
    let created = create(proposal(), valid, head()).expect("valid");

    // The reducer keeps the proposal and derives the digest and the effect hash from it; the
    // snapshot and the head are the proposal's own.
    assert_eq!(created.proposal(), &proposal());
    assert_eq!(
        created.attempt().proposal_content_id,
        ProposalContentId::derive_v1(&proposal())
    );
    assert_eq!(
        created.attempt().id,
        anonymous_governance_attempt_id_v1(ProposalContentId::derive_v1(&proposal()), 0)
    );
    assert_eq!(
        created.proposal_digest(),
        &proposal_digest_v1(&proposal()).expect("a canonical proposal")
    );
    assert_eq!(
        created.effect_preimage_hash(),
        proposal().effect_preimage_hash_v1()
    );
    assert_eq!(
        expected_head_subject(created.expected_head()),
        proposal().governed_subject_id_v1().expect("subject")
    );
    assert_restores(&created);

    // Another deployment of the same contract contends on the same subject, but this
    // snapshot is not its own.
    let other = test_driver::deployment(0xd1);
    assert_eq!(other.governed_subject_id_v1().expect("subject"), subject());
    assert_eq!(
        create(other.clone(), valid, head()).unwrap_err(),
        binding("proposal_content_id")
    );
    let own = AnonymousGovernanceAttemptV1::new_v1(
        ProposalContentId::derive_v1(&other),
        0,
        RiskTierV1::Standard,
    );
    let another = create(other, own, head()).expect("the other proposal's own attempt");
    assert_ne!(another.attempt().id, created.attempt().id);
    assert_ne!(another.proposal_digest(), created.proposal_digest());
    assert_ne!(
        another.effect_preimage_hash(),
        created.effect_preimage_hash()
    );
    // The identifier is the family's derivation for the stored sequence.
    let mut resequenced = attempt(1, RiskTierV1::Standard);
    resequenced.id = valid.id;
    assert_eq!(
        create(proposal(), resequenced, head()).unwrap_err(),
        Error::ImmutableBinding
    );

    // The head governs the proposal's subject. Its presence, version and root are whatever
    // Core read at creation.
    let foreign = GovernanceExpectedHeadV1::Absent(GovernanceExpectedHeadAbsentV1 {
        subject_id: [0xe9; 32],
    });
    assert_eq!(
        create(proposal(), valid, foreign).unwrap_err(),
        binding("expected_head")
    );
    let present = GovernanceExpectedHeadV1::Present(GovernanceExpectedHeadPresentV1 {
        subject_id: subject(),
        version: 3,
        head_root: [0xe1; 32],
    });
    let captured = create(proposal(), valid, present).expect("a present head of the subject");
    assert_eq!(captured.expected_head(), present);
    assert_restores(&captured);

    // A proposal the first release cannot represent exactly is never stored.
    let inexact =
        ProposalKind::ContractLifecycleGovernance(ContractLifecycleGovernanceProposalV1 {
            proposal_operator: test_driver::operator(),
            contract_address: test_driver::contract(),
            expected_revision: FIRST_RELEASE_MAX_EXACT_JSON_U64 + 1,
            action: ContractLifecycleGovernanceActionV1::CancelOwnershipOffer,
        });
    assert_eq!(
        inexact.governed_subject_id_v1().expect("subject"),
        subject()
    );
    let snapshot = AnonymousGovernanceAttemptV1::new_v1(
        ProposalContentId::derive_v1(&inexact),
        0,
        RiskTierV1::Standard,
    );
    assert!(matches!(
        create(inexact, snapshot, head()),
        Err(Error::ProposalInvariant(_))
    ));
}

#[test]
fn a_restored_state_whose_proposal_or_derivation_was_altered_is_refused() {
    use AnonymousParliamentErrorV1 as Error;

    /// The State a node decodes from the canonical bytes of `state`. Decoding checks no
    /// binding: the restore check does.
    fn decoded(state: &AnonymousParliamentAttemptStateV1) -> AnonymousParliamentAttemptStateV1 {
        let bytes = norito::encode_canonical(state).expect("encode");
        norito::decode_canonical(&bytes).expect("decode")
    }

    let binding = |field| Err::<(), _>(Error::ProposalBinding { field });
    let other = test_driver::deployment(0xd1);
    let other_content = ProposalContentId::derive_v1(&other);
    let other_digest = proposal_digest_v1(&other).expect("a canonical proposal");
    let foreign = GovernanceExpectedHeadV1::Absent(GovernanceExpectedHeadAbsentV1 {
        subject_id: [0xe9; 32],
    });

    let fresh = Driver::new(RiskTierV1::Standard, 40).state;
    let certified = certified().state;
    for source in [&fresh, &certified] {
        // The State roundtrips with its proposal through Norito and through JSON.
        assert_restores(source);
        assert_eq!(decoded(source).proposal(), &proposal());
        let json = norito::json::to_json(source).expect("encode the State as JSON");
        let from_json: AnonymousParliamentAttemptStateV1 =
            norito::json::from_json(&json).expect("decode the State from JSON");
        assert_eq!(&from_json, source);
        assert_eq!(from_json.proposal(), &proposal());
        assert_eq!(from_json.validate(&network()), Ok(()));

        // An altered State is well-formed bytes and decodes; only the restore check, which
        // recomputes every binding from the stored proposal, refuses it.
        let restore = |edit: &dyn Fn(&mut AnonymousParliamentAttemptStateV1)| {
            let mut altered = decoded(source);
            edit(&mut altered);
            decoded(&altered).validate(&network())
        };

        // Another proposal under the attempt's identifiers.
        assert_eq!(
            restore(&|state| state.proposal = other.clone()),
            binding("proposal_content_id")
        );
        // The identifiers follow the substituted proposal: the digest is still the original's.
        let relabel = |state: &mut AnonymousParliamentAttemptStateV1| {
            state.proposal = other.clone();
            state.attempt.proposal_content_id = other_content;
            state.attempt.id =
                anonymous_governance_attempt_id_v1(other_content, state.attempt.sequence);
        };
        assert_eq!(restore(&relabel), binding("proposal_digest"));
        // The digest follows too: the effect hash is still the original's.
        assert_eq!(
            restore(&|state| {
                relabel(&mut *state);
                state.proposal_digest = other_digest;
            }),
            binding("effect_preimage_hash")
        );

        // An altered or inert digest.
        assert_eq!(
            restore(&|state| state.proposal_digest = Digest512::new([0x77; 64])),
            binding("proposal_digest")
        );
        assert_eq!(
            restore(&|state| state.proposal_digest = Digest512::new([0; 64])),
            Err(Error::ImmutableBinding)
        );
        // An altered or inert effect hash.
        assert_eq!(
            restore(&|state| state.effect_preimage_hash = [0xd1; 32]),
            binding("effect_preimage_hash")
        );
        assert_eq!(
            restore(&|state| state.effect_preimage_hash = [0; 32]),
            Err(Error::ImmutableBinding)
        );
        // An altered content identifier, alone or with the identifier the family derives
        // from it, and an inert one.
        assert_eq!(
            restore(&|state| state.attempt.proposal_content_id = other_content),
            binding("proposal_content_id")
        );
        assert_eq!(
            restore(&|state| {
                state.attempt.proposal_content_id = other_content;
                state.attempt.id =
                    anonymous_governance_attempt_id_v1(other_content, state.attempt.sequence);
            }),
            binding("proposal_content_id")
        );
        assert_eq!(
            restore(&|state| state.attempt.proposal_content_id = ProposalContentId::new([0; 32])),
            Err(Error::ImmutableBinding)
        );
        // An identifier that is not the family's derivation for the stored sequence: the
        // baseline's derivation, and the canonical identifier of another sequence.
        assert_eq!(
            restore(&|state| {
                state.attempt.id =
                    GovernanceAttemptId::derive_v1(content(), state.attempt.sequence);
            }),
            Err(Error::ImmutableBinding)
        );
        assert_eq!(
            restore(&|state| state.attempt.sequence += 1),
            Err(Error::ImmutableBinding)
        );
        // A head of another subject, and an inert one.
        assert_eq!(
            restore(&|state| state.expected_head = foreign),
            binding("expected_head")
        );
        assert_eq!(
            restore(&|state| {
                state.expected_head =
                    GovernanceExpectedHeadV1::Absent(GovernanceExpectedHeadAbsentV1 {
                        subject_id: [0; 32],
                    });
            }),
            Err(Error::ImmutableBinding)
        );
    }

    // A complete rederivation is another attempt: consistent in itself, and of another
    // identifier, so the table refuses it under this attempt's key (`validate_cut`).
    let mut rederived = decoded(&fresh);
    rederived.proposal = other.clone();
    rederived.attempt =
        AnonymousGovernanceAttemptV1::new_v1(other_content, 0, RiskTierV1::Standard);
    rederived.proposal_digest = other_digest;
    rederived.effect_preimage_hash = other.effect_preimage_hash_v1();
    assert_eq!(decoded(&rederived).validate(&network()), Ok(()));
    assert_ne!(rederived.attempt().id, fresh.attempt().id);

    // A restore compares the captured head with no current State: the presence, version and
    // root Core read at creation stay, and the compare-and-set is decided at execution.
    let mut moved = decoded(&fresh);
    moved.expected_head = GovernanceExpectedHeadV1::Present(GovernanceExpectedHeadPresentV1 {
        subject_id: subject(),
        version: 7,
        head_root: [0xe1; 32],
    });
    assert_eq!(decoded(&moved).validate(&network()), Ok(()));
}

#[test]
fn a_restored_state_is_exactly_one_the_reducer_produces() {
    use AnonymousParliamentErrorV1 as Error;

    let certified = certified().state;
    let active = Driver::at_policy_reflection(RiskTierV1::Standard).state;
    let validate = |state: &AnonymousParliamentAttemptStateV1| state.validate(&network());

    // A missing or surplus result.
    let mut dropped = active.clone();
    dropped.results.remove(&ParliamentBody::RulesCommittee);
    assert_eq!(validate(&dropped), Err(Error::Restore { field: "results" }));
    let mut skipped = active.clone();
    skipped.attempt.stage = GovernanceStageV1::Review;
    assert_eq!(validate(&skipped), Err(Error::Restore { field: "results" }));

    // A result of another sealed body than the one State holds.
    let mut resealed = active.clone();
    resealed
        .bodies
        .get_mut(&ParliamentBody::RulesCommittee)
        .expect("sealed")
        .sealed
        .assignment_root = [0xa1; 32];
    assert_eq!(
        validate(&resealed),
        Err(Error::Restore { field: "results" })
    );

    // A certificate on an active attempt, none on a certified one, and another one.
    let mut premature = active.clone();
    premature.certificate = certified.certificate.clone();
    assert_eq!(
        validate(&premature),
        Err(Error::Restore {
            field: "certificate"
        })
    );
    let mut stripped = certified.clone();
    stripped.certificate = None;
    assert_eq!(
        validate(&stripped),
        Err(Error::Restore {
            field: "certificate"
        })
    );
    let mut altered = certified.clone();
    altered
        .certificate
        .as_mut()
        .expect("certificate")
        .effect_preimage_hash = [0xd1; 32];
    assert_eq!(
        validate(&altered),
        Err(Error::Restore {
            field: "certificate"
        })
    );

    // A rejection without its closure, and a closure that approved.
    let mut rejecting = Driver::at_policy_reflection(RiskTierV1::Standard);
    let approval = rejecting.close_record(ParliamentBody::PolicyJury, (20, 5, 0));
    let mut rejection = approval;
    rejection.aye = 5;
    rejection.nay = 20;
    rejection.outcome = BallotOutcomeV1::Rejected;
    let attempt = rejecting.id();
    rejecting
        .state
        .close_ballot(attempt, rejection, &network(), Vec::new)
        .expect("rejected");
    let mut unrecorded = rejecting.state.clone();
    unrecorded.rejection = None;
    assert_eq!(
        validate(&unrecorded),
        Err(Error::Restore { field: "rejection" })
    );
    let mut approving = rejecting.state;
    approving.rejection = Some(AnonymousAttemptRejectionV1::Ballot(Box::new(approval)));
    assert_eq!(
        validate(&approving),
        Err(Error::Restore { field: "rejection" })
    );

    // A binding jury sealed without the risk lock, or a stage outside the pipeline.
    let mut unlocked = active.clone();
    unlocked.risk_locked = false;
    assert_eq!(validate(&unlocked), Err(Error::RiskTierNotLocked));
    let mut off_pipeline = active;
    off_pipeline.attempt.stage = GovernanceStageV1::Mpc;
    assert_eq!(
        validate(&off_pipeline),
        Err(Error::Restore { field: "stage" })
    );
}
