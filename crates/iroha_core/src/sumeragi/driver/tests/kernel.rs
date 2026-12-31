//! The kernel with a real core: O1/O2 routing through the barrier and the ordered persistence
//! queue, O5 input priority (a due `Tick` first, whatever is queued), O7.

use std::sync::Arc;

use iroha_sumeragi::{
    api::{Action, CommittedTip, Event, Init, LocalFault, LocalParams},
    message::{PayloadRequest, Status, SyncRequest, TrafficClass, VoteKind, WireMessage},
    safety::{RecordState, SafetyRecord},
    testing::FakeValidators,
    types::{ChainParams, Hash32, HeightConfig, Millis},
};
use parking_lot::Mutex;

use super::{
    super::{
        Backlog, Completion, DriverConfig, Kernel, KernelStart, MAX_OPS_PER_POLL, Op, Report,
        barrier::HeldLimits,
        custody::{BodyCapacity, BodyCustody},
        exec::{ExecDone, ExecOp},
        ingress::{Ingress, IngressLimits},
        persist::Write,
        serve::{ServeRequest, Served},
    },
    block, commit_qc, hash,
};

const INSTANCE: Hash32 = Hash32([5; 32]);

/// A kernel of member 0 of a four-member committee at genesis, and the committee's keys.
pub(super) fn start_kernel(now: Millis) -> (Kernel, FakeValidators) {
    let (start, validators) = kernel_start(now, super::test_budget());
    let (kernel, _) = Kernel::start(start).unwrap();
    (kernel, validators)
}

fn kernel_start(
    now: Millis,
    allocation_budget: iroha_allocation::AllocationBudget,
) -> (KernelStart, FakeValidators) {
    let vals = FakeValidators::new(4, 7, None);
    let me = vals.key(0);
    let crypto = vals.crypto.clone();
    let record = SafetyRecord::fresh(
        INSTANCE,
        iroha_sumeragi::testing::TEST_EPOCH.id,
        me.clone(),
        0,
        None,
    )
    .encode(&crypto)
    .unwrap();
    let config = HeightConfig {
        epoch: Box::new(iroha_sumeragi::testing::TEST_EPOCH),
        committee: vals.committee.clone(),
        params: ChainParams::default(),
    };
    let init = Init {
        instance: INSTANCE,
        records: vec![(me, RecordState::Present(record), false)],
        genesis_height: 0,
        demotion_window: 128,
        nonce: 1,
        tip: CommittedTip {
            height: 0,
            block_hash: Hash32([0xa0; 32]),
            result: Hash32([0xa1; 32]),
            header: None,
            commit_qc: None,
        },
        configs: vec![
            (1, iroha_sumeragi::types::ConfigSlot::Ready(config.clone())),
            (2, iroha_sumeragi::types::ConfigSlot::Ready(config)),
        ],
        recent_headers: Vec::new(),
    };
    let start = KernelStart {
        body_custody: crate::sumeragi::driver::custody::BodyCustody::unbounded(),
        allocation_budget,
        local: LocalParams::default(),
        init,
        signers: vec![Arc::new(vals.signer(0).clone())],
        crypto: Box::new(crypto.clone()),
        hasher: Box::new(crypto),
        now,
        ingress: Arc::new(Mutex::new(Ingress::new(IngressLimits::default()))),
        config: DriverConfig::default(),
    };
    (start, vals)
}

#[test]
fn kernel_refuses_unfunded_waiter_before_constructing_consensus() {
    let budget = iroha_allocation::AllocationBudget::new(0);
    let (start, _) = kernel_start(0, budget.clone());
    assert!(matches!(
        Kernel::start(start),
        Err(super::super::KernelStartError::Admission(
            iroha_allocation::AllocationRefusal::ExceedsLimit { .. }
        ))
    ));
    assert_eq!(budget.reserved_bytes(), 0);
}

/// When the kernel first asks its executor for a payload, every other operation done at once.
fn first_build(kernel: &mut Kernel) -> Millis {
    for now in 0..10_000 {
        loop {
            while let Some(event) = kernel.next_input(now) {
                kernel.handle(now, event);
            }
            let ops = kernel.poll(now);
            if ops.is_empty() {
                break;
            }
            for op in ops {
                match op {
                    Op::Persist { seq, .. } => kernel.complete(
                        now,
                        Completion::Persisted {
                            seq,
                            result: Ok(()),
                        },
                    ),
                    Op::Exec(ExecOp::Build { .. }) => return now,
                    Op::Exec(op) => complete_exec(kernel, now, &op),
                    Op::Send { .. } | Op::Serve(_) | Op::Report(_) => {}
                }
            }
        }
    }
    panic!("the leader never built");
}

/// §9.1: the clock floor of the next block reaches the core of its leader and moves its first
/// build; a floor of another height does not.
#[test]
fn a_proposal_floor_aims_the_build_of_its_height() {
    let leader = start_kernel(0).0.core().status().leader.unwrap();
    let first = |floor: Option<(u64, Millis)>| {
        let (mut start, vals) = kernel_start(0, super::test_budget());
        let index = (0..4).find(|index| vals.key(*index) == leader).unwrap();
        let record = SafetyRecord::fresh(
            INSTANCE,
            iroha_sumeragi::testing::TEST_EPOCH.id,
            leader.clone(),
            0,
            None,
        )
        .encode(&vals.crypto)
        .unwrap();
        start.init.records = vec![(leader.clone(), RecordState::Present(record), false)];
        start.signers = vec![Arc::new(vals.signer(index).clone())];
        let (mut kernel, _) = Kernel::start(start).unwrap();
        if let Some((height, at)) = floor {
            kernel.complete(0, Completion::ProposalFloor { height, at });
        }
        first_build(&mut kernel)
    };
    let unaimed = first(None);
    assert_eq!(first(Some((2, 400))), unaimed);
    // Without an observed build the leader allows itself the whole cadence before the floor.
    assert_eq!(first(Some((1, unaimed + 400))), 400);
}

fn request(height: u64) -> WireMessage {
    WireMessage::PayloadRequest(PayloadRequest {
        instance: INSTANCE,
        height,
        block_hash: Hash32::ZERO,
    })
}

/// O6: a loop that reads nothing while one peer sends every row of a full payload loses none of
/// them. Only a second copy of the block could bring a lost row back.
#[test]
fn rows_of_a_full_payload_wait_for_a_busy_loop() {
    let layout = iroha_sumeragi::availability::recommended_data_availability_layout();
    let shape = layout.shape(layout.max_payload_size_bytes).unwrap();
    assert_eq!(shape.chunk_count(), 96);
    let (mut kernel, vals) = start_kernel(0);
    let sent: Vec<u32> = (0..u32::try_from(shape.chunk_count()).unwrap()).collect();
    for index in &sent {
        kernel.receive(
            vals.key(1),
            WireMessage::PayloadChunk(iroha_sumeragi::message::PayloadChunk {
                instance: INSTANCE,
                height: 1,
                block_hash: Hash32([7; 32]),
                index: *index,
                bytes: iroha_sumeragi::availability::RowBytes::from_untrusted(vec![1; 2]).unwrap(),
            }),
            TrafficClass::Bulk,
        );
    }
    assert_eq!(
        kernel.backlog().ingress_dropped,
        0,
        "a busy loop must not lose rows"
    );
    let mut read = Vec::new();
    while let Some(event) = kernel.next_input(0) {
        if let Event::Message {
            msg: WireMessage::PayloadChunk(chunk),
            ..
        } = &event
        {
            read.push(chunk.index);
        }
        kernel.handle(0, event);
    }
    assert_eq!(read, sent, "every row reaches the core, in order");
}

