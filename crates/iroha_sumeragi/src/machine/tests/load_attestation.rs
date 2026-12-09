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
