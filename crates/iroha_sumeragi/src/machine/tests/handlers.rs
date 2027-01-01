//! Tests of individual handler branches (§6.1–§6.13).

use super::*;

#[test]
fn smoke_voter_prepares_and_commits() {
    let mut h = H::new(4, pick::set_a(0));
    let block = h.block(0, b"tx");
    let p = h.proposal(0, &block, None);
    let leader = h.leader(0);
    let out = h.deliver(leader, WireMessage::Proposal(Box::new(p)));
    assert_eq!(executes(&out).len(), 1, "{out:#?}");
    let out = h.exec_all();
    let prepares = votes_of(&out, VoteKind::Prepare);
    assert_eq!(prepares.len(), 1, "{out:#?}");
    // The record precedes the vote.
    let persist = out
        .iter()
        .position(|a| matches!(a, Action::PersistSafety(_)))
        .unwrap();
    let send = out
        .iter()
        .position(|a| matches!(a, Action::Send { .. }))
        .unwrap();
    assert!(persist < send);
    let pqc = h.qc_q(VoteKind::Prepare, 0, &block);
    let out = h.deliver(h.proxy_tail(0), WireMessage::Qc(pqc));
    assert_eq!(votes_of(&out, VoteKind::Commit).len(), 1, "{out:#?}");
    let cqc = h.qc_q(VoteKind::Commit, 0, &block);
    let out = h.deliver(h.proxy_tail(0), WireMessage::Qc(cqc));
    assert!(
        out.iter().any(|a| matches!(a, Action::CommitBlock { .. })),
        "{out:#?}"
    );
    assert!(
        h.core.tip.exec_ok,
        "executed with exactly the certified result"
    );
    assert_eq!(h.core.height, 2);
    assert_eq!(h.core.tip.height, 1);
}

#[test]
fn smoke_leader_proposes_after_pace() {
    let mut h = H::new(4, pick::leader(0));
    let out = h.run_until(999);
    assert!(
        !out.iter().any(|a| matches!(a, Action::BuildPayload { .. })),
        "{out:#?}"
    );
    let out = h.run_until(1_000);
    assert!(
        out.iter().any(|a| matches!(
            a,
            Action::BuildPayload {
                height: 1,
                view: 0,
                ..
            }
        )),
        "{out:#?}"
    );
    let out = h.built(b"abc");
    let ps = proposals(&out);
    assert_eq!(ps.len(), 1, "{out:#?}");
    assert_eq!(
        h.bodies[&ps[0].block_hash(&h.v.crypto)]
            .payload()
            .as_slice(),
        &b"abc"[..]
    );
    assert_eq!(executes(&out).len(), 1);
}

/// A timeout can leave the actual worker building. Only the new request may supply
/// the payload, but pacing charges from the first request after the idle gap.
#[test]
fn pace_excludes_empty_wait_and_keeps_work_across_a_build_deadline() {
    let mut h = H::new(4, pick::leader(0));
    h.run_until(1_000);
    h.built(b"");
    assert_eq!(h.core.pm.build_started, None);
    let idle_deadline = h.core.view_deadline();
    h.run_until(2_000);
    h.payload_ready();
    let expired = h.last_build.unwrap();
    assert_eq!(h.core.pm.build_started, Some(2_000));
    h.run_until(2_250);
    let late = h.built(b"late");
    assert!(proposals(&late).is_empty());
    assert!(h.core.proposal.is_none());
    h.payload_ready();
    assert_ne!(h.last_build, Some(expired));
    assert_eq!(h.core.view_deadline(), idle_deadline);
    assert_eq!(h.core.pm.build_started, Some(2_000));
    assert_eq!(proposals(&h.built(b"current")).len(), 1);
}

/// §9.1: the clock floor moves only a build that is still scheduled, and no view timer. Once
/// requested, only the start of the measured work moves: past the parent's application and
/// past every wait for the floor.
#[test]
fn a_clock_floor_moves_only_a_scheduled_build() {
    let mut h = H::new(4, pick::leader(0));
    let view_deadline = h.core.view_deadline();
    h.core.aim_proposal(0, 2, 400);
    assert_eq!(h.core.build_deadline(), Some(1_000), "another height");
    h.core.aim_proposal(0, 1, 700);
    assert_eq!(h.core.build_deadline(), Some(0), "nothing observed yet");
    h.core.pm.begin_build(0, 0);
    h.core.pm.record_leader_commit(100, 300, 1_000);
    h.core.aim_proposal(0, 1, 700);
    assert_eq!(h.core.build_deadline(), Some(700 - 131));
    assert_eq!(h.core.view_deadline(), view_deadline);
    h.run_until(568);
    assert_eq!(h.last_build, None);
    h.run_until(569);
    let request = h.last_build.expect("the aimed build is requested");
    let deadline = h.core.build_deadline();
    h.core.aim_proposal(580, 1, 900);
    assert_eq!(h.core.build_deadline(), deadline);
    assert_eq!(h.core.pm.build_started, Some(580));
    h.core.exclude_build_wait(2, 50);
    assert_eq!(h.core.pm.build_started, Some(580), "another height");
    h.core.exclude_build_wait(1, 50);
    h.now = 700;
    let sent = proposals(&h.built(b"work"));
    assert_eq!((sent.len(), h.last_build), (1, Some(request)));
    let block = h.bodies[&sent[0].block_hash(&h.v.crypto)].clone();
    h.now = 900;
    let commit = h.qc_q(VoteKind::Commit, 0, &block);
    qc_msg(&mut h, commit);
    assert_eq!(h.core.tip.height, 1);
    // Turns of 70 ms + 200 ms and 100 ms + 200 ms; 200 ms stand in for the missing third.
    assert_eq!(h.core.pm.lead(1_000), 100 + 31);
    assert_eq!(h.core.pm.pace(1_000), 1_000 - 270);
}

/// §6.10: an idle leader still wakes at once for new work, whatever floor is known.
#[test]
fn a_clock_floor_never_holds_back_an_idle_wakeup() {
    let mut h = H::new(4, pick::leader(0));
    h.run_until(1_000);
    h.built(b"");
    let (idle, retry) = (h.last_build, h.core.build_deadline());
    h.core.aim_proposal(1_000, 1, 1_900);
    assert_eq!(h.core.build_deadline(), retry);
    h.run_until(1_050);
    assert_eq!(h.last_build, idle);
    h.payload_ready();
    assert_ne!(h.last_build, idle);
}

use crate::{
    api::ConfigError,
    message::{PayloadRequest, Status, SyncRequest, SyncResponse},
};

fn prop(h: &mut H, view: u64, block: &AvailableBody, justify: Option<TimeoutCert>) -> Vec<Action> {
    let p = h.proposal(view, block, justify);
    h.deliver(h.leader(view), WireMessage::Proposal(Box::new(p)))
}

fn qc_msg(h: &mut H, qc: Qc) -> Vec<Action> {
    let from = h.others(1, &[])[0];
    h.deliver(from, WireMessage::Qc(qc))
}

/// A follower can time the held proposal only if that exact block commits. A delayed
/// first sample stays capped even when a later height has a longer cadence.
#[test]
fn pacing_fallback_requires_the_committed_hash_and_caps_local_elapsed_time() {
    for (twin, delay, expected) in [
        (true, 300, 2_000),
        (false, 300, 1_700),
        (false, 1_250, 1_000),
    ] {
        let mut h = H::new(4, pick::set_b(0));
        let held = h.block(0, b"A");
        let other = h.block(0, b"B");
        prop(&mut h, 0, &held, None);
        h.exec_all();
        assert_eq!(h.core.t_prop, Some(h.now));
        h.now += delay;
        let commit = h.qc_q(VoteKind::Commit, 0, if twin { &other } else { &held });
        qc_msg(&mut h, commit);
        assert_eq!(h.core.tip.height, 1);
        assert_eq!(h.core.pm.pace(2_000), expected);
    }
}

fn status_to(actions: &[Action]) -> Vec<Vec<PublicKey>> {
    sent(actions)
        .into_iter()
        .filter(|(_, m)| matches!(m, WireMessage::Status(_)))
        .map(|(to, _)| to)
        .collect()
}

fn empty_status(height: u64, view: u64) -> Status {
    Status {
        instance: I,
        height,
        view,
        ..Status::default()
    }
}

// ---- §6.1 intake ------------------------------------------------------------------------------

#[test]
fn intake_drops_other_instances_and_oversized_structures() {
    let mut h = H::new(4, pick::set_a(0));
    let b = h.block(0, b"B");
    let mut p = h.proposal(0, &b, None);
    p.proposal.instance = Hash32([0x22; 32]);
    let out = h.deliver(h.leader(0), WireMessage::Proposal(Box::new(p)));
    assert!(out.is_empty());
    let mut p = h.proposal(0, &b, None);
    p.proposal.header.skipped_leaders = vec![h.key_at(0); crate::types::MAX_COMMITTEE_SIZE + 1];
    let out = h.deliver(h.leader(0), WireMessage::Proposal(Box::new(p)));
    assert!(out.is_empty());
}

#[test]
fn intake_rule3_status_reply_to_members_behind() {
    let mut h = H::new(4, pick::set_a(0));
    let old = h.block(0, b"old");
    h.commit_heights(1);
    let behind = h.others(1, &[])[0];
    let vote = h.v.vote(
        VoteKind::Prepare,
        behind,
        &I,
        1,
        0,
        &h.bh(&old),
        &result_of(&old),
    );
    let out = h.deliver(behind, WireMessage::Vote(vote.clone()));
    assert_eq!(status_to(&out), vec![vec![h.key_at(behind)]]);
    let out = h.deliver(behind, WireMessage::Vote(vote.clone()));
    assert!(status_to(&out).is_empty(), "rate-limited per peer");
    h.now += h.local.rebroadcast_interval;
    let out = h.deliver(behind, WireMessage::Vote(vote.clone()));
    assert_eq!(status_to(&out).len(), 1);
    // Not from a non-member.
    let stranger = PublicKey::new(vec![0x77; 32]).unwrap();
    let out = h.deliver_key(stranger, WireMessage::Vote(vote));
    assert!(out.is_empty());
}

