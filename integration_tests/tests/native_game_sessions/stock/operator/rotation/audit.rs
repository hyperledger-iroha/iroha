//! Independent verification from the original signed root, including
//! operators which are not voting at a given height.

use super::*;
use iroha_core::sumeragi::finality::pq::{PqVoteCollectorV1, archive::beacon_name};
use iroha_data_model::{
    sumeragi::epoch::{ValidatorCommitteeMemberV1, ValidatorEpochDecisionV1},
    sumeragi_finality::{
        VerifiedSumeragiBlock,
        pq_beacon::{MAX_FREEZE_BYTES, MAX_OPENING_BYTES},
    },
};

pub(super) struct Audit {
    incumbent: Vec<ValidatorCommitteeMemberV1>,
    incoming: Vec<ValidatorCommitteeMemberV1>,
    readers: Vec<SumeragiPqVerifierV1>,
    selected: Option<ValidatorCommitteePreparationV1>,
    approved_vote: Option<Vec<u8>>,
}

fn roster(peers: &[NetworkPeer]) -> Result<Vec<ValidatorCommitteeMemberV1>> {
    let mut seats = Vec::new();
    for peer in peers {
        let validator = peer.id();
        ensure!(
            validator.public_key().try_algorithm()? == Algorithm::MlDsa
                && peer.bls_public_key() == Some(validator.public_key()),
            "P2P and native ML-DSA identities differ"
        );
        seats.push(ValidatorCommitteeMemberV1 {
            validator,
            proof_of_possession: peer
                .bls_pop()
                .ok_or_else(|| eyre!("no native PoP"))?
                .to_vec(),
        });
    }
    seats.sort_by(|a, b| a.validator.cmp(&b.validator));
    ensure!(seats.len() == 4 && seats.windows(2).all(|s| s[0].validator != s[1].validator));
    Ok(seats)
}

impl Audit {
    pub(super) fn new(network: &Network, homes: &Homes) -> Result<Self> {
        let incumbent = roster(network.validators())?;
        let incoming = roster(network.committee_validators())?;
        let genesis = network.genesis().0;
        let (epoch, scope) = authenticated_genesis(&genesis)?.into_parts();
        ensure!(
            scope == SumeragiRootScope::Global
                && epoch.mode == ConsensusMode::Npos
                && epoch.committee == incumbent
                && epoch.authorization.last_height == homes.window.epoch
                && epoch.authorization.beacon == BeaconEpochBindingV1::PqV1
                && incoming
                    .iter()
                    .all(|a| incumbent.iter().all(|b| a.validator != b.validator)),
            "signed genesis must contain only the original four seats"
        );
        ensure!(
            homes.initial_keys().len() == 4
                && homes.successor_keys().len() == 4
                && homes
                    .initial_keys()
                    .iter()
                    .all(|k| !homes.successor_keys().contains(k)),
            "execution keys must all rotate"
        );
        let initial = SumeragiPqVerifierV1::new(
            &genesis,
            network.network_id(),
            network.chain_id().as_str(),
            epoch
                .committee
                .into_iter()
                .map(|seat| FinalityValidator {
                    public_key: seat.validator.public_key().clone(),
                    proof_of_possession: seat.proof_of_possession,
                })
                .collect(),
            homes.initial_keys().to_vec(),
        )?;
        initial.require_native_mldsa_without_bls_beacon()?;
        Ok(Self {
            incumbent,
            incoming,
            readers: vec![initial; 8],
            selected: None,
            approved_vote: None,
        })
    }

    pub(super) fn preparation(&self) -> Option<&ValidatorCommitteePreparationV1> {
        self.selected.as_ref()
    }

    // Preserve the exact bytes observed before live approvals. The native
    // proof needed to authenticate them is published with the later quorum.
    pub(super) async fn capture_approved_vote(
        &mut self,
        network: &Network,
        homes: &Homes,
    ) -> Result<()> {
        ensure!(
            homes.live_approvals && self.approved_vote.is_none(),
            "unexpected or duplicate vote capture"
        );
        let boundary = homes.window.boundary();
        let archive = homes
            .root(PREAPPROVED)
            .open_child("export")?
            .open_child("archive")?;
        let name = format!("vote-{boundary:020}.norito");
        timeout(network.sync_timeout(), async {
            loop {
                ensure!(
                    network.validators()[PREAPPROVED].is_running(),
                    "preapproved incumbent exited before its H{boundary} vote"
                );
                if let Some(frame) =
                    archive.read_optional(&name, PqVoteCollectorV1::MAX_FRAME_BYTES)?
                {
                    self.approved_vote = Some(frame.to_vec());
                    return Ok(());
                }
                sleep(Duration::from_millis(100)).await;
            }
        })
        .await
        .map_err(|_| eyre!("missing preapproved vote at H{boundary}"))?
    }

