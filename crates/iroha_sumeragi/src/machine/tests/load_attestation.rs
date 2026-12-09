//! Load attestation (§2.1, §3.3, §6.6, §6.7): sampling at the anchor, the header rule on both
//! sides (an honest proposer and a validator), the band `f + 1 … 2f` of guarantee (b′),
//! equivocation on `(hq, load)` and the restart rule.

use super::*;
use crate::types::Bitmap;

fn bits(n: usize, members: &[ValidatorIndex]) -> Bitmap {
    Bitmap::from_indices(n, members.iter().copied()).unwrap()
}

/// The canonical wire bytes of a timeout.
fn wire(t: &TimeoutVote) -> Vec<u8> {
    WireMessage::Timeout(Box::new(t.clone())).encode().unwrap()
}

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
    let l0 = h.leader(0);
    let anchor = h.core.anchor();
    h.now = anchor - 1;
    h.fire(Event::Work { pending: true });
    let t = own_timeout(&mut h, 0);
    assert_eq!(t.load, bits(4, &[l0]), "work at the anchor attests L(h, 0)");

    let mut h = H::new(4, pick::set_b(0));
    let anchor = h.core.anchor();
    h.run_until(anchor);
    h.now = anchor + 1;
    h.fire(Event::Work { pending: true });
    let t = own_timeout(&mut h, 0);
    assert_eq!(
        t.load,
        Bitmap::new(4),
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
    assert_eq!(t.load, bits(4, &[l0]));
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
            .map(|(k, s)| {
                let load = if k < attesting {
                    bits(4, &[l0])
                } else {
                    Bitmap::new(4)
                };
                (*s, None, load)
            })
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
            .map(|(k, s)| {
                let load = if k < attesting {
                    bits(4, &[l0])
                } else {
                    Bitmap::new(4)
                };
                (*s, None, load)
            })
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
        let l0 = h.leader(0);
        let entries: Vec<_> = carried
            .iter()
            .map(|(s, attests)| {
                let load = if *attests {
                    bits(7, &[l0])
                } else {
                    Bitmap::new(7)
                };
                (*s, None, load)
            })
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

/// Two timeouts of one signer for one view that differ only in the signed load are equivocation
/// (§6.7 step 2, MLA5).
#[test]
fn det_la_timeout_equivocation_on_load() {
    let mut h = H::new(4, pick::set_b(0));
    let s = h.others(1, &[])[0];
    let first = h.timeout_with_load(s, 0, None, Bitmap::new(4));
    h.deliver(s, WireMessage::Timeout(Box::new(first.clone())));
    let out = h.deliver(s, WireMessage::Timeout(Box::new(first.clone())));
    assert!(evidence(&out).is_empty(), "a duplicate is no evidence");
    let second = h.timeout_with_load(s, 0, None, bits(4, &[h.leader(0)]));
    let out = h.deliver(s, WireMessage::Timeout(Box::new(second.clone())));
    assert_eq!(
        evidence(&out),
        vec![Evidence::TimeoutEquivocation(
            Box::new(first),
            Box::new(second)
        )]
    );
    // Attribution of the pair: `evidence::tests::timeout_evidence_compares_signed_load`.
}

/// Restart (§2.1, §6.6): the record holds the signed load before the signature, so the timeout
/// re-sent after a restart is byte-identical although the restarted node's queue report and
/// load differ (MLA6).
#[test]
fn det_la_restart_resends_the_identical_timeout() {
    let mut h = H::new(4, pick::set_b(0));
    let l0 = h.leader(0);
    h.fire(Event::Work { pending: true });
    let signed = own_timeout(&mut h, 0);
    assert_eq!(signed.load, bits(4, &[l0]));
    let record = h.durable().expect("durable record");
    assert_eq!(
        record.timeout.as_ref().map(|t| t.load.clone()),
        Some(signed.load.clone()),
        "the load is durable with the timeout"
    );
    // The restarted node reports no work; the re-sent timeout still carries the recorded load.
    let out = h.restart();
    h.fire(Event::Work { pending: false });
    let resent = h.core.mine.timeout.clone().expect("rebuilt timeout");
    assert_eq!(wire(&resent), wire(&signed), "byte-identical re-send");
    assert!(halts(&out).is_empty());
    let rebroadcast = h.run_until(h.now + h.local.rebroadcast_interval);
    for t in timeouts(&rebroadcast) {
        assert_eq!(wire(&t), wire(&signed));
    }
}

/// Restart (§2.1): a bit set after the last recorded timeout is lost, and the anchor passed
/// while down sets nothing: the restarted member attests only what it recorded.
#[test]
fn det_la_bit_after_the_last_timeout_is_lost_on_restart() {
    let mut h = H::new(4, pick::set_b(0));
    let (l0, l1) = (h.leader(0), h.leader(1));
    h.fire(Event::Work { pending: true });
    let signed = own_timeout(&mut h, 0);
    assert_eq!(signed.load, bits(4, &[l0]));
    h.enter_view(1);
    let anchor = h.core.anchor();
    h.run_until(anchor);
    h.fire(Event::Tick);
    assert_eq!(
        h.core.current_load(),
        bits(4, &[l0, l1]),
        "the anchor of view 1 attests L(h, 1) in memory"
    );
    h.restart();
    assert_eq!(
        h.core.current_load(),
        bits(4, &[l0]),
        "only the recorded load survives the restart"
    );
}

/// A malformed load in a timeout from the wire is dropped before it reaches the pool (§6.7
/// step 1).
#[test]
fn det_la_malformed_timeout_load_is_dropped() {
    let mut h = H::new(4, pick::set_b(0));
    let s = h.others(1, &[])[0];
    let bad = h.timeout_with_load(s, 0, None, Bitmap::from_bytes(vec![0b0001_0000]));
    let out = h.deliver(s, WireMessage::Timeout(Box::new(bad)));
    assert!(evidence(&out).is_empty());
    assert!(h.core.timeouts[usize::try_from(s).unwrap()].is_none());
}
