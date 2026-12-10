//! Load attestation (§2.1, §3.3, §6.6, §6.7): sampling at the anchor and the run of loaded
//! anchors, the header rule on both sides (an honest proposer and a validator), the band
//! `f + 1 … 2f` of guarantee (b′), attestations that are not equivocation, and restart.

use super::*;

/// The core's own timeout of `view` once its view deadline has fired.
fn own_timeout(h: &mut H, view: u64) -> TimeoutVote {
    let deadline = h.core.view_deadline().expect("a view deadline");
    let out = h.run_until(deadline);
    let mine = timeouts(&out);
    assert!(!mine.is_empty(), "a timeout at the deadline");
    assert!(mine.iter().all(|t| t.view == view && t == &mine[0]));
    mine[0].clone()
}

/// Work held at the anchor of view 0 is attested; work that arrives after the anchor, before the
/// view's deadline, is not (MLA7: reading the load when the timeout is signed would attest it).
#[test]
fn det_la_load_is_sampled_at_the_anchor() {
    let mut h = H::new(4, pick::set_b(0));
    let anchor = h.core.anchor();
    h.now = anchor - 1;
    h.fire(Event::Work { pending: true });
    let t = own_timeout(&mut h, 0);
    assert_eq!(t.loaded_since, Some(0), "work at the anchor attests view 0");

    let mut h = H::new(4, pick::set_b(0));
    let anchor = h.core.anchor();
    h.run_until(anchor);
    h.now = anchor + 1;
    h.fire(Event::Work { pending: true });
    let t = own_timeout(&mut h, 0);
    assert_eq!(
        t.loaded_since, None,
        "work after the anchor attests nothing"
    );
}

/// A proposal accepted before the anchor is attested (it was built from nonempty work, §6.10),
/// even if the node's own queue is empty and the view then fails.
#[test]
fn det_la_accepted_proposal_is_attested() {
    let mut h = H::new(4, pick::set_b(0));
    let l0 = h.leader(0);
    let block = h.block(0, b"work");
    let p = h.proposal(0, &block, None);
    h.deliver(l0, WireMessage::Proposal(Box::new(p)));
    assert!(h.core.t_prop.is_some());
    let t = own_timeout(&mut h, 0);
    assert_eq!(t.loaded_since, Some(0));
}

/// The run covers consecutive loaded anchors only (MLA6): loaded at the anchors of views 0 and 1,
/// the timeout of view 1 attests `[0, 1]`; a view whose anchor the node missed (it left the view
/// first) or sampled without load starts a new run.
#[test]
fn det_la_run_needs_every_anchor() {
    // Consecutive: views 0 and 1 loaded.
    let mut h = H::new(4, pick::set_b(0));
    h.fire(Event::Work { pending: true });
    own_timeout(&mut h, 0);
    h.enter_view(1);
    assert_eq!(own_timeout(&mut h, 1).loaded_since, Some(0));

    // Missed anchor: the node leaves view 1 before its anchor.
    let mut h = H::new(4, pick::set_b(0));
    h.fire(Event::Work { pending: true });
    own_timeout(&mut h, 0);
    h.enter_view(1);
    h.enter_view(2);
    assert_eq!(h.core.view, 2);
    assert_eq!(
        own_timeout(&mut h, 2).loaded_since,
        Some(2),
        "the missed anchor of view 1 ends the run"
    );

    // Unloaded anchor: no work at the anchor of view 1, work again before view 2.
    let mut h = H::new(4, pick::set_b(0));
    h.fire(Event::Work { pending: true });
    own_timeout(&mut h, 0);
    h.fire(Event::Work { pending: false });
    h.enter_view(1);
    assert_eq!(own_timeout(&mut h, 1).loaded_since, None);
    h.fire(Event::Work { pending: true });
    h.enter_view(2);
    assert_eq!(own_timeout(&mut h, 2).loaded_since, Some(2));
}