#[test]
fn intake_rule4_next_height_messages() {
    let mut h = H::new(4, pick::set_a(0));
    let ahead = h.others(1, &[])[0];
    let mut vote = h.vote(VoteKind::Prepare, ahead, 0, &h.block(0, b"x"));
    vote.height = 2;
    let out = h.deliver(ahead, WireMessage::Vote(vote));
    assert_eq!(status_to(&out), vec![vec![h.key_at(ahead)]]);
    // A far-height CommitQC from a member is a sync hint even if unverifiable (config unknown).
    let mut qc = h.qc_q(VoteKind::Commit, 0, &h.block(0, b"x"));
    qc.height = 9;
    let stranger = PublicKey::new(vec![0x77; 32]).unwrap();
    let out = h.deliver_key(stranger, WireMessage::Qc(qc.clone()));
    assert!(
        sent(&out).is_empty(),
        "hints are accepted only from members"
    );
    let out = h.deliver(ahead, WireMessage::Qc(qc));
    assert!(sent(&out).iter().any(
        |(to, m)| matches!(m, WireMessage::SyncRequest(r) if r.from_height == 1)
            && *to == vec![h.key_at(ahead)]
    ));
    assert_eq!(h.core.sync.target(), 9);
}

#[test]
fn awaiting_configuration_freezes_the_round() {
    let mut h = H::new(4, pick::set_b(0));
    h.auto_apply = false;
    let b1 = h.commit_with(0, b"1");
    h.commit_with(0, b"2");
    assert!(h.core.awaiting, "C_3 is unknown until BlockApplied(1)");
    assert_eq!((h.height(), h.core.tip.height), (2, 2));
    assert_eq!(
        h.core.next_wakeup(),
        h.core.next_wakeup().min(h.now + 5_000)
    );
    let status = h.core.status_message();
    assert_eq!((status.height, status.view), (3, 0));
    assert_eq!(status.committed_qc, h.core.tip.commit_qc);
    // A proposal for height 3 cannot be verified yet and is dropped.
    let b3 = h.block_at(3, (h.core.tip.block_hash, h.core.tip.result), 0, b"3");
    let p = h.v.proposal(
        0,
        &I,
        3,
        0,
        b3.header().clone(),
        None,
        h.core.tip.commit_qc.clone(),
    );
    let out = h.deliver(
        0,
        WireMessage::Proposal(Box::new(ProposalMessage {
            proposal: p,
            availability: b3.availability().clone(),
        })),
    );
    assert!(executes(&out).is_empty());
    // No round timers fire while awaiting.
    let out = h.run_until(h.now + 20_000);
    assert!(timeouts(&out).is_empty() && votes(&out).is_empty());
    let event = h.applied_event(&b1);
    let out = h.fire(event);
    assert!(!h.core.awaiting);
    assert_eq!(h.height(), 3);
    assert!(halts(&out).is_empty());
}

// ---- §6.11 Status ------------------------------------------------------------------------------

#[test]
fn status_certificates_and_rate_limit() {
    let mut h = H::new(4, pick::set_b(0));
    let peer = h.others(1, &[])[0];
    let tc = h.tc_q(2);
    let b = h.block(0, b"B");
    let pqc = h.qc_q(VoteKind::Prepare, 1, &b);
    let status = Status {
        high_tc: Some(tc),
        high_pqc: Some(pqc.clone()),
        proposal_hash: Some(h.bh(&b)),
        ..empty_status(1, 3)
    };
    h.deliver(peer, WireMessage::Status(Box::new(status.clone())));
    assert_eq!(h.core.view, 3, "TC(2) from a Status advances the view");
    assert_eq!(h.core.high_pqc, Some(pqc));
    assert_eq!(h.core.peers.get(&h.key_at(peer)).map(|p| p.view), Some(3));
    // A second Status within rebroadcast_interval / 2 is ignored.
    let later = empty_status(1, 5);
    h.deliver(peer, WireMessage::Status(Box::new(later.clone())));
    assert_eq!(h.core.peers.get(&h.key_at(peer)).map(|p| p.view), Some(3));
    h.now += h.local.rebroadcast_interval / 2;
    h.deliver(peer, WireMessage::Status(Box::new(later)));
    assert_eq!(h.core.peers.get(&h.key_at(peer)).map(|p| p.view), Some(5));
}

#[test]
fn status_from_a_member_behind_is_answered_and_sources_wants() {
    // A set-A member of `(2, 0)` that does not lead it: the proposal below is signed by that
    // round's leader, and one signed with this node's key that it never made would be an
    // uncovered own signature (SR46, §12.5).
    let mut h = H::new(4, pick::at(2, 0, 1));
    h.auto_fetch = false;
    h.commit_heights(1);
    let peer = h.others(1, &[])[0];
    let out = h.deliver(peer, WireMessage::Status(Box::new(empty_status(1, 0))));
    assert_eq!(status_to(&out), vec![vec![h.key_at(peer)]]);
    // A peer reporting a wanted proposal hash becomes a fetch source.
    let b = h.block(0, b"B");
    let p = h.proposal(0, &b, None);
    h.withheld_rows.insert(h.bh(&b));
    h.deliver(h.leader(0), WireMessage::Proposal(Box::new(p)));
    let reporter = h.others(3, &[h.leader(0)])[0];
    h.now += h.local.rebroadcast_interval;
    let status = Status {
        proposal_hash: Some(h.bh(&b)),
        ..empty_status(2, 0)
    };
    h.deliver(reporter, WireMessage::Status(Box::new(status)));
    let want = h.core.wants.get(&h.bh(&b)).expect("wanted");
    assert!(want.sources.contains(&h.key_at(reporter)));
}

// ---- §6.4 votes --------------------------------------------------------------------------------

#[test]
fn votes_window_equivocation_and_formation_broadcast() {
    let mut h = H::new(4, pick::proxy_tail(0));
    let b = h.block(0, b"B");
    let o = h.others(3, &[]);
    // Outside {view − 1, view, view + 1}: dropped.
    let far = h.vote(VoteKind::Prepare, o[0], 2, &b);
    h.deliver(o[0], WireMessage::Vote(far));
    assert_eq!(h.core.votes.len(), 0);
    let next = h.vote(VoteKind::Prepare, o[0], 1, &b);
    h.deliver(o[0], WireMessage::Vote(next));
    assert_eq!(h.core.votes.len(), 1);
    // Equivocation: evidence once.
    let v1 = h.vote(VoteKind::Prepare, o[1], 0, &b);
    let v2 = h.vote(VoteKind::Prepare, o[1], 0, &h.block(0, b"B2"));
    h.deliver(o[1], WireMessage::Vote(v1));
    let out = h.deliver(o[1], WireMessage::Vote(v2.clone()));
    assert!(matches!(
        evidence(&out)[..],
        [Evidence::VoteEquivocation(..)]
    ));
    let out = h.deliver(o[1], WireMessage::Vote(v2));
    assert!(evidence(&out).is_empty(), "evidence once per key");
    // P forms the PrepareQC from q matching votes and broadcasts it, set A first.
    let v3 = h.vote(VoteKind::Prepare, o[2], 0, &b);
    let v0 = h.vote(VoteKind::Prepare, o[0], 0, &b);
    h.deliver(o[2], WireMessage::Vote(v3));
    let out = h.deliver(o[0], WireMessage::Vote(v0));
    let formed = sent(&out)
        .into_iter()
        .find(|(_, m)| matches!(m, WireMessage::Qc(q) if q.kind == VoteKind::Prepare))
        .expect("PrepareQC broadcast");
    let expected: Vec<PublicKey> = h
        .round(0)
        .order()
        .iter()
        .filter(|i| **i != h.my_idx())
        .map(|i| h.key_at(*i))
        .collect();
    assert_eq!(formed.0, expected);
    assert_eq!(h.core.high_pqc.as_ref().map(|q| q.view), Some(0));
    // P (set A) Commits on it.
    assert_eq!(
        votes_of(&out, VoteKind::Commit).len(),
        0,
        "local delivery to itself"
    );
    assert!(h.core.mine.commit.is_some());
}

#[test]
fn pqc_with_set_b_signer_raises_stage_1() {
    for with_b in [false, true] {
        let mut h = H::new(4, pick::set_a(0));
        let b = h.block(0, b"B");
        let r = h.round(0);
        let mut signers: Vec<ValidatorIndex> = r.set_a().to_vec();
        if with_b {
            signers.retain(|m| *m != h.my_idx());
            signers.push(r.set_b()[0]);
        }
        let qc = h.qc(VoteKind::Prepare, 0, &b, &signers);
        qc_msg(&mut h, qc);
        assert_eq!(h.core.stage, u8::from(with_b));
    }
}

// ---- §6.6–§6.7, §6.12 timeouts and view changes -------------------------------------------------

#[test]
fn timeout_equivocation_and_tc_unicast_to_next_leader() {
    let mut h = H::new(4, pick::set_b(0));
    let o = h.others(1, &[h.leader(1)])[0];
    let b = h.block(0, b"B");
    let t1 = h.timeout(o, 0, None);
    let t2 = h.timeout(o, 0, Some(h.qc_q(VoteKind::Prepare, 0, &b)));
    h.deliver(o, WireMessage::Timeout(Box::new(t1)));
    let out = h.deliver(o, WireMessage::Timeout(Box::new(t2)));
    assert!(matches!(
        evidence(&out)[..],
        [Evidence::TimeoutEquivocation(..)]
    ));
    // A TC from the wire: unicast to L(h, view + 1) (not this node).
    let tc = h.tc_q(0);
    let out = h.deliver(o, WireMessage::Tc(Box::new(tc.clone())));
    let unicast: Vec<_> = sent(&out)
        .into_iter()
        .filter(|(_, m)| matches!(m, WireMessage::Tc(_)))
        .collect();
    assert_eq!(unicast.len(), 1);
    assert_eq!(unicast[0].0, vec![h.key_at(h.leader(1))]);
    // The same TC again is a cheap reject.
    let out = h.deliver(o, WireMessage::Tc(Box::new(tc)));
    assert!(out.is_empty());
}

