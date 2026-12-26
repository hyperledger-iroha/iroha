//! One validator operator's genuine double-sign, delivered over the production peer transport.
//!
//! Consensus evidence has no HTTP, CLI or instruction entry: an honest core must itself
//! receive two conflicting messages signed by one committee key on an authenticated direct
//! peer session (`specs/sumeragi_evidence_api.md`). This fixture is that operator. It stops
//! one separately running, non-voting candidate process and speaks the unchanged P2P stack
//! under that process's own transport identity and effective configuration. Through it the
//! fixture delivers two Prepare votes for the next uncommitted height, both signed with the
//! offending validator's real consensus key. The offender's own daemon keeps running: the
//! second signature comes from a duplicate signer holding the same key, which is how a
//! validator double-signs in practice.
//!
//! No node carries a fault control. Detection, local retention, block admission and the
//! delayed slash are performed by the honest daemons' own production code.

use super::*;
use iroha::client::{SUMERAGI_EVIDENCE_LIST_MAX_LIMIT, SumeragiEvidenceListFilter};
use iroha::data_model::{
    block::consensus::{
        Evidence, EvidencePenaltyStatus, EvidenceRecord, EvidenceScope, PublicLaneStakingPolicy,
        RecordedEvidenceV1,
    },
    consensus::{NposConsensusEffects, NposPenaltyAction},
};
#[path = "peer_transport_config.rs"]
mod peer_transport_config;
use iroha_core::{
    IrohaNetwork,
    sumeragi::{
        crypto::{BlsCrypto, KeyPairSigner, core_key},
        driver::traits::{Frame, Net as _, SendOutcome},
        net::P2pNet,
    },
};
use iroha_futures::supervisor::Supervisor;
use iroha_p2p::{
    P2pIdentityKeys,
    network::message::{UpdatePeers, UpdateTopology},
};
use iroha_sumeragi::{
    crypto::{Crypto as _, Signer as _},
    message::{Evidence as NativeEvidence, TrafficClass, Vote, VoteKind, WireMessage},
    types::{Committee, Hash32, SIGNATURE_LEN, Signature},
};
use peer_transport_config::{handshake_capabilities, stopped_process_config};
use std::{collections::HashSet, sync::Arc};

/// The two conflicting signed votes and the single consensus slot they share.
pub struct DoubleSign {
    /// Validator whose real consensus key signed both votes.
    pub offender: PeerId,
    /// Uncommitted height both votes name; the offence height of the evidence.
    pub height: u64,
    first: Vote,
    second: Vote,
}

impl DoubleSign {
    fn evidence(&self) -> Result<Evidence> {
        Evidence::from_native(&NativeEvidence::VoteEquivocation(
            self.first.clone(),
            self.second.clone(),
        ))
        .map_err(|error| eyre!("canonical double-sign encoding failed: {error}"))
    }
}

/// Committed evidence of one double-sign after its mandatory penalty was applied.
pub struct AppliedPenalty {
    /// Height of the block that admitted the proof.
    pub admitted_height: u64,
    /// Height of the block that applied the slash.
    pub applied_height: u64,
    record: EvidenceRecord,
}

impl AppliedPenalty {
    /// The seven-seat restart precedes retirement of the original offence.
    pub(super) fn verify_restored_record(&self, restored: Option<&EvidenceRecord>) -> Result<()> {
        ensure!(
            restored == Some(&self.record),
            "restart lost or changed the original applied evidence record"
        );
        Ok(())
    }

