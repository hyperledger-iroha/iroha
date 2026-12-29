//! A second timeout quorum can exclude an unavailable high without certifying fresh work.

use super::*;
use crate::{message::Defect, pacemaker::exec_retry_delay};

fn carrying(h: &H, view: u64, high: Qc) -> TimeoutCert {
    let peers = h.others(3, &[]);
    h.tc(
        view,
        &[(peers[0], Some(high)), (peers[1], None), (peers[2], None)],
    )
}

fn receive_tc(h: &mut H, tc: &TimeoutCert) -> Vec<Action> {
    h.deliver(h.others(1, &[])[0], WireMessage::Tc(Box::new(tc.clone())))
}

fn builds(actions: &[Action]) -> usize {
    count(actions, |a| {
        matches!(
            a,
            Action::BuildPayload {
                height: 1,
                view: 2,
                ..
            }
        )
    })
}

#[test]
fn det_l44_unavailable_high_yields_to_fresh_work() {
    let mut h = H::new(4, pick::leader(2));
    let old = h.block(0, b"unavailable original");
    let high = h.qc_q(VoteKind::Prepare, 0, &old);
    let witness = h.tc_q(0);
    let tc = carrying(&h, 1, high.clone());
    receive_tc(&mut h, &witness);
    h.tick(17);
    let entry = receive_tc(&mut h, &tc);
    let fetch_old = |a: &Action| matches!(a, Action::FetchPayload { source, .. } if source.block_hash() == high.block_hash);
    assert!(entry.iter().any(fetch_old));
    assert_eq!(builds(&entry), 0);
    assert_eq!(builds(&h.tick(h.local.fetch_retry - 1)), 0);
    let due = h.tick(1);
    assert!(due.iter().any(fetch_old));
    assert_eq!(
        builds(&due),
        1,
        "the first fetch retry must request fresh work with an exclusion witness"
    );
    assert!(proposals(&h.built(&[])).is_empty());
    assert_eq!(builds(&h.payload_ready()), 1);
    let sent_fresh = proposals(&h.built(b"fresh transfer"));
    assert_eq!(sent_fresh.len(), 1);
    let p = &sent_fresh[0];
    assert_eq!(p.header.origin_view, 2);
    assert_eq!(
        p.header.payload_hash,
        preimage::payload_hash(&h.v.crypto, b"fresh transfer")
    );
    assert_ne!(p.block_hash(&h.v.crypto), high.block_hash);
    assert_eq!(p.justify.as_ref(), Some(&tc));
    assert_eq!(p.exclusion.as_deref(), Some(&witness));
    assert_eq!(h.core.high_pqc.as_ref(), Some(&high));
    assert!(p.required_high().is_none());

    // R4 must use the original signed attachments and cannot reserve a second block.
    let record = h.durable().unwrap();
    assert_eq!(record.alternate_tc.as_deref(), Some(&witness));
    assert_eq!(record.proposal.unwrap().exclusion, p.exclusion);
    assert_eq!(record.proposal_signature.as_ref(), Some(&p.sig));
    let signatures = h.log.signatures_by(&record.key).len();
    let resumed = h.restart();
    assert_eq!(proposals(&resumed), sent_fresh);
    assert_eq!(builds(&resumed), 0);
    assert_eq!(h.log.signatures_by(&record.key).len(), signatures);
    assert_eq!(h.core.alternate_tc.as_deref(), Some(&witness));
    assert!(resumed.iter().any(|a| {
        matches!(a, Action::Execute { block, certified: false, .. } if h.bh(block) == p.block_hash(&h.v.crypto))
    }));
    let gossip = sent(&h.tick(h.local.rebroadcast_interval));
    assert!(
        gossip.iter().any(
            |(_, msg)| matches!(msg, WireMessage::Status(s) if s.high_tc.as_ref() == Some(&tc))
        )
    );
    assert!(
        gossip
            .iter()
            .any(|(_, msg)| matches!(msg, WireMessage::Tc(w) if **w == witness))
    );
}