/// An honest proposer names exactly the failed leaders `f + 1` entries of its justifying TC
/// attest (requirement (a) and (b′) on the proposer's side).
#[test]
fn det_la_proposer_names_only_attested_leaders() {
    for (attesting, named) in [(0usize, false), (1, false), (2, true), (3, true)] {
        let mut h = H::new(4, pick::leader(1));
        let l0 = h.leader(0);
        let signers = h.others(3, &[]);
        let entries: Vec<_> = signers
            .iter()
            .enumerate()
            .map(|(k, s)| (*s, None, (k < attesting).then_some(0)))
            .collect();
        let tc = h.tc_with_loads(0, &entries);
        h.deliver(signers[0], WireMessage::Tc(Box::new(tc)));
        assert_eq!(h.core.view, 1);
        h.built(b"work");
        let proposed = h.core.mine.proposal.as_ref().expect("a fresh proposal");
        let expected = if named {
            vec![h.key_at(l0)]
        } else {
            Vec::new()
        };
        assert_eq!(
            proposed.header.skipped_leaders, expected,
            "{attesting} attesting entries"
        );
    }
}

/// Validators recompute the list from the carried TC: naming a leader `f` entries attest, or
/// omitting one `f + 1` entries attest, is a signed defect of the proposer (both Byzantine
/// directions of (c) on the validator's side).
#[test]
fn det_la_validator_recomputes_the_named_leaders() {
    for (attesting, header_names) in [(1usize, true), (2, false)] {
        let mut h = H::new(4, pick::set_b(1));
        let l0 = h.leader(0);
        let signers = h.others(3, &[]);
        let entries: Vec<_> = signers
            .iter()
            .enumerate()
            .map(|(k, s)| (*s, None, (k < attesting).then_some(0)))
            .collect();
        let tc = h.tc_with_loads(0, &entries);
        h.deliver(signers[0], WireMessage::Tc(Box::new(tc.clone())));
        let mut header = h.block(1, b"work").header().clone();
        header.skipped_leaders = if header_names {
            vec![h.key_at(l0)]
        } else {
            Vec::new()
        };
        let block = h.author(header, b"work");
        let p = h.proposal(1, &block, Some(tc));
        let out = h.deliver(h.leader(1), WireMessage::Proposal(Box::new(p)));
        assert!(
            evidence(&out).iter().any(|e| matches!(
                e,
                Evidence::InvalidProposal {
                    defect: crate::message::Defect::SkippedLeaders,
                    ..
                }
            )),
            "{attesting} attesting entries, header names L(h, 0): {header_names}"
        );
        assert!(votes(&out).is_empty());
    }
}

/// The band `f + 1 … 2f` of guarantee (b′), pinned: n = 7 (`f = 2`, `q = 5`), three honest
/// members held work at `L(h, 0)`'s view (`|H_m| = f + 1`). Which five timeouts the TC carries,
/// and what faulty entries sign, decides whether the leader is named.
#[test]
fn det_la_band_is_decided_by_the_carried_entries() {
    let named = |carried: &[(ValidatorIndex, bool)]| {
        let mut h = H::new(7, pick::leader(1));
        let entries: Vec<_> = carried
            .iter()
            .map(|(s, attests)| (*s, None, attests.then_some(0)))
            .collect();
        let tc = h.tc_with_loads(0, &entries);
        h.deliver(carried[0].0, WireMessage::Tc(Box::new(tc)));
        h.built(b"work");
        let proposed = h.core.mine.proposal.as_ref().expect("a fresh proposal");
        !proposed.header.skipped_leaders.is_empty()
    };
    // `L(h, 0)` crashed; the core (`me`) and `held1 … held3` are honest, `bad1, bad2` faulty;
    // `held1 … held3` held work at the anchor of view 0, the core did not.
    let h = H::new(7, pick::leader(1));
    let me = h.my_idx();
    let others = h.others(5, &[h.leader(0)]);
    let [held1, held2, held3, bad1, bad2] = others[..] else {
        panic!("five other live members")
    };
    // The TC carries every holder and both faulty members, which deny: named.
    assert!(named(&[
        (held1, true),
        (held2, true),
        (held3, true),
        (bad1, false),
        (bad2, false)
    ]));
    // The aggregator omits holder `held3` and carries the core and both denials: not named, the
    // delayed record the band allows.
    assert!(!named(&[
        (me, false),
        (held1, true),
        (held2, true),
        (bad1, false),
        (bad2, false)
    ]));
    // The same carried set with faulty `bad1` attesting: named.
    assert!(named(&[
        (me, false),
        (held1, true),
        (held2, true),
        (bad1, true),
        (bad2, false)
    ]));
}