    /// Authenticate the read-only evidence report against the original stake and every
    /// certified carrier. This disposable network has exactly one deliberate offence.
    pub(super) fn verify_history(
        &self,
        chain: &[CertifiedBlock],
        sign: &DoubleSign,
        owner: &AccountId,
        policy: &PublicLaneStakingPolicy,
        bond: u64,
    ) -> Result<Quantity> {
        let subject = chain
            .iter()
            .find(|block| block.height() == sign.height)
            .ok_or_else(|| eyre!("certified history omitted the offence height"))?;
        let qc = subject
            .commit_qc()
            .ok_or_else(|| eyre!("uncertified offence height"))?;
        let context = &subject.commitment().schedule.current;
        let member = context
            .committee
            .get(usize::try_from(sign.first.signer)?)
            .ok_or_else(|| eyre!("offender is outside the original certified committee"))?;
        ensure!(
            member.validator == sign.offender
                && self.record.attribution.authority_generation
                    == context.authorization.authority_id
                && sign.first.instance == qc.instance
                && sign.first.epoch == qc.epoch
                && sign.height < self.admitted_height
                && self.admitted_height == self.record.recorded_at_height
                && self.admitted_height.checked_add(SLASHING_DELAY) == Some(self.applied_height)
                && self.record.penalty_status
                    == (EvidencePenaltyStatus::Applied {
                        height: self.applied_height
                    })
                && chain
                    .last()
                    .is_some_and(|block| block.height() >= self.applied_height),
            "offence identity, historical authority or penalty interval differs"
        );
        let crypto = BlsCrypto::new();
        let key = crypto.admit(member.validator.public_key(), &member.proof_of_possession)?;
        for vote in [&sign.first, &sign.second] {
            ensure!(
                vote.instance == qc.instance
                    && vote.epoch == qc.epoch
                    && vote.height == sign.height
                    && vote.view == sign.first.view
                    && vote.signer == sign.first.signer
                    && vote.kind == VoteKind::Prepare
                    && crypto.verify(&key, &vote.preimage(), &vote.sig),
                "original double-sign failed historical signature verification"
            );
        }
        let proof = sign.evidence()?;
        ensure!(
            sign.first.value() != sign.second.value()
                && matches!(&self.record.evidence, RecordedEvidenceV1::Native(original) if original == &proof),
            "committed record substituted the original conflicting votes"
        );
        let slashed = committee_slashing::slash_of(bond)?;
        let mut staking = false;
        let mut npos = false;
        let mut registered = false;
        for (offset, block) in chain.iter().enumerate() {
            ensure!(
                block.height() == u64::try_from(offset)? + 1,
                "incomplete original penalty history"
            );
            let body = block.block();
            for (index, input) in body.network_entrypoints().enumerate() {
                let TransactionEntrypoint::External(tx) = input else {
                    continue;
                };
                let Executable::Instructions(instructions) = tx.instructions() else {
                    continue;
                };
                for instruction in instructions {
                    let isi = instruction.as_any();
                    if let Some(set) = isi.downcast_ref::<SetParameter>()
                        && let Parameter::Custom(custom) = set.inner()
                    {
                        if custom.id() == &PublicLaneStakingPolicy::parameter_id() {
                            ensure!(
                                !staking
                                    && block.height() == 1
                                    && PublicLaneStakingPolicy::from_custom_parameter(custom)?
                                        == *policy
                                    && policy.max_slash_bps == committee_slashing::SLASH_BPS,
                                "slash policy differs from the unique signed genesis policy"
                            );
                            staking = true;
                        } else if custom.id() == &SumeragiNposParameters::parameter_id() {
                            ensure!(
                                !npos
                                    && block.height() == 1
                                    && SumeragiNposParameters::from_custom_parameter(custom)?
                                        .is_some_and(|p| p.slashing_delay_blocks == SLASHING_DELAY
                                            && p.xor_asset_definition_id == policy.stake_asset_id),
                                "penalty delay or XOR differs from the signed NPoS policy"
                            );
                            npos = true;
                        }
                    }
                    let registration =
                        isi.downcast_ref::<RegisterPublicLaneValidator>()
                            .or_else(|| {
                                isi.downcast_ref::<RegisterPublicLaneCandidate>()
                                    .map(|r| &r.registration)
                            });
                    let Some(registration) = registration.filter(|r| r.peer_id == sign.offender)
                    else {
                        continue;
                    };
                    let plan = &registration.monetary_plan;
                    ensure!(
                        !registered
                            && block.height() < sign.height
                            && registration.lane_id == LaneId::SINGLE
                            && registration.validator == *owner
                            && registration.stake_account == *owner
                            && registration.initial_stake == Quantity::from(bond)
                            && plan.amount == registration.initial_stake
                            && plan.source_asset
                                == AssetId::new(policy.stake_asset_id.clone(), owner.clone())
                            && plan.destination_asset
                                == AssetId::new(
                                    policy.stake_asset_id.clone(),
                                    policy.stake_escrow_account_id.clone()
                                )
                            && (block.height() == 1
                                || (tx.authority() == owner
                                    && body
                                        .network_output_at(u32::try_from(index)?)
                                        .is_some_and(|(_, out)| out.result.0.is_ok()))),
                        "slash differs from the original registered owner or bonded XOR custody"
                    );
                    registered = true;
                }
            }
            self.verify_effects(
                body.header(),
                body.npos_consensus_effects(),
                &proof,
                sign,
                owner,
                &slashed,
            )?;
        }
        ensure!(
            staking && npos && registered,
            "missing original penalty policy or stake registration"
        );
        Ok(slashed)
    }