#[test]
fn restart_rechecks_each_retained_witness_before_resending() {
    for reservation in [false, true] {
        let mut h = H::new(4, pick::leader(2));
        let old = h.block(0, b"old");
        let tc = carrying(&h, 1, h.qc_q(VoteKind::Prepare, 0, &old));
        h.enter_view(1);
        receive_tc(&mut h, &tc);
        h.tick(h.local.fetch_retry);
        h.built(b"fresh");
        let mut record = h.durable().unwrap();
        let witness = if reservation {
            // A crash can leave the reservation persisted before its first signature.
            record.proposal_signature = None;
            &mut record.proposal.as_mut().unwrap().exclusion
        } else {
            &mut record.alternate_tc
        };
        witness.as_mut().unwrap().agg_sig.0[0] ^= 1;
        let bytes = record.encode(&h.v.crypto).unwrap();
        assert_eq!(SafetyRecord::decode(&h.v.crypto, &bytes).unwrap(), record);
        h.records.insert(record.key.clone(), bytes);
        let signatures = h.log.signatures_by(&record.key).len();
        let out = h.restart();
        assert_eq!(halts(&out), [HaltReason::SafetyRecordInconsistent]);
        assert!(proposals(&out).is_empty() && executes(&out).is_empty());
        assert_eq!(h.log.signatures_by(&record.key).len(), signatures);
    }
}

#[test]
fn available_high_wins_even_with_an_exclusion_witness() {
    for delayed in [false, true] {
        let mut h = H::new(4, pick::leader(2));
        let old = h.block(0, b"original");
        let high = h.qc_q(VoteKind::Prepare, 0, &old);
        let tc = carrying(&h, 1, high.clone());
        h.enter_view(1);
        if !delayed {
            h.bodies.insert(high.block_hash, old.clone());
        }
        receive_tc(&mut h, &tc);
        if delayed {
            assert_eq!(builds(&h.tick(h.local.fetch_retry)), 1);
            h.fire(Event::BodyAvailable { block: old.clone() });
            h.built(b"late fresh result");
        } else {
            h.tick(h.local.fetch_retry);
            assert_eq!(builds(&h.all), 0);
        }
        let published = proposals(&h.all);
        assert_eq!(published.len(), 1);
        assert_eq!(&published[0].header, old.header());
        assert_eq!(published[0].required_high(), Some(&high));
        assert!(published[0].exclusion.is_none());
    }
}

#[test]
fn a_timer_alone_cannot_exclude_the_high() {
    let mut h = H::new(4, pick::leader(2));
    let old = h.block(0, b"unavailable");
    let tc = carrying(&h, 1, h.qc_q(VoteKind::Prepare, 0, &old));
    receive_tc(&mut h, &tc);
    let witness = h.tc_q(0);
    let mut invalid = witness.clone();
    invalid.agg_sig.0[0] ^= 1;
    receive_tc(&mut h, &invalid);
    assert!(h.core.alternate_tc.is_none());
    assert_eq!(builds(&h.tick(h.local.fetch_retry)), 0);
    receive_tc(&mut h, &witness);
    assert_eq!(h.core.alternate_tc.as_deref(), Some(&witness));
    assert_eq!(builds(&h.tick(h.local.fetch_retry)), 1);
}

fn fresh_proposal(h: &H, tc: TimeoutCert, witness: TimeoutCert) -> ProposalMessage {
    let fresh = h.block(3, b"fresh transfer");
    let mut msg = h.proposal(3, &fresh, Some(tc));
    msg.proposal.exclusion = Some(Box::new(witness));
    msg.proposal.sig = h.sign_as(h.leader(3), &msg.proposal.signing_preimage(&h.v.crypto));
    msg
}

fn invalid_justify(out: &[Action]) -> bool {
    matches!(
        evidence(out).as_slice(),
        [Evidence::InvalidProposal {
            defect: Defect::InvalidJustify,
            ..
        }]
    )
}

