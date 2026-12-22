//! Cross-check the fee archive of two stopped, independently replayed validators.

use std::{fs, os::unix::fs::PermissionsExt as _, path::Path};

use eyre::{Result, ensure, eyre};
use iroha::crypto::Hash;
use iroha::data_model::fee_evidence::{FeeEvidenceTrustAnchorV1, FeeEvidenceWindowProofV1};
use iroha_test_network::{Network, NetworkPeer, Program, ResolvedCommand};
use norito::json;
use sha2::{Digest as _, Sha256};

/// Decisions observed through Torii while the validators were live.
pub(super) struct ObservedWindow {
    pub(super) first_transfer: Hash,
    pub(super) self_bond: Hash,
    pub(super) closing_height: u64,
}

fn replay(peer: &NetworkPeer) -> Result<ResolvedCommand> {
    ensure!(!peer.is_running(), "fee export needs a stopped validator");
    let (config, sora) = peer
        .latest_start_config()
        .ok_or_else(|| eyre!("missing fee export peer configuration"))?;
    let mut command = Program::Irohad.resolve_skip_build()?.command()?;
    command
        // Never let an inherited chain or snapshot override replace the peer's configuration.
        .env_clear()
        .current_dir(
            config
                .parent()
                .ok_or_else(|| eyre!("missing peer directory"))?,
        )
        .env("KURA_STORE_DIR", peer.kura_store_dir())
        .env("IROHA_SKIP_BIND_CHECKS", "1")
        .arg("--config")
        .arg(&config)
        .arg("--check-replay");
    if sora {
        command.arg("--sora");
    }
    Ok(command)
}

fn export(
    mut command: ResolvedCommand,
    directory: &Path,
    name: &str,
    pin: Option<&str>,
) -> Result<Vec<u8>> {
    command.arg("--fee-evidence-output").arg(directory);
    let output = command.output()?;
    ensure!(
        output.status.success(),
        "offline replay failed for {name} ({}): {}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    let bytes = fs::read(directory.join(name))?;
    let manifest: json::Value = json::from_slice(&fs::read(directory.join("manifest.json"))?)?;
    let descriptor = manifest
        .get("file")
        .ok_or_else(|| eyre!("missing fee artifact"))?;
    let digest = hex::encode(Sha256::digest(&bytes));
    ensure!(
        descriptor.get("name").and_then(json::Value::as_str) == Some(name)
            && descriptor.get("sha256").and_then(json::Value::as_str) == Some(digest.as_str())
            && descriptor.get("size").and_then(json::Value::as_str)
                == Some(bytes.len().to_string().as_str())
            && manifest
                .get("supplied_anchor_sha256")
                .and_then(json::Value::as_str)
                == pin,
        "fee export manifest differs from {name} or its supplied anchor"
    );
    Ok(bytes)
}

/// Pin the window on one validator, then require a second validator's canonical proof.
pub(super) fn verify(network: &Network, observed: ObservedWindow) -> Result<()> {
    let [first, second, ..] = network.validators() else {
        return Err(eyre!("fee evidence requires independent validator stores"));
    };
    ensure!(first.id() != second.id() && first.kura_store_dir() != second.kura_store_dir());
    let scratch = tempfile::tempdir_in(network.env_dir())?;
    let root = scratch.path().canonicalize()?;
    fs::set_permissions(&root, fs::Permissions::from_mode(0o700))?;
    let trusted = root.join("trusted");
    let mut source = replay(first)?;
    source
        .arg("--fee-evidence-anchor-range")
        .arg(format!("2:{}", observed.closing_height));
    let anchor_bytes = export(source, &trusted, "trust-anchor.nrt", None)?;
    let anchor: FeeEvidenceTrustAnchorV1 = norito::decode_canonical(&anchor_bytes)?;
    ensure!(
        anchor.network_id == network.network_id()
            && anchor.opening_height() == 2
            && anchor.closing_height == observed.closing_height
            && Hash::from(anchor.opening_block_hash()) == observed.first_transfer
            && Hash::from(anchor.closing_block_hash) == observed.self_bond,
        "anchor must span both gas transfers and the self-bond on this exact network"
    );
    let pin = hex::encode(Sha256::digest(&anchor_bytes));
    let mut producer = replay(second)?;
    producer
        .arg("--fee-evidence-anchor")
        .arg(trusted.join("trust-anchor.nrt"))
        .arg("--fee-evidence-anchor-sha256")
        .arg(&pin);
    let bytes = export(producer, &root.join("window"), "proof.nrt", Some(&pin))?;
    let proof: FeeEvidenceWindowProofV1 = norito::decode_canonical(&bytes)?;
    proof.verify(&anchor).map_err(|error| eyre!(error))?;
    ensure!(
        proof
            .blocks
            .iter()
            .all(|block| block.registry.is_none() && block.evidence.records.is_empty()),
        "pipeline gas created retail fees or funded rewards without enacted pricing"
    );
    Ok(())
}