    /// Require one exact admission, then exactly one slash and its terminal marker.
    fn verify_effects(
        &self,
        header: iroha::data_model::block::BlockHeader,
        effects: Option<&NposConsensusEffects>,
        proof: &Evidence,
        sign: &DoubleSign,
        owner: &AccountId,
        amount: &Quantity,
    ) -> Result<()> {
        let height = header.height().get();
        let admissions = effects.map_or(&[][..], |effects| effects.evidence_admissions.as_slice());
        let actions = effects.map_or(&[][..], |effects| effects.penalty_actions.as_slice());
        if height == self.admitted_height {
            ensure!(
                admissions == std::slice::from_ref(proof)
                    && header.view_change_index() == self.record.recorded_at_view
                    && header.creation_time_ms == self.record.recorded_at_ms,
                "admission lacks the exact signed proof or original carrier metadata"
            );
        } else {
            ensure!(
                admissions.is_empty(),
                "unexpected or repeated evidence admission"
            );
        }
        if height == self.applied_height {
            let key = Hash::new_from_chunks(&[
                b"iroha:native-consensus-evidence:v1\0",
                proof.native_frame(),
            ]);
            ensure!(
                matches!(actions, [
                    NposPenaltyAction::ConsensusSlash(slash),
                    NposPenaltyAction::MarkConsensusEvidenceApplied(mark)
                ] if slash.evidence_key == key && slash.slash_id == key
                    && slash.peer_id == sign.offender && slash.signer == sign.first.signer
                    && slash.validator == *owner && slash.lane_id == LaneId::SINGLE
                    && slash.amount == *amount && mark.evidence_key == key && mark.height == height),
                "missing, duplicate or misattributed consensus slash and applied marker"
            );
        } else {
            ensure!(
                actions.is_empty(),
                "unexpected or repeated consensus penalty"
            );
        }
        Ok(())
    }
}

/// Stop exactly one original process and retain the same exit evidence as an all-seat stop.
async fn stop_process_cleanly(peer: &NetworkPeer) -> Result<()> {
    let id = peer.id();
    let mut events = peer.events();
    let pid = peer
        .process_id()
        .await
        .filter(|_| peer.is_running())
        .ok_or_else(|| eyre!("transport process {id} exited before its shutdown subscription"))?;
    let broker = peer.disposable_broker_shutdown_evidence().await;
    let log = peer.latest_stdout_log_path();
    peer.shutdown().await;
    verify_clean_peer_exit(&mut events).wrap_err_with(|| format!("process {id} shutdown"))?;
    let broker =
        broker.map_err(|error| eyre!("process {id} original broker capture failed: {error:#}"))?;
    peer.verify_disposable_broker_shutdown(&broker, pid)
        .wrap_err_with(|| format!("process {id} original broker shutdown"))?;
    ensure!(
        !peer.is_running()
            && peer.process_id().await.is_none()
            && log.is_some()
            && peer.latest_stdout_log_path() == log,
        "process {id} retained a process or replaced its original boot log during shutdown"
    );
    Ok(())
}

async fn consensus_status(
    peer: &NetworkPeer,
    deadline: Instant,
) -> Result<iroha::data_model::sumeragi::SumeragiStatus> {
    let client = peer.client().client().with_request_deadline(deadline);
    read_on_dedicated_thread(move || client.get_sumeragi_status())
        .await
        .wrap_err_with(|| format!("consensus status worker failed for voter {}", peer.id()))
}

/// Observe the bounded roster concurrently while the evidence is in the view window.
/// Keep each voter paired with its result in roster order across successive polls.
#[expect(
    clippy::future_not_send,
    reason = "the future of an `AsyncFn` cannot be bounded as `Send`; every caller awaits this in place"
)]
async fn observe_witnesses<W: Copy, T>(
    witnesses: &[W],
    deadline: Instant,
    phase: &str,
    read: impl AsyncFn(W, Instant) -> Result<T>,
) -> Result<Vec<(W, T)>> {
    let reads = witnesses.iter().enumerate().map(|(index, &witness)| {
        let read = &read;
        async move {
            let status = committee_observation_until(deadline, read(witness, deadline))
                .await
                .flatten()
                .wrap_err_with(|| format!("double-sign {phase}, witness {index}"))?;
            Ok((witness, status))
        }
    });
    futures_util::future::try_join_all(reads).await
}

/// Keep the first positive observation even after Core prunes the evidence key.
/// An unconfirmed witness can receive the same pair only within its vote window.
fn witnessed_double_sign(
    retained: bool,
    before: u64,
    observed: u64,
    signed_view: u64,
    current_view: u64,
) -> Result<bool> {
    let expected = before
        .checked_add(1)
        .ok_or_else(|| eyre!("evidence count overflow"))?;
    ensure!(
        observed <= expected,
        "voter reported an unrelated consensus offence"
    );
    if retained || observed == expected {
        return Ok(true);
    }
    ensure!(
        current_view.abs_diff(signed_view) <= 1,
        "voter in view {current_view} missed the double-sign in view {signed_view}"
    );
    Ok(false)
}

