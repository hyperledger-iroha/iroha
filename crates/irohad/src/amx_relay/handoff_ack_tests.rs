//! Deterministic workflow timing for the original, already admitted relay visit.
//! The synthetic ledger exercises scheduling only. The caller still requires
//! fresh authenticated execution and custody before acknowledging a handoff.
use super::*;
use iroha::workflow::{
    DispatchOutcome, MemoryWorkflowStorage, WorkflowBindingV1,
    testing::{FakeDispatch, FakeSign, FakeStatus, FakeWorkflowWorld, run_until_interrupted},
};
use std::sync::atomic::{AtomicBool, Ordering};

struct Driver;
impl WorkflowDriver for Driver {
    fn identity(&self) -> DriverIdentityV1 {
        driver_identity()
    }

    fn build_transaction<'a>(
        &'a self,
        context: StepContext<'a>,
    ) -> WorkflowFuture<'a, Result<BuiltStepPayload, StepFailure>> {
        Box::pin(async move {
            Ok(BuiltStepPayload {
                intent_digest: context.descriptor.intent_digest,
                unsigned_payload: FakeWorkflowWorld::payload("relay"),
            })
        })
    }
}

// The first status query completes after the configured virtual latency. The
// real engine will not sleep another full cadence after a nonzero latency.
fn visit(
    boundary: bool,
    latency_ms: u64,
    dispatch: DispatchOutcome,
    outcomes: Vec<CommittedOutcome>,
) -> (Result<WorkflowProgressV1>, Vec<String>) {
    visit_with_options(
        boundary,
        latency_ms,
        dispatch,
        outcomes,
        MAX_CARRIER_IDENTITIES,
        false,
    )
}

fn visit_with_options(
    boundary: bool,
    latency_ms: u64,
    dispatch: DispatchOutcome,
    outcomes: Vec<CommittedOutcome>,
    max_identities: u8,
    cancel_while_waiting: bool,
) -> (Result<WorkflowProgressV1>, Vec<String>) {
    let world = Arc::new(FakeWorkflowWorld::new(WorkflowBindingV1 {
        network: "ack-test-network".into(),
        authority: "ack-test-owner".into(),
    }));
    world.script(
        vec![FakeSign::Ok],
        vec![FakeDispatch::Outcome(dispatch)],
        outcomes.into_iter().map(FakeStatus::Outcome).collect(),
    );
    let engine = WorkflowEngine::new(
        Arc::new(MemoryWorkflowStorage::new()),
        world.clone(),
        world.clone(),
        world.clone(),
    );
    let handle = Arc::new(
        engine
            .workflow(WorkflowPlanV1 {
                kind: WorkflowKindV1::AmxRelay,
                instance: "handoff-ack".into(),
                driver: driver_identity(),
                request_context_digest: [9; 32],
                steps: vec![
                    StepDescriptorV1::transaction("relay", [9; 32])
                        .with_max_transaction_identities(max_identities),
                ],
            })
            .unwrap(),
    );
    let clock = Arc::downgrade(&world);
    let cancel = Arc::downgrade(&handle);
    let first = AtomicBool::new(true);
    world.set_effect_hook(Some(Arc::new(move |effect| {
        if effect == "status:relay" && first.swap(false, Ordering::Relaxed) {
            let clock = clock.upgrade().unwrap();
            run_until_interrupted(&clock, clock.sleep(Duration::from_millis(latency_ms))).unwrap();
        } else if cancel_while_waiting && effect == "sleep:4999" {
            let progress = cancel.upgrade().unwrap().cancel().unwrap();
            assert_eq!(progress.status, WorkflowStatusV1::Cancelling);
        }
    })));
    let result = run_until_interrupted(
        &world,
        run_delivery(
            &handle,
            &Driver,
            if boundary {
                Delivery::Boundary
            } else {
                Delivery::Ordinary
            },
            Duration::from_secs(5),
            world.as_ref(),
        ),
    )
    .unwrap();
    (result, world.take_trace())
}

