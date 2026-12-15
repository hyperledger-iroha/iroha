//! Deliver signed shares to a proxy tail's ingress and observe the first certificate it forms.

use std::sync::Arc;

use iroha_allocation::AllocationBudget;
use iroha_core::sumeragi::driver::serve;
use iroha_sumeragi::{
    api::{Action, Event},
    crypto::{Signer, Verifier},
    message::{Evidence, Vote, VoteKind, WireMessage},
    preimage::vote_preimage,
    safety::{RecordState, SafetyRecord},
    testing::TEST_EPOCH,
    topology::Topology,
    types::{Hash32, ValidatorIndex},
};

use super::{INSTANCE, Validators, start};

const BLOCK: Hash32 = Hash32([0x42; 32]);

fn phase(kind: VoteKind) -> &'static str {
    match kind {
        VoteKind::Prepare => "prepare",
        VoteKind::Commit => "commit",
    }
}

pub(super) fn sign_for_block(
    vals: &Validators,
    kind: VoteKind,
    claimed: ValidatorIndex,
    signing: ValidatorIndex,
    block: Hash32,
    result: u8,
) -> Vote {
    let result = Hash32([result; 32]);
    let preimage = vote_preimage(kind, &INSTANCE, &TEST_EPOCH.id, 1, 0, &block, &result);
    Vote {
        kind,
        instance: INSTANCE,
        epoch: TEST_EPOCH.id,
        height: 1,
        view: 0,
        block_hash: block,
        result,
        signer: claimed,
        sig: vals.signer(signing).sign(&preimage).unwrap(),
    }
}

