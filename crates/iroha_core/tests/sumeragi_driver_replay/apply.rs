//! Follow a locally formed CommitQC to a delayed body, driver application and Core acknowledgement.

use std::sync::Arc;

use iroha_allocation::AllocationBudget;
use iroha_core::sumeragi::{
    bodies::{BodyLimits, FileBodyStore},
    crypto::BlsCrypto,
    driver::{
        Completion, Kernel, Op,
        exec::{ExecDone, ExecOp},
        persist, serve,
    },
    records::FileRecordStore,
};
use iroha_sumeragi::{
    api::{Action, Event, HaltReason},
    availability::{AvailableBody, PayloadAuthoring, PayloadBytes},
    crypto::{Crypto, Signer, Verifier},
    message::{BlockHeader, Qc, VoteKind, WireMessage},
    preimage::{block_hash_preimage, payload_hash},
    safety::{RecordState, SafetyRecord},
    testing::TEST_EPOCH,
    topology::Topology,
    types::{AppliedConfig, ConfigSlot, ControlWitness, Hash32},
};

use super::{INSTANCE, Validators, start, votes::sign_for_block};

fn hex(hash: Hash32) -> String {
    hex::encode(hash.as_bytes())
}

fn tip(kernel: &Kernel) -> String {
    let status = kernel.core().status();
    format!("tip {} {}", status.committed_height, status.applied_height)
}

/// Author a mandatory signed availability table and its payload under this kernel's allocation owner.
fn make_body(vals: &Validators, parent_result: Hash32, budget: &AllocationBudget) -> AvailableBody {
    let crypto = vals.crypto();
    let payload = b"apply-replay";
    let leader = Topology::compute(
        &crypto,
        &INSTANCE,
        &TEST_EPOCH,
        &vals.committee,
        1,
        0,
        128,
        &[],
    )
    .round(0)
    .leader();
    let header = BlockHeader {
        instance: INSTANCE,
        epoch: TEST_EPOCH.id,
        height: 1,
        origin_view: 0,
        parent_hash: Hash32([0xa0; 32]),
        parent_result,
        payload_hash: payload_hash(&crypto, payload),
        availability_digest: Hash32::ZERO,
        payload_len: u32::try_from(payload.len()).unwrap(),
        proposer: leader,
        skipped_leaders: Vec::new(),
        control_witness: ControlWitness::empty(),
    };
    let mut bytes = PayloadBytes::from_untrusted(payload.to_vec()).unwrap();
    bytes.admit(budget).unwrap();
    PayloadAuthoring::new(header, bytes)
        .complete(
            INSTANCE,
            &vals.height_config(),
            budget,
            &crypto,
            vals.signer(leader).as_ref(),
        )
        .unwrap_or_else(|(_, why)| panic!("author body: {why:?}"))
        .body
}

/// Obtain a native CommitQC from the reducer's own vote pool without delivering the body yet.
fn certify(
    kernel: &mut Kernel,
    vals: &Validators,
    block_hash: Hash32,
    trace: &mut Vec<String>,
) -> Qc {
    let crypto = vals.crypto();
    let verifier = Verifier::new(&crypto, &INSTANCE, &TEST_EPOCH.id, &vals.committee);
    let mut formed = None;
    let mut emitted = 0;
    let peers = vals
        .committee
        .members()
        .iter()
        .filter(|key| *key != vals.local.public_key())
        .take(vals.committee.q());
    for (step, peer) in peers.enumerate() {
        let signer = vals.committee.index_of(peer).unwrap();
        let share = sign_for_block(vals, VoteKind::Commit, signer, signer, block_hash, 1);
        let frame = serve::frame(&WireMessage::Vote(share)).unwrap();
        let msg = WireMessage::decode(&frame.bytes, frame.bytes.len()).unwrap();
        let WireMessage::Vote(vote) = &msg else {
            panic!("vote framing")
        };
        verifier.verify_vote(vote).unwrap();
        trace.push(format!(
            "vote {} {}",
            vote.signer,
            hex::encode(&frame.bytes[..])
        ));
        kernel.receive(peer.clone(), msg.clone(), frame.class);
        let event = kernel.next_input(0).unwrap();
        assert_eq!(
            event,
            Event::Message {
                from: peer.clone(),
                msg
            }
        );
        for action in kernel.handle_observed(0, event) {
            match action {
                Action::Broadcast {
                    msg: WireMessage::Qc(qc),
                    ..
                } => {
                    assert_eq!(step + 1, vals.committee.q());
                    verifier.verify_qc(&qc).unwrap();
                    assert_eq!(
                        (qc.kind, qc.block_hash, qc.result),
                        (VoteKind::Commit, block_hash, Hash32([1; 32]))
                    );
                    assert!(formed.replace(qc).is_none());
                }
                Action::CommitBlock { .. } => emitted += 1,
                Action::Halt(why) => panic!("unexpected halt during certification: {why:?}"),
                _ => {}
            }
        }
    }
    let qc = formed.expect("quorum must yield a CommitQC");
    let installed = kernel.core().committed_qc().expect("certified tip");
    assert_eq!(installed, &qc);
    trace.push(format!("qc {}", qc_packet(installed)));
    assert_eq!(
        (
            kernel.core().status().committed_height,
            kernel.core().status().applied_height
        ),
        (1, 0)
    );
    trace.push(tip(kernel));
    assert_eq!(emitted, 0);
    assert_eq!(kernel.core().status().footprint.pending_apply, 1);
    assert!(kernel.core().control_work_context().is_none());
    trace.push(format!("missing {emitted}"));
    qc
}

