//! A full body store with every member honest (`specs/sumeragi.md` §7.4 body durability,
//! reviewer finding F1): the kernel, its ordered persistence queue and the barrier, with the
//! stores and the executor run in the test thread.
//!
//! Before the fix, a body the store refused for capacity went back to the head of the queue and
//! was retried forever; every later safety record waited behind it, so the barrier held every
//! send and `CommitBlock`, and the apply that would prune the store never ran. A body that
//! failed while the `Prune` of its height was queued went back in front of that `Prune`. Both
//! stopped the member permanently.

use iroha_sumeragi::{
    api::{Action, Event, ExecOutcome, LocalFault},
    availability::AvailableBody,
    crypto::Crypto,
    message::{PayloadRequest, ProposalMessage, VoteKind, WireMessage},
    safety::SafetyRecord,
    sim::driver::{encode_tx, reference_exec},
    testing::FakeValidators,
    types::{ChainParams, Committee, Hash32, HeightConfig, Millis, PublicKey},
};

use super::{
    super::{
        Completion, Kernel, Op, Report,
        exec::{ExecDone, ExecOp},
        payload_worker::PayloadWork,
        persist::{self, Failed, Write},
        run_exec,
        serve::ServeRequest,
    },
    block, commit_qc,
    fakes::{FakeBlocks, FakeBodies, FakeExecutor, FakeRecords},
    hash,
    kernel::start_kernel,
};
use crate::sumeragi::{
    bodies::{BodyLimits, FileBodyStore},
    records::{Faults, FsStep},
};

/// Fails the next file write step with `EIO` once armed (a transient disk fault).
#[derive(Default)]
struct FailOnce {
    armed: std::sync::atomic::AtomicBool,
}

impl Faults for FailOnce {
    fn before(&self, step: FsStep, _path: &std::path::Path) -> std::io::Result<()> {
        let write = matches!(
            step,
            FsStep::CreateTemp | FsStep::WriteTempRest | FsStep::SyncFile | FsStep::Rename
        );
        if write && self.armed.swap(false, std::sync::atomic::Ordering::SeqCst) {
            return Err(std::io::Error::from_raw_os_error(5));
        }
        Ok(())
    }
}

const INSTANCE: Hash32 = Hash32([5; 32]);
const G: Hash32 = Hash32([0xa0; 32]);
const RG: Hash32 = Hash32([0xa1; 32]);

fn config() -> HeightConfig {
    HeightConfig {
        epoch: Box::new(iroha_sumeragi::testing::TEST_EPOCH),
        committee: Committee::new(vec![PublicKey::new(vec![1; 32]).unwrap()]).unwrap(),
        params: ChainParams::default(),
    }
}

/// The fresh body of a view of height 1 on the genesis tip.
fn body(view: u64) -> AvailableBody {
    block(1, G, RG, &encode_tx(view, false, 4))
}

fn result_of(block: &AvailableBody) -> Hash32 {
    match reference_exec(&RG, block.payload().as_slice()) {
        ExecOutcome::Valid { result, .. } => result,
        other => panic!("{other:?}"),
    }
}

fn record(height: u64, vals: &FakeValidators) -> Box<SafetyRecord> {
    Box::new(SafetyRecord::fresh(
        INSTANCE,
        iroha_sumeragi::testing::TEST_EPOCH.id,
        vals.key(0),
        height,
        None,
    ))
}

fn request(height: u64) -> WireMessage {
    WireMessage::PayloadRequest(PayloadRequest {
        instance: INSTANCE,
        height,
        block_hash: Hash32::ZERO,
    })
}

/// The stores, the executor and what left the kernel.
struct Host {
    records: FakeRecords,
    bodies: FakeBodies,
    /// A file body store that the persistence worker uses instead of `bodies` when set.
    file: Option<FileBodyStore>,
    exec: FakeExecutor,
    blocks: FakeBlocks,
    sent: Vec<WireMessage>,
    /// Blocks whose rows went to the payload worker for dissemination.
    disseminated: Vec<Hash32>,
    faults: Vec<LocalFault>,
    now: Millis,
    /// Local time between polls.
    step: Millis,
}

impl Host {
    fn new() -> Self {
        Self {
            records: FakeRecords::default(),
            bodies: FakeBodies::default(),
            file: None,
            exec: FakeExecutor::new(G, RG, config()),
            blocks: FakeBlocks::default(),
            sent: Vec::new(),
            disseminated: Vec::new(),
            faults: Vec::new(),
            now: 0,
            step: 100,
        }
    }

