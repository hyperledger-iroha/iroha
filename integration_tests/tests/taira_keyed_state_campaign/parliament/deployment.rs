//! Build and compare the two daemons at the same stopped, certified fixture cut.

use super::*;
use iroha_data_model::{
    isi::taira_parliament_bootstrap::ScheduleTairaParliamentBootstrapV1,
    runtime::taira_parliament_bootstrap::TairaParliamentBootstrapCertificateV1,
};
use std::io::Read as _;
use std::os::unix::fs::DirBuilderExt as _;

pub(super) fn digest(path: &Path) -> Result<[u8; 32]> {
    let mut hash = Sha256::new();
    let mut file = fs::File::open(path)?;
    let mut buf = vec![0; 128 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
    }
    Ok(hash.finalize().into())
}

pub(super) fn build(network: &Network) -> Result<(PathBuf, PathBuf, PathBuf)> {
    let daemon = PathBuf::from(std::env::var_os("TEST_NETWORK_BIN_IROHAD").ok_or_else(|| {
        eyre!("set TEST_NETWORK_BIN_IROHAD to an absolute fresh artifacts/iroha3d-fixture path")
    })?);
    ensure!(
        daemon.is_absolute()
            && daemon
                .file_name()
                .is_some_and(|name| name == "iroha3d-fixture"),
        "campaign daemon must name the fresh absolute iroha3d-fixture output"
    );
    let out = daemon
        .parent()
        .ok_or_else(|| eyre!("missing binary directory"))?;
    let commit = std::env::var("TAIRA_PARLIAMENT_SOURCE_COMMIT")
        .wrap_err("set the full reviewed source commit")?;
    let repo = std::env::var_os("TAIRA_PARLIAMENT_SOURCE_REPO")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join(".."));
    let mut command = Command::new("python3");
    command
        .arg(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../scripts/tests/taira_parliament_campaign_daemons.py"),
        )
        .arg("--repo")
        .arg(repo)
        .arg("--out")
        .arg(out)
        .arg("--commit")
        .arg(commit)
        .arg("--chain")
        .arg(network.chain_id().to_string())
        .arg("--network-hex")
        .arg(hex::encode(network.network_id().as_bytes()));
    if let Some(patches) = std::env::var_os("TAIRA_PARLIAMENT_CANDIDATE_PATCHES") {
        for patch in std::env::split_paths(&patches) {
            command.arg("--source-patch").arg(patch);
        }
    }
    ensure!(
        command.status()?.success(),
        "daemon build failed, see logs in {}",
        out.display()
    );
    let manifest_path = out.join("source-manifest.json");
    let manifest: Value = json::from_slice(&fs::read(&manifest_path)?)?;
    let release = out.join("iroha3d-release");
    ensure!(
        manifest["release_sha256"].as_str() == Some(hex::encode(digest(&release)?).as_str())
            && manifest["fixture_sha256"].as_str() == Some(hex::encode(digest(&daemon)?).as_str()),
        "retained daemon digest mismatch"
    );
    Ok((release, daemon, manifest_path))
}

/// The originals move aside intact. Only their fresh copies run the release negative.
struct StoppedCopy {
    active: PathBuf,
    original: PathBuf,
    comparison: PathBuf,
}
impl StoppedCopy {
    fn make(root: &Path, seat: usize, active: PathBuf) -> Result<Self> {
        let copy = Self {
            active,
            original: root.join(format!("original-{seat}")),
            comparison: root.join(format!("release-{seat}")),
        };
        let status = Command::new("cp")
            .arg("-pR")
            .arg(&copy.active)
            .arg(&copy.comparison)
            .status()?;
        ensure!(
            status.success(),
            "stopped copy failed, original intact at {}",
            copy.active.display()
        );
        fs::rename(&copy.active, &copy.original)?;
        if let Err(error) = fs::rename(&copy.comparison, &copy.active) {
            fs::rename(&copy.original, &copy.active)?;
            return Err(error.into());
        }
        Ok(copy)
    }

    fn restore(&self) -> Result<()> {
        fs::rename(&self.active, &self.comparison)?;
        fs::rename(&self.original, &self.active)?;
        Ok(())
    }
}

fn restart(f: &Fixture, daemon: &Path, cut: u64) -> Result<()> {
    f.runtime.block_on(async {
        futures_util::future::try_join_all(f.network.peers().iter().map(|peer| async move {
            let layers: Vec<_> = f.network.config_layers_for_peer(peer).collect();
            peer.restart_with_development_daemon(layers.iter(), daemon)
                .await
        }))
        .await
    })?;
    wait_until(
        "all restored seats at the same scoped comparison cut",
        Duration::from_secs(300),
        || {
            Ok(f.network.peers().iter().all(|p| {
                p.is_running()
                    && tip(&p.client()).is_ok_and(|height| height == cut)
                    && selection_id(p).is_ok_and(|id| id == SCOPED_SUCCESSOR.to_string())
            }))
        },
    )?;
    same_certified_block(&f.network, cut)
}