#[test]
fn reopened_settlement_uses_unspent_visit_only_for_unchanged_ambiguous_dispatch() {
    let unavailable = || CommittedOutcome::ReadFailed {
        detail: "busy".into(),
    };
    let applied = || CommittedOutcome::Applied {
        block_height: Some(9),
    };
    let ambiguous = || DispatchOutcome::Ambiguous {
        detail: "response lost".into(),
    };
    for (latency, first, next, dispatch, expected_count) in [
        (
            1,
            unavailable(),
            Some(CommittedOutcome::ExactAbsence),
            true,
            2,
        ),
        (1, unavailable(), Some(applied()), false, 1),
        (1, unavailable(), Some(unavailable()), false, 1),
        (
            1,
            unavailable(),
            Some(CommittedOutcome::Rejected {
                detail: "rejected".into(),
            }),
            false,
            1,
        ),
        (1, CommittedOutcome::ObservedNotFinal, None, false, 1),
        (1, CommittedOutcome::ExactAbsence, None, true, 2),
        (5000, unavailable(), None, false, 1),
    ] {
        let world = Arc::new(FakeWorkflowWorld::new(WorkflowBindingV1 {
            network: "settle-test-network".into(),
            authority: "settle-test-owner".into(),
        }));
        let engine = WorkflowEngine::new(
            Arc::new(MemoryWorkflowStorage::new()),
            world.clone(),
            world.clone(),
            world.clone(),
        );
        let plan = WorkflowPlanV1 {
            kind: WorkflowKindV1::AmxRelay,
            instance: "delayed-settlement".into(),
            driver: driver_identity(),
            request_context_digest: [1; 32],
            steps: vec![
                StepDescriptorV1::transaction("relay", [1; 32])
                    .with_max_transaction_identities(MAX_CARRIER_IDENTITIES),
            ],
        };
        let visit = || {
            let handle = engine.workflow(plan.clone()).unwrap();
            run_until_interrupted(
                &world,
                run_delivery(
                    &handle,
                    &Driver,
                    Delivery::Settle,
                    Duration::from_secs(5),
                    world.as_ref(),
                ),
            )
            .unwrap()
        };
        let clock = Arc::downgrade(&world);
        world.set_effect_hook(Some(Arc::new(move |effect| {
            if effect == "status:relay" {
                let clock = clock.upgrade().unwrap();
                run_until_interrupted(&clock, clock.sleep(Duration::from_millis(latency))).unwrap();
            }
        })));
        world.script(
            vec![FakeSign::Ok],
            vec![FakeDispatch::Outcome(ambiguous())],
            vec![FakeStatus::Outcome(unavailable())],
        );
        let initial = visit().unwrap_err().downcast::<WorkflowError>().unwrap();
        assert_eq!(initial.code, WorkflowErrorCode::SubmissionOutcomeUnknown);
        let original = initial.transaction.unwrap();
        let mut exhausted = initial.progress.unwrap();
        assert_eq!(uncertain_settlement(&exhausted), Some((*original, 1)));
        exhausted.steps[0].identities[0].dispatch_ordinal = MAX_DISPATCHES_PER_IDENTITY_V1;
        assert_eq!(uncertain_settlement(&exhausted), None);
        assert_eq!(
            world.take_trace().len(),
            4,
            "no early retry of a first send"
        );

        let retry = next.is_some();
        let expected_error = match (&first, &next) {
            (_, Some(CommittedOutcome::Applied { .. } | CommittedOutcome::ExactAbsence)) => None,
            (_, Some(CommittedOutcome::Rejected { .. })) => Some(WorkflowErrorCode::Rejected),
            (CommittedOutcome::ObservedNotFinal, _) => Some(WorkflowErrorCode::FinalityPending),
            _ => Some(WorkflowErrorCode::SubmissionOutcomeUnknown),
        };
        let mut statuses = vec![FakeStatus::Outcome(first)];
        statuses.extend(next.map(FakeStatus::Outcome));
        if dispatch {
            statuses.push(FakeStatus::Outcome(if retry {
                applied()
            } else {
                unavailable()
            }));
        }
        world.script(
            vec![],
            dispatch
                .then(|| FakeDispatch::Outcome(ambiguous()))
                .into_iter()
                .collect(),
            statuses,
        );
        let result = visit();
        let trace = world.take_trace();
        assert_eq!(
            world.unconsumed(),
            0,
            "an unresolved settlement lookup must use the original remaining cadence"
        );
        assert_eq!(
            trace.iter().filter(|s| *s == "sleep:4999").count(),
            usize::from(retry)
        );
        assert_eq!(
            trace.iter().filter(|s| *s == "dispatch:relay").count(),
            usize::from(dispatch)
        );
        assert_eq!(
            result
                .as_ref()
                .err()
                .map(|e| e.downcast_ref::<WorkflowError>().unwrap().code),
            expected_error
        );
        let progress = result
            .unwrap_or_else(|error| *error.downcast::<WorkflowError>().unwrap().progress.unwrap());
        let [attempt] = progress.steps[0].identities.as_slice() else {
            panic!("a delayed lookup cannot replace the original settlement")
        };
        assert_eq!(attempt.identity.as_ref(), Some(original.as_ref()));
        assert_eq!(attempt.dispatch_ordinal, expected_count);
        if expected_error.is_none() {
            assert_eq!(progress.status, WorkflowStatusV1::Completed);
            assert_eq!(attempt.evidence.as_ref().unwrap().block_height, Some(9));
        }
    }
}