/// O5: a due `Tick` comes before any queued input however many are queued (Tick lateness is
/// bounded by one event), then local events, then messages; the Tick consumes its deadline.
#[test]
fn tick_first_then_local_then_messages() {
    let (mut kernel, vals) = start_kernel(1_000);
    for h in 0..1_000 {
        kernel.receive(vals.key(1), request(h), TrafficClass::Control);
    }
    kernel.deliver(Event::PayloadReady { req: 99 });
    let due = kernel.core().next_wakeup();
    assert!(due < Millis::MAX);
    assert_eq!(kernel.next_input(due), Some(Event::Tick));
    kernel.handle(due, Event::Tick);
    assert!(
        kernel.core().next_wakeup() > due,
        "the Tick consumed its deadline"
    );
    assert_eq!(
        kernel.next_input(due),
        Some(Event::PayloadReady { req: 99 })
    );
    assert!(matches!(
        kernel.next_input(due),
        Some(Event::Message { .. })
    ));
    // Under the flood, the next deadline is again served first.
    let next = kernel.core().next_wakeup();
    assert_eq!(kernel.next_input(next), Some(Event::Tick));
    assert!(kernel.has_input());
    // The earlier Tick also queued original application-control work. Dispatch it
    // before comparing the kernel deadline with the still-unconsumed Core Tick.
    assert_eq!(kernel.next_wakeup(), 0, "queued control work is ready now");
    assert!(
        kernel.poll(next).iter().any(|op| matches!(op, Op::Exec(_))),
        "the immediate deadline must dispatch actual executor work"
    );
    assert_eq!(kernel.next_wakeup(), next);
}

