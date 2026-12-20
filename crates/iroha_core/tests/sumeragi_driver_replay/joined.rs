//! Drive one original native body and formed QC through the driver, Kura and Core feedback.

use std::sync::Arc;

use iroha_core::{
    state::{State, WorldReadOnly},
    sumeragi::{
        block_store::KuraBlockStore,
        bodies::FileBodyStore,
        certified_chain::committed_block,
        crypto::{BlsCrypto, KeyPairSigner},
        driver::{
            DriverConfig, Kernel, KernelStart, assemble_init,
            ingress::{Ingress, IngressLimits},
            serve,
            traits::{BodyStore as _, LogEntry, RecordStore},
        },
        records::{FileRecordStore, FreshKeyAssertion, install},
        test_chain::{CertifiedTestChain, fixture_keys, fixture_validators},
    },
};
use iroha_data_model::sumeragi_finality::{authenticated_genesis, core_epoch};
use iroha_sumeragi::{
    api::{Event, LocalParams},
    availability::AvailableBody,
    crypto::{Signer, Verifier},
    message::{Qc, Vote, VoteKind, WireMessage},
    preimage::vote_preimage,
    safety::RecordState,
    topology::Topology,
    types::Hash32,
};
use parking_lot::Mutex;

/// Exercise both first-signing owners on the same funded body before the
/// proxy receives any Commit votes. Neither request has a certificate exemption.
pub(super) fn sign_and_execute(
    chain: &mut CertifiedTestChain,
    body: &AvailableBody,
    admission: &iroha_sumeragi::proposal_admission::ProposalAdmission,
) -> (Hash32, Hash32) {
    use iroha_core::sumeragi::driver::exec::{ExecDone, ExecOp};
    use iroha_sumeragi::{
        api::ExecOutcome,
        crypto::SigningError,
        message::Proposal,
        preimage::att_digest,
        testing::{prepare_signing_request, proposal_signing_request},
    };

    let h = body.header();
    assert_eq!((h.height, h.origin_view), (chain.height() + 1, 0));
    let committee = &body.source().config().committee;
    let signer = fixture_keys()
        .iter()
        .map(|key| KeyPairSigner::new(key).unwrap())
        .find(|signer| Some(signer.public_key()) == committee.get(h.proposer))
        .unwrap();
    let crypto = committee_crypto();
    let verifier = Verifier::new(&crypto, &h.instance, &h.epoch, committee);
    let block_hash = body.hash(&crypto);
    // The first view above genesis carries neither a timeout nor a parent QC.
    let digest = att_digest(&crypto, None, None);
    let request = proposal_signing_request(body, block_hash, h.origin_view, digest, false);
    let proposal = Proposal {
        instance: h.instance,
        height: h.height,
        view: h.origin_view,
        header: h.clone(),
        justify: None,
        parent_qc: None,
        sig: signer.sign_proposal(&request, admission).unwrap(),
    };
    assert_eq!(
        verifier
            .verify_proposal_signature(h.proposer, &proposal)
            .unwrap(),
        (block_hash, digest)
    );
    let ExecDone::Executed(Ok(Some(ExecOutcome::Valid { result, admission }))) = chain
        .replay_worker(ExecOp::Execute {
            block: Arc::new(body.clone()),
            block_hash,
            certified: false,
        })
    else {
        panic!("original proposal must execute before Prepare")
    };
    let prepare = |value| {
        prepare_signing_request(
            h.instance,
            h.epoch,
            h.height,
            h.origin_view,
            block_hash,
            value,
            false,
        )
    };
    let mut changed = result;
    changed.0[0] ^= 1;
    assert!(matches!(
        signer.sign_prepare(&prepare(changed), &admission),
        Err(SigningError::InvalidInput)
    ));
    let vote = Vote {
        kind: VoteKind::Prepare,
        instance: h.instance,
        epoch: h.epoch,
        height: h.height,
        view: h.origin_view,
        block_hash,
        result,
        signer: h.proposer,
        sig: signer.sign_prepare(&prepare(result), &admission).unwrap(),
    };
    verifier.verify_vote(&vote).unwrap();
    (block_hash, result)
}

