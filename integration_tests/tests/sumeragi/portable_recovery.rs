//! Portable recovery through the shipping daemon, Torii and four real validator processes.

use std::{borrow::Cow, num::NonZeroU64, path::Path};

use iroha_config::base::toml::WriteExt as _;
use iroha_core::{
    snapshot::transfer::CheckpointTransferV1,
    sumeragi::certified_chain::{CertifiedBlock, CertifiedPrefix},
};
use iroha_data_model::{
    block::{SharedSignedBlock, consensus::SumeragiRootScope, decode_framed_signed_block},
    isi::SetParameter,
    parameter::{Parameter, RuntimeCheckpointPolicyV1},
};
use iroha_test_network::{Program, ResolvedProgram};
use norito::json::{self, Value};
use toml::Table;

use super::*;

fn checkpoint_network() -> Result<NetworkBuilder> {
    let foundation = iroha_core::runtime::catalog::axt_source_receipts_genesis_parameter_v1()?;
    let checkpoints = RuntimeCheckpointPolicyV1 {
        cadence_ms: 1,
        ..Default::default()
    };
    Ok(builder()
        .with_genesis_instruction(SetParameter::new(Parameter::Custom(foundation)))
        .with_genesis_instruction(SetParameter::new(Parameter::Custom(
            checkpoints.to_custom_parameter()?,
        )))
        .with_config_layer(|layer| {
            // A returning validator must keep its own signing history even when replacing State.
            layer
                .write(["sumeragi", "records_dir"], "consensus-records")
                .write(["sumeragi", "installation_log"], "installation.log")
                .write(["snapshot", "mode"], "read_write")
                .write(["snapshot", "store_dir"], "source-snapshots")
                .write(["snapshot", "create_every_ms"], 1_000_i64)
                .write(["pipeline", "ivm_execution_max_bytes"], 2_147_483_648_i64);
        }))
}