/// §6.7 rule 3 (revision 4, Appendix C #37): a TC's `high_pqc` only updates the lock and the
/// want (§6.5 2a, 2c); `q` members timed out of the view, so no Commit forms there.
#[test]
fn det_r4_tc_high_pqc_locks_only() {
    let mut h = H::new(4, pick::set_a(0));
    let b = h.block(0, b"B");
    let pqc = h.qc_q(VoteKind::Prepare, 0, &b);
    let o = h.others(3, &[]);
    let tc = h.tc(0, &[(o[0], Some(pqc.clone())), (o[1], None), (o[2], None)]);
    let out = h.deliver(o[0], WireMessage::Tc(Box::new(tc)));
    assert!(votes(&out).is_empty(), "no Commit from a TC's high_pqc");
    assert_eq!(h.core.high_pqc, Some(pqc));
    assert_eq!(h.core.view, 1);
    assert!(
        h.core.wants.contains_key(&h.bh(&b)),
        "the locked body is wanted"
    );
}

/// §6.7: no view follows `u64::MAX`, so a TC of that view is dropped whole: `high_tc` and the
/// lock stay as they were and the lock never rises above the view (as in Makoto `round_core`).
#[test]
fn tc_of_the_last_view_is_dropped_whole() {
    let mut h = H::new(4, pick::set_a(0));
    let b = h.block(u64::MAX, b"B");
    let pqc = h.qc_q(VoteKind::Prepare, u64::MAX, &b);
    let o = h.others(3, &[]);
    let tc = h.tc(u64::MAX, &[(o[0], Some(pqc)), (o[1], None), (o[2], None)]);
    let out = h.deliver(o[0], WireMessage::Tc(Box::new(tc)));
    assert!(votes(&out).is_empty());
    assert_eq!(h.core.high_pqc, None, "no lock from a TC of the last view");
    assert!(h.core.high_tc.is_none());
    assert_eq!(h.core.view, 0);
}

#[test]
fn view_change_keeps_the_locked_execution() {
    let mut h = H::new(4, pick::set_b(0));
    let b = h.block(0, b"B");
    prop(&mut h, 0, &b, None);
    let qc = h.qc_q(VoteKind::Prepare, 0, &b);
    qc_msg(&mut h, qc);
    let tc = h.tc_q(0);
    let out = h.deliver(h.others(1, &[])[0], WireMessage::Tc(Box::new(tc)));
    assert!(
        out.iter()
            .any(|a| matches!(a, Action::DiscardExecution { keep, .. } if *keep == vec![h.bh(&b)]))
    );
    assert!(h.core.exec.contains_key(&h.bh(&b)));
    assert!(h.core.blocks.contains_key(&h.bh(&b)));
}

// ---- §6.3 execution ------------------------------------------------------------------------------

#[test]
fn execution_retries_back_off_and_cancelled_is_retried() {
    // A long view timeout so that the retries finish within the view.
    let local = LocalParams {
        t_base: 20_000,
        ..LocalParams::default()
    };
    let mut h = H::with(4, local, ChainParams::default(), pick::set_a(0));
    let b = h.block(0, b"B");
    prop(&mut h, 0, &b, None);
    let bh = h.bh(&b);
    let mut delays = Vec::new();
    for _ in 0..5 {
        let out = h.exec(bh, ExecOutcome::Failed("io".into()));
        assert_eq!(faults(&out), vec![LocalFault::ExecutorFailed { height: 1 }]);
        let start = h.now;
        let wake = h
            .core
            .deadlines()
            .into_iter()
            .find_map(|(name, at)| (name == "exec").then_some(at).flatten())
            .expect("an execution retry is scheduled");
        h.run_until(wake);
        assert_eq!(h.pending_exec.len(), 1);
        delays.push(wake - start);
    }
    assert_eq!(
        delays,
        vec![100, 200, 400, 500, 500],
        "doubling, capped at rebroadcast_interval"
    );
    let out = h.exec(bh, ExecOutcome::Cancelled);
    assert!(
        faults(&out).is_empty(),
        "a Cancelled answer is retried without a fault"
    );
    h.run_until(h.now + 500);
    let (_, req, _) = h.pending_exec[0].clone();
    // Unknown or stale answers are ignored.
    let out = h.fire(Event::Executed {
        block_hash: bh,
        req: req + 100,
        outcome: ExecOutcome::Invalid,
    });
    assert!(out.is_empty());
    h.exec_all();
    assert_eq!(votes_of(&h.all, VoteKind::Prepare).len(), 1);
}

/// Resource contract (`specs/zk_resource_contract.json`, class `local_defer`): an executor
/// that lacks a local resource defers. The validator signs no Prepare vote and no timeout
/// vote, rejects no payload and reports no evidence; the same block is then executed and
/// voted. Only a deterministic invalid outcome rejects, and validators at different committee
/// positions with different node-local settings reach the same verdict on the same block.
#[test]
fn local_resource_failure_defers_without_vote_and_invalid_rejects_deterministically() {
    fn start(position: impl Fn(&Topology) -> ValidatorIndex, t_base: u64) -> (H, Hash32) {
        // A long view timeout so that the retries finish within the view.
        let local = LocalParams {
            t_base,
            ..LocalParams::default()
        };
        let mut h = H::with(4, local, ChainParams::default(), position);
        let b = h.block(0, b"B");
        prop(&mut h, 0, &b, None);
        let bh = h.bh(&b);
        (h, bh)
    }
    let rejected = |actions: &[Action]| {
        actions
            .iter()
            .filter(|a| matches!(a, Action::PayloadRejected { .. }))
            .count()
    };
    // Deferred: a local fault, a scheduled retry and nothing signed.
    let (mut h, bh) = start(pick::set_a(0), 20_000);
    for _ in 0..3 {
        let out = h.exec(bh, ExecOutcome::Failed("execution pool exhausted".into()));
        assert_eq!(faults(&out), vec![LocalFault::ExecutorFailed { height: 1 }]);
        assert!(votes_of(&out, VoteKind::Prepare).is_empty());
        assert!(timeouts(&out).is_empty() && evidence(&out).is_empty());
        assert_eq!(rejected(&out), 0);
        assert!(h.my_sigs(crate::preimage::KIND_PREPARE, 1, 0).is_empty());
        assert!(h.my_sigs(crate::preimage::KIND_TIMEOUT, 1, 0).is_empty());
        let wake = h
            .core
            .deadlines()
            .into_iter()
            .find_map(|(name, at)| (name == "exec").then_some(at).flatten())
            .expect("the deferred execution is retried");
        h.run_until(wake);
        assert_eq!(h.pending_exec.len(), 1, "the same block is executed again");
    }
    // The resource returns: the unchanged block is executed and voted.
    h.exec_all();
    assert_eq!(h.my_sigs(crate::preimage::KIND_PREPARE, 1, 0).len(), 1);
    assert_eq!(rejected(&h.all), 0);
    assert!(h.my_sigs(crate::preimage::KIND_TIMEOUT, 1, 0).is_empty());

    // Invalid: one rejection and one timeout vote, no Prepare vote and no local fault. The
    // verdict is taken on three different validators of the committee, each with its own
    // node-local view timeout: local position and local settings change nothing.
    let verdict = |position: &dyn Fn(&Topology) -> ValidatorIndex, t_base: u64| {
        let (mut h, bh) = start(position, t_base);
        let me = h.me;
        let out = h.exec(bh, ExecOutcome::Invalid);
        (
            me,
            (
                rejected(&out),
                timeouts(&out).len(),
                votes_of(&out, VoteKind::Prepare).len(),
                faults(&out),
                h.my_sigs(crate::preimage::KIND_PREPARE, 1, 0).len(),
            ),
        )
    };
    let (first, first_verdict) = verdict(&pick::set_a(0), 20_000);
    let (second, second_verdict) = verdict(&pick::proxy_tail(0), 35_000);
    let (third, third_verdict) = verdict(&pick::set_b(0), 50_000);
    assert!(
        first != second && second != third && first != third,
        "three different validators"
    );
    assert_eq!(first_verdict, (1, 1, 0, Vec::new(), 0));
    assert_eq!(second_verdict, first_verdict, "the proxy tail agrees");
    assert_eq!(third_verdict, first_verdict, "a set-B validator agrees");
}

#[test]
fn bodies_only_when_wanted() {
    let mut h = H::new(4, pick::set_a(0));
    let b = h.block(0, b"B");
    let out = h.fire(Event::BodyAvailable { block: b.clone() });
    assert!(out.is_empty());
    let out = h.deliver(
        h.others(1, &[])[0],
        WireMessage::PayloadManifest(manifest(&b)),
    );
    assert!(out.is_empty());
    assert!(h.core.blocks.is_empty());
}

// ---- §6.10 work-driven proposing ----------------------------------------------------------------

#[test]
fn idle_payload_wait_and_payload_ready() {
    let mut h = H::new(4, pick::leader(0));
    h.run_until(1_000);
    let first = h.last_build.expect("the view-0 build");
    let out = h.built(b"");
    assert!(
        proposals(&out).is_empty(),
        "an empty payload waits for the idle interval"
    );
    let out = h.run_until(2_000);
    assert!(!out.iter().any(|a| matches!(a, Action::BuildPayload { .. })));
    // A PayloadReady for another request changes nothing.
    let out = h.fire(Event::PayloadReady { req: first + 100 });
    assert!(out.is_empty());
    let out = h.payload_ready();
    assert!(out.iter().any(|a| matches!(a, Action::BuildPayload { .. })));
    let second = h.last_build.unwrap();
    assert_ne!(second, first, "a new request id");
    // A stale answer to the first request is ignored.
    let out = h.fire(Event::PayloadBuilt {
        req: first,
        payload: h.payload(b"stale"),
    });
    assert!(proposals(&out).is_empty());
    let out = h.built(b"tx");
    assert_eq!(
        h.bodies[&proposals(&out)[0].block_hash(&h.v.crypto)]
            .payload()
            .as_slice(),
        &b"tx"[..]
    );

    // Empty answers and build deadlines never manufacture a block.
    let mut h = H::new(4, pick::leader(0));
    let out = h.run_until(20_000);
    assert!(proposals(&out).is_empty());
    assert_eq!(h.core.tip.height, 0);
}

#[test]
fn oversized_payload_waits_for_bounded_rebuild() {
    let params = ChainParams {
        max_block_bytes: 8,
        ..ChainParams::default()
    };
    let local = LocalParams {
        sync_max_bytes: crate::pacemaker::FRAME_OVERHEAD + params.max_block_bytes,
        ..LocalParams::default()
    };
    let mut h = H::with(4, local, params, pick::leader(0));
    h.run_until(1_000);
    h.built(&[1; 9]);
    let out = h.run_until(h.params.payload_retry_interval + h.local.build_timeout);
    assert!(proposals(&out).is_empty());
    assert_eq!(h.core.tip.height, 0);
}

