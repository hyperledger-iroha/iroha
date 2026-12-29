//! Kura journal, original-capacity retry and paid expiry replay tests.

#[path = "disk_recovery.rs"]
mod disk_recovery;
#[path = "publication.rs"]
mod publication;

use super::joined;
use iroha_core::{
    private_settlement::PreparedRegistration,
    state::{State, StateReadOnlyWithTransactions as _, World, WorldReadOnly as _},
    sumeragi::{
        crypto::BlsCrypto,
        driver::{
            Completion, Op,
            exec::{Commit, ExecDone, ExecOp},
            traits::PublicationError,
        },
        test_chain::{
            CertifiedTestChain, TestChainConfig,
            native_payment::{
                PaymentKind, QueuedPayment, assert_single_payment_replay, asset, fee_asset,
                payment_config, queued_payment, recipient, signed_payment,
            },
        },
    },
};
use iroha_crypto::HashOf;
use iroha_data_model::{
    account::AccountId,
    asset::AssetId,
    isi::{
        AtomicSettlementEscrows, AtomicSettlementMovement, AtomicSettlementMovements,
        ResolvedSettlementMovement, SettleAtomic, SettlementDetails, SettlementId,
    },
    transaction::signed::TransactionEntrypoint,
};
use iroha_sumeragi::{availability::AvailableBody, message::Qc, types::Hash32};
use mv::storage::StorageReadOnly as _;
use publication::{drive_publication, frame_identity, observation, refuse_while_busy};
use std::{num::NonZeroU64, sync::Arc};

const DEADLINE: u64 = 11;
const RELEASE: u64 = DEADLINE + 1;
const FUNDING: u32 = 20;
const REFERENCE: &str = "expiry_payment";

#[test]
fn prepared_frame_survives_refused_append_disk_retry_and_state_publication() {
    drive_payment(false);
}

#[test]
fn published_payment_restarts_core_without_consuming_the_pending_acknowledgement() {
    drive_payment(true);
}

/// Exercise both first-signing owners on the same funded body before the
/// proxy receives any Commit votes. Neither request has a certificate exemption.
fn sign_and_execute(
    chain: &mut CertifiedTestChain,
    body: &AvailableBody,
    admission: &iroha_sumeragi::proposal_admission::ProposalAdmission,
) -> (Hash32, Hash32) {
    use iroha_core::sumeragi::{crypto::KeyPairSigner, test_chain::fixture_keys};
    use iroha_sumeragi::{
        api::ExecOutcome,
        crypto::{Signer, SigningError, Verifier},
        message::{Proposal, Vote, VoteKind},
        preimage::att_digest,
        testing::{prepare_signing_request, proposal_signing_request},
    };

    let h = body.header();
    assert_eq!((h.height, h.origin_view), (chain.height() + 1, 0));
    let committee = &body.source().config().committee;
    let signer = fixture_keys()
        .iter()
        .map(|key| KeyPairSigner::new(key).unwrap())
        .find(|signer| Some(signer.public_key()) == committee.get(h.proposer))
        .unwrap();
    let crypto = joined::committee_crypto();
    let verifier = Verifier::new(&crypto, &h.instance, &h.epoch, committee);
    let block_hash = body.hash(&crypto);
    // The first view above genesis carries neither a timeout nor a parent QC.
    let digest = att_digest(&crypto, None, None, None);
    let request = proposal_signing_request(body, block_hash, h.origin_view, digest, false);
    let proposal = Proposal {
        instance: h.instance,
        height: h.height,
        view: h.origin_view,
        header: h.clone(),
        exclusion: None,
        justify: None,
        parent_qc: None,
        sig: signer.sign_proposal(&request, admission).unwrap(),
    };
    assert_eq!(
        verifier
            .verify_proposal_signature(h.proposer, &proposal)
            .unwrap(),
        (block_hash, digest)
    );
    let ExecDone::Executed(Ok(Some(ExecOutcome::Valid { result, admission }))) = chain
        .replay_worker(ExecOp::Execute {
            block: Arc::new(body.clone()),
            block_hash,
            certified: false,
        })
    else {
        panic!("original proposal must execute before Prepare")
    };
    let prepare = |value| {
        prepare_signing_request(
            h.instance,
            h.epoch,
            h.height,
            h.origin_view,
            block_hash,
            value,
            false,
        )
    };
    let mut changed = result;
    changed.0[0] ^= 1;
    assert!(matches!(
        signer.sign_prepare(&prepare(changed), &admission),
        Err(SigningError::InvalidInput)
    ));
    let vote = Vote {
        kind: VoteKind::Prepare,
        instance: h.instance,
        epoch: h.epoch,
        height: h.height,
        view: h.origin_view,
        block_hash,
        result,
        signer: h.proposer,
        sig: signer.sign_prepare(&prepare(result), &admission).unwrap(),
    };
    verifier.verify_vote(&vote).unwrap();
    (block_hash, result)
}