fn qc_packet(qc: &Qc) -> String {
    let packet = serve::frame(&WireMessage::Qc(qc.clone())).unwrap();
    assert_eq!(
        WireMessage::decode(&packet.bytes, packet.bytes.len()).unwrap(),
        WireMessage::Qc(qc.clone())
    );
    hex::encode(&packet.bytes[..])
}

/// Service real persistence operations and return explicit successful application-worker outcomes.
/// The prepare, append and publication operations themselves must originate in the node scheduler.
fn apply(
    kernel: &mut Kernel,
    vals: &Validators,
    body: &AvailableBody,
    qc: &Qc,
    budget: &AllocationBudget,
    trace: &mut Vec<String>,
) {
    let crypto = vals.crypto();
    let dir = tempfile::tempdir().unwrap();
    let records =
        FileRecordStore::open(dir.path().join("records"), dir.path().join("log")).unwrap();
    let bodies = FileBodyStore::open(
        &dir.path().join("bodies"),
        &INSTANCE,
        Arc::new(BlsCrypto::new()),
        BodyLimits::default(),
        budget.clone(),
    )
    .unwrap();
    let mut steps = Vec::new();
    for _ in 0..16 {
        for op in kernel.poll(0) {
            match op {
                Op::Persist { seq, write } => {
                    let result = persist::perform(&records, &bodies, &crypto, write);
                    assert!(result.is_ok());
                    kernel.complete(0, Completion::Persisted { seq, result });
                }
                Op::Exec(exec) => {
                    if let ExecOp::Prepare(job) | ExecOp::Append(job) | ExecOp::Commit(job) = &exec
                    {
                        assert_eq!((&job.block, &job.qc), (body, qc));
                    }
                    let done = match exec {
                        ExecOp::Discard { .. } => ExecDone::Discarded,
                        ExecOp::Prepare(job) => {
                            let local_result = Hash32([1; 32]);
                            steps.push("prepare");
                            trace.push(format!(
                                "prepare {} {} {}",
                                job.block.header().height,
                                hex(job.block.hash(&crypto)),
                                hex(local_result)
                            ));
                            ExecDone::Prepared(Ok(Some(local_result)))
                        }
                        ExecOp::Append(job) => {
                            steps.push("append");
                            trace.push(format!(
                                "append {} {}",
                                job.block.header().height,
                                hex(job.block.hash(&crypto))
                            ));
                            ExecDone::Appended {
                                durable: true,
                                deferred: None,
                            }
                        }
                        ExecOp::Commit(job) => {
                            steps.push("publish");
                            trace.push(format!(
                                "publish {} {}",
                                job.block.header().height,
                                hex(job.block.hash(&crypto))
                            ));
                            ExecDone::Committed(
                                Ok(Box::new(AppliedConfig::Continuation {
                                    after_next: ConfigSlot::Ready(vals.height_config()),
                                })),
                                None,
                            )
                        }
                        other => panic!("unexpected executor operation {other:?}"),
                    };
                    kernel.complete(0, Completion::Exec(done));
                }
                _ => {}
            }
        }
        if kernel.exec().applied() == qc.height {
            break;
        }
    }
    assert_eq!(steps, ["prepare", "append", "publish"]);
    assert_eq!(kernel.exec().applied(), 1);
    assert_eq!(kernel.core().status().applied_height, 0);
    let event = kernel
        .next_input(0)
        .expect("node must deliver BlockApplied");
    let Event::BlockApplied {
        height,
        block_hash,
        header,
        config:
            AppliedConfig::Continuation {
                after_next: ConfigSlot::Ready(config),
            },
    } = &event
    else {
        panic!("unexpected apply event: {event:?}")
    };
    assert_eq!(
        (height, block_hash, header.as_ref(), config),
        (
            &qc.height,
            &qc.block_hash,
            body.header(),
            &vals.height_config()
        )
    );
    assert_eq!(
        block_hash_preimage(header),
        block_hash_preimage(body.header())
    );
    trace.push(format!(
        "applied {height} {} {} {} {}",
        hex(*block_hash),
        hex(header.hash(&crypto)),
        config.epoch.id.epoch,
        hex(config.epoch.id.context)
    ));
    kernel.handle(0, event);
    assert_eq!(kernel.core().status().applied_height, qc.height);
    let (next, _) = kernel
        .core()
        .control_work_context()
        .expect("accepted applied parent");
    assert_eq!(
        (
            next.height,
            next.parent_hash,
            next.parent_result,
            next.epoch
        ),
        (qc.height + 1, qc.block_hash, qc.result, TEST_EPOCH.id)
    );
    trace.push(format!(
        "parent {} {} {} {} {}",
        next.height,
        hex(next.parent_hash),
        hex(next.parent_result),
        next.epoch.epoch,
        hex(next.epoch.context)
    ));
    trace.push(tip(kernel));
}

