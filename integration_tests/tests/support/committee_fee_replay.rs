//! Cross-check the fee archive of two stopped, independently replayed validators.

use std::{
    fs,
    os::unix::fs::{DirBuilderExt as _, PermissionsExt as _},
    path::Path,
};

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

/// Export and return the files the manifest pins, in the order a verifier must read them.
fn export(
    mut command: ResolvedCommand,
    directory: &Path,
    name: &str,
    pin: Option<&str>,
) -> Result<Vec<Vec<u8>>> {
    command.arg("--fee-evidence-output").arg(directory);
    let output = command.output()?;
    ensure!(
        output.status.success(),
        "offline replay failed for {name} ({}): {}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    let manifest: json::Value = json::from_slice(&fs::read(directory.join("manifest.json"))?)?;
    let first = manifest
        .get("file")
        .ok_or_else(|| eyre!("missing fee artifact"))?;
    ensure!(
        first.get("name").and_then(json::Value::as_str) == Some(name)
            && manifest
                .get("supplied_anchor_sha256")
                .and_then(json::Value::as_str)
                == pin,
        "fee export manifest differs from {name} or its supplied anchor"
    );
    let continuation = manifest
        .get("continuation")
        .and_then(json::Value::as_array)
        .ok_or_else(|| eyre!("fee export manifest lists no continuation"))?;
    std::iter::once(first)
        .chain(continuation)
        .map(|descriptor| {
            let text = |field| {
                descriptor
                    .get(field)
                    .and_then(json::Value::as_str)
                    .ok_or_else(|| eyre!("fee artifact has no {field}"))
            };
            let bytes = fs::read(directory.join(text("name")?))?;
            ensure!(
                text("sha256")? == hex::encode(Sha256::digest(&bytes))
                    && text("size")? == bytes.len().to_string(),
                "fee export manifest differs from {}",
                text("name")?
            );
            Ok(bytes)
        })
        .collect()
}

/// Evidence one validator proved for the range another validator's own store pinned.
pub(super) struct Archive {
    anchor: FeeEvidenceTrustAnchorV1,
    windows: Vec<Vec<u8>>,
}

/// Pin every block after genesis on one stopped validator and prove it from a second one.
///
/// Creates `root` with `trusted/trust-anchor.nrt` and `windows/proof.nrt` and their manifests.
pub(super) fn archive(network: &Network, root: &Path, closing_height: u64) -> Result<Archive> {
    let [first, second, ..] = network.validators() else {
        return Err(eyre!("fee evidence requires independent validator stores"));
    };
    ensure!(first.id() != second.id() && first.kura_store_dir() != second.kura_store_dir());
    fs::DirBuilder::new().mode(0o700).create(root)?;
    let root = root.canonicalize()?;
    let trusted = root.join("trusted");
    let mut source = replay(first)?;
    source
        .arg("--fee-evidence-anchor-range")
        .arg(format!("2:{closing_height}"));
    let [anchor_bytes] = export(source, &trusted, "trust-anchor.nrt", None)?
        .try_into()
        .map_err(|_| eyre!("one trust anchor must pin the whole range"))?;
    let anchor: FeeEvidenceTrustAnchorV1 = norito::decode_canonical(&anchor_bytes)?;
    ensure!(
        anchor.network_id == network.network_id()
            && anchor.opening_height() == 2
            && anchor.closing_height == closing_height,
        "the anchor must span this network's whole ledger after genesis"
    );
    let pin = hex::encode(Sha256::digest(&anchor_bytes));
    let mut producer = replay(second)?;
    producer
        .arg("--fee-evidence-anchor")
        .arg(trusted.join("trust-anchor.nrt"))
        .arg("--fee-evidence-anchor-sha256")
        .arg(&pin);
    let windows = export(producer, &root.join("windows"), "proof.nrt", Some(&pin))?;
    Ok(Archive { anchor, windows })
}

/// Prove that pipeline gas alone created no fee or reward record on two validators.
pub(super) fn verify(network: &Network, observed: ObservedWindow) -> Result<()> {
    let scratch = tempfile::tempdir_in(network.env_dir())?;
    fs::set_permissions(scratch.path(), fs::Permissions::from_mode(0o700))?;
    let Archive { anchor, windows } = archive(
        network,
        &scratch.path().canonicalize()?.join("evidence"),
        observed.closing_height,
    )?;
    ensure!(
        Hash::from(anchor.opening_block_hash()) == observed.first_transfer
            && Hash::from(anchor.closing_block_hash) == observed.self_bond,
        "anchor must span both gas transfers and the self-bond on this exact network"
    );
    let [bytes] = windows.as_slice() else {
        return Err(eyre!("this short ledger must fit one fee evidence window"));
    };
    let proof: FeeEvidenceWindowProofV1 = norito::decode_canonical(bytes)?;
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