/// Proposer stage of the resource contract (`specs/zk_resource_contract.json`,
/// `block.max_block_bytes`): the committed payload limit is inclusive for the leader, as it
/// is for the follower's signed-header check.
#[test]
fn payload_at_the_committed_limit_is_proposed_and_one_byte_over_is_not() {
    let params = ChainParams {
        max_block_bytes: 8,
        ..ChainParams::default()
    };
    let local = LocalParams {
        sync_max_bytes: crate::pacemaker::FRAME_OVERHEAD + params.max_block_bytes,
        ..LocalParams::default()
    };
    let mut h = H::with(4, local, params, pick::leader(0));
    h.run_until(1_000);
    let out = h.built(&[1; 8]);
    let proposed = proposals(&out);
    assert_eq!(
        proposed.len(),
        1,
        "a payload of exactly the limit is proposed"
    );
    assert_eq!(proposed[0].header.payload_len, 8);

    let mut h = H::with(4, local, params, pick::leader(0));
    h.run_until(1_000);
    let out = h.built(&[1; 9]);
    assert!(
        proposals(&out).is_empty(),
        "one byte over is never proposed"
    );
}

#[test]
fn det_r4_payload_ready_moves_no_timer() {
    // A non-leader's queue never moves its view timer (§9.1): the view-0 deadline stays at
    // t_enter + P(0) + T.
    let mut h = H::new(4, pick::set_b(0));
    let before = h.core.view_deadline();
    h.now = 100;
    h.fire(Event::PayloadReady { req: 0 });
    let expected = h.params.payload_retry_interval + h.local.build_timeout + h.local.t_base;
    assert_eq!(before, Some(expected));
    assert_eq!(h.core.view_deadline(), Some(expected));
}

#[test]
fn leader_repushes_to_members_lacking_the_proposal() {
    let mut h = H::new(4, pick::leader(0));
    h.run_until(1_000);
    h.built(b"tx");
    let lagging = h.others(1, &[])[0];
    h.now += h.local.rebroadcast_interval + 1;
    h.deliver(lagging, WireMessage::Status(Box::new(empty_status(1, 0))));
    let out = h.run_until(h.now + h.local.rebroadcast_interval);
    let pushed: Vec<_> = sent(&out)
        .into_iter()
        .filter(|(_, m)| matches!(m, WireMessage::Proposal(_)))
        .collect();
    assert_eq!(pushed.len(), 1);
    assert_eq!(pushed[0].0, vec![h.key_at(lagging)]);
    let out = h.run_until(h.now + 3 * h.local.rebroadcast_interval);
    assert!(proposals(&out).is_empty(), "once per member per view");
}

#[test]
fn boundary_proposals_use_only_the_applied_committee() {
    let mut h = H::new(5, |_| 0);
    let keys: Vec<PublicKey> = (0..5).map(|i| h.v.key(i)).collect();
    h.committees
        .insert(0, Committee::new(keys[..4].to_vec()).unwrap());
    h.committees
        .insert(2, Committee::new(keys[1..].to_vec()).unwrap());
    h.restart();
    // Force this node to lead by entering views until it is the leader.
    let mut view = 0;
    while h.leader(view) != h.my_idx() {
        view += 1;
    }
    if view > 0 {
        h.enter_view(view);
    } else {
        h.run_until(h.now + h.params.block_time);
    }
    h.built(b"committee transition transaction");
    let broadcast = sent(&h.all)
        .into_iter()
        .find(|(_, m)| matches!(m, WireMessage::Proposal(_)))
        .expect("proposal");
    assert!(
        h.core.config(2).is_none(),
        "successor authority awaits the applied boundary"
    );
    assert!(
        !broadcast.0.contains(&keys[4]),
        "an unapplied successor cannot become an authenticated proposal recipient"
    );
    h.commit_with(view, b"authenticated committee boundary");
    assert_eq!(h.core.cfg.committee, h.config(2).committee);
    assert!(h.core.cfg.committee.contains(&keys[4]));
}

// ---- §6.9 sync and serving ------------------------------------------------------------------------

#[test]
fn sync_ignores_unsolicited_and_drops_empty_hints() {
    let mut h = H::new(4, pick::set_a(0));
    let b = h.block(0, b"B");
    let entry = crate::message::SyncEntry {
        manifest: manifest(&b),
        commit_qc: h.qc_q(VoteKind::Commit, 0, &b),
    };
    let o = h.others(2, &[]);
    h.deliver(
        o[0],
        WireMessage::SyncResponse(SyncResponse {
            instance: I,
            blocks: vec![entry],
        }),
    );
    assert_eq!(h.core.tip.height, 0, "unsolicited responses are dropped");
    // Two members hint at height 9 (unverifiable); both answer with nothing.
    let mut qc = h.qc_q(VoteKind::Commit, 0, &b);
    qc.height = 9;
    for peer in &o {
        h.deliver(*peer, WireMessage::Qc(qc.clone()));
    }
    for _ in 0..2 {
        let target = h
            .core
            .sync
            .outstanding_peer()
            .expect("a request is outstanding");
        let from = h.committee().index_of(&target).unwrap();
        h.deliver(
            from,
            WireMessage::SyncResponse(SyncResponse {
                instance: I,
                blocks: Vec::new(),
            }),
        );
    }
    assert_eq!(h.core.sync.target(), 0, "the hint is dropped");
}

#[test]
fn serving_requests() {
    let mut h = H::new(4, pick::set_a(0));
    let o = h.others(1, &[])[0];
    let out = h.deliver(
        o,
        WireMessage::SyncRequest(SyncRequest {
            instance: I,
            from_height: 3,
            max_count: u16::MAX,
            max_bytes: u32::MAX,
        }),
    );
    assert!(matches!(
        out[..],
        [Action::ServeBlocks { from_height: 3, max_count, max_bytes, .. }]
            if max_count == h.local.sync_batch && max_bytes == h.local.sync_max_bytes
    ));
    let b = h.block(0, b"B");
    prop(&mut h, 0, &b, None);
    let out = h.deliver(
        o,
        WireMessage::PayloadRequest(PayloadRequest {
            instance: I,
            height: 1,
            block_hash: h.bh(&b),
        }),
    );
    assert!(out.iter().any(|action| matches!(action,
        Action::ServePayload { to, height: 1, block_hash }
            if *to == h.v.key(o) && *block_hash == h.bh(&b)
    )));
    assert!(
        !out.iter()
            .any(|action| matches!(action, Action::DisseminatePayload { .. })),
        "a cached requested body must still use the per-requester serving path"
    );
    let expected: Vec<_> = out
        .into_iter()
        .filter(|action| matches!(action, Action::ServePayload { .. }))
        .collect();
    let hash = h.bh(&b);
    assert!(
        h.core.blocks.remove(&hash).is_some(),
        "exercise cached-body case first"
    );
    let uncached = h.deliver(
        o,
        WireMessage::PayloadRequest(PayloadRequest {
            instance: I,
            height: 1,
            block_hash: hash,
        }),
    );
    let actual: Vec<_> = uncached
        .into_iter()
        .filter(|action| matches!(action, Action::ServePayload { .. }))
        .collect();
    assert_eq!(
        actual, expected,
        "cache residency does not change request ownership or quota"
    );
}

// ---- §9.4, §12.1 configuration and startup -----------------------------------------------------------

#[test]
fn config_too_tight_is_a_local_fault() {
    let mut h = H::new(4, pick::set_b(0));
    h.params.e_max = 20_000;
    h.commit_heights(2);
    let t_req = crate::pacemaker::t_req_nominal(&h.local, &h.params, 4);
    assert!(t_req > h.local.t_max);
    assert!(faults(&h.all).contains(&LocalFault::ConfigTooTight { t_req }));
    assert_eq!(h.core.pm.t_max_eff(), t_req);
}

#[test]
fn startup_rejects_bad_input() {
    let h = H::new(4, pick::set_a(0));
    let signers =
        || -> Vec<std::sync::Arc<dyn Signer>> { vec![std::sync::Arc::new(h.signers[0].clone())] };
    let key = h.signers[0].public_key().clone();
    let fresh = vec![(
        key.clone(),
        RecordState::Present(initial_record(&h.v, &key)),
        false,
    )];
    let new = |init: Init, local: LocalParams, signers: Vec<std::sync::Arc<dyn Signer>>| {
        Core::new(
            local,
            init,
            signers,
            Box::new(h.v.crypto.clone()),
            h.budget.clone(),
            0,
            &[],
        )
        .map(|_| ())
    };
    assert_eq!(new(h.init(fresh.clone()), h.local, signers()), Ok(()));
    let mut init = h.init(fresh.clone());
    init.configs.retain(|(height, _)| *height != 2);
    assert_eq!(
        new(init, h.local, signers()),
        Err(ConfigError::InvalidInit(
            "next epoch must await its applied boundary"
        ))
    );
    let mut init = h.init(fresh.clone());
    init.tip.block_hash = Hash32([1; 32]);
    init.tip.header = Some(h.block(0, b"x").header().clone());
    assert!(matches!(
        new(init, h.local, signers()),
        Err(ConfigError::InvalidInit(_))
    ));
    let init = h.init(Vec::new());
    assert!(matches!(
        new(init, h.local, signers()),
        Err(ConfigError::InvalidInit(_))
    ));
    // A retired key has no signer; a configured one needs one; no key twice.
    let mut retired = fresh.clone();
    retired[0].2 = true;
    assert!(matches!(
        new(h.init(retired.clone()), h.local, signers()),
        Err(ConfigError::InvalidInit(_))
    ));
    assert_eq!(new(h.init(retired), h.local, Vec::new()), Ok(()));
    assert!(matches!(
        new(h.init(fresh.clone()), h.local, Vec::new()),
        Err(ConfigError::InvalidInit(_))
    ));
    let twice = [fresh.clone(), fresh.clone()].concat();
    assert!(matches!(
        new(h.init(twice), h.local, signers()),
        Err(ConfigError::InvalidInit(_))
    ));
    // `W` is a genesis constant and must be at least 1 (§9.4).
    let mut init = h.init(fresh.clone());
    init.demotion_window = 0;
    assert_eq!(
        new(init, h.local, signers()),
        Err(ConfigError::DemotionWindowZero)
    );
    let local = LocalParams {
        rebroadcast_interval: 5_000,
        ..h.local
    };
    assert_eq!(
        new(h.init(fresh), local, signers()),
        Err(ConfigError::RebroadcastTooLong)
    );
}