/// Two timeouts of one signer for one view that differ only in the load attestation are not
/// equivocation (§6.7 step 2, MLA5): each attestation is a standalone statement. The second is
/// a duplicate of the stored `(view, hq)` and is dropped before verification.
#[test]
fn det_la_attestation_is_not_equivocation() {
    let mut h = H::new(4, pick::set_b(0));
    let s = h.others(1, &[])[0];
    let first = h.timeout_with_load(s, 0, None, None);
    h.deliver(s, WireMessage::Timeout(Box::new(first.clone())));
    let second = h.timeout_with_load(s, 0, None, Some(0));
    let out = h.deliver(s, WireMessage::Timeout(Box::new(second)));
    assert!(evidence(&out).is_empty(), "no evidence");
    assert_eq!(
        h.core.timeouts[usize::try_from(s).unwrap()],
        Some(first),
        "the stored timeout is kept"
    );
}

/// Restart (§2.1, §6.6): the record holds the timeout's `(view, hq)` as before load
/// attestation; the run is not durable, so the timeout re-sent after a restart signs the same
/// timeout preimage without an attestation, which peers drop as a duplicate.
#[test]
fn det_la_restart_resends_the_recorded_timeout_without_its_attestation() {
    let mut h = H::new(4, pick::set_b(0));
    h.fire(Event::Work { pending: true });
    let signed = own_timeout(&mut h, 0);
    assert_eq!(signed.loaded_since, Some(0));
    let record = h.durable().expect("durable record");
    assert_eq!(record.timeout.as_ref().map(|t| t.view), Some(0));
    let out = h.restart();
    h.fire(Event::Work { pending: true });
    assert!(halts(&out).is_empty());
    let resent = h.core.mine.timeout.clone().expect("rebuilt timeout");
    assert_eq!(resent.preimage(), signed.preimage(), "the same timeout");
    assert_eq!(resent.loaded_since, None, "the run did not survive");
    let epoch = h.config(h.height()).epoch.id;
    let committee = h.committee();
    let verifier = crate::crypto::Verifier::new(&h.v.crypto, &I, &epoch, &committee);
    assert_eq!(verifier.verify_timeout(&resent), Ok(()));
}

/// Restart (§2.1): the run is lost and the anchor of the restored view is not sampled, so the
/// restarted member attests only anchors it reaches afterwards.
#[test]
fn det_la_run_is_lost_on_restart() {
    let mut h = H::new(4, pick::set_b(0));
    h.fire(Event::Work { pending: true });
    assert_eq!(own_timeout(&mut h, 0).loaded_since, Some(0));
    h.enter_view(1);
    let anchor = h.core.anchor();
    h.run_until(anchor);
    h.fire(Event::Tick);
    assert_eq!(
        h.core.loaded_since(1),
        Some(0),
        "the run covers views 0 and 1"
    );
    h.restart();
    h.fire(Event::Work { pending: true });
    assert_eq!(h.core.run, None, "the run is not durable");
    assert_eq!(h.core.loaded_since(1), None);
    h.enter_view(2);
    assert_eq!(own_timeout(&mut h, 2).loaded_since, Some(2));
}

