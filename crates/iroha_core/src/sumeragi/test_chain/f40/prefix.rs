//! Disjoint custody from four independently signing cores on an idle genesis network.
//! Only this deterministic prefix delays execution and row delivery. No Prepare vote,
//! result or lock is manufactured. All signatures and TC checks are native.

use eyre::{Result, bail, ensure, eyre};
use iroha_data_model::{
    NetworkId, block::SignedBlock, crypto_admission_policy::CryptoAdmissionPolicyV1,
    transaction::SignedTransaction,
};
use iroha_primitives::time::TimeSource;
use iroha_sumeragi::{
    Core,
    api::{Action, CommittedTip, Event, Init, LocalParams},
    availability::{PayloadAuthoring, PayloadBytes},
    crypto::form_tc,
    message::{TimeoutCert, TimeoutVote, WireMessage},
    proposal_admission::BuiltPayload,
    safety::RecordState,
    types::{ConfigSlot, ControlWitness},
};
use std::{collections::VecDeque, time::Duration};

use super::{FRESH_SLOTS, HEIGHT, Inventory, Peer, Source};
use crate::{
    block::BlockBuilder,
    sumeragi::{
        payload,
        proposal_admission::{self, ProposalSource},
    },
    tx::AcceptedTransaction,
};

struct Work<'a> {
    source: &'a Source,
    genesis: &'a SignedBlock,
    input: AcceptedTransaction<'static>,
    clock: TimeSource,
}

impl Work<'_> {
    fn build(&self, peer: &Peer, view: u64, max_bytes: u32) -> Result<BuiltPayload> {
        let block = BlockBuilder::network_proposal(
            std::slice::from_ref(&self.input),
            view,
            self.genesis,
            self.clock.now(),
        )
        .ok_or_else(|| eyre!("proposal time overflow"))?
        .into_network_proposal();
        let bytes = payload::encode(&block)?;
        ensure!(
            bytes.len() <= max_bytes as usize,
            "proposal exceeds the genesis maximum"
        );
        let mut payload =
            PayloadBytes::from_untrusted(bytes).map_err(|e| eyre!("payload: {e:?}"))?;
        payload
            .admit(&peer.budget)
            .map_err(|e| eyre!("payload funding: {e:?}"))?;
        let admission = proposal_admission::capture(
            ProposalSource {
                instance: self.source.instance,
                epoch: self.source.config.epoch.id,
                height: HEIGHT,
                view,
                parent_hash: self.source.genesis_hash,
                parent_result: self.source.genesis_result,
                block_hash: None,
            },
            &payload,
            block.header().creation_time(),
            &self.clock,
            &peer.budget,
            None,
        )
        .map_err(|e| eyre!("proposal admission: {e:?}"))?;
        Ok(BuiltPayload { payload, admission })
    }
}

struct Replica {
    core: Core,
    peer: Peer,
}

impl Replica {
    fn start(work: &Work<'_>, mut peer: Peer, nonce: u64) -> Result<Self> {
        let source = work.source;
        ensure!(
            peer.len() == 0
                && peer.record.prepare.is_none()
                && peer.record.proposal.is_none()
                && peer.record.lock.is_none(),
            "genesis network already has work"
        );
        let init = Init {
            instance: source.instance,
            records: vec![(
                peer.key.clone(),
                RecordState::Present(peer.record_bytes.clone()),
                false,
            )],
            genesis_height: HEIGHT - 1,
            demotion_window: source.window,
            nonce,
            tip: CommittedTip {
                height: HEIGHT - 1,
                block_hash: source.genesis_hash,
                result: source.genesis_result,
                header: None,
                commit_qc: None,
            },
            configs: (HEIGHT..=HEIGHT + 1)
                .map(|h| (h, ConfigSlot::Ready(source.config.clone())))
                .collect(),
            recent_headers: vec![],
        };
        let (core, actions) = Core::new(
            LocalParams::for_committee_size(4),
            init,
            vec![peer.signer.clone()],
            source.boxed_crypto(),
            peer.budget.clone(),
            0,
            &[],
        )
        .map_err(|e| eyre!("cannot start prefix: {e:?}"))?;
        let status = core.status();
        ensure!(
            status.height == HEIGHT
                && status.signer.as_ref() == Some(&peer.key)
                && status.halted.is_none(),
            "validator could not resume from its original record: {status:?}"
        );
        // Finish the idle view before admitting work. Peers can stop at different instants.
        for action in actions {
            match action {
                Action::PersistSafety(record) => peer.persist(&record)?,
                Action::Halt(reason) => bail!("prefix startup halt: {reason:?}"),
                Action::LocalFault(reason) => bail!("prefix startup fault: {reason:?}"),
                _ => {}
            }
        }
        Ok(Self { core, peer })
    }