/// `check_init` at a committed tip: a hash-consistent tip header of an epoch other than `C_t`'s,
/// and a tip whose `t + 2` overflows, are refused.
#[test]
fn startup_rejects_foreign_tip_epoch_and_height_overflow() {
    let mut h = H::new(4, pick::set_a(0));
    h.commit_heights(2);
    let key = h.signers[0].public_key().clone();
    let state = RecordState::Present(h.records[&key].clone());
    let new = |init: Init| {
        let signers: Vec<std::sync::Arc<dyn Signer>> =
            vec![std::sync::Arc::new(h.signers[0].clone())];
        Core::new(
            h.local,
            init,
            signers,
            Box::new(h.v.crypto.clone()),
            h.budget.clone(),
            0,
            &[],
        )
        .map(|_| ())
    };
    let valid = h.init(vec![(key, state, false)]);
    assert!(valid.tip.height > valid.genesis_height);
    assert_eq!(new(valid.clone()), Ok(()));
    let mut foreign = valid.clone();
    let header = foreign.tip.header.as_mut().unwrap();
    header.epoch.epoch += 1;
    foreign.tip.block_hash = header.hash(&h.v.crypto);
    assert_eq!(
        new(foreign),
        Err(ConfigError::InvalidInit(
            "noncontiguous authenticated epoch window"
        ))
    );
    let mut overflow = valid;
    overflow.tip.height = u64::MAX - 1;
    let header = overflow.tip.header.as_mut().unwrap();
    header.height = u64::MAX - 1;
    overflow.tip.block_hash = header.hash(&h.v.crypto);
    overflow.configs.clear();
    assert_eq!(
        new(overflow),
        Err(ConfigError::InvalidInit("height overflow"))
    );
}

#[test]
fn corrupt_record_halts_and_only_serves() {
    let mut h = H::new(4, pick::set_a(0));
    let key = h.signers[0].public_key().clone();
    let out = h.start(vec![(key, RecordState::Present(vec![1, 2, 3]))]);
    assert_eq!(halts(&out), vec![HaltReason::SafetyRecordCorrupt]);
    assert_eq!(h.core.next_wakeup(), Millis::MAX);
    assert_eq!(
        h.core.status().halted,
        Some(HaltReason::SafetyRecordCorrupt)
    );
    let b = h.block(0, b"B");
    let out = prop(&mut h, 0, &b, None);
    assert!(out.is_empty());
    let out = h.deliver(
        h.others(1, &[])[0],
        WireMessage::PayloadRequest(PayloadRequest {
            instance: I,
            height: 1,
            block_hash: h.bh(&b),
        }),
    );
    assert!(matches!(out[..], [Action::ServePayload { .. }]));
}

#[test]
fn observer_follows_without_signing() {
    // The core's key is not in the committee.
    let mut h = H::new(5, |_| 4);
    let keys: Vec<PublicKey> = (0..5).map(|i| h.v.key(i)).collect();
    h.committees
        .insert(0, Committee::new(keys[..4].to_vec()).unwrap());
    h.restart();
    assert!(h.core.status().signer.is_none());
    h.commit_heights(3);
    h.run_until(h.now + 30_000);
    assert_eq!(h.core.tip.height, 3);
    assert!(h.log.signatures_by(&keys[4]).is_empty());
    assert!(
        !status_to(&h.all).is_empty(),
        "observers still send Status to the members"
    );
}

#[test]
fn tick_consumes_every_deadline() {
    let mut h = H::new(4, pick::leader(0));
    let mut last = 0;
    for _ in 0..2_000 {
        let wake = h.core.next_wakeup();
        assert!(wake >= last, "deadlines never move backwards past a tick");
        h.now = wake;
        h.fire(Event::Tick);
        assert!(h.core.next_wakeup() > h.now);
        last = h.now;
        if h.now > 600_000 {
            break;
        }
    }
    assert!(h.now > 100_000, "time advances");
}

/// Actual received row provenance survives Core dispatch independently of original authorship.
#[test]
fn wanted_row_preserves_authenticated_relay_and_intake_filters() {
    let mut h = H::new(4, pick::set_a(0));
    let body = h.block(0, b"original availability bytes");
    let bh = body.hash(&h.v.crypto);
    let shape = body
        .source()
        .config()
        .epoch
        .da_layout
        .shape(body.header().payload_len.into())
        .unwrap();
    let encoded = iroha_primitives::erasure::rs16::compact::encode_funded(
        shape,
        body.payload().as_slice(),
        &h.budget,
    )
    .unwrap();
    let bytes = encoded.codeword()[shape.chunk_range(0).unwrap()].to_vec();
    let mut chunk = PayloadChunk {
        instance: I,
        height: 1,
        block_hash: bh,
        index: 0,
        bytes: RowBytes::from_untrusted(bytes).unwrap(),
    };
    chunk.bytes.admit(&h.budget).unwrap();
    h.core.want(bh, 1, Vec::new());
    assert!(
        matches!(h.core.out.as_slice(), [Action::FetchPayload { source, .. }] if source.block_hash() == bh)
    );
    h.core.out.clear(); // The fixture has dispatched the initial acquisition request.
    let relays = [h.v.key(1), PublicKey::new(vec![0xfa; 32]).unwrap()];
    for relay in relays {
        let actions = h.core.handle(
            h.now,
            Event::Message {
                from: relay.clone(),
                msg: WireMessage::PayloadChunk(chunk.clone()),
            },
        );
        assert_eq!(
            actions,
            vec![Action::ReceivePayloadChunk {
                from: relay,
                chunk: chunk.clone()
            }]
        );
        assert!(
            h.core.blocks.is_empty(),
            "forwarding is not row authentication or body custody"
        );
    }
    let from = h.v.key(2);
    let mut rejects = Vec::new();
    let mut wrong_height = chunk.clone();
    wrong_height.height += 1;
    rejects.push(wrong_height);
    let mut wrong_hash = chunk.clone();
    wrong_hash.block_hash = Hash32::ZERO;
    rejects.push(wrong_hash);
    let mut wrong_instance = chunk.clone();
    wrong_instance.instance = Hash32::ZERO;
    rejects.push(wrong_instance);
    let mut foreign = chunk.clone();
    foreign.bytes = RowBytes::from_untrusted(chunk.bytes.as_slice().to_vec()).unwrap();
    foreign
        .bytes
        .admit(&iroha_allocation::AllocationBudget::new(1 << 20))
        .unwrap();
    rejects.push(foreign);
    for rejected in rejects {
        assert!(
            h.core
                .handle(
                    h.now,
                    Event::Message {
                        from: from.clone(),
                        msg: WireMessage::PayloadChunk(rejected),
                    }
                )
                .is_empty()
        );
    }
}

#[test]
fn durable_prepare_replay_forms_only_exact_delayed_quorum() {
    let mut h = H::new(4, pick::set_a(0));
    let block = h.block(0, b"held");
    h.deliver(
        h.leader(0),
        WireMessage::Proposal(Box::new(h.proposal(0, &block, None))),
    );
    let actions = h.exec_all();
    let own = votes_of(&actions, VoteKind::Prepare)[0].clone();
    let mut signed = h.core.safety.clone().unwrap();
    assert_eq!(h.core.dispatched_prepare(&signed), Some(own.clone()));
    signed.prepare_signature = None;
    assert_eq!(h.core.dispatched_prepare(&signed), None);
    signed.prepare_signature = Some(own.sig.clone());
    signed.prepare.as_mut().unwrap().result = Hash32::ZERO;
    assert_eq!(h.core.dispatched_prepare(&signed), None);
    let mut forged = own.clone();
    forged.sig.0[0] ^= 1;
    h.core.acknowledge_prepare(forged.clone());
    h.core.request_prepare_replay();
    assert!(h.core.prepare_replay.votes.is_empty());
    h.core.acknowledge_prepare(own.clone());
    h.core.request_prepare_replay();
    h.enter_view(1);
    assert!(votes_of(&h.tick(500), VoteKind::Prepare).is_empty());
    h.enter_view(2);
    assert_eq!(votes_of(&h.tick(500), VoteKind::Prepare), [own.clone()]);
    let peers = h.others(3, &[]);
    let valid = h.vote(VoteKind::Prepare, peers[0], 0, &block);
    let mut wrong_epoch = valid.clone();
    wrong_epoch.epoch.epoch += 1;
    let mut wrong_height = valid.clone();
    wrong_height.height += 1;
    let mut tampered = valid.clone();
    tampered.sig.0[0] ^= 1;
    for vote in [
        wrong_epoch,
        wrong_height,
        tampered,
        h.vote(VoteKind::Commit, peers[0], 0, &block),
        h.vote(VoteKind::Prepare, peers[0], 0, &h.block(0, b"conflict")),
    ] {
        h.deliver(peers[0], WireMessage::Vote(vote.clone()));
        assert_eq!(h.core.prepare_replay.votes, [own.clone()]);
    }
    for _ in 0..2 {
        h.deliver(peers[0], WireMessage::Vote(valid.clone()));
    }
    assert_eq!(h.core.prepare_replay.votes.len(), 2);
    assert_eq!(votes_of(&h.tick(500), VoteKind::Prepare), [own.clone()]);
    for &peer in &peers[1..] {
        h.deliver(
            peer,
            WireMessage::Vote(h.vote(VoteKind::Prepare, peer, 0, &block)),
        );
    }
    assert_eq!(h.core.prepare_replay.votes.len(), 3);
    assert!(h.core.status().footprint.within(&h.core.footprint_bound()));
    let qc = sent(&h.tick(500))
        .into_iter()
        .find_map(|(_, m)| match m {
            WireMessage::Qc(q) => Some(q),
            _ => None,
        })
        .expect("a delayed exact quorum must broadcast its certificate");
    assert_eq!(
        (qc.kind, qc.view, qc.value()),
        (VoteKind::Prepare, 0, own.value())
    );
    assert_eq!(qc.signers.ones().count(), 3);
    assert!(h.core.lock().is_none(), "no privileged local adoption");
    let out = h.deliver(peers[0], WireMessage::Qc(qc.clone()));
    assert_eq!(h.core.lock(), Some(&qc));
    assert!(votes_of(&out, VoteKind::Commit).is_empty());
    assert!(h.core.prepare_replay.votes.is_empty());
}