/// A load attestation starting after its timeout's view is dropped before it reaches the pool
/// (§6.7 step 1).
#[test]
fn det_la_malformed_timeout_load_is_dropped() {
    let mut h = H::new(4, pick::set_b(0));
    let s = h.others(1, &[])[0];
    let bad = h.timeout_with_load(s, 0, None, Some(1));
    let out = h.deliver(s, WireMessage::Timeout(Box::new(bad)));
    assert!(evidence(&out).is_empty());
    assert!(h.core.timeouts[usize::try_from(s).unwrap()].is_none());
}

/// Whether `out` reports the proposal's `skipped_leaders` as a signed defect.
fn skipped_leaders_defect(out: &[Action]) -> bool {
    evidence(out).iter().any(|e| {
        matches!(
            e,
            Evidence::InvalidProposal {
                defect: crate::message::Defect::SkippedLeaders,
                ..
            }
        )
    })
}

/// A faulty member signs two versions of its view-0 timeout that differ only in the attestation
/// (both verify, and neither is evidence), so honest members form TC(0)s that count different
/// attestations. Validity of the next proposal is a function of the TC it carries only: the
/// core's own TC counts three attesting entries (it names `L(h, 0)`), yet it accepts a proposal
/// justified by a TC that counts `b` unattested and does not name `L(h, 0)`, and rejects the
/// header its own TC implies.
#[test]
fn adv_la_equivocating_attestations_do_not_split_validity() {
    let neither = |t: &Topology| {
        (0..4)
            .find(|i| *i != t.leader(0) && *i != t.leader(1))
            .expect("a member leading neither view")
    };
    for b_attests_in_carried in [false, true] {
        for header_names_l0 in [false, true] {
            let mut h = H::new(4, neither);
            let (l0, l1) = (h.leader(0), h.leader(1));
            let not_l1: Vec<_> = h.others(3, &[]).into_iter().filter(|s| *s != l1).collect();
            let (b, s) = (not_l1[0], not_l1[1]);
            h.fire(Event::Work { pending: true });
            assert_eq!(own_timeout(&mut h, 0).loaded_since, Some(0));
            for signer in [b, s] {
                let t = h.timeout_with_load(signer, 0, None, Some(0));
                h.deliver(signer, WireMessage::Timeout(Box::new(t)));
            }
            assert_eq!(h.core.view, 1, "the core formed its own TC(0)");
            let own_tc = h.core.high_tc.clone().expect("own TC(0)");
            assert_eq!(own_tc.load_count(0, 4), 3);
            let carried = h.tc_with_loads(
                0,
                &[
                    (l1, None, None),
                    (b, None, b_attests_in_carried.then_some(0)),
                    (s, None, Some(0)),
                ],
            );
            // f = 1: the carried TC names L(h, 0) only when `b` attests in it.
            let named = b_attests_in_carried;
            let mut header = h.block(1, b"work").header().clone();
            header.skipped_leaders = if header_names_l0 {
                vec![h.key_at(l0)]
            } else {
                Vec::new()
            };
            let block = h.author(header, b"work");
            let p = h.proposal(1, &block, Some(carried));
            let out = h.deliver(l1, WireMessage::Proposal(Box::new(p)));
            let held = h
                .core
                .proposal
                .as_ref()
                .is_some_and(|held| held.bh == h.bh(&block));
            let case =
                format!("b attests in carried: {named}, header names L(h, 0): {header_names_l0}");
            assert_eq!(
                skipped_leaders_defect(&out),
                header_names_l0 != named,
                "{case}"
            );
            assert_eq!(held, header_names_l0 == named, "{case}");
        }
    }
}