    fn step(
        &mut self,
        work: &Work<'_>,
        now: u64,
        event: Event,
        building: bool,
    ) -> Result<Option<Box<TimeoutVote>>> {
        let mut actions: VecDeque<_> = self.core.handle(now, event).into();
        let mut timeout = None;
        while let Some(action) = actions.pop_front() {
            let reply = match action {
                Action::PersistSafety(record) => {
                    self.peer.persist(&record)?;
                    continue;
                }
                Action::BuildPayload {
                    req,
                    height,
                    view,
                    max_bytes,
                    ..
                } if building => {
                    ensure!(height == HEIGHT, "unexpected prefix height");
                    Event::PayloadBuilt {
                        req,
                        payload: Some(work.build(&self.peer, view, max_bytes)?),
                    }
                }
                Action::BuildControlWitness { req, context } if building => {
                    Event::ControlWitnessBuilt {
                        req,
                        context,
                        witness: ControlWitness::empty(),
                    }
                }
                Action::AuthorPayload {
                    req,
                    config,
                    header,
                    payload,
                } => {
                    let authored = PayloadAuthoring::new(header, payload)
                        .complete(
                            work.source.instance,
                            &config,
                            &self.peer.budget,
                            &*work.source.crypto,
                            &*self.peer.signer,
                        )
                        .map_err(|(_, e)| eyre!("native authorship: {e:?}"))?;
                    Event::PayloadAuthored {
                        req,
                        body: authored.body,
                    }
                }
                Action::StoreBody { block } => {
                    self.peer.put(&block)?;
                    continue;
                }
                Action::Broadcast {
                    msg: WireMessage::Timeout(vote),
                    ..
                } => {
                    timeout = Some(vote);
                    continue;
                }
                Action::Halt(reason) => bail!("prefix halted: {reason:?}"),
                Action::LocalFault(reason) => bail!("prefix fault: {reason:?}"),
                Action::CommitBlock { .. }
                | Action::ReportEvidence(_)
                | Action::PayloadRejected { .. } => {
                    bail!("unexpected decision in an execution-delayed prefix")
                }
                // No payload delivery or execution completion before the partition heals.
                _ => continue,
            };
            actions.extend(self.core.handle(now, reply));
        }
        Ok(timeout)
    }
}

fn enter(
    replicas: &mut [Replica],
    work: &Work<'_>,
    now: u64,
    tc: &TimeoutCert,
    building: bool,
) -> Result<()> {
    let keys: Vec<_> = replicas.iter().map(|r| r.peer.key.clone()).collect();
    for (index, replica) in replicas.iter_mut().enumerate() {
        let from = keys[(index + 1) % keys.len()].clone();
        let msg = WireMessage::Tc(Box::new(tc.clone()));
        replica.step(work, now, Event::Message { from, msg }, building)?;
        let status = replica.core.status();
        ensure!(
            status.view == tc.view + 1 && status.high_qc_view.is_none() && status.height == HEIGHT,
            "timeout did not advance the unprepared prefix: {status:?}"
        );
        if building && status.leader.as_ref() == Some(&replica.peer.key) {
            ensure!(
                replica.peer.record.proposal_signature.is_some()
                    && replica
                        .peer
                        .record
                        .proposal
                        .as_ref()
                        .is_some_and(|p| p.view == status.view),
                "no signed proposal in view {}",
                status.view
            );
        }
    }
    Ok(())
}

/// Continue the idle genesis network offline until every member holds 4,090 distinct
/// ordinary proposals. Resume only the original stores, once all four devices finish.
///
/// # Errors
/// Returns a failure on any lost reservation, incorrect quorum, invalid source, refusal,
/// execution, unexpected progress, or change to the original installation.
pub fn populate(
    source: &Source,
    genesis: &SignedBlock,
    peers: Vec<Peer>,
    input: SignedTransaction,
) -> Result<Vec<Inventory>> {
    ensure!(peers.len() == 4, "F40 requires four distinct validators");
    let policy = CryptoAdmissionPolicyV1::new(vec![iroha_crypto::Algorithm::Ed25519])
        .map_err(|e| eyre!("test admission policy: {e:?}"))?;
    let input = AcceptedTransaction::accept(
        input,
        &NetworkId::from_genesis_hash(genesis.hash()),
        Duration::from_secs(10),
        Default::default(),
        &policy,
    )?;
    let work = Work {
        source,
        genesis,
        input,
        clock: TimeSource::new_system(),
    };
    let mut replicas = peers
        .into_iter()
        .enumerate()
        .map(|(index, peer)| Replica::start(&work, peer, index as u64 + 1))
        .collect::<Result<Vec<_>>>()?;
    if let Some(tc) = replicas
        .iter()
        .filter_map(|r| r.peer.record.high_tc.as_ref())
        .max_by_key(|tc| tc.view)
        .cloned()
    {
        enter(&mut replicas, &work, 0, &tc, false)?;
    }
    for step in 0..=FRESH_SLOTS * 4 {
        // Advance the virtual clock past the current capped deadline. A resumed timeout
        // is rebroadcast by its signer, never reconstructed from a view counter.
        let now = (step as u64 + 1) * 120_000;
        let votes = replicas
            .iter_mut()
            .map(|r| {
                r.step(&work, now, Event::Tick, false)?.ok_or_else(|| {
                    eyre!(
                        "missing timeout at step {step}, view {}",
                        r.core.status().view
                    )
                })
            })
            .collect::<Result<Vec<_>>>()?;
        let votes: Vec<_> = votes.iter().map(Box::as_ref).collect();
        let tc = form_tc(&*source.crypto, 4, &votes)
            .map_err(|e| eyre!("timeout at step {step}: {e:?}"))?;
        ensure!(
            tc.entries.len() == 3 && tc.high_pqc.is_none(),
            "incorrect prefix timeout quorum"
        );
        if step == FRESH_SLOTS * 4 {
            break;
        }
        enter(&mut replicas, &work, now, &tc, true)?;
        let total = replicas.iter().map(|r| r.peer.len()).sum::<usize>();
        ensure!(
            total == step + 1,
            "expected one new original at step {step}, found {total} total"
        );
        if total.is_multiple_of(1024) || total == 4 * FRESH_SLOTS {
            eprintln!(
                "F40 signed proposal files {total}/{} at view {}",
                FRESH_SLOTS * 4,
                tc.view + 1
            );
        }
    }
    replicas.into_iter().map(|r| r.peer.finish()).collect()
}