    /// The refusals reported so far.
    fn refusals(&self) -> Vec<LocalFault> {
        self.faults
            .iter()
            .filter(|fault| matches!(fault, LocalFault::BodyStoreFull { .. }))
            .copied()
            .collect()
    }

    /// Perform one write on the stores.
    fn perform(&self, crypto: &dyn Crypto, write: Write) -> Result<(), Failed> {
        match &self.file {
            Some(file) => persist::perform(&self.records, file, crypto, write),
            None => persist::perform(&self.records, &self.bodies, crypto, write),
        }
    }

    /// Perform every operation the kernel starts for `rounds` polls, `step` apart (so backoffs
    /// end). The core is not driven: only the actions routed by the test enter the kernel.
    fn pump(&mut self, kernel: &mut Kernel, crypto: &dyn Crypto, rounds: usize) {
        for _ in 0..rounds {
            for op in kernel.poll(self.now) {
                match op {
                    Op::Persist { seq, write } => {
                        let result = self.perform(crypto, write);
                        kernel.complete(self.now, Completion::Persisted { seq, result });
                    }
                    Op::Exec(ExecOp::PendingWork { .. }) => {
                        kernel.complete(self.now, Completion::Exec(ExecDone::WorkHeld(Some(None))));
                    }
                    Op::Exec(ExecOp::Build { .. }) => {
                        kernel.complete(self.now, Completion::Exec(ExecDone::Built(Ok(None))));
                    }
                    Op::Exec(op) => {
                        let done = run_exec(&mut self.exec, &self.blocks, op);
                        kernel.complete(self.now, Completion::Exec(done));
                    }
                    Op::Send { msg, .. } => self.sent.push(msg),
                    Op::Serve(ServeRequest::Payload(work)) => {
                        if let PayloadWork::Disseminate { body, .. } = *work {
                            self.disseminated.push(hash(&body));
                        }
                    }
                    Op::Report(Report::Fault(fault)) => self.faults.push(fault),
                    Op::Serve(_) | Op::Report(_) => {}
                }
            }
            self.now += self.step;
        }
    }
}

/// The local events queued for the core, taken without handling them; a due `Tick` is handled
/// (the core's timers are not under test).
fn local_events(kernel: &mut Kernel, now: Millis) -> Vec<Event> {
    let mut events = Vec::new();
    while let Some(event) = kernel.next_input(now) {
        if matches!(event, Event::Tick) {
            kernel.handle(now, Event::Tick);
        } else {
            events.push(event);
        }
    }
    events
}

/// F1, the all-honest schedule of §7.4: 64 failed views of one height leave 64 fresh bodies,
/// which fill the store; the next body is refused. The timeout record behind it becomes durable
/// and its effect leaves, the `CommitBlock` of the height reaches the executor, and the apply
/// prunes the store. Before the fix the refused body was retried at the head forever, the record
/// and every effect behind it waited, and the member never signed or committed again.
#[test]
fn a_full_body_store_holds_no_record_and_the_apply_frees_it() {
    let (mut kernel, vals) = start_kernel(0);
    let mut host = Host::new();
    let crypto = vals.crypto.clone();
    host.pump(&mut kernel, &crypto, 10);
    host.bodies.set_capacity(Some(64));
    let bodies: Vec<AvailableBody> = (0..65).map(body).collect();
    kernel.route(
        bodies[..64]
            .iter()
            .map(|block| Action::StoreBody {
                block: block.clone(),
            })
            .collect(),
    );
    host.pump(&mut kernel, &crypto, 70);
    assert_eq!(host.bodies.len(), 64, "the store is full");
    let committed = &bodies[0];
    kernel.route(vec![
        Action::StoreBody {
            block: bodies[64].clone(),
        },
        Action::PersistSafety(record(1, &vals)),
        Action::Broadcast {
            to: vec![vals.key(1)],
            msg: request(1),
        },
        Action::CommitBlock {
            block: committed.clone(),
            commit_qc: commit_qc(committed, result_of(committed)),
        },
    ]);
    host.pump(&mut kernel, &crypto, 50);
    // The stop of the defect is checked first: before the fix these fail.
    assert!(
        host.sent.contains(&request(1)),
        "the record behind the refused body became durable and released its effect"
    );
    assert_eq!(kernel.exec().applied(), 1, "the commit was not held");
    assert_eq!(host.bodies.len(), 0, "the apply pruned the store");
    assert_eq!(kernel.backlog().writes, 0, "nothing waits in the queue");
    assert_eq!(
        host.refusals(),
        vec![LocalFault::BodyStoreFull {
            height: 1,
            block_hash: hash(&bodies[64]),
        }],
        "the refusal is reported"
    );
}