/// §15 Q2. Empty-high timeout quorums do not exclude a hidden PrepareQC.
/// A repeated second share cannot stand in for the collector's withheld vote.
#[test]
fn delayed_prepare_below_quorum_survives_empty_timeouts_and_nested_revelation() {
    use crate::crypto::{FormError, form_qc};

    let mut h = H::new(4, pick::set_a(0));
    let leader = h.leader(0);
    let collector = h.proxy_tail(0);
    let witness = h.others(1, &[leader, collector])[0];
    let block = h.block(0, b"retained");
    prop(&mut h, 0, &block, None);
    let own = votes_of(&h.exec_all(), VoteKind::Prepare)[0].clone();
    let peer = h.vote(VoteKind::Prepare, leader, 0, &block);
    assert!(matches!(
        form_qc(&h.v.crypto, 4, &[&own, &peer]),
        Err(FormError::TooFew)
    ));
    let withheld = h.vote(VoteKind::Prepare, collector, 0, &block);
    let hidden = form_qc(&h.v.crypto, 4, &[&own, &peer, &withheld]).unwrap();
    let record = h.core.safety.as_ref().unwrap();
    assert_eq!(h.core.dispatched_prepare(record), Some(own.clone()));
    h.core.acknowledge_prepare(own.clone());
    h.core.request_prepare_replay();

    // All three honest members time out. Neither the collector nor its
    // certificate participates in this prefix, even when the votes age out.
    let reproposal = (33..=36).find(|&view| h.leader(view) == leader).unwrap();
    for view in 0..reproposal - 1 {
        h.run_until(h.core.view_deadline().unwrap());
        for sender in [leader, witness] {
            let timeout = h.timeout(sender, view, None);
            h.deliver(sender, WireMessage::Timeout(Box::new(timeout)));
        }
        assert_eq!(h.core.view, view + 1);
        assert!(h.core.high_tc.as_ref().unwrap().high_pqc.is_none());
        assert!(h.core.lock().is_none());
        if view >= 1 {
            for sender in [leader, witness] {
                h.deliver(sender, WireMessage::Vote(peer.clone()));
            }
            let out = h.tick(h.local.rebroadcast_interval);
            assert_eq!(votes_of(&out, VoteKind::Prepare), [own.clone()]);
            assert_eq!(h.core.prepare_replay.votes, [own.clone(), peer.clone()]);
        }
    }
    assert!(qcs(&h.all).is_empty());
    assert!(votes_of(&h.all, VoteKind::Commit).is_empty());
    assert!(h.bodies.contains_key(&own.block_hash));

    // Only the later timeout certificate discloses the original exact QC.
    let tc = h.tc(
        reproposal - 1,
        &[
            (leader, None),
            (witness, None),
            (collector, Some(hidden.clone())),
        ],
    );
    let out = h.deliver(leader, WireMessage::Tc(Box::new(tc.clone())));
    assert_eq!(h.core.lock(), Some(&hidden));
    assert!(h.core.prepare_replay.votes.is_empty());
    assert!(votes_of(&out, VoteKind::Commit).is_empty());
    prop(&mut h, reproposal, &block, Some(tc));
    let &(hash, req, _) = h.pending_exec.last().expect("execute the certified block");
    assert_eq!(hash, own.block_hash);
    assert!(
        h.exec_certified[&req],
        "the hidden PrepareQC must authorize certified execution after empty-high timeouts"
    );

    // The ordinary three honest seats can now certify and apply that body
    // without the collector. The old QC never supplied a current-view vote.
    let mut out = h.exec_all();
    for kind in [VoteKind::Prepare, VoteKind::Commit] {
        let vote = votes_of(&out, kind)[0].clone();
        assert_eq!((vote.view, vote.value()), (reproposal, own.value()));
        let other = h.vote(kind, leader, reproposal, &block);
        let third = h.vote(kind, witness, reproposal, &block);
        let qc = form_qc(&h.v.crypto, 4, &[&vote, &other, &third]).unwrap();
        out = h.deliver(leader, WireMessage::Qc(qc));
    }
    assert!(out.iter().any(|a| matches!(a, Action::CommitBlock { .. })));
    assert_eq!(h.core.tip.block_hash, own.block_hash);
    assert_eq!(h.core.applied, own.height);
}

#[test]
fn durable_prepare_replay_stops_on_higher_nested_lock_and_restart() {
    for restart in [false, true] {
        let mut h = H::new(4, pick::set_a(0));
        let old = h.block(0, b"old");
        h.deliver(
            h.leader(0),
            WireMessage::Proposal(Box::new(h.proposal(0, &old, None))),
        );
        let own = votes_of(&h.exec_all(), VoteKind::Prepare)[0].clone();
        h.core.acknowledge_prepare(own.clone());
        h.enter_view(2);
        let peers = h.others(3, &[]);
        h.deliver(
            peers[0],
            WireMessage::Vote(h.vote(VoteKind::Prepare, peers[0], 0, &old)),
        );
        assert_eq!(votes_of(&h.tick(500), VoteKind::Prepare), [own.clone()]);
        if restart {
            h.restart();
            // The ordinary R4 path may retransmit a current-view stored
            // vote. Leave that view before testing old-vote replay.
            if h.core.status().view < 2 {
                h.enter_view(2);
            }
        } else {
            let other = h.block(1, b"other");
            let higher = h.qc_q(VoteKind::Prepare, 1, &other);
            let tc = h.tc(
                2,
                &[
                    (peers[0], Some(higher.clone())),
                    (peers[1], None),
                    (peers[2], None),
                ],
            );
            h.deliver(peers[0], WireMessage::Tc(Box::new(tc)));
            h.deliver(
                peers[0],
                WireMessage::Qc(h.qc_q(VoteKind::Prepare, 0, &old)),
            );
            assert_eq!(h.core.lock(), Some(&higher));
        }
        h.core.request_prepare_replay();
        assert!(h.core.prepare_replay.votes.is_empty());
        assert!(!votes_of(&h.tick(500), VoteKind::Prepare).contains(&own));
    }
}

#[test]
fn restarted_prepare_replay_uses_only_the_stored_signature_and_original_body() {
    let mut h = H::new(4, pick::set_a(0));
    let block = h.block(0, b"stored");
    h.deliver(
        h.leader(0),
        WireMessage::Proposal(Box::new(h.proposal(0, &block, None))),
    );
    let own = votes_of(&h.exec_all(), VoteKind::Prepare)[0].clone();
    h.core.acknowledge_prepare(own.clone());
    h.enter_view(2);
    let peers = h.others(3, &[]);
    h.deliver(
        peers[0],
        WireMessage::Vote(h.vote(VoteKind::Prepare, peers[0], 0, &block)),
    );
    assert_eq!(h.core.prepare_replay.votes.len(), 2);
    let mut original = h.core.safety.clone().unwrap();
    original.high_tc = Some(h.tc_q(1));
    let body = (own.height, own.block_hash, 1);
    let restore = |record: &SafetyRecord, stored: &[_]| {
        let bytes = record.encode(&h.v.crypto).unwrap();
        let init = h.init(vec![(
            original.key.clone(),
            RecordState::Present(bytes),
            false,
        )]);
        let (core, _) = Core::new(
            h.local,
            init,
            vec![std::sync::Arc::new(h.signers[0].clone())],
            Box::new(h.v.crypto.clone()),
            h.budget.clone(),
            h.now,
            stored,
        )
        .unwrap();
        core
    };
    for absent in [
        vec![],
        vec![(own.height + 1, own.block_hash, 1)],
        vec![(own.height, Hash32::ZERO, 1)],
        vec![(own.height, own.block_hash, 0)],
    ] {
        let core = restore(&original, &absent);
        assert!(core.halted.is_none());
        assert!(core.prepare_replay.votes.is_empty());
    }
    let mut unsigned = original.clone();
    unsigned.prepare_signature = None;
    assert!(restore(&unsigned, &[body]).prepare_replay.votes.is_empty());
    let mut tampered = original.clone();
    tampered.prepare_signature.as_mut().unwrap().0[0] ^= 1;
    let corrupt = restore(&tampered, &[body]);
    assert!(corrupt.halted.is_some());
    assert!(corrupt.prepare_replay.votes.is_empty());
    let mut foreign = original.clone();
    foreign.epoch.epoch += 1;
    let corrupt = restore(&foreign, &[body]);
    assert!(corrupt.halted.is_some());
    assert!(corrupt.prepare_replay.votes.is_empty());
    let other = h.block(1, b"other");
    let higher = h.qc_q(VoteKind::Prepare, 1, &other);
    let mut locked = original.clone();
    locked.lock = Some(higher.clone());
    let core = restore(&locked, &[body]);
    assert_eq!(core.lock(), Some(&higher));
    assert!(core.prepare_replay.votes.is_empty());
    let mut nested = original.clone();
    nested.high_tc = Some(h.tc(
        2,
        &[
            (peers[0], Some(higher.clone())),
            (peers[1], None),
            (peers[2], None),
        ],
    ));
    let core = restore(&nested, &[body]);
    assert!(core.halted.is_none());
    assert!(core.prepare_replay.votes.is_empty());
    let count = h.log.signatures().len();
    h.core = restore(&original, &[body]);
    assert_eq!(h.core.view, 2);
    assert_eq!(
        h.core.prepare_replay.votes,
        [own.clone()],
        "restore only the original Prepare"
    );
    assert_eq!(h.log.signatures().len(), count);
    assert!(votes_of(&h.tick(500), VoteKind::Prepare).is_empty());
    h.core.request_prepare_replay();
    assert_eq!(votes_of(&h.tick(500), VoteKind::Prepare), [own.clone()]);
    assert_eq!(h.log.signatures().len(), count);
    h.deliver(peers[0], WireMessage::Qc(higher.clone()));
    assert_eq!(h.core.lock(), Some(&higher));
    assert!(h.core.prepare_replay.votes.is_empty());
}

