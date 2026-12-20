//! Compare the original prepared execution with the independently opened Kura journals.

use std::{io, num::NonZeroUsize, sync::Arc, time::Duration};

use iroha_allocation::{AllocationBudget, AllocationRefusal};
use iroha_core::{
    execution_attempt::ExecutionAttemptError,
    kura::{BlockIndex, BlockStore, Kura},
    state::{State, StateViewError},
    sumeragi::{
        crypto::BlsCrypto,
        driver::{
            Completion, Kernel, Op,
            exec::{Commit, ExecDone, ExecOp},
            traits::{BlockStore as _, PublicationDeferral, PublicationError},
        },
        test_chain::CertifiedTestChain,
    },
};
use iroha_crypto::Hash;
use iroha_data_model::block::SignedBlock;
use iroha_sumeragi::{message::Qc, types::ControlWitness};

pub(super) fn frame_identity(block: &SignedBlock, wire: &[u8]) -> String {
    let certificate = block.commit_certificate().expect("original certificate");
    let qc: Qc = norito::decode_canonical(certificate.commit_qc()).unwrap();
    format!(
        "{} {} {} {}",
        hex::encode(qc.block_hash.0),
        hex::encode(qc.result.0),
        hex::encode(qc.digest(&BlsCrypto::new()).0),
        hex::encode(Hash::new(wire).as_ref())
    )
}

pub(super) fn observation(
    stage: &str,
    outcome: &str,
    state: &State,
    kura: &Kura,
    height: usize,
    prepared_wire: Option<&[u8]>,
) -> String {
    let disk = kura.exact_durable_blocks_count().unwrap();
    let block = kura
        .get_block(
            NonZeroUsize::new(height).unwrap(),
            &state.ivm_execution_budget(),
        )
        .unwrap();
    let stored = if disk >= height {
        let block = block.expect("original committed carrier");
        let path = Kura::canonical_storage_path(&kura.store_root());
        let mut reader = BlockStore::open_read_only(path).unwrap();
        let mut index = [BlockIndex::default()];
        reader
            .read_block_indices(u64::try_from(height - 1).unwrap(), &mut index)
            .unwrap();
        let wire = reader.block_bytes(index[0].start, index[0].length).unwrap();
        assert_eq!(
            Some(wire),
            prepared_wire,
            "journal retains the original prepared bytes"
        );
        assert_eq!(wire, block.encode_wire().unwrap());
        frame_identity(&block, wire)
    } else {
        assert!(block.is_none());
        assert!(
            prepared_wire.is_none(),
            "the original height must be durable"
        );
        "- - - -".into()
    };
    format!(
        "{stage} {outcome} {} {} {disk} {stored}",
        state.committed_height(),
        kura.blocks_count()
    )
}

/// Exercise both the store boundary and the scheduler's original wait registration.
pub(super) fn refuse_while_busy(
    chain: &mut CertifiedTestChain,
    state: &State,
    kernel: &mut Kernel,
    job: &Arc<Commit>,
) {
    std::thread::scope(|scope| {
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        let writer = state.lane_manifests.write();
        let original = state.lane_manifests.try_read_or_wait().err().unwrap();
        let job = Arc::clone(job);

        scope.spawn(move || {
            let raw = chain.replay_block_store().append(&job.block, &job.qc);
            let done = chain.replay_worker(ExecOp::Append(job));
            tx.send((raw, done)).unwrap();
        });
        let attempt = rx.recv_timeout(Duration::from_secs(120));

        let (raw, done) = attempt.expect("both append attempts return while blocked");
        let Err(ExecutionAttemptError::Rejected(error)) = raw else {
            panic!("expected original schedule reader refusal")
        };
        assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
        let cause = error
            .get_ref()
            .and_then(|e| e.downcast_ref::<StateViewError>());
        assert!(matches!(cause, Some(StateViewError::Busy(wait)) if wait == &original));
        let ExecDone::Appended {
            durable: false,
            deferred: Some(PublicationDeferral::StateViewBusy(wait)),
        } = &done
        else {
            panic!("worker lost the original State refusal: {done:?}");
        };
        assert_eq!(wait, &original);
        kernel.complete(0, Completion::Exec(done));
        assert_eq!(kernel.exec().wakeup(), u64::MAX);
        // The refusal still names the physical writer holding this view.
        // The scheduler cannot dispatch the pending append while it is held.
        assert!(
            kernel
                .poll(0)
                .iter()
                .all(|op| matches!(op, Op::Send { .. } | Op::Report(_)))
        );
        drop(writer);
    });
}