    pub(super) fn verify(
        &mut self,
        network: &Network,
        homes: &Homes,
        verify_paid: impl Fn(&SignedBlock) -> Result<()>,
        first: u64,
        last: u64,
    ) -> Result<()> {
        let window = homes.window;
        ensure!(
            2 <= first && first <= last && last <= window.last(),
            "invalid rotation audit range H{first}–H{last}"
        );
        // Keep only the eight authenticated cursors and the pending selection.
        // Different valid vote panels may be retained by each publisher.
        for at in first..=last {
            let mut digest = None;
            let mut voters = 0;
            for (index, peer) in peers(network).enumerate() {
                let root = homes.root(index);
                let export = root.open_child("export")?;
                let archive = export.open_child("archive")?;
                let reader = &mut self.readers[index];
                if at == 2 {
                    let bytes = export.read(
                        "genesis-proof.norito",
                        PqArchivedDecisionV1::MAX_NATIVE_BYTES,
                    )?;
                    reader.verify_genesis(&norito::decode_canonical_with_limits(
                        &bytes,
                        norito::canonical_decode_limits(bytes.len()),
                    )?)?;
                }
                ensure!(reader.authenticated_height() == Some(at - 1));
                let decision = PqArchivedDecisionV1::read(archive.path(), at)?;
                if index == 0 {
                    reject_stale_assignment(reader, &archive, &decision, homes, at)?;
                }
                if homes.live_approvals && at == window.boundary() && index == PREAPPROVED {
                    let frame = self
                        .approved_vote
                        .take()
                        .ok_or_else(|| eyre!("no vote captured before live approvals"))?;
                    let slot = self
                        .incumbent
                        .iter()
                        .position(|seat| seat.validator == peer.id())
                        .ok_or_else(|| eyre!("missing preapproved incumbent"))?;
                    let mut collector = PqVoteCollectorV1::new(
                        reader,
                        &decision.proof,
                        Some(homes.successor_keys()),
                    )?;
                    collector.accept(&frame)?;
                    ensure!(
                        collector.has_verified_slot(u8::try_from(slot)?),
                        "preapproval vote came from another seat"
                    );
                }
                let block = decision.verify(reader)?;
                let current = &block.commitment().schedule.current;
                let (expected, keys) = if at < window.first() {
                    (&self.incumbent, homes.initial_keys())
                } else {
                    (&self.incoming, homes.successor_keys())
                };
                ensure!(
                    block.height() == at
                        && current.authorization.epoch == (at - 1) / window.epoch
                        && current.authorization.authority_generation
                            == u64::from(at >= window.first())
                        && current.authorization.beacon == BeaconEpochBindingV1::PqV1
                        && &current.committee == expected
                        && reader.keys() == keys,
                    "wrong active assignment at H{at}, validator {index}"
                );
                let slot = expected.iter().position(|seat| seat.validator == peer.id());
                let signed = archive.read_optional(
                    format!("vote-{at:020}.norito"),
                    PqVoteCollectorV1::MAX_FRAME_BYTES,
                )?;
                ensure!(
                    signed.is_some() == slot.is_some(),
                    "missing active or unexpected observer vote at H{at}, validator {index}"
                );
                if let Some(slot) = slot {
                    // The local signer enters its own collector before any
                    // relayed votes. Verify that even the fourth seat signed.
                    ensure!(
                        decision.votes.iter().any(|(s, _)| usize::from(*s) == slot),
                        "local vote absent from verified certificate at H{at}, validator {index}"
                    );
                    voters += 1;
                }
                let bound = match window.epoch - at % window.epoch {
                    2 => Some(MAX_FREEZE_BYTES),
                    1 => Some(MAX_OPENING_BYTES),
                    _ => None,
                };
                if let Some(bound) = bound {
                    let retained = root
                        .open_child("beacon-committed")?
                        .read(beacon_name(at), bound)?;
                    ensure!(decision.beacon.as_deref() == Some(retained.as_slice()));
                } else {
                    ensure!(decision.beacon.is_none());
                }
                let tip = reader
                    .tip_digest()
                    .copied()
                    .ok_or_else(|| eyre!("no verified tip"))?;
                ensure!(
                    digest.replace(tip).is_none_or(|original| original == tip),
                    "divergent authenticated execution at H{at}, validator {index}"
                );
                // Inspect each replica's authenticated transaction, including
                // application traffic in the funded handoff scenario.
                verify_paid(block.block())?;
                if index == 0 && at % window.epoch == 0 {
                    check_boundary(
                        &block,
                        reader,
                        &decision,
                        homes,
                        &self.incoming,
                        &mut self.selected,
                    )?;
                }
            }
            ensure!(voters == 4, "missing active seat at H{at}");
        }
        Ok(())
    }
}