/// The header rule at exactly `f` and `f + 1` covering entries, with attested runs that do not
/// cover a slot (n = 7, f = 2, a TC of view 2 justifying the core's fresh proposal of view 3):
/// a run `[since, 2]` covers slot `x < 3` only when `since ≤ x`.
#[test]
fn adv_la_mixed_runs_at_the_threshold() {
    let named = |sinces: [Option<u64>; 5]| {
        let mut h = H::new(7, pick::leader(3));
        let signers = h.others(5, &[]);
        let entries: Vec<_> = signers
            .iter()
            .zip(sinces)
            .map(|(s, since)| (*s, None, since))
            .collect();
        let tc = h.tc_with_loads(2, &entries);
        h.deliver(signers[0], WireMessage::Tc(Box::new(tc)));
        assert_eq!(h.core.view, 3);
        h.built(b"work");
        let proposed = h.core.mine.proposal.as_ref().expect("a fresh proposal");
        (0..3)
            .filter(|x| {
                proposed
                    .header
                    .skipped_leaders
                    .contains(&h.key_at(h.leader(*x)))
            })
            .collect::<Vec<u64>>()
    };
    // c(0) = 1, c(1) = 3, c(2) = 4.
    assert_eq!(
        named([Some(0), Some(1), Some(2), None, Some(1)]),
        vec![1, 2]
    );
    // c(0) = 2 = f: not named.
    assert_eq!(
        named([Some(0), Some(1), Some(2), Some(0), Some(1)]),
        vec![1, 2]
    );
    // c(0) = 3 = f + 1: named.
    assert_eq!(
        named([Some(0), Some(1), Some(2), Some(0), Some(0)]),
        vec![0, 1, 2]
    );
    // Exactly f + 1 entries attest, all covering, the rest unattested.
    assert_eq!(
        named([Some(0), Some(0), Some(0), None, None]),
        vec![0, 1, 2]
    );
    // Exactly f entries attest.
    assert_eq!(
        named([Some(0), Some(0), None, None, None]),
        Vec::<u64>::new()
    );
}

/// Restart between the attested and the bare signing of one timeout (§2.1): a peer keeps the
/// version it pooled first, in either order, and reports neither as evidence. Which version a
/// TC carries depends on delivery order only.
#[test]
fn adv_la_restart_order_decides_the_pooled_version() {
    for attested_first in [true, false] {
        let mut h = H::new(4, pick::set_b(0));
        let s = h.others(1, &[])[0];
        let attested = h.timeout_with_load(s, 0, None, Some(0));
        let bare = h.timeout_with_load(s, 0, None, None);
        let (first, second) = if attested_first {
            (attested, bare)
        } else {
            (bare, attested)
        };
        let out1 = h.deliver(s, WireMessage::Timeout(Box::new(first.clone())));
        let out2 = h.deliver(s, WireMessage::Timeout(Box::new(second)));
        assert!(evidence(&out1).is_empty() && evidence(&out2).is_empty());
        assert_eq!(
            h.core.timeouts[usize::try_from(s).unwrap()],
            Some(first),
            "attested first: {attested_first}"
        );
    }
}

/// A signed defect in the current view's proposal triggers the early timeout in the event that
/// receives it. Before the anchor the view was never sampled, so that timeout carries no
/// attestation although the member holds work; after the anchor it does. A leader whose signed
/// defect reaches honest members before their anchor is therefore not named in
/// `skipped_leaders` (it is reported as evidence instead). This pins the current behaviour.
#[test]
fn adv_la_signed_defect_before_the_anchor_is_not_attested() {
    for after_anchor in [false, true] {
        let mut h = H::new(4, pick::set_b(0));
        let l0 = h.leader(0);
        h.fire(Event::Work { pending: true });
        if after_anchor {
            let anchor = h.core.anchor();
            h.run_until(anchor);
            h.fire(Event::Tick);
        }
        let mut header = h.block(0, b"work").header().clone();
        header.skipped_leaders = vec![h.key_at(l0)];
        let block = h.author(header, b"work");
        let p = h.proposal(0, &block, None);
        let out = h.deliver(l0, WireMessage::Proposal(Box::new(p)));
        assert!(
            skipped_leaders_defect(&out),
            "after the anchor: {after_anchor}"
        );
        let mine = timeouts(&out);
        assert_eq!(mine.len(), 1, "an early timeout");
        assert_eq!(
            mine[0].loaded_since,
            after_anchor.then_some(0),
            "after the anchor: {after_anchor}"
        );
    }
}