fn drive_payment(crash_before_ack: bool) {
    use iroha_core::sumeragi::{
        bodies::{BodyLimits, FileBodyStore},
        driver::{persist, traits::BodyStore as _},
        records::FileRecordStore,
    };
    use iroha_sumeragi::api::Event;

    let QueuedPayment {
        mut chain,
        queue,
        original,
        body,
        admission,
    } = queued_payment();
    let state = Arc::clone(chain.state());
    let kura = Arc::clone(chain.kura());
    let height = usize::try_from(body.header().height).unwrap();
    let (block_hash, result) = sign_and_execute(&mut chain, &body, &admission);
    let mut joined = Vec::new();
    let dir = tempfile::tempdir().unwrap();
    let records =
        FileRecordStore::open(dir.path().join("records"), dir.path().join("log")).unwrap();
    let bodies = FileBodyStore::open(
        &dir.path().join("bodies"),
        &body.header().instance,
        Arc::new(BlsCrypto::new()),
        BodyLimits::default(),
        state.ivm_execution_budget(),
    )
    .unwrap();
    let (mut kernel, qc, local) =
        super::joined::form(&chain, &body, result, &mut joined, (&records, &bodies));
    assert_eq!(
        (qc.block_hash, qc.result, qc.height),
        (block_hash, result, body.header().height)
    );
    let staging = chain.replay_block_store().staging().clone();
    assert!(staging.get(&block_hash).is_none());
    let mut store = Vec::new();
    let mut wire = None;
    let mut refused = false;
    let mut durable = false;
    let mut published = false;
    for _ in 0..32 {
        for op in kernel.poll(0) {
            match op {
                Op::Persist { seq, write } => {
                    let result = persist::perform(&records, &bodies, &BlsCrypto::new(), write);
                    assert!(result.is_ok());
                    kernel.complete(0, Completion::Persisted { seq, result });
                }
                Op::Exec(op) => {
                    match &op {
                        ExecOp::Prepare(job) | ExecOp::Append(job) | ExecOp::Commit(job) => {
                            assert_eq!((&job.block, &job.qc), (&body, &qc));
                        }
                        ExecOp::Discard { .. } => {}
                        other => panic!("unexpected operation {other:?}"),
                    }
                    let done = match op {
                        ExecOp::Prepare(_) => {
                            assert!(wire.is_none());
                            let done = chain.replay_worker(op);
                            assert!(matches!(done, ExecDone::Prepared(Ok(Some(r))) if r == result));
                            joined.push(format!(
                                "prepare {height} {} {}",
                                hex::encode(block_hash.0),
                                hex::encode(result.0)
                            ));
                            let staged = staging.get(&block_hash).expect("original frame staged");
                            let block = &staged.executed;
                            let original: Qc = norito::decode_canonical(
                                block.commit_certificate().unwrap().commit_qc(),
                            )
                            .unwrap();
                            assert_eq!(original, qc);
                            let bytes = block.encode_wire().unwrap();
                            store.push(format!(
                                "request {height} {}",
                                frame_identity(block, &bytes)
                            ));
                            store
                                .push(observation("start", "observe", &state, &kura, height, None));
                            wire = Some(bytes);
                            done
                        }
                        ExecOp::Append(ref job) if !refused => {
                            assert!(wire.is_some());
                            refuse_while_busy(&mut chain, &state, &mut kernel, job);
                            assert_eq!(queue.queued_len(), 1);
                            refused = true;
                            joined.push(format!("refused {height}"));
                            store.push(observation(
                                "refused",
                                "stateViewBusy",
                                &state,
                                &kura,
                                height,
                                None,
                            ));
                            continue;
                        }
                        ExecOp::Append(ref job) => {
                            assert!(refused && !durable);
                            let repeat = ExecOp::Append(Arc::clone(job));
                            let done = chain.replay_worker(op);
                            assert!(matches!(
                                done,
                                ExecDone::Appended {
                                    durable: true,
                                    deferred: None
                                }
                            ));
                            assert_eq!(state.committed_height(), height - 1);
                            store.push(observation(
                                "stored",
                                "ok",
                                &state,
                                &kura,
                                height,
                                wire.as_deref(),
                            ));
                            assert!(matches!(
                                chain.replay_worker(repeat),
                                ExecDone::Appended {
                                    durable: true,
                                    deferred: None
                                }
                            ));
                            store.push(observation(
                                "retry",
                                "ok",
                                &state,
                                &kura,
                                height,
                                wire.as_deref(),
                            ));
                            assert_eq!(queue.queued_len(), 1);
                            durable = true;
                            joined.push(format!("append {height}"));
                            done
                        }
                        ExecOp::Commit(ref job) => {
                            assert!(durable && !published);
                            let retry = crash_before_ack.then(|| ExecOp::Commit(Arc::clone(job)));
                            let mut done = chain.replay_worker(op);
                            let ExecDone::Committed(Ok(applied)) = &done else {
                                panic!("the original decision must publish")
                            };
                            if let Some(retry) = retry {
                                // Lose the first worker reply. Retry the real commit before
                                // losing Core feedback as well, without publishing twice.
                                assert_eq!(queue.queued_len(), 0);
                                assert_eq!(state.committed_height(), height);
                                let budget = state.ivm_execution_budget();
                                let held = budget.reserved_bytes();
                                let ExecDone::Committed(Ok(repeated)) = chain.replay_worker(retry)
                                else {
                                    panic!("the published decision must remain retryable")
                                };
                                assert_eq!(&repeated, applied);
                                assert!(budget.reserved_bytes() <= held);
                                done = ExecDone::Committed(Ok(repeated));
                            }
                            joined.push(format!("publish {height}"));
                            let actual = chain.committed(qc.height);
                            assert_eq!(
                                (actual.height(), actual.core_hash(), actual.result()),
                                (qc.height, block_hash, result)
                            );
                            assert_eq!(Some(actual.block().encode_wire().unwrap()), wire);
                            assert_eq!(state.committed_height(), height);
                            store.push(observation(
                                "published",
                                "ok",
                                &state,
                                &kura,
                                height,
                                wire.as_deref(),
                            ));
                            published = true;
                            done
                        }
                        _ => chain.replay_worker(op),
                    };
                    kernel.complete(0, Completion::Exec(done));
                }
                _ => {}
            }
        }
        if published {
            break;
        }
    }
    assert!(published);
    assert_eq!(kernel.exec().applied(), qc.height);
    assert_eq!(kernel.core().status().applied_height, qc.height - 1);
    assert_eq!(queue.queued_len(), 0);
    if crash_before_ack {
        use iroha_core::sumeragi::driver::traits::RecordStore;
        use iroha_sumeragi::crypto::Signer;

        // Keep these observations solely to compare the files after restart.
        let log = records.log().unwrap();
        let record = records.load(&qc.instance, local.public_key()).unwrap();
        let stored = bodies.stored().unwrap();
        assert!(matches!(stored.as_slice(), [(h, hash, bytes)]
            if (*h, *hash) == (qc.height, block_hash) && *bytes > 0));
        assert!(!bodies.retirement_authorized(qc.height));
        // Lose the entire feedback queue. The new driver gets only the re-opened
        // safety record, local signer and independently replayed State and store.
        drop((
            kernel, body, bodies, records, kura, staging, state, queue, admission,
        ));
        let node = assert_single_payment_replay(chain, &original);
        let records =
            FileRecordStore::open(dir.path().join("records"), dir.path().join("log")).unwrap();
        let (state, blocks) = node.replayed_sources_for_test();
        let bodies = FileBodyStore::open(
            &dir.path().join("bodies"),
            &qc.instance,
            Arc::new(BlsCrypto::new()),
            BodyLimits::default(),
            state.ivm_execution_budget(),
        )
        .unwrap();
        assert_eq!(bodies.stored().unwrap(), stored);
        let mut restarted = super::joined::open_kernel(
            state,
            blocks,
            node.instance(),
            &local,
            (&records, &bodies),
            None,
            2,
        );
        // The lost feedback also lost the queued prune. The restored applied
        // height must authorize it again before the next body may be written.
        let (seq, write) = restarted
            .poll(0)
            .into_iter()
            .find_map(|op| match op {
                Op::Persist { seq, write } => Some((seq, write)),
                _ => None,
            })
            .expect("restart queues the lost body prune");
        assert_eq!(write, persist::Write::Prune(qc.height));
        assert!(!bodies.retirement_authorized(qc.height));
        let pruned = persist::perform(&records, &bodies, &BlsCrypto::new(), write);
        assert!(pruned.is_ok());
        restarted.complete(
            0,
            Completion::Persisted {
                seq,
                result: pruned,
            },
        );
        assert!(bodies.retirement_authorized(qc.height));
        assert!(bodies.stored().unwrap().is_empty());
        assert_eq!(state.committed_height(), height);
        assert_eq!(
            observation(
                "published",
                "ok",
                state,
                state.kura(),
                height,
                wire.as_deref()
            ),
            *store.last().unwrap()
        );
        assert!(records.log().unwrap() == log);
        assert!(records.load(&qc.instance, local.public_key()).unwrap() == record);
        assert_eq!(restarted.core().committed_qc(), Some(&qc));
        assert_eq!(restarted.exec().applied(), qc.height);
        assert_eq!(restarted.core().status().applied_height, qc.height);
        assert_eq!(restarted.core().status().footprint.pending_apply, 0);
        let (next, _) = restarted.core().control_work_context().unwrap();
        assert_eq!(
            (next.height, next.parent_hash, next.parent_result),
            (qc.height + 1, block_hash, result)
        );
        return;
    }
    let event = kernel
        .next_input(0)
        .expect("published worker fills the feedback queue");
    let Event::BlockApplied {
        height: applied,
        block_hash: hash,
        header,
        ..
    } = &event
    else {
        panic!("unexpected feedback {event:?}")
    };
    assert_eq!(
        (*applied, *hash, header.as_ref()),
        (qc.height, block_hash, body.header())
    );
    joined.push(format!("feedback {height} {}", hex::encode(hash.0)));
    kernel.handle(0, event);
    assert_eq!(kernel.core().status().applied_height, qc.height);
    let (next, _) = kernel
        .core()
        .control_work_context()
        .expect("applied parent");
    assert_eq!(
        (next.height, next.parent_hash, next.parent_result),
        (qc.height + 1, block_hash, result)
    );
    joined.push(format!(
        "applied {height} {} {}",
        hex::encode(next.parent_hash.0),
        hex::encode(next.parent_result.0)
    ));
    assert_eq!(state.committed_height(), height);
    assert_eq!(queue.queued_len(), 0);
    drop((staging, state, queue, admission));
    drop(assert_single_payment_replay(chain, &original));
    if let Some(path) = std::env::var_os("SUMERAGI_LEAN_STORE_TRACE") {
        std::fs::write(path, store.join("\n") + "\n").unwrap();
    }
    if let Some(path) = std::env::var_os("SUMERAGI_LEAN_JOINED_TRACE") {
        joined.extend(store);
        std::fs::write(path, joined.join("\n") + "\n").unwrap();
    }
}

