//! Eight independent processes. The incoming validators start without a
//! genesis seat, pay to enter the election and supply all four readiness
//! signatures. Only the incumbent quorum may authorize the new seats.

use super::*;
use iroha_data_model::{
    block::consensus::{ConsensusMode, SumeragiRootScope},
    nexus::ValidatorCommitteePreparationV1,
    parameter::{Parameter, SumeragiParameter, system::SumeragiNposParameters},
    sumeragi::epoch::BeaconEpochBindingV1,
    sumeragi_finality::pq_beacon_parameter_v1,
};
use iroha_test_network::CommitteeValidatorP2pBootstrap;
use std::num::NonZeroU64;

#[path = "rotation/admission.rs"]
mod admission;
#[path = "rotation/audit.rs"]
mod audit;
#[path = "rotation/homes.rs"]
mod homes;
use admission::Admission;
use audit::Audit;
use homes::Homes;

const EPOCH: u64 = 8;
const BOUNDARY: u64 = 2 * EPOCH;
const FIRST: u64 = BOUNDARY + 1;
const LAST: u64 = 3 * EPOCH;

#[test]
#[ignore = "requires eight local iroha3d_pq processes and the iroha-stock operator"]
fn commissioned_pq_rotation_and_recovery_from_signed_genesis() -> Result<()> {
    run_game_gate(|| async {
        init_instruction_registry();
        let (network, admission) = build()?;
        let homes = Homes::commission(&network)?;
        let result = timeout(
            Duration::from_mins(45),
            exercise(&network, homes, &admission),
        )
        .await;
        network.shutdown().await;
        result.map_err(|_| eyre!("eight-validator PQ rotation timed out"))?
    })
}

fn build() -> Result<(Network, Admission)> {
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
    let builder = NetworkBuilder::new()
        .with_peers(4)
        .with_committee_validator_p2p_bootstrap(CommitteeValidatorP2pBootstrap::new(4)?)?
        .with_auto_populated_trusted_peers()
        .with_ml_dsa_validators()
        .with_genesis_keypair(stock_genesis::authority())
        .with_npos_consensus()
        // The fixture's four incumbents have no stake. All eligible seats
        // come from ordinary post-genesis registrations, before the freeze.
        .without_npos_genesis_bootstrap()
        .with_block_cadence(Duration::from_millis(500))
        .with_genesis_instruction(SetParameter::new(Parameter::Sumeragi(
            SumeragiParameter::EpochLengthBlocks(npos.epoch_length_blocks),
        )))
        .with_genesis_instruction(SetParameter::new(Parameter::Custom(
            npos.clone().into_custom_parameter(),
        )))
        .with_genesis_instruction(SetParameter::new(Parameter::Custom(
            pq_beacon_parameter_v1(),
        )))
        .with_config_layer(|layer| {
            layer.write(["snapshot", "mode"], "disabled").write(
                ["nexus", "storage", "local_budget_bytes"],
                1_073_741_824_i64,
            );
        });
    let (builder, admission) = Admission::configure(builder, &npos)?;
    let network = builder.build();
    ensure!(
        network.validators().len() == 4
            && network.committee_validators().len() == 4
            && network.observers().is_empty(),
        "expected exactly four genesis and four supplementary validators"
    );
    Ok((network, admission))
}

fn peers(network: &Network) -> impl Iterator<Item = &NetworkPeer> {
    network
        .validators()
        .iter()
        .chain(network.committee_validators())
}

async fn applied(network: &Network, at: u64) -> Result<()> {
    // ensure_blocks checks only running peers, and Kura can be ahead of
    // application. Require all eight live status endpoints at the exact cut.
    network.ensure_blocks(at).await?;
    timeout(network.sync_timeout(), async {
        for (index, peer) in peers(network).enumerate() {
            let reader = peer.client();
            loop {
                ensure!(peer.is_running(), "validator {index} exited before H{at}");
                let seen = height(&reader).await?;
                ensure!(seen <= at, "validator {index} passed H{at} at H{seen}");
                if seen == at {
                    break;
                }
                sleep(Duration::from_millis(100)).await;
            }
        }
        Ok::<_, eyre::Report>(())
    })
    .await
    .map_err(|_| eyre!("not all eight validators applied H{at}"))?
}

async fn exercise(network: &Network, homes: Homes, admission: &Admission) -> Result<()> {
    let mut audit = Audit::new(network, &homes)?;
    network.start_all().await?;
    applied(network, 1).await?;
    for (first, last) in [(2, EPOCH), (EPOCH + 1, BOUNDARY), (FIRST, LAST)] {
        for at in first..=last {
            admission.submit(network, at, audit.preparation()).await?;
            applied(network, at).await?;
        }
        homes.replicate(first, last).await?;
        audit.verify(network, &homes, admission, first, last)?;
        eprintln!("Verified all eight PQ archives through H{last}");
        if last == BOUNDARY {
            homes.verify_handoff(network)?;
            // Reopen one outgoing and one incoming operator from their own
            // stores at the cut. H17 must use the new credentials, even on
            // the first block after a complete signed-genesis replay.
            for peer in [&network.validators()[3], &network.committee_validators()[3]] {
                let layers: Vec<_> = network
                    .config_layers_for_peer(peer)
                    .map(|layer| ConfigLayer(layer.into_owned()))
                    .collect();
                peer.shutdown().await;
                ensure!(!peer.is_running(), "validator did not stop at the handoff");
                peer.start_checked(layers.iter(), None).await?;
                applied(network, BOUNDARY).await?;
            }
        }
    }
    homes.verify_successor()
}