/// A run longer than the load window is attested from its last 64 views (§2.1, MLA8): loaded
/// at every anchor of views 0 … 70, the timeout of view `w` attests `[max(0, w − 63), w]`.
#[test]
fn det_la_long_run_is_attested_within_the_window() {
    let mut h = H::new(4, pick::set_b(0));
    h.fire(Event::Work { pending: true });
    assert_eq!(own_timeout(&mut h, 0).loaded_since, Some(0));
    for view in 1..=70u64 {
        h.enter_view(view);
        if h.me == h.leader(view) {
            // The leader samples at its anchor too; it builds rather than timing out here.
            let anchor = h.core.anchor();
            h.run_until(anchor);
            continue;
        }
        let since = own_timeout(&mut h, view).loaded_since;
        assert_eq!(since, Some(view.saturating_sub(63)), "view {view}");
    }
}

/// §6.7: no view follows `u64::MAX`, so a TC of that view is dropped before it is verified (no
/// pairing), and its sender is not refused for it.
#[test]
fn tc_of_the_last_view_is_dropped_before_verification() {
    let mut h = H::new(4, pick::set_b(0));
    let o = h.others(3, &[]);
    let tc = h.tc(u64::MAX, &[(o[0], None), (o[1], None), (o[2], None)]);
    let before = h.log.multi_groups();
    h.deliver(o[0], WireMessage::Tc(Box::new(tc)));
    assert_eq!(h.log.multi_groups(), before, "no pairing");
    assert!(h.core.high_tc.is_none());
    let tc = h.tc_q(0);
    h.deliver(o[0], WireMessage::Tc(Box::new(tc)));
    assert_eq!(h.core.view, 1, "the sender is not refused");
}

/// §3.4, §6.7 (MLA9): a peer whose TC fails verification, on the wire or in a `Status`, has
/// its TCs refused unverified for one `rebroadcast_interval`; other peers' TCs are verified as
/// before, and the refusal lapses.
#[test]
fn adv_la_tc_sender_failing_verification_is_refused() {
    for via_status in [false, true] {
        let mut h = H::new(4, pick::set_b(0));
        let o = h.others(3, &[]);
        let (sender, other) = (o[0], o[1]);
        let mut forged = h.tc_q(0);
        forged.agg_sig = crate::types::AggregateSignature([7; crate::types::SIGNATURE_LEN]);
        let msg = if via_status {
            WireMessage::Status(Box::new(crate::message::Status {
                instance: I,
                height: h.height(),
                view: 0,
                high_tc: Some(forged),
                ..crate::message::Status::default()
            }))
        } else {
            WireMessage::Tc(Box::new(forged))
        };
        let before = h.log.multi_groups();
        h.deliver(sender, msg);
        assert!(h.log.multi_groups() > before, "the forged TC is verified");
        assert_eq!(h.core.view, 0, "and refused");
        let before = h.log.multi_groups();
        let tc = h.tc_q(0);
        h.deliver(sender, WireMessage::Tc(Box::new(tc.clone())));
        assert_eq!(
            (h.core.view, h.log.multi_groups()),
            (0, before),
            "status: {via_status}: the sender's next TC is refused unverified"
        );
        h.deliver(other, WireMessage::Tc(Box::new(tc)));
        assert_eq!(h.core.view, 1, "another peer's TC is verified");
        h.now += h.local.rebroadcast_interval;
        let tc = h.tc_q(1);
        h.deliver(sender, WireMessage::Tc(Box::new(tc)));
        assert_eq!(h.core.view, 2, "the refusal lapses");
    }
}