#[test]
fn det_s87_exclusion_must_cover_the_high_view() {
    let mut h = H::new(4, pick::set_a(3));
    let old = h.block(1, b"later prepared body");
    let tc = carrying(&h, 2, h.qc_q(VoteKind::Prepare, 1, &old));
    let msg = fresh_proposal(&h, tc, h.tc_q(0));
    let out = h.deliver(h.leader(3), WireMessage::Proposal(Box::new(msg)));
    assert!(
        invalid_justify(&out),
        "an earlier timeout cannot exclude a later PrepareQC"
    );
    assert_eq!(h.core.view, 0);
    assert!(h.pending_exec.is_empty());
}

#[test]
fn both_timeout_quorums_must_authenticate_and_disagree() {
    for case in [
        "bad signature",
        "foreign",
        "same block",
        "future",
        "no high",
    ] {
        let mut h = H::new(4, pick::set_a(3));
        let old = h.block(1, b"old");
        let high = h.qc_q(VoteKind::Prepare, 1, &old);
        let mut tc = carrying(&h, 2, high.clone());
        let mut witness = h.tc_q(1);
        match case {
            "bad signature" => witness.agg_sig.0[0] ^= 1,
            "foreign" => {
                let peers = h.others(3, &[]);
                witness = h.v.tc(
                    &Hash32([0xaf; 32]),
                    1,
                    1,
                    &[(peers[0], None), (peers[1], None), (peers[2], None)],
                );
            }
            "same block" => witness = carrying(&h, 1, high),
            "future" => witness = h.tc_q(3),
            "no high" => tc = h.tc_q(2),
            _ => unreachable!(),
        }
        let msg = fresh_proposal(&h, tc, witness);
        let out = h.deliver(h.leader(3), WireMessage::Proposal(Box::new(msg)));
        assert!(invalid_justify(&out), "{case}");
        assert_eq!(h.core.view, 0, "{case}");
        assert!(
            h.core.proposal.is_none() && h.pending_exec.is_empty(),
            "{case}"
        );
    }
}

#[test]
fn signed_exclusion_does_not_exempt_fresh_execution_from_the_clock() {
    let mut h = H::new(4, pick::set_a(3));
    let old = h.block(1, b"old");
    let high = h.qc_q(VoteKind::Prepare, 1, &old);
    let tc = carrying(&h, 2, high.clone());
    let other = h.block(0, b"different earlier high");
    let witness = carrying(&h, 1, h.qc_q(VoteKind::Prepare, 0, &other));
    let msg = fresh_proposal(&h, tc, witness.clone());
    let bh = msg.proposal.block_hash(&h.v.crypto);
    let mut altered = msg.clone();
    // Even another valid witness cannot be substituted after the leader signs.
    altered.proposal.exclusion = Some(Box::new(h.tc_q(1)));
    let out = h.deliver(h.leader(3), WireMessage::Proposal(Box::new(altered)));
    assert!(evidence(&out).is_empty());
    assert_eq!(h.core.view, 0);
    h.deliver(h.leader(3), WireMessage::Proposal(Box::new(msg)));
    assert_eq!(h.core.alternate_tc.as_deref(), Some(&witness));
    assert!(h.core.proposal.as_ref().unwrap().expected.is_none());
    assert_eq!(h.pending_exec.len(), 1);
    let (hash, req, _) = h.pending_exec.pop().unwrap();
    assert_eq!(hash, bh);
    assert!(!h.exec_certified[&req]);
    h.fire(Event::Executed {
        block_hash: bh,
        req,
        outcome: ExecOutcome::Failed("ClockAhead".to_owned()),
    });
    h.run_until(h.now + exec_retry_delay(0, h.local.rebroadcast_interval));
    assert_eq!(h.core.high_pqc, Some(high));
    assert_eq!(h.pending_exec.len(), 1);
    let (retry_hash, retry_req, _) = &h.pending_exec[0];
    assert_eq!(*retry_hash, bh);
    assert!(*retry_req > req && !h.exec_certified[retry_req]);
    assert!(votes_of(&h.all, VoteKind::Prepare).is_empty());
    let prepared = votes_of(&h.exec_all(), VoteKind::Prepare);
    assert_eq!(prepared.len(), 1);
    assert_eq!(prepared[0].block_hash, bh);
}