/// F1 (a), the interleaving behind a restart that did not recover: a body of height 1 is in
/// flight when height 1 is applied (the node caught up) and its `Prune` is queued; the body
/// keeps failing. It is dropped and the `Prune` runs. Before the fix it went back in front of
/// the `Prune` and was retried forever.
#[test]
fn a_body_failing_in_flight_behind_the_prune_of_its_height_is_dropped() {
    let (mut kernel, vals) = start_kernel(0);
    let mut host = Host::new();
    let crypto = vals.crypto.clone();
    host.pump(&mut kernel, &crypto, 10);
    let (committed, late) = (body(0), body(1));
    kernel.route(vec![Action::StoreBody {
        block: committed.clone(),
    }]);
    host.pump(&mut kernel, &crypto, 3);
    assert_eq!(host.bodies.len(), 1);
    kernel.route(vec![Action::StoreBody {
        block: late.clone(),
    }]);
    let in_flight = kernel
        .poll(host.now)
        .into_iter()
        .find_map(|op| match op {
            Op::Persist {
                seq,
                write: Write::Body(_),
            } => Some(seq),
            _ => None,
        })
        .expect("the late body is in flight");
    kernel.route(vec![Action::CommitBlock {
        block: committed.clone(),
        commit_qc: commit_qc(&committed, result_of(&committed)),
    }]);
    host.pump(&mut kernel, &crypto, 10);
    assert_eq!(kernel.exec().applied(), 1);
    assert_eq!(
        host.bodies.len(),
        1,
        "the prune waits behind the write in flight"
    );
    host.bodies.fail_next(u32::MAX);
    kernel.complete(
        host.now,
        Completion::Persisted {
            seq: in_flight,
            result: Err(Write::Body(Box::new(late)).into()),
        },
    );
    host.pump(&mut kernel, &crypto, 20);
    assert_eq!(host.bodies.len(), 0, "the prune ran");
    assert_eq!(kernel.backlog().writes, 0, "the failing body is gone");
}

/// N1 (re-review of F1): a body that fails in flight with a transient fault while the `Prune`
/// of its height is queued behind a body of the next height. The file store still holds the
/// failed body as its one pending publication, which refuses every other body. The failed body
/// is replaced by a `Prune` of its height under its own sequence number, which releases that
/// publication, so the next body is stored and the queued `Prune` runs. Before the fix the
/// failed body was dropped with its publication held: the next body was refused as
/// `WouldBlock` and retried at the head forever, and nothing behind it ran.
#[test]
fn a_transient_fault_of_a_pruned_body_releases_the_file_store() {
    let (mut kernel, vals) = start_kernel(0);
    let dir = tempfile::tempdir().unwrap();
    let faults = std::sync::Arc::new(FailOnce::default());
    let mut host = Host::new();
    host.file = Some(
        FileBodyStore::open_with_faults(
            dir.path(),
            &INSTANCE,
            std::sync::Arc::new(iroha_sumeragi::testing::FakeCrypto::new()),
            BodyLimits::default(),
            super::test_budget(),
            faults.clone(),
        )
        .unwrap(),
    );
    let crypto = vals.crypto.clone();
    host.pump(&mut kernel, &crypto, 10);
    let committed = body(0);
    let next = block(
        2,
        hash(&committed),
        result_of(&committed),
        &encode_tx(7, false, 4),
    );
    kernel.route(vec![Action::StoreBody {
        block: committed.clone(),
    }]);
    let (in_flight, write) = kernel
        .poll(host.now)
        .into_iter()
        .find_map(|op| match op {
            Op::Persist {
                seq,
                write: write @ Write::Body(_),
            } => Some((seq, write)),
            _ => None,
        })
        .expect("the body of height 1 is in flight");
    kernel.route(vec![
        Action::CommitBlock {
            block: committed.clone(),
            commit_qc: commit_qc(&committed, result_of(&committed)),
        },
        Action::StoreBody {
            block: next.clone(),
        },
    ]);
    host.pump(&mut kernel, &crypto, 10);
    assert_eq!(kernel.exec().applied(), 1, "height 1 is applied");
    // The write in flight fails once; the store keeps it as its pending publication.
    faults
        .armed
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let result = host.perform(&crypto, write);
    assert!(result.is_err(), "the injected fault");
    kernel.complete(
        host.now,
        Completion::Persisted {
            seq: in_flight,
            result,
        },
    );
    host.pump(&mut kernel, &crypto, 30);
    let file = host.file.as_ref().unwrap();
    assert_eq!(kernel.backlog().writes, 0, "every write ran");
    assert_eq!(
        file.heights().unwrap(),
        vec![2],
        "height 1 pruned, height 2 stored"
    );
    assert!(file.body_path(2, &hash(&next)).is_file());
}