/// Seats 0 and 1 reopen the last signed Prepare. Live seats retain both
/// original votes. No holder starts with a replay request or peer shares.
fn mixed_restart_prepare_holders<const N: usize>(
    seats: [ValidatorIndex; N],
) -> [(H, Vec<Vote>); N] {
    seats.map(|me| {
        let mut h = H::new(4, |_| me);
        let mut signed = Vec::new();
        for view in 0..=1 {
            if view > 0 {
                h.enter_view(view);
            }
            let payload = if view == 0 { b"first" } else { b"later" };
            if h.leader(view) == me {
                if view == 0 {
                    h.run_until(h.params.block_time);
                }
                h.built(payload);
            } else {
                let block = h.block(view, payload);
                let justify = (view == 1).then(|| h.tc_q(0));
                h.deliver(
                    h.leader(view),
                    WireMessage::Proposal(Box::new(h.proposal(view, &block, justify))),
                );
            }
            h.exec_all();
            h.run_until(h.now + h.core.pm.t_retx(view));
            let own = h
                .core
                .votes
                .get(VoteKind::Prepare, view, me)
                .unwrap_or_else(|| panic!("no Prepare for {me} at {view}"))
                .clone();
            signed.push(own.clone());
            let record = h.core.safety.as_ref().unwrap();
            assert_eq!(record.prepare_signature, Some(own.sig.clone()));
            if let Some(vote) = h.core.dispatched_prepare(record) {
                h.core.acknowledge_prepare(vote);
            }
        }
        h.enter_view(3);
        h.run_until(h.core.view_deadline().unwrap());
        if me < 2 {
            // A timeout enclosing the last signed vote persists the later view.
            let record = h.core.safety.as_ref().unwrap();
            let bytes = h.records.get(&record.key).unwrap().clone();
            assert_eq!(bytes, record.encode(&h.v.crypto).unwrap());
            let init = h.init(vec![(
                record.key.clone(),
                RecordState::Present(bytes),
                false,
            )]);
            let stored = signed
                .iter()
                .map(|v| (v.height, v.block_hash, 1))
                .collect::<Vec<_>>();
            let (core, _) = Core::new(
                h.local,
                init,
                vec![std::sync::Arc::new(h.signers[0].clone())],
                Box::new(h.v.crypto.clone()),
                h.budget.clone(),
                h.now,
                &stored,
            )
            .unwrap();
            h.core = core;
        }
        assert_eq!(h.core.prepare_replay.votes[0], signed[usize::from(me < 2)]);
        assert!(h.core.lock().is_none());
        (h, signed)
    })
}

#[test]
fn mixed_restart_recovers_exact_newer_prepare_without_displacing_the_first() {
    let mut members = mixed_restart_prepare_holders([0, 1, 2, 3]);
    let mut votes = Vec::new();
    for (h, signed) in &mut members {
        h.core.request_prepare_replay();
        let count = h.log.signatures().len();
        let mut sent = Vec::new();
        for _ in 0..2 {
            let out = h.tick(h.local.rebroadcast_interval);
            let replay = votes_of(&out, VoteKind::Prepare);
            assert_eq!(replay.len(), 1, "one replay per normal broadcast interval");
            sent.push(replay[0].clone());
        }
        assert_eq!(h.log.signatures().len(), count);
        assert!(h.core.status().footprint.within(&h.core.footprint_bound()));
        if h.me >= 2 {
            assert_eq!(sent[0], signed[0]);
        }
        assert_eq!(
            sent[1], signed[1],
            "mixed restart must relay the exact newer durable Prepare"
        );
        votes.push(sent);
    }
    let (h, signed) = &mut members[0];
    for vote in votes.iter().skip(1).flatten() {
        h.deliver(vote.signer, WireMessage::Vote(vote.clone()));
    }
    let out = h.tick(h.local.rebroadcast_interval);
    let qc = qcs(&out)
        .into_iter()
        .find(|q| q.kind == VoteKind::Prepare)
        .unwrap();
    assert_eq!((qc.view, qc.value()), (1, signed[1].value()));
    assert_eq!(qc.signers.ones().count(), 3);
    assert!(h.core.lock().is_none());
    h.deliver(1, WireMessage::Qc(qc.clone()));
    assert_eq!(h.core.lock(), Some(&qc));
    assert!(h.core.prepare_replay.votes.is_empty());
}

/// Only A requests replay. B and C restart with the common latest vote.
/// The fourth seat is silent throughout the replay.
#[test]
fn mixed_restart_recovers_with_one_replay_request_and_lost_broadcasts() {
    fn replay(h: &mut H, expected: Vote) -> Vote {
        let out = h.tick(h.local.rebroadcast_interval);
        assert!(qcs(&out).is_empty());
        let sent = votes_of(&out, VoteKind::Prepare);
        assert_eq!(sent, [expected]);
        sent[0].clone()
    }

    let [(mut a, live), (mut b, second), (mut c, third)] = mixed_restart_prepare_holders([2, 0, 1]);
    let counts = [&a, &b, &c].map(|h| h.log.signatures().len());
    a.core.request_prepare_replay();

    // Neither restarted holder has A's first view in its collector.
    let first = replay(&mut a, live[0].clone());
    for h in [&mut b, &mut c] {
        h.deliver(a.me, WireMessage::Vote(first.clone()));
        let out = h.tick(h.local.rebroadcast_interval);
        assert!(votes_of(&out, VoteKind::Prepare).is_empty());
        assert!(qcs(&out).is_empty());
    }

    // A's matching broadcast reaches only B. B's own durable vote is
    // the only matching input that can start C's retransmission.
    let latest = replay(&mut a, live[1].clone());
    b.deliver(a.me, WireMessage::Vote(latest.clone()));
    let from_b = replay(&mut b, second[1].clone());
    a.deliver(b.me, WireMessage::Vote(from_b.clone()));
    c.deliver(b.me, WireMessage::Vote(from_b.clone()));
    let lost = replay(&mut c, third[1].clone());

    // Lose C's first reply. Even when forwarded by C, B's signature
    // still contributes only once to the view-1 collector.
    for _ in 0..2 {
        let out = a.deliver(c.me, WireMessage::Vote(from_b.clone()));
        assert!(qcs(&out).is_empty());
    }
    assert_eq!(
        a.core.prepare_replay.votes,
        [first.clone(), latest.clone(), from_b]
    );
    replay(&mut a, first);
    assert!(a.core.lock().is_none());

    let retry = replay(&mut c, lost);
    a.deliver(c.me, WireMessage::Vote(retry));
    let out = a.tick(a.local.rebroadcast_interval);
    assert!(votes_of(&out, VoteKind::Prepare).is_empty());
    let certs = qcs(&out);
    assert_eq!(certs.len(), 1);
    let qc = &certs[0];
    assert_eq!(
        (qc.kind, qc.view, qc.value()),
        (VoteKind::Prepare, latest.view, latest.value())
    );
    assert_eq!(qc.signers.ones().collect::<Vec<_>>(), [0, 1, 2]);
    assert_eq!([&a, &b, &c].map(|h| h.log.signatures().len()), counts);
    for h in [&a, &b, &c] {
        assert!(h.core.lock().is_none());
        assert!(h.core.status().footprint.within(&h.core.footprint_bound()));
    }

    let out = b.deliver(a.me, WireMessage::Qc(qc.clone()));
    assert_eq!(b.core.lock(), Some(qc));
    assert!(b.core.prepare_replay.votes.is_empty());
    assert!(votes_of(&out, VoteKind::Commit).is_empty());
}

#[test]
fn newer_prepare_relay_cannot_supply_the_first_quorum_or_survive_a_nested_lock() {
    let mut h = H::new(4, |topology| topology.leader(3));
    let mut originals = Vec::new();
    for view in 0..3 {
        if view > 0 {
            h.enter_view(view);
        }
        let block = h.block(view, &[20 + u8::try_from(view).unwrap()]);
        let tc = h.core.high_tc.clone();
        h.deliver(
            h.leader(view),
            WireMessage::Proposal(Box::new(h.proposal(view, &block, tc))),
        );
        h.exec_all();
        h.run_until(h.now + h.core.pm.t_retx(view));
        let record = h.core.safety.clone().unwrap();
        let own = h.core.dispatched_prepare(&record).unwrap();
        let mut forged = own.clone();
        forged.sig.0[0] ^= 1;
        h.core.acknowledge_prepare(forged.clone());
        assert!(!h.core.prepare_replay.votes.contains(&forged));
        h.core.acknowledge_prepare(own.clone());
        assert!(h.core.dispatched_prepare(&record).is_none());
        originals.push((own, block));
    }
    let (first, old_body) = &originals[0];
    let (latest, new_body) = &originals[2];
    h.core.acknowledge_prepare(originals[1].0.clone());
    assert_eq!(h.core.prepare_replay.votes, [first.clone(), latest.clone()]);
    h.enter_view(4);
    let peers = h.others(3, &[]);
    let valid = h.vote(VoteKind::Prepare, peers[0], 2, new_body);
    let mut tampered = valid.clone();
    tampered.sig.0[0] ^= 1;
    h.deliver(peers[0], WireMessage::Vote(tampered));
    assert!(votes_of(&h.tick(500), VoteKind::Prepare).is_empty());
    h.deliver(peers[0], WireMessage::Vote(valid.clone()));
    h.deliver(peers[0], WireMessage::Vote(valid.clone()));
    assert_eq!(
        h.core.prepare_replay.votes,
        [first.clone(), latest.clone(), valid]
    );
    assert_eq!(votes_of(&h.tick(500), VoteKind::Prepare), [first.clone()]);
    h.deliver(
        peers[0],
        WireMessage::Vote(h.vote(VoteKind::Prepare, peers[0], 0, old_body)),
    );
    let out = h.tick(500);
    assert!(qcs(&out).is_empty());
    assert_eq!(votes_of(&out, VoteKind::Prepare), [latest.clone()]);
    h.deliver(
        peers[1],
        WireMessage::Vote(h.vote(VoteKind::Prepare, peers[1], 0, old_body)),
    );
    assert_eq!(h.core.prepare_replay.votes.len(), h.q() + 2);
    assert!(h.core.status().footprint.within(&h.core.footprint_bound()));
    let qc = qcs(&h.tick(500))
        .into_iter()
        .find(|q| q.kind == VoteKind::Prepare)
        .unwrap();
    assert_eq!((qc.view, qc.value()), (0, first.value()));
    assert_eq!(qc.signers.ones().count(), h.q());
    let higher = h.qc_q(VoteKind::Prepare, 3, &h.block(3, b"conflicting"));
    let tc = h.tc(
        4,
        &[
            (peers[0], Some(higher.clone())),
            (peers[1], None),
            (peers[2], None),
        ],
    );
    h.deliver(peers[0], WireMessage::Tc(Box::new(tc)));
    assert_eq!(h.core.lock(), Some(&higher));
    assert!(h.core.prepare_replay.votes.is_empty());
    h.core.request_prepare_replay();
    assert!(votes_of(&h.tick(500), VoteKind::Prepare).is_empty());
}