#[test]
fn original_state_capacity_retry_publishes_and_advances_core_parent() {
    // Keep retired fixture generations from refunding credits during the refusal.
    let _retirement = crossbeam_epoch::pin();
    replay_publication(true);
}

// Only the original case writes the Lean traces. The capacity case additionally
// refuses Prepare before taking the same append, journal and feedback path.
fn replay_publication(refuse_prepare: bool) -> (Vec<String>, Vec<String>) {
    let mut chain = CertifiedTestChain::start(TestChainConfig::new(World::new(), 1_000)).unwrap();
    let proposal = chain.proposal(None, Vec::new());
    drive_publication(&mut chain, proposal, refuse_prepare, |_, _| {})
}

fn block_time(height: u64) -> u64 {
    10_000 + 100 * height
}

fn paid_config(registration: &PreparedRegistration) -> TestChainConfig {
    let mut world = registration.world();
    iroha_core::runtime::keyed_state::install_for_test(&mut world);
    let mut config = payment_config(world, PaymentKind::Applied, FUNDING, FUNDING);
    config.clock_bootstrap_in_genesis = true;
    config
}

fn inspect_payment(
    state: &State,
    registration: &PreparedRegistration,
    payer: &AccountId,
    id: HashOf<TransactionEntrypoint>,
    published: bool,
) {
    let settlement = SettlementId::new(payer.clone(), REFERENCE.parse().unwrap());
    let height = if published { RELEASE } else { DEADLINE };
    assert_eq!(state.committed_height(), usize::try_from(height).unwrap());
    registration.assert_custody(state);
    let paid = u32::try_from(height - 1).unwrap();
    let view = state.view();
    assert_eq!(view.has_entrypoint(id), published);
    let world = view.world();
    for (key, amount) in [
        (AssetId::of(asset("cash"), payer.clone()), FUNDING - paid),
        (AssetId::of(asset("cash"), recipient()), paid),
        (AssetId::of(fee_asset(), payer.clone()), FUNDING - paid),
    ] {
        assert_eq!(world.assets().get(&key).unwrap().as_ref(), &amount.into());
    }
    assert!(
        world
            .assets()
            .get(&AssetId::of(fee_asset(), recipient()))
            .is_none()
    );
    assert_eq!(
        world
            .asset_definition(&asset("cash"))
            .unwrap()
            .total_quantity(),
        &FUNDING.into()
    );
    assert_eq!(
        world
            .asset_definition(&fee_asset())
            .unwrap()
            .total_quantity(),
        &(FUNDING - paid).into()
    );
    let receipts = world.settlement_receipts();
    assert_eq!(receipts.len(), usize::try_from(paid).unwrap());
    let receipt = receipts.get(&settlement);
    assert_eq!(receipt.is_some(), published);
    if let Some(payment) = receipt {
        assert_eq!(&payment.authority, payer);
        assert_eq!(payment.block_height, RELEASE);
        assert_eq!(payment.executed_at_ms, block_time(RELEASE));
        assert!(payment.metadata.is_empty());
        let SettlementDetails::Atomic(details) = &payment.details else {
            panic!("expected the original atomic cash transfer");
        };
        assert!(details.escrow_ids.is_empty());
        let source = AssetId::of(asset("cash"), payer.clone());
        assert_eq!(
            details.movements.as_slice(),
            &[ResolvedSettlementMovement {
                source: source.clone(),
                destination: AssetId::of(asset("cash"), recipient()),
                quantity: 1_u32.into(),
                metadata: Default::default(),
            }]
        );
        // Match the exact signed intent of native_payment::signed_payment.
        // Its height 101 expiry is separate from the private custody deadline.
        let intent = SettleAtomic::new(
            *state.network_id_ref(),
            settlement,
            AtomicSettlementMovements::try_from(vec![AtomicSettlementMovement {
                source,
                recipient: recipient(),
                quantity: 1_u32.into(),
            }])
            .unwrap(),
            AtomicSettlementEscrows::empty(),
            NonZeroU64::new(101).unwrap(),
            Default::default(),
        );
        assert_eq!(details.intent_hash, intent.intent_hash().unwrap());
    }
}