/// F1 (b): the core is never told that a block whose body the store refused executed, so it
/// never Prepare-votes it, and no proposal of it or Prepare vote for it that the core signed
/// before the refusal leaves the node. The verdict for a block whose body is stored waits until
/// the body is durable. Other effects behind the refused body leave as usual.
#[test]
fn no_vote_or_proposal_of_a_refused_body_leaves() {
    let (mut kernel, vals) = start_kernel(0);
    let mut host = Host::new();
    host.step = 0;
    let crypto = vals.crypto.clone();
    host.pump(&mut kernel, &crypto, 10);
    local_events(&mut kernel, host.now);
    host.pump(&mut kernel, &crypto, 10);
    host.bodies.set_capacity(Some(1));
    let (stored, refused) = (body(0), body(1));
    let vote = |block: &AvailableBody| {
        WireMessage::Vote(vals.vote(
            VoteKind::Prepare,
            0,
            &INSTANCE,
            1,
            0,
            &hash(block),
            &result_of(block),
        ))
    };
    // The stored body: its verdict waits for its write.
    kernel.route(vec![
        Action::StoreBody {
            block: stored.clone(),
        },
        Action::Execute {
            block: stored.clone(),
            req: 1,
            certified: false,
        },
    ]);
    let ops = kernel.poll(host.now);
    let (seq, write) = ops
        .iter()
        .find_map(|op| match op {
            Op::Persist { seq, write } => Some((*seq, write.clone())),
            _ => None,
        })
        .expect("the body write starts");
    let execute = ops
        .into_iter()
        .find_map(|op| match op {
            Op::Exec(op @ ExecOp::Execute { .. }) => Some(op),
            _ => None,
        })
        .expect("the execution starts beside it");
    let done = run_exec(&mut host.exec, &host.blocks, execute);
    kernel.complete(host.now, Completion::Exec(done));
    assert!(
        !local_events(&mut kernel, host.now)
            .iter()
            .any(|e| matches!(e, Event::Executed { .. })),
        "the verdict waits for the body"
    );
    let result = persist::perform(&host.records, &host.bodies, &crypto, write);
    assert!(result.is_ok());
    kernel.complete(host.now, Completion::Persisted { seq, result });
    assert!(
        local_events(&mut kernel, host.now)
            .iter()
            .any(|e| matches!(e, Event::Executed { req: 1, .. })),
        "the body is durable: the verdict reaches the core"
    );
    // The refused body: signed before the refusal was known, held behind its record.
    kernel.route(vec![
        Action::StoreBody {
            block: refused.clone(),
        },
        Action::Execute {
            block: refused.clone(),
            req: 2,
            certified: false,
        },
        Action::PersistSafety(record(1, &vals)),
        Action::Broadcast {
            to: vec![vals.key(1), vals.key(2)],
            msg: vote(&refused),
        },
        Action::Broadcast {
            to: vec![vals.key(1)],
            msg: request(1),
        },
    ]);
    host.pump(&mut kernel, &crypto, 10);
    assert_eq!(
        host.refusals(),
        vec![LocalFault::BodyStoreFull {
            height: 1,
            block_hash: hash(&refused),
        }]
    );
    assert!(host.sent.contains(&request(1)), "other effects leave");
    assert!(
        !host.sent.contains(&vote(&refused)),
        "no Prepare vote for a refused body leaves"
    );
    assert_eq!(
        answers(&mut kernel, host.now, 2),
        vec![ExecOutcome::Cancelled],
        "the core learns only that it cannot vote for the refused block now, so it neither \
         votes nor counts the execution as slow"
    );
    // A later retransmission of the vote, without a record, is dropped too.
    kernel.route(vec![Action::Send {
        to: vals.key(3),
        msg: vote(&refused),
    }]);
    host.pump(&mut kernel, &crypto, 2);
    assert!(!host.sent.contains(&vote(&refused)));
    // A vote for the stored body leaves.
    kernel.route(vec![Action::Send {
        to: vals.key(3),
        msg: vote(&stored),
    }]);
    host.pump(&mut kernel, &crypto, 2);
    assert!(host.sent.contains(&vote(&stored)));
    // The core's retry of the refused block is answered at once, without running it.
    kernel.route(vec![Action::Execute {
        block: refused.clone(),
        req: 3,
        certified: false,
    }]);
    assert!(
        !kernel
            .poll(host.now)
            .iter()
            .any(|op| matches!(op, Op::Exec(ExecOp::Execute { .. }))),
        "a refused block is not run again"
    );
    assert_eq!(
        answers(&mut kernel, host.now, 3),
        vec![ExecOutcome::Cancelled]
    );
}