/// Double-sign the next uncommitted height as `offender` through `carrier`'s transport.
///
/// `tip` is the caller's independently authenticated committed tip. Every other voter of its
/// committee must have applied it and no later block; each receives both votes directly and
/// must retain the conflict for delivery to succeed. The votes name the view
/// the voters report once the transport is authenticated. Exactly one pair is signed: a
/// failed delivery fails the fixture and never signs a second offence.
#[cfg(unix)]
pub async fn double_sign(
    network: &Network,
    carrier: &PeerId,
    offender: &PeerId,
    tip: &CertifiedBlock,
) -> Result<DoubleSign> {
    let deadline = Instant::now() + WAIT;
    let schedule = &tip.commitment().schedule;
    let roster = schedule
        .current
        .committee
        .iter()
        .map(|seat| seat.validator.clone())
        .collect::<Vec<_>>();
    let certificate = tip
        .commit_qc()
        .ok_or_else(|| eyre!("authenticated tip retained no commit certificate"))?;
    ensure!(
        roster.contains(offender)
            && !roster.contains(carrier)
            && certificate.height == tip.height()
            && schedule.boundary.is_none(),
        "double-sign requires a current voter, a non-voting transport and a successor in the tip's own epoch"
    );
    let height = tip
        .height()
        .checked_add(1)
        .ok_or_else(|| eyre!("offence height overflow"))?;
    let carrier_process = exact_process_roster(network, std::slice::from_ref(carrier))?[0];
    let offender_process = exact_process_roster(network, std::slice::from_ref(offender))?[0];
    let witnesses = roster
        .iter()
        .filter(|peer| *peer != offender)
        .cloned()
        .collect::<Vec<_>>();
    let witness_processes = exact_process_roster(network, &witnesses)?;
    let observe = |phase| observe_witnesses(&witness_processes, deadline, phase, consensus_status);

    // Every voter must have applied the authenticated tip, and none may have passed it.
    loop {
        let mut applying = false;
        for (process, status) in observe("tip application").await? {
            ensure!(
                status.instance == certificate.instance.0
                    && status.applied_height <= tip.height()
                    && status.height <= height
                    && status.halted.is_none(),
                "voter {} left the authenticated tip before the offence",
                process.id()
            );
            applying |= status.applied_height < tip.height() || status.height < height;
        }
        if !applying {
            break;
        }
        ensure!(
            Instant::now() < deadline,
            "voters did not all reach the authenticated tip"
        );
        sleep(POLL).await;
    }

    let committee = Committee::new(
        roster
            .iter()
            .map(|peer| core_key(peer.public_key()))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| eyre!("authenticated committee key: {error}"))?,
    )
    .map_err(|error| eyre!("authenticated committee: {error:?}"))?;
    let signer = KeyPairSigner::new(
        offender_process
            .bls_key_pair()
            .ok_or_else(|| eyre!("offender has no real consensus key"))?,
    )
    .map_err(|error| eyre!("offender consensus key: {error}"))?;
    let index = committee
        .index_of(signer.public_key())
        .ok_or_else(|| eyre!("offender key is not a member of the authenticated committee"))?;
    let signed = |view: u64, label: &[u8]| -> Result<Vote> {
        ensure!(
            Instant::now() < deadline,
            "offence signing deadline elapsed"
        );
        let mut vote = Vote {
            kind: VoteKind::Prepare,
            instance: certificate.instance,
            epoch: certificate.epoch,
            height,
            view,
            block_hash: Hash32(Hash::new_from_chunks(&[b"double-signed block", label]).into()),
            result: Hash32(Hash::new_from_chunks(&[b"double-signed result", label]).into()),
            signer: index,
            sig: Signature([0; SIGNATURE_LEN]),
        };
        vote.sig = signer
            .sign(&vote.preimage())
            .map_err(|error| eyre!("offender signature: {error:?}"))?;
        Ok(vote)
    };

    stop_process_cleanly(carrier_process).await?;
    let config = stopped_process_config(carrier_process)?;
    ensure!(
        carrier_process.p2p_address() == *config.network.address.value(),
        "transport process configuration lost its original peer address"
    );
    let genesis = network.genesis();
    let capabilities = handshake_capabilities(&config, &genesis.0)?;
    let targets = witness_processes
        .iter()
        .map(|process| process.network_peer_id())
        .collect::<HashSet<_>>();
    let mut supervisor = Supervisor::new();
    let (endpoint, child) = IrohaNetwork::start_with_crypto_and_initial_authorities(
        P2pIdentityKeys::new(
            carrier_process
                .bls_key_pair()
                .ok_or_else(|| eyre!("transport process has no peer identity key"))?
                .clone(),
            carrier_process.soranet_transport_key_pair().clone(),
        )
        .map_err(|error| eyre!("transport identity: {error}"))?,
        config.network.clone(),
        network.network_id(),
        capabilities,
        targets.clone(),
        targets.clone(),
        None,
        supervisor.shutdown_signal(),
    )
    .await
    .map_err(|error| eyre!("start the transport endpoint: {error}"))?;
    supervisor.monitor(child);

    let delivered = async {
        endpoint.update_topology(UpdateTopology(targets.clone()));
        endpoint.update_peers_addresses(UpdatePeers(
            witness_processes
                .iter()
                .map(|process| (process.network_peer_id(), process.p2p_address()))
                .collect(),
        ));
        let mut online = endpoint.online_peers_receiver();
        tokio::time::timeout_at(deadline.into(), async {
            loop {
                if targets
                    .iter()
                    .all(|id| online.borrow().iter().any(|peer| peer.id() == id))
                {
                    return Ok::<_, eyre::Report>(());
                }
                online
                    .changed()
                    .await
                    .map_err(|_| eyre!("transport endpoint closed before every voter connected"))?;
            }
        })
        .await
        .wrap_err("voters did not all authenticate the transport endpoint")??;

        // Sign only now, with every session already authenticated. An uncommitted height is
        // not a fixed slot: voters keep rotating views without work, and a core accepts a
        // vote only within one view of its own. The highest view any voter reports is
        // inside every voter's window while their views differ by at most one.
        let (view, reported) = loop {
            let mut views = Vec::with_capacity(witness_processes.len());
            let mut reported = Vec::with_capacity(witness_processes.len());
            for (process, status) in observe("view convergence").await? {
                ensure!(
                    status.height == height
                        && status.applied_height == tip.height()
                        && status.halted.is_none(),
                    "voter {} left the authenticated tip before the offence",
                    process.id()
                );
                views.push(status.view);
                reported.push(status.footprint.evidence_keys);
            }
            let highest = *views
                .iter()
                .max()
                .ok_or_else(|| eyre!("committee has no witness besides the offender"))?;
            if views.iter().all(|view| highest - view <= 1) {
                break (highest, reported);
            }
            ensure!(
                Instant::now() < deadline,
                "voters did not converge within one view of each other"
            );
            sleep(POLL).await;
        };
        let first = signed(view, b"first")?;
        let second = signed(view, b"second")?;
        ensure!(
            first.value() != second.value(),
            "the two votes must sign different values in one slot"
        );

        let transport = P2pNet::new(endpoint.clone());
        let frame = |vote: &Vote| -> Result<Frame> {
            Ok(Frame {
                instance: vote.instance,
                class: TrafficClass::Control,
                bytes: Arc::from(
                    WireMessage::Vote(vote.clone())
                        .encode()
                        .map_err(|error| eyre!("encode the signed vote: {error}"))?,
                ),
            })
        };
        let frames = [frame(&first)?, frame(&second)?];
        // Admission only transfers a frame into the local transport queue.
        // Reuse the same signed pair until each witness reports the conflict.
        let mut retained = vec![false; witness_processes.len()];
        loop {
            for (process, confirmed) in witness_processes.iter().zip(&retained) {
                if *confirmed {
                    continue;
                }
                let recipient = core_key(process.network_peer_id().public_key())
                    .map_err(|error| eyre!("voter transport key: {error}"))?;
                for frame in &frames {
                    ensure!(
                        Instant::now() < deadline,
                        "offence delivery deadline elapsed"
                    );
                    ensure!(
                        matches!(transport.send(&recipient, frame), SendOutcome::Admitted),
                        "the transport refused a signed vote for voter {}",
                        process.id()
                    );
                }
            }
            let observations = observe("evidence retention").await?;
            for (index, (process, status)) in observations.into_iter().enumerate() {
                ensure!(
                    status.height == height && status.applied_height == tip.height(),
                    "voter {} left the double-signed height before every voter retained the conflict",
                    process.id()
                );
                retained[index] = witnessed_double_sign(
                    retained[index],
                    reported[index],
                    status.footprint.evidence_keys,
                    view,
                    status.view,
                )
                .wrap_err_with(|| format!("evidence retention for voter {}", process.id()))?;
            }
            ensure!(
                Instant::now() < deadline,
                "voters did not all retain the conflicting signed votes"
            );
            if retained.iter().all(|retained| *retained) {
                return Ok((first, second));
            }
            sleep(POLL).await;
        }
    }
    .await;
    supervisor.shutdown_signal().send();
    let closed = supervisor
        .start()
        .await
        .map_err(|error| eyre!("transport endpoint shutdown: {error:?}"));
    // Restore the carrier for the network's shutdown census even if delivery failed.
    // Its original address must first be released by the temporary endpoint.
    let restored = async {
        closed?;
        // Reuse the retained genesis. Supplying it again lets start_checked
        // accept old Kura blocks before this boot can serve HTTP or shut down cleanly.
        tokio::time::timeout(
            network.peer_startup_timeout(),
            carrier_process.start_checked(network.config_layers_for_peer(carrier_process), None),
        )
        .await
        .wrap_err("transport process restart did not reach HTTP readiness")?
        .wrap_err("restart the original transport process")
    }
    .await;
    let (first, second) = match (delivered, restored) {
        (Ok(votes), Ok(())) => votes,
        (Err(error), Ok(())) | (Ok(_), Err(error)) => return Err(error),
        (Err(error), Err(cleanup)) => {
            return Err(error).wrap_err(format!("carrier cleanup also failed: {cleanup:#}"));
        }
    };
    Ok(DoubleSign {
        offender: offender.clone(),
        height,
        first,
        second,
    })
}