fn replay_case(vals: &Validators, parent_result: Hash32, trace: &mut Vec<String>) {
    let crypto = vals.crypto();
    let budget = AllocationBudget::new(1 << 28);
    let body = make_body(vals, parent_result, &budget);
    let record = SafetyRecord::fresh(
        INSTANCE,
        TEST_EPOCH.id,
        vals.local.public_key().clone(),
        0,
        None,
    );
    let mut kernel = start(
        vals,
        RecordState::Present(record.encode(&crypto).unwrap()),
        0,
        budget.clone(),
    );
    let startup = kernel.next_input(0).unwrap();
    assert_eq!(startup, Event::Tick);
    kernel.handle(0, startup);
    let good = parent_result == Hash32([0xa1; 32]);
    trace.push(format!(
        "case {}",
        if good { "good" } else { "wrongParent" }
    ));
    let proxy_key = kernel.core().status().proxy_tail.expect("current proxy");
    assert_eq!(&proxy_key, vals.local.public_key());
    trace.push(format!(
        "committee {} {} {}",
        vals.committee.n(),
        vals.committee.q(),
        vals.committee.index_of(&proxy_key).unwrap()
    ));
    let (genesis, _) = kernel
        .core()
        .control_work_context()
        .expect("genesis parent");
    trace.push(format!(
        "genesis {} {} {}",
        kernel.core().status().committed_height,
        hex(genesis.parent_hash),
        hex(genesis.parent_result)
    ));
    let qc = certify(&mut kernel, vals, body.hash(&crypto), trace);
    let preimage = block_hash_preimage(body.header());
    assert_eq!(crypto.hash(&preimage), qc.block_hash);
    trace.push(format!(
        "body {} {} {} {} {}",
        body.header().height,
        hex(body.hash(&crypto)),
        hex(body.header().parent_hash),
        hex(body.header().parent_result),
        hex::encode(preimage)
    ));
    let actions = kernel.handle_observed(
        0,
        Event::BodyAvailable {
            block: body.clone(),
        },
    );
    let commits: Vec<_> = actions
        .iter()
        .filter_map(|action| match action {
            Action::CommitBlock { block, commit_qc } => Some((block, commit_qc)),
            _ => None,
        })
        .collect();
    if good {
        assert_eq!(commits, vec![(&body, &qc)]);
        assert_eq!(kernel.core().status().footprint.pending_apply, 0);
        let (block, emitted) = commits[0];
        trace.push(format!(
            "emit {} {} {}",
            block.header().height,
            hex(block.hash(&crypto)),
            qc_packet(emitted)
        ));
        apply(&mut kernel, vals, &body, &qc, &budget, trace);
    } else {
        assert!(commits.is_empty());
        assert!(
            actions
                .iter()
                .any(|a| matches!(a, Action::Halt(HaltReason::SafetyRecordInconsistent)))
        );
        assert_eq!(
            kernel.core().status().halted,
            Some(HaltReason::SafetyRecordInconsistent)
        );
        assert_eq!(kernel.core().status().applied_height, 0);
        trace.push("halt inconsistent".into());
        trace.push(tip(&kernel));
    }
}

#[test]
fn formed_commit_waits_for_parent_bound_body_and_application() {
    let mut vals = Validators::new(7);
    let proxy = Topology::compute(
        &vals.crypto(),
        &INSTANCE,
        &TEST_EPOCH,
        &vals.committee,
        1,
        0,
        128,
        &[],
    )
    .round(0)
    .proxy_tail();
    vals.local = Arc::clone(vals.signer(proxy));
    let mut trace = Vec::new();
    for parent in [0xa1, 0xa2] {
        replay_case(&vals, Hash32([parent; 32]), &mut trace);
    }
    if let Some(path) = std::env::var_os("SUMERAGI_LEAN_APPLY_TRACE") {
        std::fs::write(path, trace.join("\n") + "\n").unwrap();
    }
}