/// O7 and routing by instance: the node's own messages and other instances' are dropped.
#[test]
fn own_and_foreign_messages_are_dropped() {
    let (mut kernel, vals) = start_kernel(0);
    kernel.receive(vals.key(0), request(1), TrafficClass::Control);
    let foreign = WireMessage::PayloadRequest(PayloadRequest {
        instance: Hash32([6; 32]),
        height: 1,
        block_hash: Hash32::ZERO,
    });
    kernel.receive(vals.key(1), foreign, TrafficClass::Control);
    assert!(!kernel.has_input());
    kernel.receive(vals.key(1), request(1), TrafficClass::Control);
    assert!(kernel.has_input());
    assert_eq!(kernel.ingress_drops(), 0);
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

/// Complete an executor operation the way an executor without post-states would (builds are
/// `EMPTY`, executions lack their parent).
fn complete_exec(kernel: &mut Kernel, now: Millis, op: &ExecOp) {
    let done = match op {
        ExecOp::BuildControlWitness { .. } => {
            ExecDone::ControlWitnessBuilt(Ok(iroha_sumeragi::types::ControlWitness::empty()))
        }
        ExecOp::DriveApplicationControl(_) => ExecDone::ApplicationControlDriven(Ok(None)),
        ExecOp::ReceiveApplicationControl {
            occurrence,
            from,
            message,
        } => ExecDone::ApplicationControlReceived {
            occurrence: *occurrence,
            from: from.clone(),
            message: message.clone(),
            result: Ok(()),
        },
        ExecOp::Build { .. } => ExecDone::Built(Ok(None)),
        ExecOp::Execute { .. } => ExecDone::Executed(Ok(None)),
        ExecOp::Discard { .. } => ExecDone::Discarded,
        ExecOp::Reject { .. } => ExecDone::Rejected,
        op => panic!("no commit here: {op:?}"),
    };
    kernel.complete(now, Completion::Exec(done));
}

/// Complete every start-up operation (writes durable, builds `EMPTY`) until none is left.
fn settle(kernel: &mut Kernel) {
    loop {
        let ops = kernel.poll(0);
        if ops.is_empty() {
            return;
        }
        for op in ops {
            match op {
                Op::Persist { seq, .. } => {
                    kernel.complete(
                        0,
                        Completion::Persisted {
                            seq,
                            result: Ok(()),
                        },
                    );
                }
                Op::Exec(op) => complete_exec(kernel, 0, &op),
                Op::Send { .. } | Op::Serve(_) | Op::Report(_) => {}
            }
        }
    }
}

/// Run the kernel at `now` until it is idle: handle every input, make every write durable and
/// complete executor operations; the other operations are returned (serving is not completed).
fn run(kernel: &mut Kernel, now: Millis) -> Vec<Op> {
    let mut out = Vec::new();
    loop {
        while let Some(event) = kernel.next_input(now) {
            kernel.handle(now, event);
        }
        let ops = kernel.poll(now);
        if ops.is_empty() {
            return out;
        }
        for op in ops {
            match op {
                Op::Persist { seq, .. } => kernel.complete(
                    now,
                    Completion::Persisted {
                        seq,
                        result: Ok(()),
                    },
                ),
                Op::Exec(op) => complete_exec(kernel, now, &op),
                other => out.push(other),
            }
        }
    }
}

fn sync_request(from_height: u64) -> WireMessage {
    WireMessage::SyncRequest(SyncRequest {
        instance: INSTANCE,
        from_height,
        max_count: u16::MAX,
        max_bytes: u32::MAX,
    })
}

/// O1/O2: after a `PersistSafety`, gated effects wait for its durability and leave in order;
/// exempt actions (execution, faults, bodies) go at once; one write at a time, in order, so
/// the record is durable only after the body stored before it; a failed write is retried, not
/// skipped; the node never addresses itself (O7).
#[test]
fn barrier_and_ordered_persistence() {
    let (mut kernel, vals) = start_kernel(0);
    settle(&mut kernel);
    let b1 = block(
        1,
        Hash32([0xa0; 32]),
        Hash32([0xa1; 32]),
        &iroha_sumeragi::sim::driver::encode_tx(0, false, 0),
    );
    let send = |h: u64| Action::Broadcast {
        to: vec![vals.key(0), vals.key(1)],
        msg: request(h),
    };
    kernel.route(vec![
        Action::StoreBody { block: b1.clone() },
        Action::PersistSafety(record(1, &vals)),
        send(1),
        Action::Execute {
            block: b1.clone(),
            req: 1,
            certified: false,
        },
        Action::LocalFault(LocalFault::RecordMissing),
        Action::CommitBlock {
            block: b1.clone(),
            commit_qc: commit_qc(&b1, Hash32([3; 32])),
        },
    ]);
    let ops = kernel.poll(0);
    assert!(ops.contains(&Op::Report(Report::Fault(LocalFault::RecordMissing))));
    let body = ops
        .iter()
        .find_map(|op| match op {
            Op::Persist {
                seq,
                write: Write::Body(_),
            } => Some(*seq),
            _ => None,
        })
        .expect("the body is written first");
    assert!(ops.iter().any(|op| matches!(
        op,
        Op::Exec(ExecOp::Execute {
            certified: false,
            ..
        })
    )));
    assert!(!ops.iter().any(|op| matches!(
        op,
        Op::Send { .. }
            | Op::Persist {
                write: Write::Record(_),
                ..
            }
    )));
    assert_eq!(kernel.held().len(), 2, "the broadcast and the commit wait");
    // The body is durable: the record is written next; the effects still wait.
    kernel.complete(
        0,
        Completion::Persisted {
            seq: body,
            result: Ok(()),
        },
    );
    let ops = kernel.poll(0);
    let [Op::Persist { seq, write }] = &ops[..] else {
        panic!("{ops:?}")
    };
    let (seq, write) = (*seq, write.clone());
    assert_eq!(seq, body + 1);
    assert!(matches!(write, Write::Record(_)));
    // The record write fails: retried after the backoff, nothing released meanwhile.
    kernel.complete(
        0,
        Completion::Persisted {
            seq,
            result: Err(write),
        },
    );
    assert!(kernel.poll(5).is_empty());
    let ops = kernel.poll(10);
    assert!(
        matches!(&ops[..], [Op::Persist { seq: s, .. }] if *s == seq),
        "retried, not skipped"
    );
    kernel.complete(
        10,
        Completion::Persisted {
            seq,
            result: Ok(()),
        },
    );
    let ops = kernel.poll(10);
    // The routed actions bypass this kernel's core, which keeps no body of height 1: the
    // lock-superseded release (§7.4 body durability) drops the unsigned b1, behind the effects.
    assert_eq!(
        ops,
        vec![
            Op::Send {
                to: vec![vals.key(1)],
                msg: request(1)
            },
            Op::Persist {
                seq: seq + 1,
                write: Write::Release {
                    height: 1,
                    hashes: vec![hash(&b1)],
                },
            },
        ],
        "released in order, without the node's own key; the commit waits for the executor"
    );
    assert!(kernel.held().is_empty());
    assert!(kernel.exec().busy());
}

/// A local event from serving reaches the core like any local event.
#[test]
fn served_bodies_become_local_events() {
    let (mut kernel, _) = start_kernel(0);
    let b1 = block(
        1,
        Hash32([0xa0; 32]),
        Hash32([0xa1; 32]),
        &iroha_sumeragi::sim::driver::encode_tx(0, false, 0),
    );
    kernel.complete(
        0,
        Completion::Served(Served {
            events: vec![Event::BodyAvailable { block: b1.clone() }],
            ..Served::default()
        }),
    );
    kernel.transactions_available();
    let mut now = 0;
    loop {
        match kernel.next_input(now) {
            Some(Event::Tick) => {
                kernel.handle(now, Event::Tick);
                now += 1;
            }
            other => {
                assert_eq!(other, Some(Event::BodyAvailable { block: b1 }));
                break;
            }
        }
    }
}

#[test]
fn pending_custody_coalesces_acquire_only_for_a_wanted_body_in_the_original_pool() {
    let vals = FakeValidators::new(4, 7, None);
    let bytes = [1, 2, 3];
    let original = block(1, Hash32([0xa0; 32]), Hash32([0xa1; 32]), &bytes);
    let source = original.source().clone();
    let mut config = source.config().clone();
    config.params.payload_retry_interval += 1;
    let author = |config: &HeightConfig, budget: &iroha_allocation::AllocationBudget| {
        let mut header = original.header().clone();
        header.availability_digest = Hash32::ZERO;
        iroha_sumeragi::testing::author_body(
            header,
            &bytes,
            config,
            budget,
            &vals.crypto,
            vals.signer(0),
        )
    };
    let other_source = author(&config, &super::test_budget());
    let foreign_pool = author(
        source.config(),
        &iroha_allocation::AllocationBudget::new(1 << 28),
    );
    assert_eq!(hash(&other_source), hash(&original));
    assert_ne!(other_source.source(), &source);
    assert_eq!(foreign_pool.source(), &source);

    let qc = vals.qc(
        VoteKind::Commit,
        &INSTANCE,
        1,
        0,
        &hash(&original),
        &Hash32([3; 32]),
        &[1, 2, 3],
    );
    let certified_tip = Event::Message {
        from: vals.key(1),
        msg: WireMessage::Status(Box::new(Status {
            instance: INSTANCE,
            height: 2,
            committed_qc: Some(qc),
            ..Status::default()
        })),
    };
    let acquire = Action::AcquirePayload {
        source,
        manifest: iroha_sumeragi::message::PayloadManifest {
            header: original.header().clone(),
            availability: original.availability().clone(),
        },
    };
    for (body, establish_want, expected) in [
        (other_source, true, 1),
        (foreign_pool, true, 1),
        (original.clone(), false, 1),
        (original, true, 0),
    ] {
        let (mut kernel, _) = start_kernel(0);
        settle(&mut kernel);
        if establish_want {
            kernel.handle(0, certified_tip.clone());
        }
        let event = Event::BodyAvailable { block: body };
        kernel.complete(
            0,
            Completion::Served(Served {
                events: vec![event.clone()],
                ..Served::default()
            }),
        );
        let before = kernel.serve.len();
        kernel.effect(acquire.clone());
        assert_eq!(
            kernel.serve.len() - before,
            expected,
            "only pending custody accepted by Core can suppress a fresh acquisition"
        );
        assert_eq!(kernel.local.back(), Some(&event));
    }
}

/// The lock-superseded release (§7.4 body durability, HC826) is queued only once the record
/// carrying its lock is durable. A queued record that a newer record of its key supersedes is never
/// written, so a release queued with it would run before any record carries the lock.
#[test]
fn release_follows_its_lock_record() {
    let (mut kernel, vals) = start_kernel(0);
    settle(&mut kernel);
    kernel.set_body_custody(BodyCustody {
        capacity: BodyCapacity::fixed(u64::MAX),
        stored: Vec::new(),
    });
    let body = block(3, Hash32([0xb0; 32]), Hash32([0xb1; 32]), &[1, 2, 3]);
    let lock_block = Hash32([0xb2; 32]);
    let me = vals.key(0);
    let record = |prepare: Option<u64>, lock: Option<u64>| {
        let mut record = SafetyRecord::fresh(
            INSTANCE,
            iroha_sumeragi::testing::TEST_EPOCH.id,
            me.clone(),
            3,
            None,
        );
        record.prepare = prepare.map(|view| iroha_sumeragi::safety::RecordedVote {
            view,
            block_hash: hash(&body),
            result: Hash32([0xb1; 32]),
        });
        record.lock = lock.map(|view| {
            vals.qc(
                VoteKind::Prepare,
                &INSTANCE,
                3,
                view,
                &lock_block,
                &Hash32([0xb3; 32]),
                &[1, 2, 3],
            )
        });
        Box::new(record)
    };
    // Signed at view 1, then locked on another block at view 2; the lock's record is replaced
    // by a newer one of the same key before it is written.
    kernel.route(vec![
        Action::StoreBody {
            block: body.clone(),
        },
        Action::PersistSafety(record(Some(1), None)),
        Action::PersistSafety(record(None, Some(2))),
        Action::PersistSafety(record(None, Some(2))),
    ]);
    let mut lock_durable = false;
    let mut released = Vec::new();
    for _ in 0..16 {
        let Some((seq, write)) = kernel.poll(0).into_iter().find_map(|op| match op {
            Op::Persist { seq, write } => Some((seq, write)),
            _ => None,
        }) else {
            break;
        };
        if let Write::Release { height, hashes } = &write {
            assert!(
                lock_durable,
                "a release follows the durable record carrying its lock"
            );
            released.push((*height, hashes.clone()));
        }
        let carries_lock = matches!(&write, Write::Record(record) if record.lock.is_some());
        kernel.complete(
            0,
            Completion::Persisted {
                seq,
                result: Ok(()),
            },
        );
        lock_durable |= carries_lock;
    }
    assert_eq!(released, vec![(3, vec![hash(&body)])]);
    assert_eq!(kernel.body_custody().released(), 1);
    assert_eq!(kernel.body_custody().total(), 0);
}

/// R4 keeps the maximum of an unsigned proposal and a Prepare
/// reservation. No ceiling is inferred from a missing or second key.
#[test]
fn sole_verified_record_bounds_restored_body_views() {
    use iroha_sumeragi::safety::{RecordedProposal, RecordedVote};
    let (mut start, vals) = kernel_start(0, super::test_budget());
    let mut record = SafetyRecord::fresh(
        INSTANCE,
        iroha_sumeragi::testing::TEST_EPOCH.id,
        vals.key(0),
        1,
        None,
    );
    record.proposal = Some(RecordedProposal {
        view: 0,
        block_hash: Hash32([11; 32]),
        exclusion: None,
        justify: None,
    });
    record.prepare = Some(RecordedVote {
        view: 4,
        block_hash: Hash32([12; 32]),
        result: Hash32([13; 32]),
    });
    start.init.records[0].1 = RecordState::Present(record.encode(&vals.crypto).unwrap());
    let (mut kernel, _) = Kernel::start(start).unwrap();
    assert_eq!(kernel.core().restored_body_signing_ceiling(), Some((1, 4)));
    kernel.set_body_custody(BodyCustody {
        capacity: BodyCapacity::fixed(u64::MAX),
        stored: vec![(1, Hash32([10; 32]), 10), (2, Hash32([20; 32]), 10)],
    });
    for view in [4, 5] {
        record.lock = Some(vals.qc(
            VoteKind::Prepare,
            &INSTANCE,
            1,
            view,
            &Hash32([17; 32]),
            &Hash32([18; 32]),
            &[1, 2, 3],
        ));
        kernel.route(vec![Action::PersistSafety(Box::new(record.clone()))]);
        settle(&mut kernel);
        assert_eq!(kernel.body_custody().holds(1, &Hash32([10; 32])), view == 4);
        assert!(kernel.body_custody().holds(2, &Hash32([20; 32])));
    }
    let (mut start, vals) = kernel_start(0, super::test_budget());
    start.init.records[0].1 = RecordState::Present(record.encode(&vals.crypto).unwrap());
    let retired = SafetyRecord::fresh(
        INSTANCE,
        iroha_sumeragi::testing::TEST_EPOCH.id,
        vals.key(1),
        0,
        None,
    );
    start.init.records.push((
        vals.key(1),
        RecordState::Present(retired.encode(&vals.crypto).unwrap()),
        true,
    ));
    let (kernel, _) = Kernel::start(start).unwrap();
    assert_eq!(kernel.core().restored_body_signing_ceiling(), None);
    let (fresh, _) = start_kernel(0);
    assert_eq!(fresh.core().restored_body_signing_ceiling(), None);
}

/// The actual installation result, including a retired key omitted
/// from configuration, must reach R1/R2 and the restored custody check.
#[test]
fn retired_installation_disables_ceiling_and_retains_restart_checks() {
    use super::{
        super::{persist::install_records, traits::RecordStore as _},
        fakes::FakeRecords,
    };
    use iroha_sumeragi::{api::HaltReason, safety::RecordedVote};

    let store = FakeRecords::default();
    let (mut start, vals) = kernel_start(0, super::test_budget());
    let (active, retired) = (vals.key(0), vals.key(1));
    let mut id = 0;
    let mut install = |key, fresh| {
        install_records(
            &store,
            &vals.crypto,
            &INSTANCE,
            iroha_sumeragi::testing::TEST_EPOCH.id,
            &[(key, false)],
            0,
            fresh,
            &mut || {
                id += 1;
                id
            },
        )
        .unwrap()
    };
    // A was imported without a record. B's first installation may seed
    // B only. On restart even an operator assertion cannot recreate A.
    assert_eq!(install(retired.clone(), false)[0].1, RecordState::Absent);
    let _ = install(active.clone(), true);
    let mut reserved = record(1, &vals);
    reserved.prepare = Some(RecordedVote {
        view: 4,
        block_hash: Hash32([12; 32]),
        result: Hash32([13; 32]),
    });
    store
        .write(&INSTANCE, &active, &reserved.encode(&vals.crypto).unwrap())
        .unwrap();
    let original = store.snapshot_log();
    start.init.records = install(active.clone(), true);
    assert_eq!(
        start.init.records.get(1),
        Some(&(retired.clone(), RecordState::Absent, true)),
        "a missing retired record still participates in R2"
    );
    assert!(store.bytes(&INSTANCE, &retired).is_none());
    let (kernel, actions) = Kernel::start(start).unwrap();
    let status = kernel.core().status();
    assert_eq!(status.signer.as_ref(), Some(&active));
    assert!(status.unanchored && status.halted.is_none());
    assert!(actions.contains(&Action::LocalFault(LocalFault::RecordMissing)));
    assert_eq!(kernel.core().restored_body_signing_ceiling(), None);

    // An unreadable encoding is never treated as absent or ignored.
    store.write(&INSTANCE, &retired, &[0xff]).unwrap();
    let (mut start, _) = kernel_start(0, super::test_budget());
    start.init.records = install(active, false);
    let (kernel, _) = Kernel::start(start).unwrap();
    assert_eq!(
        kernel.core().status().halted,
        Some(HaltReason::SafetyRecordCorrupt)
    );
    assert_eq!(kernel.core().restored_body_signing_ceiling(), None);
    assert_eq!(store.snapshot_log(), original);
}

/// A kernel at genesis that wants the body of height 1, named by a `CommitQC` it holds, and
/// whose body store holds `stored` bytes at height 2 under a fixed limit of `limit` bytes.
fn kernel_wanting_next_body(
    original: &iroha_sumeragi::availability::AvailableBody,
    limit: u64,
    stored: u64,
) -> Kernel {
    let (mut kernel, vals) = start_kernel(0);
    settle(&mut kernel);
    kernel.set_body_custody(BodyCustody {
        capacity: BodyCapacity::fixed(limit),
        stored: vec![(2, Hash32([9; 32]), stored)],
    });
    let qc = vals.qc(
        VoteKind::Commit,
        &INSTANCE,
        1,
        0,
        &hash(original),
        &Hash32([3; 32]),
        &[1, 2, 3],
    );
    kernel.handle(
        0,
        Event::Message {
            from: vals.key(1),
            msg: WireMessage::Status(Box::new(Status {
                instance: INSTANCE,
                height: 2,
                committed_qc: Some(qc),
                ..Status::default()
            })),
        },
    );
    assert!(kernel.core().wanted_body_hash(original).is_some());
    kernel
}

/// A crash after applying height 1 can lose its queued prune. Reopen the file store at a
/// certified tip with space for either original, then drive the next certified body and a
/// safety record through the actual persistence worker.
#[test]
fn restart_prunes_applied_files_before_spending_their_capacity() {
    use super::super::{persist, traits::BodyStore};
    use crate::sumeragi::{
        bodies::{BodyLimits, FileBodyStore},
        body_record::record_len,
    };

    let (mut start, vals) = kernel_start(0, super::test_budget());
    let tip = block(1, start.init.tip.block_hash, start.init.tip.result, &[1]);
    let result = Hash32([3; 32]);
    let next = block(2, hash(&tip), result, &[2]);
    let max_bytes = record_len(&tip).unwrap().max(record_len(&next).unwrap());
    let dir = tempfile::tempdir().unwrap();
    let open = || {
        FileBodyStore::open(
            dir.path(),
            &INSTANCE,
            Arc::new(vals.crypto.clone()),
            BodyLimits { max_bytes },
            super::test_budget(),
        )
        .unwrap()
    };
    let before_crash = open();
    before_crash.put(&hash(&tip), &tip).unwrap();
    drop(before_crash);

    let certificate = |body: &iroha_sumeragi::availability::AvailableBody| {
        vals.qc(
            VoteKind::Commit,
            &INSTANCE,
            body.header().height,
            0,
            &hash(body),
            &result,
            &[1, 2, 3],
        )
    };
    start.init.tip = CommittedTip {
        height: 1,
        block_hash: hash(&tip),
        result,
        header: Some(tip.header().clone()),
        commit_qc: Some(certificate(&tip)),
    };
    start
        .init
        .configs
        .push((3, start.init.configs[1].1.clone()));
    let (mut kernel, _) = Kernel::start(start).unwrap();
    let store = open();
    // Exercise the same admission and the real file device at a small fixed limit.
    let mut inventory = store.custody().unwrap();
    inventory.capacity = BodyCapacity::fixed(max_bytes);
    kernel.set_body_custody(inventory);
    let qc = certificate(&next);
    kernel.handle(
        0,
        Event::Message {
            from: vals.key(1),
            msg: WireMessage::Status(Box::new(Status {
                instance: INSTANCE,
                height: 3,
                committed_qc: Some(qc),
                ..Status::default()
            })),
        },
    );
    let actions = kernel.handle_observed(
        0,
        Event::BodyAvailable {
            block: next.clone(),
        },
    );
    assert!(
        actions
            .iter()
            .any(|a| matches!(a, Action::StoreBody { .. }))
    );
    kernel.route(vec![Action::PersistSafety(record(3, &vals))]);

    let records = super::fakes::FakeRecords::default();
    let mut persisted_record_after_body = false;
    let mut stored_next = false;
    while let Some((seq, write)) = kernel.poll(0).into_iter().find_map(|op| match op {
        Op::Persist { seq, write } => Some((seq, write)),
        _ => None,
    }) {
        let is_body = matches!(&write, Write::Body(body) if body.as_ref() == &next);
        let is_record = matches!(&write, Write::Record(_));
        persist::perform(&records, &store, &vals.crypto, write)
            .expect("the restarted writer must have room for the next certified body");
        stored_next |= is_body;
        persisted_record_after_body |= stored_next && is_record;
        kernel.complete(
            0,
            Completion::Persisted {
                seq,
                result: Ok(()),
            },
        );
    }
    assert!(persisted_record_after_body);
    assert_eq!(
        store.stored().unwrap(),
        vec![(2, hash(&next), record_len(&next).unwrap())]
    );
}

/// §7.4 body admission (HC821): a body the store has no room for is refused before the core
/// takes it. The core never sees it and keeps its want open (its fetch retry asks again),
/// nothing is queued for the disk, so later records, timeouts and commits are never held
/// behind a body write that cannot succeed.
#[test]
fn full_store_refuses_body_before_core() {
    let original = block(1, Hash32([0xa0; 32]), Hash32([0xa1; 32]), &[1, 2, 3]);
    let len = crate::sumeragi::body_record::record_len(&original).unwrap();
    // Even the record kept for the next applied body is taken.
    let mut kernel = kernel_wanting_next_body(&original, len + 10, 11);
    let actions = kernel.handle_observed(
        0,
        Event::BodyAvailable {
            block: original.clone(),
        },
    );
    assert!(actions.is_empty(), "the core never saw the refused body");
    assert!(
        kernel.core().wanted_body_hash(&original).is_some(),
        "its want stays open"
    );
    assert_eq!(kernel.body_custody().refused(), 1);
    assert_eq!(kernel.body_custody().total(), 11);
    assert!(kernel.persist.queued_bodies().is_empty());
    assert!(
        kernel.poll(0).iter().all(|op| !matches!(
            op,
            Op::Persist {
                write: Write::Body(_),
                ..
            }
        )),
        "no body write reaches the disk"
    );
}

/// §7.4 (HC823): the next body to apply may use the record kept beyond the capacity (here the
/// capacity itself is smaller than one maximum record), so a node with a full store still
/// applies; the admitted body is written and counted by its exact record length.
#[test]
fn next_applied_body_admitted_beyond_full_store() {
    let original = block(1, Hash32([0xa0; 32]), Hash32([0xa1; 32]), &[1, 2, 3]);
    let len = crate::sumeragi::body_record::record_len(&original).unwrap();
    let mut kernel = kernel_wanting_next_body(&original, len + 10, 10);
    assert_eq!(
        kernel.body_custody().cap(),
        0,
        "the capacity holds no maximum record"
    );
    let actions = kernel.handle_observed(
        0,
        Event::BodyAvailable {
            block: original.clone(),
        },
    );
    assert!(
        actions
            .iter()
            .any(|action| matches!(action, Action::StoreBody { .. }))
    );
    assert_eq!(kernel.body_custody().refused(), 0);
    assert_eq!(kernel.body_custody().total(), len + 10);
    assert!(kernel.body_custody().holds(1, &hash(&original)));
    assert_eq!(
        kernel.persist.queued_bodies(),
        std::collections::BTreeMap::from([(1, 3)])
    );
}

/// §12.2 serving limits: a flood of `SyncRequest`s from three peers leaves one pending
/// `ServeBlocks` per peer (one in flight), and the node's own `FetchBody` — a body it lacks
/// for a `CommitQC` — runs after the in-flight request and its mandatory lifetime cleanup,
/// before any queued peer response.
#[test]
fn serving_is_bounded_and_the_nodes_fetch_goes_first() {
    let (mut kernel, vals) = start_kernel(0);
    settle(&mut kernel);
    for i in 0..3_000u64 {
        let peer = vals.key([1, 2, 3][usize::try_from(i % 3).unwrap()]);
        kernel.receive(peer, sync_request(i), TrafficClass::Control);
    }
    let ops = run(&mut kernel, 0);
    let serving = ops.iter().filter(|op| matches!(op, Op::Serve(_))).count();
    assert_eq!(serving, 1, "one request in flight");
    let backlog = kernel.backlog();
    assert!(
        backlog.serve <= 3,
        "one pending request per peer: {backlog:?}"
    );
    assert!(backlog.serve_dropped >= 700, "{backlog:?}");
    // A CommitQC of height 1 whose body the node lacks.
    let b1 = block(1, Hash32([0xa0; 32]), Hash32([0xa1; 32]), &[1, 2, 3]);
    let qc = vals.qc(
        VoteKind::Commit,
        &INSTANCE,
        1,
        0,
        &hash(&b1),
        &Hash32([3; 32]),
        &[1, 2, 3],
    );
    let status = Status {
        instance: INSTANCE,
        height: 2,
        view: 0,
        committed_qc: Some(qc),
        high_pqc: None,
        high_tc: None,
        proposal_hash: None,
        want_proposal: false,
        probe: None,
        echo: None,
    };
    kernel.receive(
        vals.key(1),
        WireMessage::Status(Box::new(status)),
        TrafficClass::Control,
    );
    let ops = run(&mut kernel, 0);
    assert!(
        !ops.iter().any(|op| matches!(op, Op::Serve(_))),
        "the serve thread is busy: {ops:?}"
    );
    kernel.complete(0, Completion::Served(Served::default()));
    let ops = kernel.poll(0);
    assert!(
        matches!(
            &ops[..],
            [Op::Serve(ServeRequest::Payload(work))] if matches!(&**work,
                super::super::payload_worker::PayloadWork::Retain { height: 1, keep }
                if keep.as_slice() == [hash(&b1)])
        ),
        "authorized cleanup precedes local recovery: {ops:?}"
    );
    kernel.complete(
        0,
        Completion::Served(Served {
            payload: true,
            ..Served::default()
        }),
    );
    let ops = kernel.poll(0);
    assert!(
        matches!(
            &ops[..],
            [Op::Serve(ServeRequest::Payload(work))] if matches!(&**work, super::super::payload_worker::PayloadWork::Fetch { source, .. } if source.block_hash() == hash(&b1))
        ),
        "{ops:?}"
    );
}

/// A disk that keeps failing: the core keeps running (timeouts, rebroadcasts, serving requests
/// behind its pending record), yet the queues stay bounded — one queued record per key, held
/// effects within their limits. Once the disk recovers the held effects leave in batches of at
/// most `MAX_OPS_PER_POLL`, with a due `Tick` handled between batches (O5).
#[test]
fn failing_disk_bounds_the_queues_and_releases_in_batches() {
    let (mut kernel, vals) = start_kernel(0);
    settle(&mut kernel);
    let limits = HeldLimits::default();
    let mut max = Backlog::default();
    let mut now = 0;
    for step in 0..6_000u64 {
        now += 25;
        if step < 2_000 {
            for peer in 1..=3 {
                kernel.receive(vals.key(peer), sync_request(step), TrafficClass::Control);
            }
        }
        while let Some(event) = kernel.next_input(now) {
            kernel.handle(now, event);
        }
        for op in kernel.poll(now) {
            match op {
                Op::Persist { seq, write } => kernel.complete(
                    now,
                    Completion::Persisted {
                        seq,
                        result: Err(write),
                    },
                ),
                Op::Exec(op) => complete_exec(&mut kernel, now, &op),
                Op::Serve(_) => kernel.complete(now, Completion::Served(Served::default())),
                Op::Send { .. } | Op::Report(_) => {}
            }
        }
        let backlog = kernel.backlog();
        max.held = max.held.max(backlog.held);
        max.records = max.records.max(backlog.records);
        max.writes = max.writes.max(backlog.writes);
        max.serve = max.serve.max(backlog.serve);
        max.held_dropped = backlog.held_dropped;
    }
    assert!(max.held <= limits.effects, "{max:?}");
    assert!(
        max.held >= 100,
        "the core kept emitting behind its record: {max:?}"
    );
    assert!(max.held_dropped > 0, "the bound was reached: {max:?}");
    assert!(max.records <= 1, "one queued record per key: {max:?}");
    assert!(max.writes <= 3, "{max:?}");
    assert!(max.serve <= 3, "{max:?}");
    // The disk recovers: the record becomes durable and the held effects are released.
    let held = kernel
        .held()
        .iter()
        .filter(|a| matches!(a, Action::Send { .. } | Action::Broadcast { .. }))
        .count();
    assert!(held > MAX_OPS_PER_POLL, "{held} held messages");
    let mut batches = 0;
    let mut released = 0;
    let mut ticks_between = 0;
    for round in 0.. {
        assert!(round < 100_000, "the release never finished");
        let ops = kernel.poll(now);
        let idle = ops.is_empty();
        let sends = ops
            .iter()
            .filter(|op| matches!(op, Op::Send { .. }))
            .count();
        assert!(sends <= MAX_OPS_PER_POLL, "{sends}");
        released += sends;
        batches += usize::from(sends > 0);
        for op in ops {
            match op {
                Op::Persist { seq, .. } => kernel.complete(
                    now,
                    Completion::Persisted {
                        seq,
                        result: Ok(()),
                    },
                ),
                Op::Exec(op) => complete_exec(&mut kernel, now, &op),
                Op::Serve(_) => kernel.complete(now, Completion::Served(Served::default())),
                Op::Send { .. } | Op::Report(_) => {}
            }
        }
        if kernel.has_output() {
            // A deadline that falls due between two batches is served first.
            now = now.max(kernel.core().next_wakeup());
            assert_eq!(kernel.next_input(now), Some(Event::Tick));
            kernel.handle(now, Event::Tick);
            ticks_between += 1;
        } else if kernel.backlog().writes == 0 && kernel.backlog().held == 0 {
            break;
        } else if idle {
            // The record's retry is due later.
            now = now.max(kernel.next_wakeup());
            while let Some(event) = kernel.next_input(now) {
                kernel.handle(now, event);
            }
        }
    }
    assert!(released >= held, "released {released} of {held}");
    assert!(batches > 1 && ticks_between > 0, "{batches} batches");
}

/// A delayed certified body can apply during a failed publication's backoff. A successor
/// already queued ahead of the prune must be able to write before the prune reaches disk.
#[test]
fn applied_original_does_not_block_a_body_already_ahead_of_prune() {
    use std::sync::atomic::{AtomicBool, Ordering};

    use iroha_sumeragi::types::{AppliedConfig, ConfigSlot};

    use super::super::{persist, traits::BodyStore};
    use crate::sumeragi::{
        bodies::{BodyLimits, FileBodyStore},
        records::{Faults, FsStep},
    };

    #[derive(Default)]
    struct FailOneSync(AtomicBool);
    impl Faults for FailOneSync {
        fn before(&self, step: FsStep, _: &std::path::Path) -> std::io::Result<()> {
            if step == FsStep::SyncDir && self.0.swap(false, Ordering::SeqCst) {
                return Err(std::io::Error::other("directory sync refused"));
            }
            Ok(())
        }
    }

    let (mut kernel, vals) = start_kernel(0);
    settle(&mut kernel);
    let dir = tempfile::tempdir().unwrap();
    let faults = Arc::new(FailOneSync::default());
    let store = FileBodyStore::open_with_faults(
        dir.path(),
        &INSTANCE,
        Arc::new(vals.crypto.clone()),
        BodyLimits::default(),
        super::test_budget(),
        faults.clone(),
    )
    .unwrap();
    kernel.set_body_custody(store.custody().unwrap());
    let records = super::fakes::FakeRecords::default();
    let result = Hash32([3; 32]);
    let first = block(1, Hash32([0xa0; 32]), Hash32([0xa1; 32]), &[1]);
    let next = block(2, hash(&first), result, &[2]);
    kernel.route(vec![
        Action::StoreBody {
            block: first.clone(),
        },
        Action::CommitBlock {
            commit_qc: commit_qc(&first, result),
            block: first,
        },
    ]);
    faults.0.store(true, Ordering::SeqCst);
    let initial = kernel.poll(0);
    assert!(
        initial
            .iter()
            .any(|op| matches!(op, Op::Exec(ExecOp::Prepare(_))))
    );
    for op in initial {
        if let Op::Persist { seq, write } = op {
            let failed = persist::perform(&records, &store, &vals.crypto, write).unwrap_err();
            assert!(!faults.0.load(Ordering::SeqCst));
            kernel.complete(
                0,
                Completion::Persisted {
                    seq,
                    result: Err(failed),
                },
            );
        }
    }
    assert!(kernel.persist.queued_bodies().contains_key(&1));
    kernel.route(vec![Action::StoreBody {
        block: next.clone(),
    }]);
    assert!(kernel.persist.queued_bodies().contains_key(&2));

    kernel.complete(0, Completion::Exec(ExecDone::Prepared(Ok(Some(result)))));
    assert!(
        kernel
            .poll(0)
            .iter()
            .any(|op| matches!(op, Op::Exec(ExecOp::Append(_))))
    );
    kernel.complete(
        0,
        Completion::Exec(ExecDone::Appended {
            durable: true,
            deferred: None,
        }),
    );
    assert!(
        kernel
            .poll(0)
            .iter()
            .any(|op| matches!(op, Op::Exec(ExecOp::Commit(_))))
    );
    let config = AppliedConfig::Continuation {
        after_next: ConfigSlot::Ready(kernel.core().height_config().clone()),
    };
    kernel.complete(
        0,
        Completion::Exec(ExecDone::Committed(Ok(Box::new(config)))),
    );
    assert_eq!(kernel.exec().applied(), 1);
    assert!(!kernel.persist.queued_bodies().contains_key(&1));
    let retry_at = kernel.persist.wakeup();
    let take_write = |kernel: &mut Kernel| {
        kernel
            .poll(retry_at)
            .into_iter()
            .find_map(|op| match op {
                Op::Persist { seq, write } => Some((seq, write)),
                _ => None,
            })
            .unwrap()
    };
    let (seq, write) = take_write(&mut kernel);
    assert!(matches!(&write, Write::Body(body) if body.as_ref() == &next));
    assert!(!store.retirement_authorized(1));
    persist::perform(&records, &store, &vals.crypto, write)
        .expect("the queued successor must write before the retired height's prune");
    kernel.complete(
        retry_at,
        Completion::Persisted {
            seq,
            result: Ok(()),
        },
    );
    let (_, prune) = take_write(&mut kernel);
    assert_eq!(prune, Write::Prune(1));
    persist::perform(&records, &store, &vals.crypto, prune).unwrap();
    assert!(store.retirement_authorized(1));
    assert!(store.body_path(2, &hash(&next)).is_file());
}

/// Recovery is synchronous: queued consensus effects never escape, but O2 writes and serving do.
#[test]
fn publication_recovery_halts_before_poll_and_preserves_safety_persistence() {
    use super::super::traits::PublicationError;
    use iroha_sumeragi::api::HaltReason;

    let (mut kernel, vals) = start_kernel(0);
    settle(&mut kernel);
    let block = block(
        1,
        Hash32([0xa0; 32]),
        Hash32([0xa1; 32]),
        &iroha_sumeragi::sim::driver::encode_tx(0, false, 0),
    );
    let result = Hash32([0x31; 32]);
    kernel.route(vec![Action::CommitBlock {
        commit_qc: commit_qc(&block, result),
        block: block.clone(),
    }]);
    assert!(
        kernel
            .poll(0)
            .iter()
            .any(|op| matches!(op, Op::Exec(ExecOp::Prepare(_))))
    );
    kernel.complete(0, Completion::Exec(ExecDone::Prepared(Ok(Some(result)))));
    assert!(
        kernel
            .poll(0)
            .iter()
            .any(|op| matches!(op, Op::Exec(ExecOp::Append(_))))
    );
    kernel.complete(
        0,
        Completion::Exec(ExecDone::Appended {
            durable: true,
            deferred: None,
        }),
    );
    assert!(
        kernel
            .poll(0)
            .iter()
            .any(|op| matches!(op, Op::Exec(ExecOp::Commit(_))))
    );
    kernel.route(vec![
        Action::Broadcast {
            to: vec![vals.key(1)],
            msg: request(1),
        },
        Action::PersistSafety(record(2, &vals)),
        Action::Broadcast {
            to: vec![vals.key(1)],
            msg: request(2),
        },
        Action::Execute {
            block,
            req: 444,
            certified: true,
        },
        Action::BuildPayload {
            req: 445,
            height: 1,
            view: 0,
            max_bytes: 1024,
            exec_budget_ms: 10,
        },
    ]);
    kernel.complete(
        0,
        Completion::Exec(ExecDone::Committed(Err(
            PublicationError::RecoveryRequired("consuming state failure".into()),
        ))),
    );
    let halt = HaltReason::PublicationRecoveryRequired { height: 1 };
    assert_eq!(
        kernel.core().status().halted,
        Some(halt),
        "no Tick or poll precedes the halt"
    );
    assert_eq!(kernel.exec().applied(), 0);
    let ops = kernel.poll(0);
    assert!(
        !ops.iter()
            .any(|op| matches!(op, Op::Send { .. } | Op::Exec(_)))
    );
    let seq = ops
        .iter()
        .find_map(|op| match op {
            Op::Persist {
                seq,
                write: Write::Record(_),
            } => Some(*seq),
            _ => None,
        })
        .expect("pending safety record remains ordered");
    assert!(
        !ops.iter()
            .any(|op| matches!(op, Op::Report(Report::Halt(_)))),
        "halt report preserves O2"
    );
    kernel.complete(
        0,
        Completion::Persisted {
            seq,
            result: Ok(()),
        },
    );
    let ops = kernel.poll(0);
    assert_eq!(
        ops.iter()
            .filter(|op| matches!(op, Op::Report(Report::Halt(reason)) if *reason == halt))
            .count(),
        1
    );
    assert!(
        !ops.iter()
            .any(|op| matches!(op, Op::Send { .. } | Op::Exec(_))),
        "durability cannot release stale signing or apply work"
    );
    kernel.handle(10_000, Event::Tick);
    kernel.transactions_available();
    kernel.handle(
        10_000,
        Event::Message {
            from: vals.key(1),
            msg: sync_request(1),
        },
    );
    let ops = kernel.poll(10_000);
    assert!(
        ops.iter()
            .any(|op| matches!(op, Op::Serve(ServeRequest::Blocks { .. })))
    );
    assert!(
        !ops.iter()
            .any(|op| matches!(op, Op::Send { .. } | Op::Exec(_)))
    );
    assert_eq!(kernel.core().status().halted, Some(halt));
}

#[test]
fn frame_limits_cover_both_atomic_boundary_configs_without_pending_fallback() {
    use iroha_sumeragi::types::{AppliedConfig, ConfigSlot};
    let (_, vals) = start_kernel(0);
    let mut next = HeightConfig {
        epoch: Box::new(iroha_sumeragi::testing::TEST_EPOCH),
        committee: vals.committee,
        params: ChainParams::default(),
    };
    next.params.max_block_bytes = 1_000;
    let mut after_next = next.clone();
    after_next.params.max_block_bytes = 2_000;
    let output = AppliedConfig::Boundary { next, after_next };
    let found = super::super::applied_frame_limits(1, 3, &output);
    assert_eq!(found[0].as_ref().unwrap().height, 4);
    assert_eq!(found[1].as_ref().unwrap().height, 5);
    assert_eq!(
        found[1].as_ref().unwrap().needed - found[0].as_ref().unwrap().needed,
        1_000
    );
    let pending = AppliedConfig::Continuation {
        after_next: ConfigSlot::PendingBoundary {
            boundary_height: 4,
            predecessor: iroha_sumeragi::testing::TEST_EPOCH.id,
        },
    };
    assert_eq!(
        super::super::applied_frame_limits(1, 3, &pending),
        [None, None]
    );
}

#[test]
fn core_discard_routes_the_same_authorized_keep_set_to_payload_lifetime() {
    let (mut kernel, _) = start_kernel(0);
    let keep = vec![Hash32([0x73; 32])];
    kernel.route(vec![Action::DiscardExecution {
        height: 1,
        keep: keep.clone(),
    }]);
    let operations = kernel.poll(0);
    assert!(operations.iter().any(|operation| matches!(operation,
        Op::Serve(ServeRequest::Payload(work))
            if matches!(&**work, super::super::payload_worker::PayloadWork::Retain { height: 1, keep: retained } if retained == &keep)
    )), "the exact Core lifetime reaches the payload worker before another author job");
}

/// SR46 is committed before the first poll, even behind earlier reports and a held Halt.
/// Repeat startup using the original bytes, a replacement key and the quarantined store.
#[test]
fn contradiction_refuses_restart_until_quarantine() {
    use crate::sumeragi::{
        driver::{DriverError, NodeGate},
        node::{NodeError, guard_signing_key},
        records::{
            CONTRADICTED_KEY, FileRecordStore, FreshKeyAssertion, install, quarantine_record_store,
        },
    };
    use iroha_sumeragi::api::{ConfigError, HaltReason};

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("records");
    let log = dir.path().join("keys/installation.log");
    let open = || Arc::new(FileRecordStore::open(&root, &log).unwrap());
    let (mut start, vals) = kernel_start(0, super::test_budget());
    let key = vals.key(0);
    let config = start.config;
    let gate = NodeGate::new();
    let records = open();
    guard_signing_key(&gate, &records, &key, &config).unwrap();
    assert!(guard_signing_key(&gate, &records, &vals.key(1), &config).is_err());
    let load = |store: &FileRecordStore, fresh| {
        install(
            store,
            &vals.crypto,
            &INSTANCE,
            iroha_sumeragi::testing::TEST_EPOCH.id,
            &[(key.clone(), false)],
            0,
            FreshKeyAssertion::from_operator_flag(fresh).as_ref(),
        )
        .unwrap()
    };
    start.init.records = load(&records, true);
    let (mut kernel, _) = Kernel::start(start).unwrap();
    settle(&mut kernel);
    let vote = vals.vote(
        VoteKind::Prepare,
        0,
        &INSTANCE,
        1,
        3,
        &Hash32([9; 32]),
        &Hash32([10; 32]),
    );
    let mut forged = vote.clone();
    forged.view += 1;
    let deliver = |kernel: &mut Kernel, vote| {
        let before = kernel.out.len();
        kernel.handle(
            0,
            Event::Message {
                from: vals.key(1),
                msg: WireMessage::Vote(vote),
            },
        );
        before
    };
    let before = deliver(&mut kernel, forged);
    assert!(gate.commit_contradiction(&kernel, before).is_none());
    assert!(!gate.is_closed());
    kernel.route(vec![
        Action::PersistSafety(record(1, &vals)),
        Action::LocalFault(LocalFault::RecordMissing),
    ]);
    let before = deliver(&mut kernel, vote);
    assert!(before > 0);
    assert_eq!(
        kernel.core().status().halted,
        Some(HaltReason::SafetyRecordInconsistent)
    );
    // A kill right here loses an unacknowledged input. The driver has not polled,
    // dispatched or published this step, and the old image is still a rollback fault.
    guard_signing_key(&NodeGate::new(), &open(), &key, &config).unwrap();
    let reported = gate.commit_contradiction(&kernel, before);
    assert!(
        matches!(
            guard_signing_key(&NodeGate::new(), &open(), &key, &config),
            Err(NodeError::Driver(DriverError::Config(
                ConfigError::InvalidInit(CONTRADICTED_KEY)
            )))
        ),
        "the same signing key must be refused on restart"
    );
    assert!(matches!(
        reported,
        Some(LocalFault::RecordContradicted {
            height: 1,
            view: 3,
            ..
        })
    ));
    assert!(gate.contradicted() && gate.enter().is_none());
    assert!(
        gate.bind_signing_key(&records, &key, config.backoff)
            .is_err()
    );
    guard_signing_key(&NodeGate::new(), &open(), &vals.key(1), &config).unwrap();
    drop((kernel, records, gate));

    quarantine_record_store(&root, &log, &[]).unwrap().unwrap();
    let restarted = open();
    guard_signing_key(&NodeGate::new(), &restarted, &key, &config).unwrap();
    let (mut start, _) = kernel_start(0, super::test_budget());
    start.init.records = load(&restarted, false);
    assert_eq!(start.init.records[0].1, RecordState::Absent);
    let (kernel, _) = Kernel::start(start).unwrap();
    let status = kernel.core().status();
    assert!(status.unanchored && status.signer.is_none() && status.halted.is_none());
}

#[test]
fn startup_retains_only_the_verified_prepare_with_its_stored_body() {
    use iroha_sumeragi::safety::RecordedVote;

    for (signed, held) in [(true, false), (false, true), (true, true)] {
        let (mut start, validators) = kernel_start(0, super::test_budget());
        let own = validators.vote(
            VoteKind::Prepare,
            0,
            &INSTANCE,
            1,
            0,
            &Hash32([11; 32]),
            &Hash32([12; 32]),
        );
        let mut record = SafetyRecord::fresh(INSTANCE, own.epoch, validators.key(0), 1, None);
        record.prepare = Some(RecordedVote {
            block_hash: own.block_hash,
            result: own.result,
            view: own.view,
        });
        record.prepare_signature = signed.then(|| own.sig.clone());
        record.high_tc = Some(validators.tc(&INSTANCE, 1, 1, &[(1, None), (2, None), (3, None)]));
        start.init.records[0].1 = RecordState::Present(record.encode(&validators.crypto).unwrap());
        if held {
            start.body_custody.stored.push((1, own.block_hash, 128));
        }
        let (mut kernel, _) = Kernel::start(start).unwrap();
        assert_eq!(kernel.core().status().view, 2);
        kernel.core.request_prepare_replay();
        let ops = run(&mut kernel, 500);
        let sent = ops.iter().any(|op| {
            matches!(
                op, Op::Send { msg: WireMessage::Vote(vote), .. } if vote == &own
            )
        });
        assert!(
            sent == (held && signed),
            "restart must replay exactly the durable Prepare with its body"
        );
    }
}