fn wait_for_checkpoint(peer: &NetworkPeer, height: u64) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let report = peer
            .client()
            .with_request_deadline(deadline)?
            .client()
            .get_runtime_boundaries_json()?;
        if report["held_checkpoints"].as_array().is_some_and(|held| {
            held.iter()
                .any(|entry| entry["height"].as_u64() == Some(height))
        }) {
            return Ok(());
        }
        ensure!(
            Instant::now() < deadline,
            "missing retained checkpoint {height} on {}: {report:?}",
            peer.id()
        );
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// Run the operator command on the stopped node's own configuration, including its genesis pin.
fn offline(
    daemon: &ResolvedProgram,
    peer: &NetworkPeer,
    args: &[&str],
    destination: Option<&Path>,
) -> Result<Value> {
    ensure!(!peer.is_running(), "refuse to inspect a live validator");
    let (config, sora) = peer
        .latest_start_config()
        .ok_or_else(|| eyre!("no validator config"))?;
    let mut command = daemon.command()?;
    command
        .arg("--config")
        .arg(&config)
        .args(args)
        .current_dir(
            config
                .parent()
                .ok_or_else(|| eyre!("missing peer directory"))?,
        )
        .env("KURA_STORE_DIR", peer.kura_store_dir())
        .env("IROHA_SKIP_BIND_CHECKS", "1");
    if sora {
        command.arg("--sora");
    }
    if let Some(output) = destination {
        command.arg("--runtime-checkpoint-output").arg(output);
    }
    let output = command.output()?;
    let text = String::from_utf8_lossy(&output.stdout);
    ensure!(
        output.status.success(),
        "{args:?} failed on {} ({}): {}\n{text}",
        peer.id(),
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    let report = text
        .lines()
        .rev()
        .find(|line| line.trim_start().starts_with('{'))
        .ok_or_else(|| eyre!("no JSON report from {args:?}"))?;
    Ok(json::from_json(report)?)
}

fn verify_replay(report: &Value, from: u64, tip: u64) -> Result<()> {
    ensure!(
        report["outcome"].as_str() == Some("matched")
            && report["start"]["source"].as_str() == Some("snapshot")
            && report["start"]["height"].as_u64() == Some(from)
            && report["tip_height"].as_u64() == Some(tip)
            && report["replayed_to"].as_u64() == Some(tip),
        "expected strict snapshot replay from {from} through {tip}: {report:?}"
    );
    Ok(())
}

fn boot(
    network: &Network,
    rt: &Runtime,
    peer: &NetworkPeer,
    recovered: Option<&Path>,
    package: Option<&Path>,
) -> Result<()> {
    let mut layer = Table::new();
    if let Some(dir) = recovered {
        layer = layer
            .write(
                ["kura", "store_dir"],
                dir.join("kura").display().to_string(),
            )
            .write(
                ["snapshot", "store_dir"],
                dir.join("snapshots").display().to_string(),
            );
    }
    if let Some(dir) = package {
        let allowed = network
            .validators()
            .iter()
            .filter(|other| other.id() != peer.id())
            .map(|other| other.public_key().to_string())
            .collect::<Vec<_>>();
        layer = layer
            .write(["torii", "operator_signatures", "enabled"], true)
            .write(
                ["torii", "operator_signatures", "allowed_public_keys"],
                allowed,
            )
            .write(
                ["torii", "runtime_checkpoint", "package_dir"],
                dir.display().to_string(),
            );
    }
    let mut layers: Vec<_> = network.config_layers_for_peer(peer).collect();
    layers.push(Cow::Owned(layer));
    rt.block_on(async {
        tokio::time::timeout(
            network.peer_startup_timeout(),
            peer.start_checked(layers.iter(), None),
        )
        .await
    })
    .map_err(|_| eyre!("checkpoint restart timed out on {}", peer.id()))??;
    if let Some(dir) = recovered {
        ensure!(
            peer.kura_store_dir() == dir.join("kura"),
            "daemon reopened a source store"
        );
    }
    Ok(())
}

fn receive(
    daemon: &ResolvedProgram,
    receiver: &NetworkPeer,
    publisher: &NetworkPeer,
    expected: &Value,
    height: u64,
    output: &Path,
) -> Result<()> {
    // Make even an accidental fallback to the receiver's full local history impossible.
    let (config, _) = receiver
        .latest_start_config()
        .ok_or_else(|| eyre!("no receiver config"))?;
    let dir = config
        .parent()
        .ok_or_else(|| eyre!("missing receiver directory"))?;
    let stores = [receiver.kura_store_dir(), dir.join("source-snapshots")];
    for (store, retired) in stores.iter().zip(["retired-kura", "retired-snapshots"]) {
        std::fs::rename(store, dir.join(retired))?;
        // Give the configuration fresh, empty stores with existing canonical paths.
        std::fs::create_dir(store)?;
    }
    let received = offline(
        daemon,
        receiver,
        &["--receive-runtime-checkpoint-from", &publisher.torii_url()],
        Some(output),
    )?;
    for store in stores {
        ensure!(
            std::fs::read_dir(&store)?.next().is_none(),
            "receive wrote outside its destination into {}",
            store.display()
        );
    }
    ensure!(
        received["transfer"] == *expected,
        "receiver accepted another package"
    );
    ensure!(
        receiver.public_key() != publisher.public_key()
            && received["restart_verification_key"] == json::to_value(receiver.public_key())?,
        "receiver must restart under its own key"
    );
    verify_replay(&received["replay"], height, height + 1)
}

pub(super) fn proof(
    peer: &NetworkPeer,
    height: u64,
    scope: SumeragiRootScope,
) -> Result<SharedSignedBlock> {
    let proof = peer.client().client().get_sumeragi_finality_proof(
        NonZeroU64::new(height).ok_or_else(|| eyre!("zero proof height"))?,
        scope,
    )?;
    let block = decode_framed_signed_block(&proof.block_wire)?;
    let budget = iroha_core::state::AllocationBudget::new(32 * 1024 * 1024);
    Ok(SharedSignedBlock::try_new(block, &budget).map_err(|(_, error)| error)?)
}

/// Keep each peer's independently verified prefix across the replacement of its block store.
/// A sparse receiver cannot re-serve old bodies below its certified successor.
pub(super) fn anchored_prefix(
    network: &Network,
    peer: &NetworkPeer,
    height: u64,
) -> Result<CertifiedPrefix> {
    let genesis = &network.genesis().0;
    let scope = iroha_genesis::signed_genesis_consensus_metadata(genesis)?
        .sumeragi_context
        .root_scope;
    let first = proof(peer, 1, scope)?;
    ensure!(
        first.canonical_resultless_proposal()?.encode_wire()?
            == genesis.canonical_resultless_proposal()?.encode_wire()?,
        "substituted genesis"
    );
    let mut prefix = CertifiedPrefix::new(
        &network.chain_id(),
        NetworkId::from_genesis_hash(genesis.hash()),
        first,
    )?;
    for at in 2..=height {
        prefix.push(proof(peer, at, scope)?)?;
    }
    Ok(prefix)
}

pub(super) fn verify_commit(
    network: &Network,
    prefixes: &mut [CertifiedPrefix],
    height: u64,
    accounts: &[AccountId],
) -> Result<CertifiedBlock> {
    wait_for_progress(
        network,
        height,
        Duration::from_secs(60),
        &[],
        sumeragi_statuses_applied_through_commit,
    )?;
    let mut agreed: Option<CertifiedBlock> = None;
    for (peer, prefix) in network.validators().iter().zip(prefixes) {
        let block = proof(peer, height, prefix.root_scope())?;
        let verified = prefix.push(block)?.into_parts().0;
        ensure!(
            verified
                .commit_qc()
                .is_some_and(|qc| qc.signers.count_ones() == 3),
            "wrong recovery quorum"
        );
        if let Some(original) = &agreed {
            ensure!(
                original.committed().block_hash() == verified.committed().block_hash()
                    && original.committed().result() == verified.committed().result(),
                "validators disagree on the certified result at {height}"
            );
        }
        agreed = Some(verified);
        for account in accounts {
            let found = peer
                .client()
                .client()
                .query_single(FindAccountById::new(account.clone()))?;
            ensure!(
                found.id() == account,
                "missing restored account at {height}"
            );
        }
    }
    agreed.ok_or_else(|| eyre!("no verified recovery prefix"))
}

#[test]
fn four_validators_restore_portable_state() -> Result<()> {
    init_instruction_registry();
    let name = stringify!(four_validators_restore_portable_state);
    let started = sandbox::start_network_blocking_or_skip(checkpoint_network()?, name)?;
    let temp = tempfile::tempdir()?;
    let root = temp.path().canonicalize()?;
    with_validators(started, [4, 3, 3, 3], |network, rt| {
        let daemon = Program::Irohad.resolve()?;
        let peers = network.validators();
        wait_for_committed(network, 1, network.sync_timeout(), &[])?;
        let mut accounts = vec![register_account_everywhere(network, &[])?];
        let height = committed_height(network)?;
        accounts.push(register_account_everywhere(network, &[])?);
        ensure!(
            committed_height(network)? == height + 1,
            "missing direct successor"
        );
        let mut prefixes = peers
            .iter()
            .map(|p| anchored_prefix(network, p, height))
            .collect::<Result<Vec<_>>>()?;
        let stores = (0..4)
            .map(|seat| root.join(format!("seat-{seat}")))
            .collect::<Vec<_>>();

        // Use two independent exports so even the first publisher receives a foreign generation.
        let packages = [root.join("first"), root.join("second")];
        let mut manifests = Vec::new();
        for seat in 0..2 {
            let peer = &peers[seat];
            wait_for_checkpoint(peer, height)?;
            rt.block_on(peer.shutdown());
            let report = offline(
                &daemon,
                peer,
                &[
                    "--check-replay",
                    "--export-runtime-checkpoint",
                    &height.to_string(),
                ],
                Some(&packages[seat]),
            )?;
            let manifest: CheckpointTransferV1 = json::from_value(report.clone())?;
            ensure!(
                manifest.height == height
                    && manifest.snapshot_verification_key == *peer.public_key(),
                "unexpected exported checkpoint"
            );
            manifests.push(report);
            if seat == 0 {
                boot(network, rt, peer, None, Some(&packages[0]))?;
            }
        }
        for (seat, publisher) in [(1, 0), (2, 0), (3, 0), (0, 1)] {
            let peer = &peers[seat];
            if seat != 1 {
                rt.block_on(peer.shutdown());
            }
            receive(
                &daemon,
                peer,
                &peers[publisher],
                &manifests[publisher],
                height,
                &stores[seat],
            )?;
            boot(
                network,
                rt,
                peer,
                Some(&stores[seat]),
                (seat == 1).then_some(packages[1].as_path()),
            )?;
        }

        let successor = verify_commit(network, &mut prefixes, height + 1, &accounts)?;
        for report in manifests {
            let manifest: CheckpointTransferV1 = json::from_value(report)?;
            ensure!(
                manifest.published_state_root
                    == successor
                        .committed()
                        .commitment()
                        .execution
                        .parent_world_state_root,
                "package State does not match the certified successor's parent"
            );
        }
        for at in [height + 2, height + 3] {
            accounts.push(register_account_everywhere(network, &[])?);
            verify_commit(network, &mut prefixes, at, &accounts)?;
        }

        // A new, receiver-signed checkpoint must itself support replay and a cold network boot.
        for peer in peers {
            wait_for_checkpoint(peer, height + 2)?;
            rt.block_on(peer.shutdown());
            verify_replay(
                &offline(&daemon, peer, &["--check-replay"], None)?,
                height + 2,
                height + 3,
            )?;
        }
        for (peer, store) in peers.iter().zip(&stores) {
            boot(network, rt, peer, Some(store), None)?;
        }
        wait_for_committed(network, height + 3, network.sync_timeout(), &[])?;
        accounts.push(register_account_everywhere(network, &[])?);
        verify_commit(network, &mut prefixes, height + 4, &accounts)?;
        for status in statuses(network) {
            ensure!(status?.is_signing(), "a restored validator cannot sign");
        }
        Ok(())
    })
}
