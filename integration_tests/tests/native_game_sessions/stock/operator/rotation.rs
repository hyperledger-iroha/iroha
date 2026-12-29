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
#[path = "rotation/race.rs"]
mod race;
use admission::Admission;
use audit::Audit;
use homes::Homes;

#[derive(Clone, Copy)]
struct Window {
    epoch: u64,
    ready_first: u64,
}

impl Window {
    const fn boundary(self) -> u64 {
        2 * self.epoch
    }
    const fn first(self) -> u64 {
        self.boundary() + 1
    }
    const fn last(self) -> u64 {
        3 * self.epoch
    }
}

const EPOCH: u64 = 8;
const BOUNDARY: u64 = 2 * EPOCH;
const FIRST: u64 = BOUNDARY + 1;
const LAST: u64 = 3 * EPOCH;
// Index in the launch order. The signed committee uses canonical PeerId order.
const PREAPPROVED: usize = 3;

#[test]
#[ignore = "requires eight local iroha3d_pq processes and the iroha-stock operator"]
fn commissioned_pq_rotation_and_recovery_from_signed_genesis() -> Result<()> {
    run_game_gate(|| async {
        init_instruction_registry();
        let window = Window {
            epoch: EPOCH,
            ready_first: EPOCH + 1,
        };
        let (network, admission) = build(NetworkBuilder::new().with_peers(4), window)?;
        let homes = Homes::commission(&network, window, [0x51; 32], 2, true)?;
        let result = timeout(
            Duration::from_mins(45),
            exercise(&network, homes, &admission),
        )
        .await;
        network.shutdown().await;
        result.map_err(|_| eyre!("eight-validator PQ rotation timed out"))?
    })
}

fn build(builder: NetworkBuilder, window: Window) -> Result<(Network, Admission)> {
    let npos = SumeragiNposParameters {
        xor_asset_definition_id: iroha_config::parameters::defaults::nexus::fees::fee_asset_id()
            .parse()?,
        epoch_length_blocks: NonZeroU64::new(window.epoch).unwrap(),
        max_validators: 4,
        finality_margin_blocks: 1,
        evidence_horizon_blocks: window.epoch,
        activation_lag_blocks: 1,
        slashing_delay_blocks: window.epoch,
        ..Default::default()
    };
    npos.validate().map_err(|reason| eyre!(reason))?;
    let builder = builder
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
    let (builder, admission) = Admission::configure(builder, &npos, window)?;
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

// During a handoff an idle HTTP connection can close between status
// reads. Retry only this idempotent read, on a live local process. Neither
// transaction submission nor an unexpected height is retried here.
async fn observed_height(peer: &NetworkPeer, reader: &Client, at: u64) -> Result<u64> {
    use eyre::WrapErr as _;
    let mut delays = [250, 500].into_iter();
    loop {
        let result = height(reader).await;
        if let Err(error) = &result
            && peer.is_running()
            && matches!(
                error.downcast_ref::<iroha::Error>(),
                Some(iroha::Error::Transport { .. } | iroha::Error::Timeout { .. })
            )
            && let Some(delay) = delays.next()
        {
            eprintln!(
                "Retrying H{at} status on {} after {error}",
                reader.client().endpoint()
            );
            sleep(Duration::from_millis(delay)).await;
            continue;
        }
        return result
            .wrap_err_with(|| format!("reading H{at} status on {}", reader.client().endpoint()));
    }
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
                let seen = observed_height(peer, &reader, at).await?;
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
    let mut successor = None;
    network.start_all().await?;
    applied(network, 1).await?;
    for (first, last) in [(2, EPOCH), (EPOCH + 1, BOUNDARY), (FIRST, LAST)] {
        for at in first..=last {
            admission.submit(network, at, audit.preparation()).await?;
            applied(network, at).await?;
            eprintln!("All eight operators applied H{at}");
        }
        if last == BOUNDARY {
            homes.replicate(first, BOUNDARY - 1).await?;
            // Observe the one preapproved publisher make progress before
            // Homes checks the three withheld votes and installs approvals.
            audit.capture_approved_vote(network, &homes).await?;
            homes.replicate(BOUNDARY, BOUNDARY).await?;
        } else {
            homes.replicate(first, last).await?;
        }
        audit.verify(
            network,
            &homes,
            |block| admission.verify_paid(block),
            first,
            last,
        )?;
        eprintln!("Verified all eight PQ archives through H{last}");
        if last == BOUNDARY {
            successor = Some(homes.successor(network)?);
            // Reopen one outgoing and one incoming operator from their own
            // stores at the cut. H17 must use the new credentials, even on
            // the first block after a complete signed-genesis replay.
            restart_at_handoff(network, BOUNDARY).await?;
        }
    }
    let published = successor.ok_or_else(|| eyre!("missing successor policy"))?;
    published.verify(LAST, 3)?;
    println!(
        "\nSTOCK_ROTATION_NETWORK={}",
        hex::encode(published.network.as_bytes())
    );
    Ok(())
}

async fn restart_at_handoff(network: &Network, boundary: u64) -> Result<()> {
    for peer in [
        &network.validators()[PREAPPROVED],
        &network.committee_validators()[3],
    ] {
        let layers: Vec<_> = network
            .config_layers_for_peer(peer)
            .map(|layer| ConfigLayer(layer.into_owned()))
            .collect();
        peer.shutdown().await;
        ensure!(!peer.is_running(), "validator did not stop at the handoff");
        peer.start_checked(layers.iter(), None).await?;
        applied(network, boundary).await?;
    }
    Ok(())
}

#[test]
#[ignore = "requires Chromium, independent desktop wallet and eight local PQ daemons"]
fn browser_race_across_pq_handoff_from_signed_genesis() -> Result<()> {
    run_game_gate(|| race::run(Pricing::DeferredDesktop))
}

#[test]
#[ignore = "requires Chromium, independent desktop wallet and eight local PQ daemons"]
fn browser_one_xor_across_pq_handoff_from_signed_genesis() -> Result<()> {
    run_game_gate(|| race::run(Pricing::OneXor))
}