#[test]
fn paid_expiry_survives_capacity_and_append_refusals_through_core() {
    exercise_paid_expiry(
        &PreparedRegistration::new(DEADLINE),
        |config| CertifiedTestChain::start(config).unwrap(),
        |_, _, _| {},
    );
}

fn exercise_paid_expiry(
    registration: &PreparedRegistration,
    begin: impl FnOnce(TestChainConfig) -> CertifiedTestChain,
    observe: impl Fn(&State, bool, HashOf<TransactionEntrypoint>),
) {
    // Keep the full pool stable across the refusal. A guard acquired after
    // the prefix is published cannot protect already retired generations.
    let retirement = crossbeam_epoch::pin();
    let config = paid_config(registration);
    let signer = config.genesis_key.clone();
    let mut chain = begin(config);
    let payer = chain.genesis_account().clone();
    for height in 2..=DEADLINE {
        let payment = signed_payment(
            &chain,
            &signer,
            &format!("expiry_control_{height}"),
            block_time(height) - 1,
            0,
            PaymentKind::Applied,
        );
        assert_eq!(chain.commit_at(block_time(height), vec![payment]), [true]);
        registration.assert_custody(chain.state());
    }

    let payment = signed_payment(
        &chain,
        &signer,
        REFERENCE,
        block_time(RELEASE) - 1,
        0,
        PaymentKind::Applied,
    );
    let id = payment.hash_as_entrypoint();
    let settlement = SettlementId::new(payer.clone(), REFERENCE.parse().unwrap());

    let proposal = chain.proposal(Some(block_time(RELEASE)), vec![payment]);

    let inspect = |state: &State, published: bool| {
        inspect_payment(state, registration, &payer, id, published)
    };
    inspect(chain.state(), false);
    let mut restarted = CertifiedTestChain::start(paid_config(registration)).unwrap();
    restarted.replay_from(&chain).unwrap();
    inspect(restarted.state(), false);
    drive_publication(&mut chain, proposal, true, |state, published| {
        inspect(state, published);
        observe(state, published, id);
    });
    drop(retirement);
    inspect(chain.state(), true);
    // A successful worker commit must advance both the published State and
    // the certified source used for restart, even outside PendingTestExecution.
    restarted.replay_from(&chain).unwrap();
    assert_eq!(restarted.height(), RELEASE);
    assert_eq!(chain.height(), RELEASE);
    inspect(restarted.state(), true);
    let committed = chain.committed(RELEASE);
    let replayed = restarted.committed(RELEASE);
    assert_eq!(
        committed.block().encode_wire().unwrap(),
        replayed.block().encode_wire().unwrap()
    );
    assert_eq!(replayed.result(), committed.result());

    // Retry the exact durable original, then submit the previous genuine decision.
    // Neither completion can replace the published parent or repeat its payment.
    let retry = |chain: &mut CertifiedTestChain, height| {
        let (block, qc) = chain.committed_body(height).unwrap().unwrap();
        chain.replay_worker(ExecOp::Commit(Arc::new(Commit { block, qc })))
    };
    assert!(matches!(
        retry(&mut chain, RELEASE),
        ExecDone::Committed(Ok(_))
    ));
    assert_eq!(chain.height(), RELEASE);
    assert!(matches!(
        retry(&mut chain, DEADLINE),
        ExecDone::Committed(Err(PublicationError::Retryable(_)))
    ));
    assert_eq!(chain.height(), RELEASE);
    inspect(chain.state(), true);
    // Equal-height replay authenticates the cached hash and result against the
    // independently replayed prefix. It cannot apply another block.
    chain.replay_from(&restarted).unwrap();
    restarted.replay_from(&chain).unwrap();
    inspect(restarted.state(), true);
    let view = chain.state().view();
    assert_eq!(
        view.world()
            .settlement_receipts()
            .get(&settlement)
            .unwrap()
            .block_hash,
        committed.block_hash()
    );
}