/// Read the committed record of exactly this double-sign, if a block has admitted it.
///
/// The evidence list is a node-local operator read that only the node's own key may sign, so it
/// goes through `reader`'s own client, never an account client re-pointed at another node.
pub(super) async fn committed_record(
    reader: &NetworkPeer,
    sign: &DoubleSign,
    deadline: Instant,
) -> Result<Option<EvidenceRecord>> {
    let client = reader.client().client().with_request_deadline(deadline);
    // One explicit maximal page: a qualification network retains far fewer records, and a
    // truncated page must never be read as absence.
    let page = committee_observation_until(
        deadline,
        read_on_dedicated_thread(move || {
            client.get_sumeragi_evidence_list_wire(SumeragiEvidenceListFilter {
                limit: Some(SUMERAGI_EVIDENCE_LIST_MAX_LIMIT),
                ..SumeragiEvidenceListFilter::default()
            })
        }),
    )
    .await?
    .wrap_err("committed evidence worker failed")?;
    ensure!(
        page.total == u64::try_from(page.items.len())?,
        "committed evidence exceeds the one page this fixture reads"
    );
    ensure!(
        page.items.len() <= 1,
        "one double-sign produced more than one committed evidence record"
    );
    let Some(record) = page.items.into_iter().next() else {
        return Ok(None);
    };
    let RecordedEvidenceV1::Native(proof) = &record.evidence else {
        return Err(eyre!("double-sign was recorded as non-native evidence"));
    };
    let NativeEvidence::VoteEquivocation(left, right) = proof
        .decode_native()
        .map_err(|error| eyre!("decode the committed proof: {error}"))?
    else {
        return Err(eyre!("double-sign was recorded as a different offence"));
    };
    ensure!(
        ((left == sign.first && right == sign.second)
            || (left == sign.second && right == sign.first))
            && record.attribution.scope == EvidenceScope::Root
            && record.attribution.height == sign.height
            && record.attribution.instance == sign.first.instance.0
            && record.attribution.epoch == sign.first.epoch.epoch
            && record.attribution.context_id == sign.first.epoch.context.0
            && record.attribution.offenders.len() == 1
            && record.attribution.offenders[0].peer_id == sign.offender
            && record.attribution.offenders[0].signer == sign.first.signer
            && record.attribution.offenders[0].lane_stake.is_none()
            && !record.attribution.safety_violation,
        "committed evidence is not the exact original double-sign attributed to its one signer"
    );
    Ok(Some(record))
}

