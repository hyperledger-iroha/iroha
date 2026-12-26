//! Drive one real voting owner from independently supplied proposals, bodies and QCs.
//! Every released share comes from Core after the stock application worker and durable safety.
#[path = "participant_author.rs"]
mod author;
use super::{CertifiedTestChain, Result, scan_applied};
use iroha_allocation::AllocationBudget;
use iroha_core::{
    state::WorldReadOnly,
    sumeragi::{
        crypto::{BlsCrypto, KeyPairSigner},
        driver::{
            exec::{Commit, ExecDone, ExecOp},
            traits::RecordStore,
        },
        records::{FileRecordStore, install, register_generated_key},
        test_chain::fixture_keys,
    },
};
use iroha_sumeragi::{
    Core,
    api::{Action, CommittedTip, Event, ExecOutcome, Init, LocalParams},
    availability::{AvailabilitySource, BodyRestoration, PayloadBytes},
    crypto::{Signer, SigningError, Verifier},
    message::{Qc, Vote, VoteKind, WireMessage},
    safety::{RecordState, RecordedVote, SafetyRecord},
    topology::Topology,
    types::{ConfigSlot, PublicKey, Signature},
};
use std::{
    fs,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};

// A proxy tail can pool its own signed vote without issuing an outward Send action.
struct Observed {
    owner: KeyPairSigner,
    signatures: Mutex<Vec<(Vec<u8>, Signature)>>,
}
impl Signer for Observed {
    fn public_key(&self) -> &PublicKey {
        self.owner.public_key()
    }
    fn sign(&self, preimage: &[u8]) -> std::result::Result<Signature, SigningError> {
        let signature = self.owner.sign(preimage)?;
        self.signatures
            .lock()
            .unwrap()
            .push((preimage.to_vec(), signature.clone()));
        Ok(signature)
    }
}
fn read(stream: &mut TcpStream) -> Result<Vec<u8>> {
    let mut length = [0; 4];
    stream.read_exact(&mut length)?;
    let n = u32::from_le_bytes(length) as usize;
    if n == 0 || n > 16 << 20 {
        return Err("invalid frame length".into());
    }
    let mut frame = vec![0; n];
    stream.read_exact(&mut frame)?;
    Ok(frame)
}
fn send(stream: &mut TcpStream, bytes: &[u8]) -> Result<()> {
    stream.write_all(&u32::try_from(bytes.len())?.to_le_bytes())?;
    stream.write_all(bytes)?;
    Ok(())
}
fn receive(stream: &mut TcpStream, budget: &AllocationBudget) -> Result<WireMessage> {
    let bytes = read(stream)?;
    let mut message = WireMessage::decode(&bytes, bytes.len())?;
    message
        .admit_owned_bytes(budget)
        .map_err(|_| "message admission failed")?;
    Ok(message)
}
fn persist(
    actions: &[Action],
    store: &FileRecordStore,
    crypto: &BlsCrypto,
    key: &PublicKey,
    instance: &iroha_sumeragi::types::Hash32,
) -> Result<()> {
    for action in actions {
        if let Action::PersistSafety(record) = action {
            let bytes = record.encode(crypto).map_err(|_| "safety encoding")?;
            store
                .write(instance, key, &bytes)
                .map_err(|_| "safety write")?;
        }
    }
    Ok(())
}
fn release(
    stream: &mut TcpStream,
    signer: &Observed,
    verifier: &Verifier<'_>,
    vote: &mut Vote,
    store: &FileRecordStore,
    crypto: &BlsCrypto,
) -> Result<()> {
    let preimage = vote.preimage();
    vote.sig = signer
        .signatures
        .lock()
        .unwrap()
        .iter()
        .find_map(|(p, s)| (*p == preimage).then(|| s.clone()))
        .ok_or("Core withheld its share")?;
    verifier.verify_vote(vote).map_err(|_| "unverified share")?;
    // An observed signer invocation alone does not authorize a network action.
    // Reopen the physical safety record before exposing even a proxy-tail share.
    let RecordState::Present(record) = store.load(&vote.instance, signer.public_key())? else {
        return Err("missing durable safety".into());
    };
    let record = SafetyRecord::decode(crypto, &record).map_err(|_| "invalid safety record")?;
    let prepared = RecordedVote {
        view: vote.view,
        block_hash: vote.block_hash,
        result: vote.result,
    };
    let retained = match vote.kind {
        VoteKind::Prepare => {
            record.prepare_signature.as_ref() == Some(&vote.sig) && record.lock.is_none()
        }
        VoteKind::Commit => record.lock.as_ref().is_some_and(|qc| {
            qc.kind == VoteKind::Prepare
                && qc.height == vote.height
                && qc.view == vote.view
                && qc.block_hash == vote.block_hash
                && qc.result == vote.result
                && verifier.verify_qc(qc).is_ok()
        }),
    };
    if record.instance != vote.instance
        || record.epoch != vote.epoch
        || record.height != vote.height
        || record.key != *signer.public_key()
        || record.prepare != Some(prepared)
        || !retained
    {
        return Err("missing durable vote authority".into());
    }
    send(stream, &WireMessage::Vote(vote.clone()).encode()?)
}
fn certificate(
    stream: &mut TcpStream,
    budget: &AllocationBudget,
    verifier: &Verifier<'_>,
    vote: &Vote,
    crypto: &BlsCrypto,
    committee: &iroha_sumeragi::types::Committee,
    active: bool,
) -> Result<Qc> {
    let WireMessage::Qc(qc) = receive(stream, budget)? else {
        return Err("expected QC".into());
    };
    verifier.verify_qc(&qc).map_err(|_| "invalid QC")?;
    if qc.kind != vote.kind
        || qc.height != vote.height
        || qc.view != vote.view
        || qc.block_hash != vote.block_hash
        || qc.result != vote.result
    {
        return Err("QC for a different cut".into());
    }
    // Independently form the exact threshold from our released share and the
    // live native votes. Feed Core only the matching, locally formed certificate.
    let mut votes = Vec::new();
    if active {
        votes.push(vote.clone());
    }
    while votes.len() < committee.q() {
        let WireMessage::Vote(other) = receive(stream, budget)? else {
            return Err("expected an individual signed vote".into());
        };
        verifier.verify_vote(&other).map_err(|_| "invalid vote")?;
        votes.push(other);
    }
    let originals = votes.iter().collect::<Vec<_>>();
    let formed = iroha_sumeragi::crypto::form_qc(crypto, committee.n(), &originals)
        .map_err(|_| "invalid voting quorum")?;
    if formed != qc {
        return Err("formed QC disagrees with relay".into());
    }
    Ok(formed)
}