#[test]
fn replay_preserves_all_collector_slots_without_a_fault_allowance() {
    // A zero-fault committee retains only its first collector.
    let mut h = H::new(3, |topology| topology.leader(2));
    assert_eq!(h.q(), 3);
    for view in 0..2 {
        if view > 0 {
            // A peer-only TC cannot exist for q = n. Complete our own
            // timeout first, then deliver both original peer timeouts.
            h.run_until(h.core.view_deadline().unwrap());
            for peer in h.others(2, &[]) {
                let timeout = h.timeout(peer, view - 1, None);
                h.deliver(peer, WireMessage::Timeout(Box::new(timeout)));
            }
            assert_eq!(h.core.view, view);
        }
        let block = h.block(view, &[30 + u8::try_from(view).unwrap()]);
        let tc = h.core.high_tc.clone();
        h.deliver(
            h.leader(view),
            WireMessage::Proposal(Box::new(h.proposal(view, &block, tc))),
        );
        h.exec_all();
        h.run_until(h.now + h.core.pm.t_retx(view));
        let record = h.core.safety.as_ref().unwrap();
        let local = h.core.dispatched_prepare(record).unwrap();
        h.core.acknowledge_prepare(local.clone());
        let votes = &h.core.prepare_replay.votes;
        assert_eq!(votes.capacity(), 3);
        assert_eq!(votes.len(), 1);
        assert_eq!(votes[0].view, 0);
        assert!(h.core.status().footprint.within(&h.core.footprint_bound()));
    }
}

#[test]
fn delayed_prepare_recovers_common_latest_without_restarting_a_holder() {
    // Two disjoint groups saw different early proposals. All four then
    // prepared the same third block. No holder restarted or learned a lock.
    let mut members = Vec::new();
    for me in 0..4 {
        let mut h = H::new(4, |_| me);
        for view in [u64::from(me % 2), 2] {
            if view > 0 {
                h.enter_view(view);
            }
            let payload = [u8::try_from(view).unwrap()];
            if h.leader(view) == me {
                if view == 0 {
                    h.run_until(h.params.block_time);
                }
                h.built(&payload);
            } else {
                let block = h.block(view, &payload);
                let justify = (view > 0).then(|| h.tc_q(view - 1));
                prop(&mut h, view, &block, justify);
            }
            h.exec_all();
            h.run_until(h.now + h.core.pm.t_retx(view));
            let own = h
                .core
                .dispatched_prepare(h.core.safety.as_ref().unwrap())
                .unwrap();
            h.core.acknowledge_prepare(own.clone());
        }
        h.enter_view(4);
        if me == 0 {
            h.core.request_prepare_replay();
        }
        let signed = h.log.signatures().len();
        members.push((h, signed));
    }
    for _ in 0..8 {
        let mut sent = Vec::new();
        for (h, count) in &mut members {
            let out = h.tick(h.local.rebroadcast_interval);
            let replay = votes_of(&out, VoteKind::Prepare);
            assert!(replay.len() <= 1);
            assert_eq!(h.log.signatures().len(), *count);
            assert!(h.core.status().footprint.within(&h.core.footprint_bound()));
            if let Some(qc) = qcs(&out)
                .into_iter()
                .find(|qc| qc.kind == VoteKind::Prepare)
            {
                assert!(replay.is_empty());
                assert_eq!(qc.view, 2);
                assert_eq!(qc.signers.ones().count(), h.q());
                assert!(h.core.lock().is_none());
                h.deliver(h.others(1, &[])[0], WireMessage::Qc(qc.clone()));
                assert_eq!(h.core.lock(), Some(&qc));
                assert!(h.core.prepare_replay.votes.is_empty());
                return;
            }
            sent.extend(replay);
        }
        for vote in sent {
            for (h, _) in &mut members {
                if h.me != vote.signer {
                    h.deliver(vote.signer, WireMessage::Vote(vote.clone()));
                }
            }
        }
    }
    panic!("a common latest Prepare quorum must recover without restarting any holder");
}

#[test]
fn newer_prepare_replacement_retires_only_the_superseded_view_and_its_peers() {
    let mut h = H::new(4, |topology| topology.leader(2));
    let peer = h.others(1, &[])[0];
    let mut expected = Vec::new();
    for view in [0, 1, 3] {
        if view > 0 {
            h.enter_view(view);
        }
        if view == 3 {
            // Both original views are now outside the live window. The
            // same peer can contribute once to each collector.
            for old in [0, 1] {
                let block = h.block(old, &[u8::try_from(old).unwrap()]);
                let vote = h.vote(VoteKind::Prepare, peer, old, &block);
                h.deliver(peer, WireMessage::Vote(vote.clone()));
                if old == 0 {
                    expected.push(vote);
                }
            }
            assert_eq!(h.core.prepare_replay.votes.len(), 4);
        }
        let block = h.block(view, &[u8::try_from(view).unwrap()]);
        let tc = h.core.high_tc.clone();
        h.deliver(
            h.leader(view),
            WireMessage::Proposal(Box::new(h.proposal(view, &block, tc))),
        );
        h.exec_all();
        h.run_until(h.now + h.core.pm.t_retx(view));
        let local = h
            .core
            .dispatched_prepare(h.core.safety.as_ref().unwrap())
            .unwrap();
        h.core.acknowledge_prepare(local.clone());
        if view != 1 {
            expected.push(local);
        }
    }
    assert_eq!(h.core.prepare_replay.votes, expected);
    assert!(h.core.status().footprint.within(&h.core.footprint_bound()));
}

/// A successor write can already be queued when the first write completes.
#[test]
fn first_prepare_survives_a_later_reservation_and_restart() {
    let mut h = H::new(4, |topology| topology.leader(3));
    let mut signed = Vec::new();
    for view in 0..2 {
        if view > 0 {
            h.enter_view(view);
        }
        let block = h.block(view, &[20 + u8::try_from(view).unwrap()]);
        let tc = h.core.high_tc.clone();
        h.deliver(
            h.leader(view),
            WireMessage::Proposal(Box::new(h.proposal(view, &block, tc))),
        );
        h.exec_all();
        h.run_until(h.now + h.core.pm.t_retx(view));
        let record = h.core.safety.clone().unwrap();
        signed.push((h.core.dispatched_prepare(&record).unwrap(), record));
    }
    let (first, initial) = signed.remove(0);
    let (last, mut queued) = signed.remove(0);
    h.core.retain_first_prepare(&mut queued);
    assert!(
        queued.first_prepare.is_none(),
        "unacknowledged write became a replay seed"
    );
    h.core.acknowledge_prepare(first.clone());
    assert_eq!(h.core.prepare_replay.votes, [first.clone()]);
    for i in 0..5 {
        let mut foreign = queued.clone();
        match i {
            0 => foreign = initial.clone(),
            1 => foreign.height += 1,
            2 => foreign.epoch.epoch += 1,
            3 => foreign.instance = Hash32::ZERO,
            _ => foreign.key = h.v.key(h.others(1, &[])[0]),
        }
        h.core.retain_first_prepare(&mut foreign);
        assert!(foreign.first_prepare.is_none());
    }
    h.core.retain_first_prepare(&mut queued);
    assert_eq!(
        queued.first_prepare,
        Some((initial.prepare.unwrap(), first.sig.clone())),
        "dispatch must retain the first acknowledged Prepare"
    );
    let original = queued.clone();
    h.core.retain_first_prepare(&mut queued);
    assert_eq!(queued, original);
    queued.high_tc = Some(h.tc_q(2));
    let restore = |record: &SafetyRecord, stored: &[_]| {
        let bytes = record.encode(&h.v.crypto).unwrap();
        assert_eq!(SafetyRecord::decode(&h.v.crypto, &bytes).unwrap(), *record);
        let init = h.init(vec![(
            initial.key.clone(),
            RecordState::Present(bytes),
            false,
        )]);
        let (core, _) = Core::new(
            h.local,
            init,
            vec![std::sync::Arc::new(h.signers[0].clone())],
            Box::new(h.v.crypto.clone()),
            h.budget.clone(),
            h.now,
            stored,
        )
        .unwrap();
        assert!(core.halted.is_none());
        core.prepare_replay.votes
    };
    let a = (first.height, first.block_hash, 1);
    let b = (last.height, last.block_hash, 1);
    assert_eq!(
        restore(&queued, &[a, b]),
        [first.clone(), last.clone()],
        "restart must restore both exact local Prepare seeds"
    );
    assert_eq!(restore(&queued, &[a]), [first.clone()]);
    assert_eq!(restore(&queued, &[b]), [last.clone()]);
    assert!(restore(&queued, &[]).is_empty());
    let mut unsigned = queued.clone();
    unsigned.prepare_signature = None;
    assert_eq!(restore(&unsigned, &[a, b]), [first.clone()]);
    for i in 0..5 {
        let mut invalid = queued.clone();
        let (early, sig) = invalid.first_prepare.as_mut().unwrap();
        match i {
            0 => sig.0[0] ^= 1,
            1 => early.result = Hash32::ZERO,
            2 => early.block_hash = Hash32::ZERO,
            3 => invalid.first_prepare = Some((queued.prepare.unwrap(), last.sig.clone())),
            _ => {
                invalid.prepare = None;
                invalid.prepare_signature = None;
            }
        }
        let bytes = invalid.encode(&h.v.crypto).unwrap();
        assert!(
            SafetyRecord::decode(&h.v.crypto, &bytes).is_err(),
            "restart must reject invalid historical Prepare evidence"
        );
    }
}