/// The outcomes of the `Executed` answers to request `req` queued for the core.
fn answers(kernel: &mut Kernel, now: Millis, req: u64) -> Vec<ExecOutcome> {
    local_events(kernel, now)
        .into_iter()
        .filter_map(|event| match event {
            Event::Executed {
                req: answered,
                outcome,
                ..
            } if answered == req => Some(outcome),
            _ => None,
        })
        .collect()
}

/// Re-review finding N5: a proposal of a block, a Prepare vote for it and the dissemination of
/// its rows wait for a queued write of its body even when no record comes between (a recorded
/// proposal re-sent after a restart), none of them leaves if the store refuses the body, and
/// what was emitted after them goes on.
#[test]
fn signatures_and_rows_of_a_block_wait_for_its_body_write() {
    let (mut kernel, vals) = start_kernel(0);
    let mut host = Host::new();
    host.step = 0;
    let crypto = vals.crypto.clone();
    host.pump(&mut kernel, &crypto, 10);
    local_events(&mut kernel, host.now);
    host.pump(&mut kernel, &crypto, 10);
    let peers = vec![vals.key(1), vals.key(2)];
    let proposal = |block: &AvailableBody| {
        WireMessage::Proposal(Box::new(ProposalMessage {
            proposal: vals.proposal(0, &INSTANCE, 1, 0, block.header().clone(), None, None),
            availability: block.availability().clone(),
        }))
    };
    let vote = |block: &AvailableBody| {
        WireMessage::Vote(vals.vote(
            VoteKind::Prepare,
            0,
            &INSTANCE,
            1,
            0,
            &hash(block),
            &result_of(block),
        ))
    };
    let effects = |block: &AvailableBody| {
        vec![
            Action::StoreBody {
                block: block.clone(),
            },
            Action::Broadcast {
                to: peers.clone(),
                msg: proposal(block),
            },
            Action::Broadcast {
                to: peers.clone(),
                msg: vote(block),
            },
            Action::DisseminatePayload {
                peers: peers.clone(),
                body: block.clone(),
            },
            Action::Broadcast {
                to: peers.clone(),
                msg: request(1),
            },
        ]
    };
    let (stored, refused) = (body(0), body(1));
    kernel.route(effects(&stored));
    let ops = kernel.poll(host.now);
    let (seq, write) = ops
        .iter()
        .find_map(|op| match op {
            Op::Persist { seq, write } => Some((*seq, write.clone())),
            _ => None,
        })
        .expect("the body write starts");
    assert!(
        !ops.iter()
            .any(|op| matches!(op, Op::Send { .. } | Op::Serve(_))),
        "the proposal, the vote, the rows and what follows wait for the body"
    );
    let result = host.perform(&crypto, write);
    assert!(result.is_ok());
    kernel.complete(host.now, Completion::Persisted { seq, result });
    host.pump(&mut kernel, &crypto, 2);
    for msg in [proposal(&stored), vote(&stored), request(1)] {
        assert!(
            host.sent.contains(&msg),
            "the body is durable: {msg:?} leaves"
        );
    }
    assert_eq!(host.disseminated, vec![hash(&stored)], "and the rows");
    host.sent.clear();
    host.bodies.set_capacity(Some(1));
    kernel.route(effects(&refused));
    host.pump(&mut kernel, &crypto, 10);
    assert_eq!(
        host.refusals(),
        vec![LocalFault::BodyStoreFull {
            height: 1,
            block_hash: hash(&refused),
        }]
    );
    assert!(
        !host.sent.contains(&proposal(&refused)),
        "no proposal of a refused body leaves"
    );
    assert!(
        !host.sent.contains(&vote(&refused)),
        "no Prepare vote for it"
    );
    assert_eq!(
        host.disseminated,
        vec![hash(&stored)],
        "and none of its rows"
    );
    assert!(
        host.sent.contains(&request(1)),
        "what followed them goes on"
    );
}

/// `Failed` from a plain write is an I/O fault.
#[test]
fn a_plain_failure_is_not_a_capacity_refusal() {
    let failed: Failed = Write::Prune(1).into();
    assert!(!failed.full);
}
