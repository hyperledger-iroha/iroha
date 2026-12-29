//! Four independent validators, two PQ elections and a paid Stock race.
//! Only the signed genesis parameters select the beacon. No dealer, private
//! row, proposal, opening or beacon inbox is supplied by the test harness.

use super::*;
use iroha_core::sumeragi::finality::pq::archive::beacon_name;
use iroha_data_model::{
    parameter::{SumeragiParameter, system::SumeragiNposParameters},
    sumeragi::epoch::{BeaconEpochBindingV1, ValidatorEpochDecisionV1},
    sumeragi_finality::{pq_beacon::MAX_FREEZE_BYTES, pq_beacon_parameter_v1},
};
use iroha_wallet::stock::{StockBeaconVerifierV1, StockHistoryPageV1};
use std::{collections::BTreeSet, num::NonZeroU64, time::Instant};

// H14/H15 overlap runtime activation and support. H30/H31 overlap the
// second paid join and Start. H32 is the checkpoint, H33 settlement.
const EPOCH: u64 = 16;
const FREEZE: u64 = EPOCH - 2;
const OPENING: u64 = EPOCH - 1;
const _: () = assert!(CHECKPOINT == 2 * EPOCH);

pub(super) fn configure(builder: NetworkBuilder) -> Result<NetworkBuilder> {
    let npos = SumeragiNposParameters {
        xor_asset_definition_id: iroha_config::parameters::defaults::nexus::fees::fee_asset_id()
            .parse()?,
        epoch_length_blocks: NonZeroU64::new(EPOCH).unwrap(),
        max_validators: 4,
        finality_margin_blocks: 1,
        evidence_horizon_blocks: EPOCH,
        activation_lag_blocks: 1,
        slashing_delay_blocks: EPOCH,
        ..Default::default()
    };
    npos.validate().map_err(|reason| eyre!(reason))?;
    Ok(builder
        .with_npos_consensus()
        .with_genesis_instruction(SetParameter::new(Parameter::Sumeragi(
            SumeragiParameter::EpochLengthBlocks(npos.epoch_length_blocks),
        )))
        .with_genesis_instruction(SetParameter::new(Parameter::Custom(
            npos.into_custom_parameter(),
        )))
        .with_genesis_instruction(SetParameter::new(Parameter::Custom(
            pq_beacon_parameter_v1(),
        ))))
}