#[test]
fn delayed_boundary_acknowledgements_use_the_original_visit_before_ordinary_work() {
    for budget in [1, 32] {
        let mut scan = pending_boundary_scan(193, None);
        let mut steps = Vec::new();
        let mut received = Vec::new();
        let mut ordinary = None;
        'passes: for pass in 0..8 {
            for _ in 0..budget {
                let Some(step) = scan.step(|height| {
                    let last = height.div_ceil(64) * 64;
                    Some((last - 63, last))
                }) else {
                    ordinary = Some(pass);
                    break 'passes;
                };
                steps.push(step);
                if let BoundaryStep::Offer(height) = step {
                    let (result, trace) = visit(
                        true,
                        1,
                        DispatchOutcome::Accepted,
                        vec![
                            CommittedOutcome::ObservedNotFinal,
                            CommittedOutcome::Applied {
                                block_height: Some(height),
                            },
                        ],
                    );
                    assert!(
                        result.is_ok(),
                        "a delayed acknowledgement must complete on its original boundary visit"
                    );
                    let progress = result.unwrap();
                    assert_eq!(progress.status, WorkflowStatusV1::Completed);
                    let attempts = &progress.steps[0].identities;
                    assert_eq!(attempts.len(), 1);
                    assert_eq!(attempts[0].dispatch_ordinal, 1);
                    assert_eq!(
                        attempts[0].evidence.as_ref().unwrap().block_height,
                        Some(height)
                    );
                    assert_eq!(
                        trace,
                        [
                            "sign:relay",
                            "dispatch:relay",
                            "status:relay",
                            "sleep:1",
                            "sleep:4999",
                            "status:relay"
                        ]
                    );
                    received.push(height);
                }
            }
        }
        assert_eq!(steps.len(), 7);
        assert_eq!(received, [64, 128, 192]);
        assert_eq!(ordinary, Some(if budget == 1 { 7 } else { 0 }));
    }
}

#[test]
fn a_delayed_read_cannot_redispatch_or_extend_the_original_visit() {
    for outcome in [
        CommittedOutcome::ObservedNotFinal,
        CommittedOutcome::ExactAbsence,
        CommittedOutcome::ReadFailed {
            detail: "no proof allowance".into(),
        },
    ] {
        let (result, trace) = visit(
            true,
            1,
            DispatchOutcome::Accepted,
            vec![CommittedOutcome::ObservedNotFinal, outcome],
        );
        let report = result.unwrap_err();
        let error = report.downcast_ref::<WorkflowError>().unwrap();
        assert_eq!(error.code, WorkflowErrorCode::FinalityPending);
        let progress = error.progress.as_ref().unwrap();
        assert_eq!(progress.partial_completion.unresolved_steps, [0]);
        assert!(progress.steps[0].identities[0].evidence.is_none());
        assert_eq!(
            trace,
            [
                "sign:relay",
                "dispatch:relay",
                "status:relay",
                "sleep:1",
                "sleep:4999",
                "status:relay"
            ]
        );
    }
}