fn receive_round(
    vals: &Validators,
    kind: VoteKind,
    peers: [ValidatorIndex; 6],
    trace: &mut Vec<String>,
) {
    let crypto = vals.crypto();
    let verifier = Verifier::new(&crypto, &INSTANCE, &TEST_EPOCH.id, &vals.committee);
    let local = vals.local.public_key().clone();
    let record = SafetyRecord::fresh(INSTANCE, TEST_EPOCH.id, local.clone(), 0, None);
    let mut kernel = start(
        vals,
        RecordState::Present(record.encode(&crypto).unwrap()),
        0,
        AllocationBudget::new(1 << 28),
    );
    // O5 handles the startup status deadline before the first inbound share.
    let tick = kernel.next_input(0).expect("startup status deadline");
    assert_eq!(tick, Event::Tick);
    kernel.handle(0, tick);
    assert!(kernel.next_input(0).is_none());
    let status = kernel.core().status();
    assert_eq!(status.proxy_tail, Some(local));
    assert!(!status.abstaining && !status.unanchored);
    assert_eq!(
        (status.height, status.view, status.footprint.votes),
        (1, 0, 0)
    );
    trace.push(format!(
        "round {} {} {}",
        phase(kind),
        status.height,
        status.view
    ));

    let [peer_a, peer_b, peer_c, peer_d, peer_e, peer_f] = peers;
    let signed_vote =
        |claimed, signing, result| sign_for_block(vals, kind, claimed, signing, BLOCK, result);
    let first = signed_vote(peer_a, peer_a, 1);
    let conflict = signed_vote(peer_a, peer_a, 2);
    let inputs = [
        &first,
        &first,
        &signed_vote(peer_b, peer_a, 1),
        &signed_vote(peer_f, peer_f, 2),
        &conflict,
        &signed_vote(peer_b, peer_b, 1),
        &signed_vote(peer_c, peer_c, 1),
        &signed_vote(peer_d, peer_d, 1),
        &signed_vote(peer_e, peer_e, 1),
    ];
    let mut first_packet = None;
    for (step, input) in inputs.into_iter().enumerate() {
        let frame = serve::frame(&WireMessage::Vote(input.clone())).expect("encoded vote");
        let msg = WireMessage::decode(&frame.bytes, frame.bytes.len()).unwrap();
        let WireMessage::Vote(vote) = &msg else {
            panic!("expected share frame")
        };
        assert_eq!(vote, input);
        let valid = verifier.verify_vote(vote).is_ok();
        assert_eq!(valid, step != 2);
        let result = vote.result.0[0];
        assert_eq!(vote.result, Hash32([result; 32]));
        let packet = hex::encode(&frame.bytes[..]);
        if step == 0 {
            first_packet = Some(packet.clone());
        } else if step == 1 {
            assert_eq!(first_packet.as_ref(), Some(&packet));
        } else if step == 2 {
            // Changing only the claimed index preserves the signed preimage and signature.
            assert_eq!(vote.sig, first.sig);
            assert_ne!(first_packet.as_ref(), Some(&packet));
        }
        trace.push(format!(
            "vote {} {result} {} {packet}",
            vote.signer,
            u8::from(valid)
        ));
        let from = vals.committee.members()[usize::try_from(vote.signer).unwrap()].clone();
        kernel.receive(from.clone(), msg.clone(), frame.class);
        let event = kernel.next_input(0).expect("admitted vote is ready");
        assert_eq!(event, Event::Message { from, msg });
        let actions = kernel.handle_observed(0, event);
        let mut evidence = 0;
        let mut certificates = Vec::new();
        for action in actions {
            match action {
                Action::ReportEvidence(report) => {
                    assert_eq!(
                        *report,
                        Evidence::VoteEquivocation(first.clone(), conflict.clone())
                    );
                    verifier.verify_vote(&first).unwrap();
                    verifier.verify_vote(&conflict).unwrap();
                    evidence += 1;
                }
                Action::Broadcast {
                    msg: WireMessage::Qc(qc),
                    ..
                } => {
                    let frame =
                        serve::frame(&WireMessage::Qc(qc.clone())).expect("certificate frame");
                    let WireMessage::Qc(decoded) =
                        WireMessage::decode(&frame.bytes, frame.bytes.len()).unwrap()
                    else {
                        panic!("expected certificate")
                    };
                    assert_eq!(qc, decoded);
                    verifier.verify_qc(&decoded).unwrap();
                    assert_eq!((decoded.kind, decoded.height, decoded.view), (kind, 1, 0));
                    assert_eq!(
                        (decoded.block_hash, decoded.result),
                        (BLOCK, Hash32([1; 32]))
                    );
                    let signers: Vec<_> = decoded.signers.ones().collect();
                    assert_eq!(signers, [peer_a, peer_b, peer_c, peer_d, peer_e]);
                    assert_eq!(signers.len(), vals.committee.q());
                    let indices = signers
                        .iter()
                        .map(ToString::to_string)
                        .collect::<Vec<_>>()
                        .join(" ");
                    certificates.push(format!(
                        "qc {} {} {} {} {} {indices}",
                        phase(decoded.kind),
                        decoded.height,
                        decoded.view,
                        decoded.result.0[0],
                        hex::encode(&frame.bytes[..])
                    ));
                }
                Action::Send {
                    msg: WireMessage::Qc(_),
                    ..
                } => panic!("unexpected unicast certificate"),
                Action::Halt(reason) => panic!("unexpected halt during share receipt: {reason:?}"),
                Action::LocalFault(fault) => {
                    panic!("unexpected local fault during share receipt: {fault:?}")
                }
                _ => {}
            }
        }
        assert_eq!(evidence, usize::from(step == 4));
        assert_eq!(certificates.len(), usize::from(step == inputs.len() - 1));
        trace.push(format!("observed {evidence} {}", certificates.len()));
        trace.extend(certificates);
        if let Some(expected) = [1, 1, 1, 2, 2, 3, 4, 5].get(step) {
            assert_eq!(kernel.core().status().footprint.votes, *expected);
        }
    }
}

#[test]
fn receive_shares_form_only_a_same_value_exact_quorum() {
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
    let peers: [ValidatorIndex; 6] = (0..7)
        .filter(|index| *index != proxy)
        .collect::<Vec<_>>()
        .try_into()
        .unwrap();
    let mut trace = vec![format!(
        "committee {} {} {proxy}",
        vals.committee.n(),
        vals.committee.q()
    )];
    for kind in [VoteKind::Prepare, VoteKind::Commit] {
        receive_round(&vals, kind, peers, &mut trace);
    }
    if let Some(path) = std::env::var_os("SUMERAGI_LEAN_VOTE_TRACE") {
        std::fs::write(path, trace.join("\n") + "\n").unwrap();
    }
}
