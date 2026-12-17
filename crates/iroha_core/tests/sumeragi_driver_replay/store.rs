//! Compare the original prepared execution with the independently opened Kura journals.

use std::{io, num::NonZeroUsize, sync::Arc, time::Duration};

use iroha_core::{
    execution_attempt::ExecutionAttemptError,
    kura::{BlockIndex, BlockStore, Kura},
    state::{State, StateViewError},
    sumeragi::{
        crypto::BlsCrypto,
        driver::{
            Completion, Kernel, Op,
            exec::{Commit, ExecDone, ExecOp},
            traits::{BlockStore as _, PublicationDeferral},
        },
        test_chain::{
            CertifiedTestChain,
            native_payment::{QueuedPayment, assert_single_payment_replay, queued_payment},
        },
    },
};
use iroha_crypto::Hash;
use iroha_data_model::block::SignedBlock;
use iroha_sumeragi::message::Qc;

fn frame_identity(block: &SignedBlock, wire: &[u8]) -> String {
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

fn observation(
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
fn refuse_while_busy(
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

#[test]
fn prepared_frame_survives_refused_append_disk_retry_and_state_publication() {
    drive_payment(false);
}

#[test]
fn published_payment_restarts_core_without_consuming_the_pending_acknowledgement() {
    drive_payment(true);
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
    let (block_hash, result) = super::joined::sign_and_execute(&mut chain, &body, &admission);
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