fn committee_crypto() -> BlsCrypto {
    let crypto = BlsCrypto::new();
    crypto
        .admit_committee(
            fixture_validators()
                .iter()
                .map(|(peer, pop)| (peer.public_key(), pop.as_slice())),
        )
        .unwrap();
    crypto
}

/// Both boots derive their parent, schedule and committed tip from the supplied
/// State and Kura. No live proposal, applied feedback or synthetic tip is an input.
pub(super) fn open_kernel(
    state: &State,
    blocks: &KuraBlockStore,
    instance: Hash32,
    local: &Arc<KeyPairSigner>,
    (records, bodies): (&FileRecordStore, &FileBodyStore),
    fresh: Option<FreshKeyAssertion>,
    nonce: u64,
) -> Kernel {
    let view = state.view();
    let genesis = committed_block(&view, 1).unwrap();
    let slots = view.world().consensus_schedule().init_configs(1).unwrap();
    let window = view.world().parameters().sumeragi().demotion_window.get();
    drop(view);
    // The schedule can retire the genesis slot. On both boots derive the
    // installation epoch from the signed genesis retained by this Kura.
    let (epoch, _) = authenticated_genesis(genesis.block()).unwrap().into_parts();
    let crypto = committee_crypto();
    let key = local.public_key();
    if fresh.is_some() {
        assert!(records.log().unwrap().is_empty());
        assert_eq!(records.load(&instance, key).unwrap(), RecordState::Absent);
    }
    let installed = install(
        records,
        &crypto,
        &instance,
        core_epoch(&epoch).unwrap().id,
        &[(key.clone(), false)],
        genesis.height(),
        fresh.as_ref(),
    )
    .unwrap();
    assert!(
        matches!(installed.as_slice(), [(owner, RecordState::Present(_), false)] if owner == key)
    );
    let log = records.log().unwrap();
    assert!(matches!(log.as_slice(), [
        LogEntry::Key { key: imported, generated: false, .. },
        LogEntry::Instance { instance: id, key: installed, .. }
    ] if imported == key && installed == key && *id == instance));
    assert_eq!(
        records.store_id().unwrap(),
        log.last().map(LogEntry::store_id)
    );
    let init = assemble_init(
        blocks,
        instance,
        1,
        (genesis.core_hash(), genesis.result()),
        window,
        installed,
        slots,
        nonce,
    )
    .unwrap();
    let (kernel, _) = Kernel::start(KernelStart {
        body_custody: bodies.custody().unwrap(),
        allocation_budget: state.ivm_execution_budget(),
        local: LocalParams::default(),
        init,
        signers: vec![local.clone()],
        crypto: Box::new(crypto),
        hasher: Box::new(BlsCrypto::new()),
        now: 0,
        ingress: Arc::new(Mutex::new(Ingress::new(IngressLimits::default()))),
        config: DriverConfig::default(),
    })
    .unwrap();
    kernel
}

pub(super) fn form(
    chain: &CertifiedTestChain,
    body: &AvailableBody,
    result: Hash32,
    trace: &mut Vec<String>,
    stores: (&FileRecordStore, &FileBodyStore),
) -> (Kernel, Qc, Arc<KeyPairSigner>) {
    let h = body.header();
    let state = chain.state();
    let genesis = chain.genesis().header().height().get();
    let anchor = chain.committed(genesis);
    let parent = chain.height();
    assert_eq!(h.height, parent + 1);
    let cfg = body.source().config();
    let crypto_votes = committee_crypto();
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
    let init = assemble_init(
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
    let mut kernel = open_kernel(
        state,
        chain.replay_block_store(),
        h.instance,
        local,
        stores,
        FreshKeyAssertion::from_operator_flag(true),
        1,
    );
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
    (kernel, qc, Arc::clone(local))
}