#[test]
fn a_closed_handoff_reports_its_durable_outcome_without_replacement() {
    for (max_identities, cancel, status) in [
        (MAX_CARRIER_IDENTITIES, false, WorkflowStatusV1::InProgress),
        (1, false, WorkflowStatusV1::Failed),
        (MAX_CARRIER_IDENTITIES, true, WorkflowStatusV1::Cancelled),
    ] {
        for (outcome, kind, code) in [
            (
                CommittedOutcome::Rejected {
                    detail: "rejected".into(),
                },
                AttemptEvidenceKindV1::LedgerRejected,
                WorkflowErrorCode::Rejected,
            ),
            (
                CommittedOutcome::Expired,
                AttemptEvidenceKindV1::LedgerExpired,
                WorkflowErrorCode::Expired,
            ),
        ] {
            let (result, trace) = visit_with_options(
                true,
                1,
                DispatchOutcome::Accepted,
                vec![CommittedOutcome::ObservedNotFinal, outcome],
                max_identities,
                cancel,
            );
            let report = result.unwrap_err();
            let error = report.downcast_ref::<WorkflowError>().unwrap();
            let progress = error.progress.as_ref().unwrap();
            let attempts = &progress.steps[0].identities;
            assert_eq!(progress.status, status);
            assert_eq!(
                progress.failure_code,
                (status == WorkflowStatusV1::Failed).then_some(code)
            );
            assert_eq!(error.step_index, Some(0));
            assert_eq!(error.last_validated_sequence, Some(progress.sequence));
            assert!(progress.partial_completion.unresolved_steps.is_empty());
            assert_eq!(attempts.len(), 1);
            assert_eq!(attempts[0].dispatch_ordinal, 1);
            assert_eq!(attempts[0].evidence.as_ref().unwrap().kind, kind);
            assert_eq!(error.transaction.as_deref(), attempts[0].identity.as_ref());
            if cancel {
                assert_eq!(error.code, WorkflowErrorCode::CancelledBeforeSubmission);
                assert_eq!(error.stage, WorkflowStage::Cancel);
            } else {
                assert_eq!(error.code, code);
                assert_eq!(error.stage, WorkflowStage::Reconcile);
            }
            assert_eq!(
                trace,
                [
                    "sign:relay",
                    "dispatch:relay",
                    "status:relay",
                    "sleep:1",
                    "sleep:4999",
                    "status:relay"
                ]
            );
        }
    }
}

#[test]
fn ordinary_work_unknown_submission_and_spent_cadence_keep_the_original_retry_schedule() {
    for (boundary, latency, dispatch, outcome, expected) in [
        (
            false,
            1,
            DispatchOutcome::Accepted,
            CommittedOutcome::ObservedNotFinal,
            WorkflowErrorCode::FinalityPending,
        ),
        (
            true,
            5000,
            DispatchOutcome::Accepted,
            CommittedOutcome::ObservedNotFinal,
            WorkflowErrorCode::FinalityPending,
        ),
        (
            true,
            1,
            DispatchOutcome::Ambiguous {
                detail: "unknown".into(),
            },
            CommittedOutcome::ReadFailed {
                detail: "unavailable".into(),
            },
            WorkflowErrorCode::SubmissionOutcomeUnknown,
        ),
    ] {
        let (result, trace) = visit(boundary, latency, dispatch, vec![outcome]);
        assert_eq!(
            result
                .unwrap_err()
                .downcast_ref::<WorkflowError>()
                .unwrap()
                .code,
            expected
        );
        assert_eq!(trace.len(), 4);
        assert_eq!(trace.last(), Some(&format!("sleep:{latency}")));
    }
}