fn check_boundary(
    block: &VerifiedSumeragiBlock,
    reader: &SumeragiPqVerifierV1,
    decision: &PqArchivedDecisionV1,
    homes: &Homes,
    incoming: &[ValidatorCommitteeMemberV1],
    selected: &mut Option<ValidatorCommitteePreparationV1>,
) -> Result<()> {
    let at = block.height();
    let schedule = &block.commitment().schedule;
    let boundary = schedule
        .boundary
        .as_ref()
        .ok_or_else(|| eyre!("no boundary at H{at}"))?;
    let next = &boundary.next;
    let draw = reader
        .last_beacon_draw()
        .ok_or_else(|| eyre!("missing PQ draw"))?;
    let window = homes.window;
    let handoff = window.boundary();
    let keys = if at == window.epoch {
        homes.initial_keys()
    } else {
        homes.successor_keys()
    };
    ensure!(
        next.authorization.first_height == at + 1
            && next.authorization.last_height == at + window.epoch
            && next.authorization.beacon == BeaconEpochBindingV1::PqV1
            && next.leader_seed == draw.leader_seed()
            && decision.next_keys.as_deref() == Some(keys),
        "boundary ignored the draw or execution assignment at H{at}"
    );
    match at {
        h if h == window.epoch => ensure!(
            next.authorization.decision == ValidatorEpochDecisionV1::Retain
                && next.authorization.authority_generation == 0
                && next.committee == schedule.current.committee,
            "incumbents must retain the first preparation epoch"
        ),
        h if h == handoff => {
            let frozen = selected
                .as_ref()
                .ok_or_else(|| eyre!("missing original preparation"))?;
            ensure!(
                next.authorization.decision == ValidatorEpochDecisionV1::Activate
                    && next.authorization.authority_generation == 1
                    && next.authorization.transition_id
                        == frozen.transition_id().map_err(eyre::Report::msg)?
                    && next.committee == frozen.committee,
                "handoff did not activate the original complete selection"
            );
        }
        h if h == window.last() => {
            // The same four operators were selected again at the handoff.
            // Their earlier readiness cannot renew this new preparation.
            let pending = selected
                .take()
                .ok_or_else(|| eyre!("missing second preparation"))?;
            ensure!(
                next.authorization.decision == ValidatorEpochDecisionV1::RetainAndCancel
                    && next.authorization.transition_id
                        == pending.transition_id().map_err(eyre::Report::msg)?
                    && next.authorization.authority_generation == 1
                    && next.authorization.authority_id
                        == schedule.current.authorization.authority_id
                    && next.committee == incoming,
                "H{at} must cancel the unacknowledged H{handoff} selection and retain its voters"
            );
            return Ok(());
        }
        _ => return Err(eyre!("unexpected boundary")),
    }
    // The first two boundaries each freeze an election for the epoch after the next.
    // Save the exact preparation, including the draw, for the next boundary.
    let preparation = boundary
        .preparation
        .as_ref()
        .ok_or_else(|| eyre!("missing election at H{at}"))?;
    ensure!(
        preparation.selection_height == at
            && preparation.selection_epoch == at / window.epoch - 1
            && preparation.election_seed == draw.election_seed()
            && preparation.target_epoch == at / window.epoch + 1
            && preparation.first_height == at + window.epoch + 1
            && preparation.last_height == at + 2 * window.epoch
            && preparation.authority_generation == next.authorization.authority_generation + 1
            && preparation.committee == incoming,
        "wrong election interval, draw, generation or paid candidates at H{at}"
    );
    *selected = Some(preparation.clone());
    Ok(())
}

fn reject_stale_assignment(
    reader: &SumeragiPqVerifierV1,
    archive: &PrivateDirectory,
    decision: &PqArchivedDecisionV1,
    homes: &Homes,
    at: u64,
) -> Result<()> {
    if at == homes.window.boundary() {
        ensure!(
            reader
                .clone()
                .verify(&decision.proof, Some(homes.initial_keys()), &decision.votes)
                .is_err(),
            "accepted the retired assignment on a certified handoff"
        );
    } else if at == homes.window.first() {
        let old = PqArchivedDecisionV1::read(archive.path(), homes.window.boundary())?;
        ensure!(
            reader
                .clone()
                .verify(&decision.proof, None, &old.votes)
                .is_err(),
            "accepted the prior quorum on the first rotated execution"
        );
    }
    Ok(())
}
