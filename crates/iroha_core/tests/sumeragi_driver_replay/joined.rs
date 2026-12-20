//! Drive one original native body and formed QC through the driver, Kura and Core feedback.

use std::sync::Arc;

use iroha_core::{
    state::WorldReadOnly,
    sumeragi::{
        crypto::{BlsCrypto, KeyPairSigner},
        driver::{
            DriverConfig, Kernel, KernelStart, assemble_init,
            ingress::{Ingress, IngressLimits},
            serve,
        },
        test_chain::{CertifiedTestChain, fixture_keys},
    },
};
use iroha_sumeragi::{
    api::{Event, LocalParams},
    availability::AvailableBody,
    crypto::{Signer, Verifier},
    message::{Qc, Vote, VoteKind, WireMessage},
    preimage::vote_preimage,
    safety::{RecordState, SafetyRecord},
    topology::Topology,
    types::Hash32,
};
use parking_lot::Mutex;

pub(super) fn form(
    chain: &CertifiedTestChain,
    body: &AvailableBody,
    result: Hash32,
    trace: &mut Vec<String>,
) -> (Kernel, Qc) {
    let h = body.header();
    let state = chain.state();
    let genesis = chain.genesis().header().height().get();
    let anchor = chain.committed(genesis);
    let parent = chain.height();
    assert_eq!(h.height, parent + 1);
    let cfg = body.source().config();
    let crypto = || {
        let crypto = BlsCrypto::new();
        crypto
            .admit_committee(
                chain
                    .validators()
                    .iter()
                    .map(|(peer, pop)| (peer.public_key(), pop.as_slice())),
            )
            .unwrap();
        crypto
    };
    let crypto_votes = crypto();
    let committee = &cfg.committee;
    let view = state.view();
    let window = view.world().parameters().sumeragi().demotion_window.get();
    let slots = view
        .world()
        .consensus_schedule()
        .init_configs(genesis)
        .unwrap();
    drop(view);
    // The paid case starts above genesis. Resolve the proxy from the complete
    // startup window and check the exact parent before accepting a vote.
    let mut init = assemble_init(
        chain.replay_block_store(),
        h.instance,
        genesis,
        (anchor.core_hash(), anchor.result()),
        window,
        Vec::new(),
        slots,
        1,
    )
    .unwrap();
    assert_eq!(
        (init.tip.height, init.tip.block_hash, init.tip.result),
        (parent, h.parent_hash, h.parent_result),
    );
    let proxy = Topology::compute(
        &crypto_votes,
        &h.instance,
        &cfg.epoch,
        committee,
        h.height,
        genesis,
        window,
        &init.recent_headers,
    )
    .round(0)
    .proxy_tail();
    let keys: Vec<_> = fixture_keys()
        .iter()
        .map(|k| Arc::new(KeyPairSigner::new(k).unwrap()))
        .collect();
    let local = keys
        .iter()
        .find(|signer| Some(signer.public_key()) == committee.get(proxy))
        .unwrap();
    let record = SafetyRecord::fresh(
        h.instance,
        h.epoch,
        local.public_key().clone(),
        if parent == genesis { genesis } else { h.height },
        init.tip.commit_qc.clone(),
    );
    init.records.push((
        local.public_key().clone(),
        RecordState::Present(record.encode(&crypto_votes).unwrap()),
        false,
    ));
    let mut kernel = Kernel::start(KernelStart {
        body_custody: iroha_core::sumeragi::driver::custody::BodyCustody::unbounded(),
        allocation_budget: state.ivm_execution_budget(),
        local: LocalParams::default(),
        init,
        signers: vec![local.clone()],
        crypto: Box::new(crypto()),
        hasher: Box::new(BlsCrypto::new()),
        now: 0,
        ingress: Arc::new(Mutex::new(Ingress::new(IngressLimits::default()))),
        config: DriverConfig::default(),
    })
    .unwrap()
    .0;
    assert_eq!(
        kernel.core().status().proxy_tail.as_ref(),
        Some(local.public_key())
    );
    assert_eq!(kernel.next_input(0), Some(Event::Tick));
    kernel.handle(0, Event::Tick);
    let hash = body.hash(&crypto_votes);
    trace.push(format!(
        "domain {genesis} {} {} {} {} {} {}",
        h.height,
        hex::encode(h.instance.0),
        h.epoch.epoch,
        hex::encode(h.epoch.context.0),
        committee.n(),
        committee.q()
    ));
    let verifier = Verifier::new(&crypto_votes, &h.instance, &h.epoch, committee);
    let mut formed = None;
    for (i, peer) in committee
        .members()
        .iter()
        .filter(|key| *key != local.public_key())
        .take(committee.q())
        .enumerate()
    {
        let signer = keys
            .iter()
            .find(|signer| signer.public_key() == peer)
            .unwrap();
        let vote = Vote {
            kind: VoteKind::Commit,
            instance: h.instance,
            epoch: h.epoch,
            height: h.height,
            view: 0,
            block_hash: hash,
            result,
            signer: committee.index_of(peer).unwrap(),
            sig: signer
                .sign(&vote_preimage(
                    VoteKind::Commit,
                    &h.instance,
                    &h.epoch,
                    h.height,
                    0,
                    &hash,
                    &result,
                ))
                .unwrap(),
        };
        verifier.verify_vote(&vote).unwrap();
        let idx = vote.signer;
        let frame = serve::frame(&WireMessage::Vote(vote)).unwrap();
        trace.push(format!("vote {idx} {}", hex::encode(&frame.bytes[..])));
        let msg = WireMessage::decode(&frame.bytes, frame.bytes.len()).unwrap();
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
                iroha_sumeragi::api::Action::Broadcast {
                    msg: WireMessage::Qc(qc),
                    ..
                } => {
                    assert_eq!(i + 1, committee.q());
                    verifier.verify_qc(&qc).unwrap();
                    assert!(formed.replace(qc).is_none());
                }
                iroha_sumeragi::api::Action::CommitBlock { .. }
                | iroha_sumeragi::api::Action::Halt(_) => {
                    panic!("unexpected pre-body action {action:?}")
                }
                _ => {}
            }
        }
    }
    let qc = formed.expect("locally formed certificate");
    assert_eq!(kernel.core().committed_qc(), Some(&qc));
    assert_eq!(kernel.core().status().applied_height, parent);
    assert_eq!(kernel.core().status().footprint.pending_apply, 1);
    trace.push(format!(
        "qc {}",
        hex::encode(&serve::frame(&WireMessage::Qc(qc.clone())).unwrap().bytes[..])
    ));
    trace.push(format!(
        "body {}",
        hex::encode(iroha_sumeragi::preimage::block_hash_preimage(h))
    ));
    let actions = kernel.handle_observed(
        0,
        Event::BodyAvailable {
            block: body.clone(),
        },
    );
    let jobs: Vec<_> = actions
        .iter()
        .filter_map(|a| {
            if let iroha_sumeragi::api::Action::CommitBlock { block, commit_qc } = a {
                Some((block, commit_qc))
            } else {
                None
            }
        })
        .collect();
    assert_eq!(jobs, vec![(body, &qc)]);
    (kernel, qc)
}