// Re-read the stopped/restarted validator's own archive and compare it
// with a wallet that has only the selected public mirror and local pins.
pub(super) fn verify(deployment: &Deployment, through: u64) -> Result<()> {
    let policy = deployment.entry_policy()?;
    let pins: StockFinalityPolicyV1 = norito::decode_canonical_with_limits(
        &policy,
        norito::canonical_decode_limits(policy.len()),
    )?;
    let genesis = iroha_data_model::block::decode_framed_signed_block(&pins.genesis)?;
    let mut wallet = StockBeaconVerifierV1::new(
        &genesis,
        deployment.network,
        &pins.chain,
        pins.initial.clone(),
        pins.initial_keys.clone(),
    )?;
    let published = deployment
        .public
        .open_child(hex::encode(deployment.network.as_bytes()))?;
    let export = deployment.roots[3].open_child("export")?;
    let archive = export.open_child("archive")?;
    let committed = deployment.roots[3].open_child("beacon-committed")?;
    let mut verifier = Deployment::verifier(&pins, &export)?;
    let mut previous = None;
    let mut draws = 0;
    for height in 1..=through {
        let bytes = published.read(
            format!("history-{height}.stock"),
            StockFinalityPolicyV1::MAX_EVIDENCE_BYTES + 8,
        )?;
        ensure!(bytes.starts_with(&height.to_be_bytes()));
        let frame = &bytes[8..];
        if matches!(height % EPOCH, FREEZE | OPENING) {
            let mut stripped: StockHistoryPageV1 = norito::decode_canonical_with_limits(
                frame,
                norito::canonical_decode_limits(frame.len()),
            )?;
            let [step] = stripped.successors.as_mut_slice() else {
                return Err(eyre!("expected a single PQ step at {height}"));
            };
            ensure!(
                step.beacon.take().is_some(),
                "missing public evidence at {height}"
            );
            ensure!(
                wallet.advance(&stripped.encode_frame()?).is_err()
                    && wallet.height() == height - 1
                    && wallet.last_draw() == previous,
                "wallet advanced without the certified PQ evidence at {height}"
            );
        }
        ensure!(wallet.advance(frame)? == height);
        if height == 1 {
            continue;
        }
        let decision = PqArchivedDecisionV1::read(archive.path(), height)?;
        let block = decision.verify(&mut verifier)?;
        let schedule = &block.commitment().schedule;
        ensure!(
            schedule.current.authorization.beacon == BeaconEpochBindingV1::PqV1
                && verifier.last_beacon_draw() == wallet.last_draw(),
            "wrong authenticated beacon at {height}"
        );
        if matches!(height % EPOCH, FREEZE | OPENING) {
            let retained = committed.read(beacon_name(height), MAX_FREEZE_BYTES)?;
            ensure!(
                decision.beacon.as_deref() == Some(retained.as_slice()),
                "publisher substituted committed evidence at {height}"
            );
        } else {
            ensure!(decision.beacon.is_none());
        }
        if height % EPOCH == EPOCH - 1 {
            let draw = wallet.last_draw().ok_or_else(|| eyre!("missing PQ draw"))?;
            ensure!(previous != Some(draw), "reused an earlier draw");
            previous = Some(draw);
            draws += 1;
        }
        if height % EPOCH == 0 {
            let next = &schedule
                .boundary
                .as_ref()
                .ok_or_else(|| eyre!("missing PQ boundary"))?
                .next;
            // No seat readiness transaction was submitted. The first
            // election retains authority and the second cancels its
            // unprepared target without changing execution keys.
            let expected = if height == EPOCH {
                ValidatorEpochDecisionV1::Retain
            } else {
                ValidatorEpochDecisionV1::RetainAndCancel
            };
            ensure!(
                next.authorization.decision == expected
                    && next.authorization.first_height == height + 1
                    && next.committee == schedule.current.committee
                    && decision.next_keys.as_ref() == Some(&pins.initial_keys),
                "unexpected authority change at {height}"
            );
        }
        if height % EPOCH == 1 {
            let draw = previous.ok_or_else(|| eyre!("successor without draw"))?;
            ensure!(
                schedule.current.authorization.first_height == height
                    && schedule.current.leader_seed == draw.leader_seed(),
                "successor ignored the certified beacon at {height}"
            );
        }
    }
    ensure!(
        draws == 2,
        "expected two independently verified PQ elections"
    );
    if through > 2 * EPOCH {
        for root in &deployment.roots {
            await_retired_first_round(root)?;
        }
    }
    eprintln!("Stock wallet verified both PQ draws through height {through}");
    Ok(())
}

// Applying the second boundary starts the third round. Every live worker then
// removes the first round's private records and staged frames. The loop above
// already re-read that round's certified originals from the committed archive.
fn await_retired_first_round(root: &PrivateDirectory) -> Result<()> {
    let deliveries = root
        .open_child("beacon-custody")?
        .open_child("deliveries")?;
    let inbox = root.open_child("beacon-inbox")?;
    let staged = [EPOCH - 2, EPOCH - 1].map(|height| format!("-{height:020}"));
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        // The live owner may change either directory during a scan.
        if let (Ok(records), Ok(frames)) = (names(&deliveries), names(&inbox)) {
            let rounds = records
                .iter()
                .filter_map(|name| name.strip_prefix("deal-")?.get(..96))
                .collect::<BTreeSet<_>>();
            ensure!(!rounds.is_empty(), "the worker lost its current custody");
            if rounds.len() <= 2
                && frames
                    .iter()
                    .all(|name| staged.iter().all(|height| !name.contains(height)))
            {
                return Ok(());
            }
        }
        ensure!(
            Instant::now() < deadline,
            "a finished PQ round stayed in local custody"
        );
        std::thread::sleep(Duration::from_millis(200));
    }
}

fn names(directory: &PrivateDirectory) -> std::io::Result<Vec<String>> {
    let mut names = Vec::new();
    directory.visit_private_files(4096, |name, _| {
        names.push(name.to_string_lossy().into_owned());
        Ok(())
    })?;
    Ok(names)
}