/// Drive separately paid heights until the proof is admitted and its delayed slash applied.
///
/// A block led by the offender carries no admission, so the proof may enter one or more
/// heights after the offence. The penalty must then follow exactly `slashing_delay_blocks`
/// later. Every height is ordinary paid work signed by the current exact quorum. Committed
/// evidence is read through the honest `reader` node's own operator client.
pub async fn await_applied_penalty(
    network: &Network,
    voters: &[PeerId],
    reader: &NetworkPeer,
    sign: &DoubleSign,
    slashing_delay_blocks: u64,
) -> Result<AppliedPenalty> {
    let mut height = sign
        .height
        .checked_sub(1)
        .ok_or_else(|| eyre!("invalid offence height"))?;
    // Each voter leads at most once in a rotation; the delay then elapses.
    let bound = sign
        .height
        .checked_add(u64::try_from(voters.len())?)
        .and_then(|last| last.checked_add(slashing_delay_blocks))
        .ok_or_else(|| eyre!("penalty observation bound overflow"))?;
    loop {
        if let Some(record) = committed_record(reader, sign, Instant::now() + WAIT).await? {
            ensure!(
                record.recorded_at_height > sign.height && record.recorded_at_height <= height,
                "evidence was recorded outside the paid heights after its offence"
            );
            let due = record
                .recorded_at_height
                .checked_add(slashing_delay_blocks)
                .ok_or_else(|| eyre!("penalty due height overflow"))?;
            match record.penalty_status {
                EvidencePenaltyStatus::Applied { height: applied } => {
                    ensure!(
                        applied == due && applied <= height,
                        "the mandatory penalty did not follow the signed slashing delay"
                    );
                    return Ok(AppliedPenalty {
                        admitted_height: record.recorded_at_height,
                        applied_height: applied,
                        record,
                    });
                }
                EvidencePenaltyStatus::Pending => {
                    ensure!(height < due, "the mandatory penalty is overdue")
                }
            }
        }
        ensure!(
            height < bound,
            "no honest leader admitted the retained double-sign"
        );
        height += 1;
        advance_to_height(network, voters, height).await?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha::data_model::{
        block::{
            BlockHeader,
            consensus::{EvidenceAttribution, EvidenceOffender},
        },
        consensus::{
            NposConsensusSlashAction, NposMarkConsensusEvidenceAppliedAction, NposPenaltyActions,
        },
    };
    use iroha_core::sumeragi::test_chain::fixture_keys;
    use iroha_sumeragi::types::EpochId;

    #[test]
    fn unconfirmed_votes_can_only_repeat_in_the_original_view_window() -> Result<()> {
        // One witness saw both original frames. Another missed one of them.
        let confirmed = witnessed_double_sign(false, 0, 1, 7, 7)?;
        assert!(confirmed);
        for current in 6..=8 {
            assert!(!witnessed_double_sign(false, 0, 0, 7, current)?);
        }
        assert!(witnessed_double_sign(false, 0, 1, 7, 8)?);
        assert!(witnessed_double_sign(confirmed, 0, 0, 7, 9)?);
        assert!(witnessed_double_sign(false, 0, 0, 7, 9).is_err());
        assert!(witnessed_double_sign(false, 0, 0, 7, 5).is_err());
        assert!(witnessed_double_sign(confirmed, 0, 2, 7, 8).is_err());
        assert!(witnessed_double_sign(false, u64::MAX, 0, 7, 7).is_err());
        Ok(())
    }

    #[tokio::test]
    async fn witness_reads_overlap_and_preserve_roster_order() -> Result<()> {
        let deadline = Instant::now() + WAIT;
        let release_first = tokio::sync::Notify::new();
        let completed = std::cell::Cell::new(0);
        let batch = observe_witnesses(
            &[2, 0, 1],
            deadline,
            "evidence retention",
            async |witness, cutoff| {
                assert_eq!(cutoff, deadline);
                if witness == 2 {
                    release_first.notified().await;
                }
                completed.set(completed.get() + 1);
                Ok(witness + 10)
            },
        );
        tokio::pin!(batch);
        assert!(futures_util::poll!(&mut batch).is_pending());
        assert_eq!(completed.get(), 2, "both later witnesses must finish first");
        release_first.notify_one();
        assert_eq!(batch.await?, [(2, 12), (0, 10), (1, 11)]);
        Ok(())
    }

    #[tokio::test]
    async fn witness_reads_reject_expired_dispatch_and_preserve_phase_and_error() {
        let expired = observe_witnesses(
            &[0],
            Instant::now(),
            "view convergence",
            async |_, _| -> Result<()> { panic!("expired read was dispatched") },
        )
        .await
        .unwrap_err();
        let message = format!("{expired:#}");
        assert!(message.contains("view convergence, witness 0"));
        assert!(message.contains("original read deadline"));

        let failed = observe_witnesses(
            &[2, 0, 1],
            Instant::now() + WAIT,
            "evidence retention",
            async |witness, _| {
                ensure!(witness != 0, "status unavailable");
                Ok(witness)
            },
        )
        .await
        .expect_err("one failed witness invalidates the whole observation");
        let message = format!("{failed:#}");
        assert!(message.contains("evidence retention, witness 1"));
        assert!(message.contains("status unavailable"));
    }

    #[test]
    fn certified_effects_require_one_original_admission_and_one_exact_delayed_slash() -> Result<()>
    {
        let keys = fixture_keys();
        let signer = KeyPairSigner::new(&keys[0])?;
        let vote = |tag| -> Result<Vote> {
            let mut vote = Vote {
                kind: VoteKind::Prepare,
                instance: Hash32([1; 32]),
                epoch: EpochId {
                    epoch: 0,
                    context: Hash32([2; 32]),
                },
                height: 3,
                view: 1,
                block_hash: Hash32([tag; 32]),
                result: Hash32([tag; 32]),
                signer: 0,
                sig: Signature([0; SIGNATURE_LEN]),
            };
            vote.sig = signer
                .sign(&vote.preimage())
                .map_err(|error| eyre!("{error:?}"))?;
            Ok(vote)
        };
        let sign = DoubleSign {
            offender: PeerId::new(keys[0].public_key().clone()),
            height: 3,
            first: vote(3)?,
            second: vote(4)?,
        };
        let proof = sign.evidence()?;
        let NativeEvidence::VoteEquivocation(left, right) = proof
            .decode_native()
            .map_err(|error| eyre!("decode the original proof: {error}"))?
        else {
            return Err(eyre!("double-sign proof changed offence kind"));
        };
        assert!(
            (left == sign.first && right == sign.second)
                || (left == sign.second && right == sign.first)
        );
        let key = Hash::new_from_chunks(&[
            b"iroha:native-consensus-evidence:v1\0",
            proof.native_frame(),
        ]);
        let penalty = AppliedPenalty {
            admitted_height: 4,
            applied_height: 5,
            record: EvidenceRecord {
                evidence: RecordedEvidenceV1::Native(proof.clone()),
                attribution: EvidenceAttribution {
                    scope: EvidenceScope::Root,
                    instance: sign.first.instance.0,
                    height: 3,
                    epoch: 0,
                    context_id: sign.first.epoch.context.0,
                    authority_generation: [5; 32],
                    offenders: vec![EvidenceOffender {
                        signer: 0,
                        peer_id: sign.offender.clone(),
                        lane_stake: None,
                    }],
                    safety_violation: false,
                },
                recorded_at_height: 4,
                recorded_at_view: 1,
                recorded_at_ms: 4_000,
                penalty_status: EvidencePenaltyStatus::Applied { height: 5 },
            },
        };
        penalty.verify_restored_record(Some(&penalty.record))?;
        assert!(penalty.verify_restored_record(None).is_err());
        for mutation in 0..4 {
            let mut restored = penalty.record.clone();
            match mutation {
                0 => restored.penalty_status = EvidencePenaltyStatus::Pending,
                1 => restored.penalty_status = EvidencePenaltyStatus::Applied { height: 6 },
                2 => restored.attribution.authority_generation = [6; 32],
                _ => restored.recorded_at_height = 3,
            }
            assert!(penalty.verify_restored_record(Some(&restored)).is_err());
        }
        let owner = ALICE_ID.clone();
        let amount = Quantity::from(100_u64);
        let check = |height, admissions, actions| {
            let header = BlockHeader::new(
                NonZeroU64::new(height).unwrap(),
                None,
                None,
                height * 1000,
                1,
            );
            let effects = NposConsensusEffects {
                evidence_admissions:
                    iroha::data_model::consensus::NposEvidenceAdmissions::from_untrusted(admissions),
                penalty_actions: NposPenaltyActions::from_untrusted(actions),
                ..Default::default()
            };
            penalty.verify_effects(header, Some(&effects), &proof, &sign, &owner, &amount)
        };
        check(4, vec![proof.clone()], vec![])?;
        assert!(check(4, vec![], vec![]).is_err());
        assert!(check(4, vec![proof.clone(), proof.clone()], vec![]).is_err());
        assert!(check(6, vec![proof.clone()], vec![]).is_err());
        let slash = NposPenaltyAction::ConsensusSlash(NposConsensusSlashAction {
            evidence_key: key,
            signer: 0,
            peer_id: sign.offender.clone(),
            lane_id: LaneId::SINGLE,
            validator: owner.clone(),
            slash_id: key,
            amount: amount.clone(),
        });
        let mark = NposPenaltyAction::MarkConsensusEvidenceApplied(
            NposMarkConsensusEvidenceAppliedAction {
                evidence_key: key,
                height: 5,
            },
        );
        check(5, vec![], vec![slash.clone(), mark.clone()])?;
        assert!(check(6, vec![], vec![slash.clone(), mark.clone()]).is_err());
        assert!(check(5, vec![], vec![slash.clone()]).is_err());
        assert!(check(5, vec![], vec![slash.clone(), slash.clone(), mark.clone()]).is_err());
        for mutation in 0..8 {
            let mut actions = vec![slash.clone(), mark.clone()];
            let [
                NposPenaltyAction::ConsensusSlash(slash),
                NposPenaltyAction::MarkConsensusEvidenceApplied(mark),
            ] = actions.as_mut_slice()
            else {
                unreachable!()
            };
            let foreign = Hash::new(b"another offence");
            match mutation {
                0 => slash.amount = 99_u64.into(),
                1 => slash.validator = iroha_test_samples::BOB_ID.clone(),
                2 => slash.signer = 1,
                3 => slash.peer_id = PeerId::new(keys[1].public_key().clone()),
                4 => slash.evidence_key = foreign,
                5 => slash.slash_id = foreign,
                6 => mark.evidence_key = foreign,
                _ => mark.height = 6,
            }
            assert!(
                check(5, vec![], actions).is_err(),
                "accepted mutation {mutation}"
            );
        }
        let policy = committee_slashing::signed_policy(&TAIRA_XOR.parse()?);
        assert!(
            penalty
                .verify_history(&[], &sign, &owner, &policy, 1000)
                .is_err()
        );
        Ok(())
    }
}