fn valid_at_cut(
    f: &Fixture,
    cert: &TairaParliamentBootstrapCertificateV1,
    height: u64,
) -> Result<()> {
    cert.verify()?;
    let plan = &cert.plan;
    let id = plan.change_set.id()?.to_string();
    let next = height
        .checked_add(1)
        .ok_or_else(|| eyre!("height overflow"))?;
    ensure!(
        unix_ms()? < plan.expires_at_unix_ms
            && plan.chain_id == f.network.chain_id()
            && plan.network_id == f.network.network_id()
            && plan.runtime_proposer == f.proposer
            && plan.change_set.predecessor == SCOPED_SUCCESSOR
            && plan
                .change_set
                .effective_height
                .checked_sub(next)
                .is_some_and(|remaining| remaining >= plan.notice.blocks)
            && plan
                .committee
                .iter()
                .eq(committee(&f.network)?.iter().map(|seat| seat.public_key())),
        "wrong deployment, proposer, roster, notice or expiry in comparison certificate"
    );
    for peer in f.network.peers() {
        ensure!(
            record(peer, &id)?.is_none()
                && selection_id(peer)? == SCOPED_SUCCESSOR.to_string()
                && tip(&peer.client())? == height,
            "comparison not at the exact unscheduled cut"
        );
        let draft = peer.client().client().post_runtime_draft_upgrade_json(
            "iroha.governance.parliament.anonymous.v1",
            plan.change_set.effective_height,
            &hex::encode(plan.change_set.qualification),
        )?;
        let drafted: ChangeSetV1 = json::from_value(draft["change_set"].clone())?;
        ensure!(
            drafted == plan.change_set,
            "authenticated World draft differs from signed plan"
        );
    }
    Ok(())
}

pub(super) fn verify_production_refusal(
    f: &Fixture,
    cert: &TairaParliamentBootstrapCertificateV1,
) -> Result<()> {
    let cut = tip(&f.network.client())?;
    let original_header = f
        .network
        .client()
        .client()
        .get_sumeragi_finality_proof(
            NonZeroU64::new(cut).ok_or_else(|| eyre!("empty cut"))?,
            iroha_data_model::block::consensus::SumeragiRootScope::Global,
        )?
        .block_header
        .hash();
    valid_at_cut(f, cert, cut)?;
    let backup = f.network.env_dir().join("parliament-comparison");
    fs::DirBuilder::new().mode(0o700).create(&backup)?;
    f.runtime.block_on(f.network.shutdown());
    let mut copies = Vec::new();
    let comparison = (|| -> Result<()> {
        for (index, peer) in f.network.peers().iter().enumerate() {
            let active = peer
                .kura_store_dir()
                .parent()
                .ok_or_else(|| eyre!("no peer directory"))?
                .to_owned();
            ensure!(
                active.parent() == Some(f.network.env_dir()),
                "expected four disposable seat roots"
            );
            copies.push(StoppedCopy::make(&backup, index, active)?);
        }
        restart(f, &f.release, cut)?;
        for peer in f.network.peers() {
            let proof = peer.client().client().get_sumeragi_finality_proof(
                NonZeroU64::new(cut).unwrap(),
                iroha_data_model::block::consensus::SumeragiRootScope::Global,
            )?;
            ensure!(
                proof.block_header.hash() == original_header,
                "release restored a different predecessor"
            );
        }
        valid_at_cut(f, cert, cut)?;
        let client = f.network.client();
        let outcome = client
            .submit(
                ScheduleTairaParliamentBootstrapV1 {
                    certificate: cert.clone(),
                },
                fee(),
            )
            .and_then(|hash| {
                client.wait_for_transaction_applied(
                    hash,
                    iroha::client::TransactionWaitOptions::default(),
                )
            });
        let Err(error) = outcome else {
            return Err(eyre!("unmodified release accepted local deployment"));
        };
        ensure!(
            format!("{error:?}").contains("definition_inactive"),
            "unexpected release refusal: {error:?}"
        );
        let id = cert.plan.change_set.id()?.to_string();
        for peer in f.network.peers() {
            ensure!(
                record(peer, &id)?.is_none() && selection_id(peer)? == SCOPED_SUCCESSOR.to_string(),
                "production control retained a schedule or changed the scoped selection"
            );
        }
        eprintln!(
            "campaign: release {} refused certificate {} at {} with definition_inactive and no schedule on all four peers",
            hex::encode(digest(&f.release)?),
            hex::encode(Sha256::digest(cert.to_bytes()?)),
            cut
        );
        Ok(())
    })();
    f.runtime.block_on(f.network.shutdown());
    for copy in copies.iter().rev() {
        copy.restore()?;
    }
    comparison?;
    restart(f, &f.daemon, cut)?;
    valid_at_cut(f, cert, cut)
}