/// Hold the original State pool across the dispatched Prepare and a foreign refund.
/// Keep the kernel clock fixed so only a real release can enable this retry.
fn refuse_prepare_at_capacity(
    chain: &mut CertifiedTestChain,
    kernel: &mut Kernel,
    job: &Arc<Commit>,
) {
    let pool = chain.state().ivm_execution_budget();
    let held = pool
        .try_reserve_bytes(pool.limit_bytes() - pool.reserved_bytes())
        .unwrap();
    let done = chain.replay_worker(ExecOp::Prepare(Arc::clone(job)));
    let ExecDone::Prepared(Err(PublicationError::Deferred(reason))) = &done else {
        panic!("expected original preparation deferral: {done:?}");
    };
    let refusal = reason
        .allocation_refusal()
        .expect("typed allocation refusal")
        .clone();
    let AllocationRefusal::Capacity { release, .. } = &refusal else {
        panic!("the original demand must fit after release: {refusal:?}");
    };
    assert!(pool.is_source_of(release));
    kernel.complete(0, Completion::Exec(done));
    let pending = |kernel: &mut Kernel| {
        assert_eq!(
            kernel
                .exec()
                .preparation_refusal()
                .and_then(PublicationDeferral::allocation_refusal),
            Some(&refusal)
        );
        assert_eq!(kernel.exec().wakeup(), u64::MAX);
        assert!(
            kernel
                .poll(0)
                .iter()
                .all(|op| matches!(op, Op::Send { .. } | Op::Report(_)))
        );
        assert!(!kernel.has_input());
    };
    pending(kernel);
    let foreign = AllocationBudget::new(1);
    assert!(!foreign.is_source_of(release));
    drop(foreign.try_reserve_bytes(1).unwrap());
    pending(kernel);

    let parent = job.qc.height - 1;
    assert_eq!(kernel.exec().applied(), parent);
    assert_eq!(kernel.core().status().applied_height, parent);
    assert!(
        chain
            .replay_block_store()
            .staging()
            .get(&job.qc.block_hash)
            .is_none()
    );
    let parent = usize::try_from(parent).unwrap();
    assert_eq!(chain.state().committed_height(), parent);
    assert_eq!(chain.kura().exact_durable_blocks_count().unwrap(), parent);
    drop(held);
}

/// Drive the original signed proposal through real storage and one Core acknowledgement.
/// Inspect the visible State at both refusals, durable append and publication.
pub(super) fn drive_publication(
    chain: &mut CertifiedTestChain,
    proposal: SignedBlock,
    refuse_prepare: bool,
    observe: impl Fn(&State, bool),
) -> (Vec<String>, Vec<String>) {
    use iroha_core::sumeragi::{
        bodies::{BodyLimits, FileBodyStore},
        driver::persist,
        records::FileRecordStore,
    };
    use iroha_sumeragi::api::{Event, ExecOutcome};

    let state = Arc::clone(chain.state());
    let kura = Arc::clone(chain.kura());
    let body = chain.author_proposal(proposal, ControlWitness::default());
    let height = usize::try_from(body.header().height).unwrap();
    let block_hash = body.hash(&BlsCrypto::new());
    let ExecDone::Executed(Ok(Some(ExecOutcome::Valid { result, .. }))) =
        chain.replay_worker(ExecOp::Execute {
            block: Arc::new(body.clone()),
            block_hash,
            certified: false,
        })
    else {
        panic!("original proposal must execute before signing")
    };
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
    let (mut kernel, qc, _) =
        super::joined::form(chain, &body, result, &mut joined, (&records, &bodies));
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
    let mut published = None;
    let mut refused_job = None;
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
                            if let Some(original) = &refused_job {
                                assert!(Arc::ptr_eq(original, job));
                            }
                        }
                        ExecOp::Discard { .. } => {}
                        other => panic!("unexpected operation {other:?}"),
                    }
                    let done = match op {
                        ExecOp::Prepare(job) if refuse_prepare && refused_job.is_none() => {
                            refuse_prepare_at_capacity(chain, &mut kernel, &job);
                            assert_eq!(chain.height(), qc.height - 1);
                            observe(&state, false);
                            refused_job = Some(job);
                            continue;
                        }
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
                            refuse_while_busy(chain, &state, &mut kernel, job);
                            assert_eq!(chain.height(), qc.height - 1);
                            observe(&state, false);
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
                            assert_eq!(chain.height(), qc.height - 1);
                            observe(&state, false);
                            durable = true;
                            joined.push(format!("append {height}"));
                            done
                        }
                        ExecOp::Commit(_) => {
                            assert!(durable && published.is_none());
                            assert!(kernel.exec().preparation_refusal().is_none());
                            assert_eq!(kura.exact_durable_blocks_count().unwrap(), height);
                            let done = chain.replay_worker(op);
                            let ExecDone::Committed(Ok(config)) = &done else {
                                panic!("original publication must succeed: {done:?}");
                            };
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
                            assert_eq!(chain.height(), qc.height);
                            observe(&state, true);
                            published = Some(config.as_ref().clone());
                            done
                        }
                        _ => chain.replay_worker(op),
                    };
                    kernel.complete(0, Completion::Exec(done));
                }
                _ => {}
            }
        }
        if published.is_some() {
            break;
        }
    }
    let published = published.expect("worker published the original commit");
    assert_eq!(refused_job.is_some(), refuse_prepare);
    assert_eq!(kernel.exec().applied(), qc.height);
    assert_eq!(kernel.core().status().applied_height, qc.height - 1);
    let event = kernel
        .next_input(0)
        .expect("published worker fills the feedback queue");
    let Event::BlockApplied {
        height: applied,
        block_hash: hash,
        header,
        config,
    } = &event
    else {
        panic!("unexpected feedback {event:?}")
    };
    assert_eq!(
        (*applied, *hash, header.as_ref()),
        (qc.height, block_hash, body.header())
    );
    assert_eq!(config, &published);
    assert!(!kernel.has_input(), "expected a single acknowledgement");
    joined.push(format!("feedback {height} {}", hex::encode(hash.0)));
    kernel.handle(0, event);
    assert_eq!(kernel.core().status().applied_height, qc.height);
    assert_eq!(kura.exact_durable_blocks_count().unwrap(), height);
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
    (store, joined)
}