pub(super) fn run(out: &Path, chain: &mut CertifiedTestChain) -> Result<()> {
    let through: u64 = std::env::args()
        .nth(3)
        .ok_or("missing through height")?
        .parse()?;
    if !(2..=6).contains(&through) {
        return Err("participant covers H2 through H6".into());
    }
    let seat = 3;
    let instance = chain.instance();
    let genesis = chain.committed(1);
    let mut tip = CommittedTip {
        height: 1,
        block_hash: iroha_core::sumeragi::startup::core_hash_of(chain.genesis()),
        result: genesis.result(),
        header: None,
        commit_qc: None,
    };
    let mut previous = Vec::new();
    let records = out.join("records");
    fs::create_dir_all(&records)?;
    let listener = TcpListener::bind("127.0.0.1:0")?;
    println!("READY {}", listener.local_addr()?.port());
    std::io::stdout().flush()?;
    let (mut stream, _) = listener.accept()?;
    stream.set_read_timeout(Some(Duration::from_secs(120)))?;
    for height in 2..=through {
        let view = chain.state().world_view();
        let schedule = view.consensus_schedule().clone();
        let window = view.parameters().sumeragi().demotion_window.get();
        drop(view);
        let slot = schedule.ready(height).map_err(|_| "no elected schedule")?;
        let cfg = slot.height_config().map_err(|_| "bad height config")?;
        let crypto = || {
            let c = BlsCrypto::new();
            for member in &slot.epoch.committee {
                c.admit(member.validator.public_key(), &member.proof_of_possession)
                    .unwrap();
            }
            c
        };
        let verify = crypto();
        let verifier = Verifier::new(&verify, &instance, &cfg.epoch.id, &cfg.committee);
        let topology = Topology::compute(
            &verify,
            &instance,
            &cfg.epoch,
            &cfg.committee,
            height,
            1,
            window,
            &previous,
        );
        let leader = topology.leader(0);
        let active = topology.round(0).set_a().contains(&seat);
        let source = cfg.committee.get(leader).unwrap().clone();
        let signer = Arc::new(Observed {
            owner: KeyPairSigner::new(&fixture_keys()[seat as usize])?,
            signatures: Mutex::new(Vec::new()),
        });
        let key = signer.public_key();
        let store = FileRecordStore::open(&records, out.join("installation.log"))?;
        if height == 2 {
            register_generated_key(&store, key)?;
            install(
                &store,
                &verify,
                &instance,
                cfg.epoch.id,
                &[(key.clone(), false)],
                1,
                None,
            )?;
        }
        let configs = (height.saturating_sub(1).max(2)..=height + 1)
            .map(|n| {
                (
                    n,
                    ConfigSlot::Ready(schedule.ready(n).unwrap().height_config().unwrap()),
                )
            })
            .collect();
        let init = Init {
            instance,
            records: vec![(key.clone(), store.load(&instance, key).unwrap(), false)],
            genesis_height: 1,
            demotion_window: window,
            nonce: height,
            tip: tip.clone(),
            configs,
            recent_headers: previous.clone(),
        };
        let budget = chain.state().ivm_execution_budget();
        let (mut core, mut actions) = Core::new(
            LocalParams::default(),
            init,
            vec![signer.clone()],
            Box::new(crypto()),
            budget.clone(),
            100,
            &[],
        )
        .map_err(|_| "core startup")?;
        let mut now = 100;
        let body = if leader == seat {
            let body = author::build(
                chain,
                &mut core,
                &mut actions,
                &mut now,
                &tip,
                &cfg,
                seat,
                &signer,
                &verify,
                &budget,
                read(&mut stream)?,
            )?;
            persist(&actions, &store, &verify, key, &instance)?;
            let proposal = actions
                .iter()
                .find_map(|a| match a {
                    Action::Broadcast {
                        msg: WireMessage::Proposal(p),
                        ..
                    } => Some(p),
                    _ => None,
                })
                .ok_or("Core withheld authored proposal")?;
            verifier
                .verify_proposal_signature(leader, &proposal.proposal)
                .map_err(|_| "invalid authored proposal")?;
            let RecordState::Present(bytes) = store.load(&instance, key)? else {
                return Err("missing authored custody".into());
            };
            let record =
                SafetyRecord::decode(&verify, &bytes).map_err(|_| "invalid authored record")?;
            if record.proposal_signature.as_ref() != Some(&proposal.proposal.sig)
                || record
                    .proposal
                    .as_ref()
                    .is_none_or(|p| p.block_hash != body.hash(&verify))
            {
                return Err("missing signed author record".into());
            }
            send(
                &mut stream,
                &WireMessage::Proposal(proposal.clone()).encode()?,
            )?;
            body
        } else {
            let WireMessage::Proposal(p) = receive(&mut stream, &budget)? else {
                return Err("expected signed proposal".into());
            };
            let header = p.proposal.header.clone();
            verifier
                .verify_proposal_signature(leader, &p.proposal)
                .map_err(|_| "invalid elected proposal")?;
            let bh = header.hash(&verify);
            let payload =
                PayloadBytes::from_untrusted(read(&mut stream)?).map_err(|_| "payload budget")?;
            let admitted = AvailabilitySource::new(instance, height, bh, cfg.clone())
                .map_err(|_| "availability source")?;
            let body =
                BodyRestoration::new(admitted, header.clone(), p.availability.clone(), payload)
                    .complete(&budget, &verify)
                    .map_err(|_| "invalid availability")?;
            actions.extend(core.handle(
                now + 1,
                Event::Message {
                    from: source.clone(),
                    msg: WireMessage::Proposal(p),
                },
            ));
            actions.extend(core.handle(
                now + 2,
                Event::BodyAvailable {
                    block: body.clone(),
                },
            ));
            persist(&actions, &store, &verify, key, &instance)?;
            body
        };
        let header = body.header().clone();
        let bh = header.hash(&verify);
        let req = actions
            .iter()
            .find_map(|a| match a {
                Action::Execute { req, block, .. } if block.hash(&verify) == bh => Some(*req),
                _ => None,
            })
            .ok_or("Core withheld execution")?;
        let completed = chain.replay_worker(ExecOp::Execute {
            block: Arc::new(body.clone()),
            block_hash: bh,
            certified: false,
        });
        let ExecDone::Executed(Ok(Some(outcome))) = completed else {
            return Err(format!("worker refused {completed:?}").into());
        };
        let ExecOutcome::Valid { result, .. } = &outcome else {
            return Err(format!("application refused {outcome:?}").into());
        };
        let mut vote = Vote {
            kind: VoteKind::Prepare,
            instance,
            epoch: cfg.epoch.id,
            height,
            view: 0,
            block_hash: bh,
            result: *result,
            signer: seat,
            sig: Signature([0; 96]),
        };
        let actions = core.handle(
            now + 3,
            Event::Executed {
                block_hash: bh,
                req,
                outcome,
            },
        );
        persist(&actions, &store, &verify, key, &instance)?;
        if active {
            release(&mut stream, &signer, &verifier, &mut vote, &store, &verify)?;
            let pqc = certificate(
                &mut stream,
                &budget,
                &verifier,
                &vote,
                &verify,
                &cfg.committee,
                active,
            )?;
            let actions = core.handle(
                now + 4,
                Event::Message {
                    from: source.clone(),
                    msg: WireMessage::Qc(pqc),
                },
            );
            persist(&actions, &store, &verify, key, &instance)?;
            vote.kind = VoteKind::Commit;
            release(&mut stream, &signer, &verifier, &mut vote, &store, &verify)?;
        } else {
            if signer
                .signatures
                .lock()
                .unwrap()
                .iter()
                .any(|(p, _)| *p == vote.preimage())
            {
                return Err("unexpected inactive Prepare".into());
            }
            send(&mut stream, &[])?;
            vote.kind = VoteKind::Commit;
        }
        let qc = certificate(
            &mut stream,
            &budget,
            &verifier,
            &vote,
            &verify,
            &cfg.committee,
            active,
        )?;
        let actions = core.handle(
            now + 5,
            Event::Message {
                from: source,
                msg: WireMessage::Qc(qc.clone()),
            },
        );
        persist(&actions, &store, &verify, key, &instance)?;
        let (decided, certificate) = actions
            .into_iter()
            .find_map(|action| match action {
                Action::CommitBlock { block, commit_qc } => Some((block, commit_qc)),
                _ => None,
            })
            .ok_or("Core withheld publication")?;
        assert_eq!(certificate, qc);
        assert_eq!(decided, body);
        let commit = Arc::new(Commit {
            block: decided,
            qc: certificate,
        });
        assert!(
            matches!(chain.replay_worker(ExecOp::Prepare(commit.clone())),ExecDone::Prepared(Ok(Some(r))) if r==vote.result)
        );
        assert!(matches!(
            chain.replay_worker(ExecOp::Append(commit.clone())),
            ExecDone::Appended { durable: true, .. }
        ));
        assert!(matches!(
            chain.replay_worker(ExecOp::Commit(commit)),
            ExecDone::Committed(Ok(_))
        ));
        let cut = chain.committed(height);
        fs::write(
            out.join(format!("{height}.wire")),
            cut.block().encode_wire()?,
        )?;
        fs::write(
            out.join(format!("{height}.world.nrt")),
            scan_applied(chain.state())?,
        )?;
        tip = CommittedTip {
            height,
            block_hash: bh,
            result: vote.result,
            header: Some(header.clone()),
            commit_qc: Some(qc.clone()),
        };
        previous.push(header);
        send(&mut stream, &WireMessage::Qc(qc).encode()?)?;
    }
    Ok(())
}
