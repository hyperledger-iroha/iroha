//! Commission independent production daemons on a disposable local network.
//! No test process holds an execution or witness signing seed. Only public
//! vote frames cross peer directories. Baseline State is never published.
use super::*;
use iroha_wallet::stock::StockHistoryV1;
use sha2::{Digest as _, Sha256};
use std::{path::PathBuf, process::Command};

#[path = "operator/keyed.rs"]
mod keyed;
#[path = "operator/rotation.rs"]
mod rotation;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Schedule {
    Fixed,
    PqNpos,
}

#[test]
#[ignore = "requires TEST_NETWORK_BIN_IROHAD=.../iroha3d_pq and IROHA_STOCK_CLI=.../iroha-stock"]
fn commissioned_pq_validators_settle_and_export_verified_history() -> Result<()> {
    run_game_gate(|| async {
        init_instruction_registry();
        let drivers = [test_key(81)?, test_key(82)?];
        let payer = test_key(83)?;
        let accounts = [account(&drivers[0]), account(&drivers[1]), account(&payer)];
        let network = game_network_builder(&accounts)?
            .with_ml_dsa_validators()
            .with_genesis_keypair(stock_genesis::authority())
            .with_config_layer(|layer| {
                layer.write(["snapshot", "mode"], "disabled");
            })
            .build();
        let deployment = Deployment::commission(&network, [0x51; 32], 2..=64, Schedule::Fixed)?;
        let result = timeout(Duration::from_mins(30), async {
            network.start_all().await?;
            let (source, _) = Box::pin(publish_terminal(&network, drivers)).await?;
            Box::pin(assert_replicas(&network, &source, 4)).await?;
            let checkpoint = height(&network.peers()[0].client()).await?;
            ensure!(checkpoint == 6, "unexpected checkpoint height");
            deployment.replicate(2, checkpoint).await?;
            deployment.verify(checkpoint, 3)?;
            let layers: Vec<_> = network
                .config_layers()
                .map(|layer| ConfigLayer(layer.into_owned()))
                .collect();
            let peer = &network.peers()[3];
            peer.shutdown().await;
            deployment.check_baseline_replay(peer, source.session_id, checkpoint)?;
            peer.start_checked(layers.iter(), None).await?;
            Box::pin(assert_replicas(&network, &source, 4)).await?;
            let client = client(peer, &payer)?;
            let (proof, outcome) = derive_stock_settlement_v1(&source)?;
            verify_stock_settlement_v1(&source, &proof, &outcome)?;
            ensure!(outcome.winner_slots == [0], "wrong Stock result");
            submit_instruction(
                &client,
                SettleStockSessionV1::new(source.session_id, proof, outcome),
                fees(),
            )
            .await?;
            let settled = record(&client, source.session_id).await?;
            ensure!(
                settled.phase == GamePhaseV1::Settled
                    && settled.liability == Quantity::zero()
                    && settled
                        .payout_claims
                        .iter()
                        .all(|claim| claim.remaining == Quantity::zero()),
                "unpaid Stock liability"
            );
            Box::pin(assert_replicas(&network, &settled, 4)).await?;
            let through = height(&client).await?;
            ensure!(through == checkpoint + 1, "unexpected settlement height");
            deployment.replicate(through, through).await?;
            deployment.verify(through, 0)?;
            Ok(())
        })
        .await;
        network.shutdown().await;
        result.map_err(|_| eyre!("commissioned Stock network timed out"))?
    })
}

pub(super) struct Deployment {
    cli: PathBuf,
    roots: Vec<PrivateDirectory>,
    policy: PrivateDirectory,
    public: PrivateDirectory,
    network: NetworkId,
    replay_timeout: Duration,
    interval: std::ops::RangeInclusive<u64>,
}

fn executable(variable: &str, name: &str) -> Result<PathBuf> {
    let path = PathBuf::from(std::env::var_os(variable).ok_or_else(|| eyre!("set {variable}"))?);
    ensure!(
        path.is_absolute() && path.file_name().is_some_and(|file| file == name),
        "expected absolute path to {name}"
    );
    Ok(path)
}

fn launch(command: &mut Command) -> Result<()> {
    ensure!(command.status()?.success(), "operator command failed");
    Ok(())
}

impl Deployment {
    fn enroll(
        peer: &NetworkPeer,
        cli: &std::path::Path,
        daemon: &std::path::Path,
        network_id: &str,
        authority: &str,
    ) -> Result<PrivateDirectory> {
        let home = peer.kura_store_dir();
        let home = home
            .parent()
            .ok_or_else(|| eyre!("no validator directory"))?;
        let validator = peer
            .bls_public_key()
            .ok_or_else(|| eyre!("no native validator key"))?
            .to_string();
        launch(Command::new(daemon).current_dir(home).args([
            "enroll",
            "--network-id",
            network_id,
            "--validator",
            &validator,
            "--genesis-authority",
            authority,
            "--replicas",
            "3",
            "--retain-public-stock",
        ]))?;
        launch(
            Command::new(cli)
                .args([
                    "witness-init",
                    "--network-id",
                    network_id,
                    "--validator",
                    &validator,
                    "--home",
                ])
                .arg(home),
        )?;
        Ok(PrivateDirectory::open(home.join("pq-finality"))?)
    }

    fn commission(
        network: &Network,
        schema: [u8; 32],
        interval: std::ops::RangeInclusive<u64>,
        schedule: Schedule,
    ) -> Result<Self> {
        let cli = executable("IROHA_STOCK_CLI", "iroha-stock")?;
        let daemon = executable("TEST_NETWORK_BIN_IROHAD", "iroha3d_pq")?;
        let release =
            OwnerDirectory::open(network.env_dir())?.create_private_child("stock-release")?;
        let policy = release.create_child("pins")?;
        let public = release.create_child("public")?;
        let wire = network.genesis().0.encode_wire()?;
        release.write_atomic("genesis.norito", &wire, PublishMode::CreateNew)?;
        let network_id = network.network_id().to_string();
        let authority = stock_genesis::authority().public_key().to_string();
        let mut make = Command::new(&cli);
        make.args([
            "policy",
            "--network-id",
            &network_id,
            "--chain",
            network.chain_id().as_str(),
            "--genesis-authority",
            &authority,
            "--genesis-sha256",
            &hex::encode(Sha256::digest(&wire)),
            "--schema",
            &hex::encode(schema),
            "--first",
            &interval.start().to_string(),
            "--last",
            &interval.end().to_string(),
            "--output",
        ])
        .arg(policy.path())
        .arg("--genesis")
        .arg(release.path().join("genesis.norito"));
        if schedule == Schedule::PqNpos {
            make.arg("--pq-beacon");
        }
        let mut roots = Vec::new();
        for peer in network.peers() {
            let root = Self::enroll(peer, &cli, &daemon, &network_id, &authority)?;
            let home = root
                .path()
                .parent()
                .ok_or_else(|| eyre!("no validator home"))?;
            make.arg("--execution")
                .arg(home.join("pq-finality/export/enrollment.norito"))
                .arg("--witness")
                .arg(home.join("stock-witness/export/enrollment.norito"));
            roots.push(root);
        }
        launch(&mut make)?;
        let pins = policy.read("pins.norito", StockFinalityPolicyV1::MAX_POLICY_BYTES)?;
        for root in &roots {
            root.write_atomic("pins.norito", &pins, PublishMode::CreateNew)?;
        }
        Ok(Self {
            cli,
            roots,
            policy,
            public,
            interval,
            network: network.network_id(),
            // Checking the stopped peer replays the complete signed log before
            // its ordinary restart. Give this offline process the same startup
            // budget, bounded by the commissioned scenario's overall limit.
            replay_timeout: network.peer_startup_timeout().min(Duration::from_mins(30)),
        })
    }

    async fn replicate(&self, first: u64, last: u64) -> Result<()> {
        // Exercise the bounded public relay with one vote endpoint unavailable.
        // The reader sees no enrollment, custody, policy or secret key paths.
        // An additional four observers follow the same votes until handoff.
        // The active operators must occupy the first four slots.
        ensure!(
            matches!(self.roots.len(), 4 | 8)
                && first >= 2
                && first <= last
                && last <= *self.interval.end()
        );
        let script = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/native_game_sessions/stock/operator/votes.py");
        Self::relay(script, self.network, self.roots.iter(), first, last).await
    }

    async fn relay<'a>(
        script: PathBuf,
        network: NetworkId,
        roots: impl Iterator<Item = &'a PrivateDirectory>,
        first: u64,
        last: u64,
    ) -> Result<()> {
        let python = std::env::var_os("IROHA_STOCK_PYTHON")
            .map(PathBuf::from)
            .or_else(|| {
                std::env::split_paths(&std::env::var_os("PATH")?)
                    .filter(|dir| dir.is_absolute())
                    .map(|dir| dir.join("python3.12"))
                    .find(|path| path.is_file())
            })
            .ok_or_else(|| eyre!("set IROHA_STOCK_PYTHON to an absolute Python 3.11+ path"))?;
        let mut command = iroha_fs::ProcessCommand::new(python)?;
        command
            .env_clear()
            .args(["-I", "-S", "-B"])
            .arg(script)
            .arg(hex::encode(network.as_bytes()))
            .arg(first.to_string())
            .arg(last.to_string());
        for root in roots {
            let path = root.path().canonicalize()?;
            command
                .arg(path.join("export/archive"))
                .arg(path.join("replicas"));
        }
        let output = integration_tests::process::tokio_output_with_timeout(
            command,
            Duration::from_secs(200),
        )
        .await?;
        ensure!(
            output.status.success(),
            "vote relay failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        ensure!(
            output.stdout == format!("replicated {first} {last} 3/4\n").into_bytes(),
            "missing three-source vote relay result"
        );
        Ok(())
    }

    // A successful block replay alone must never export an unscoped World
    // or claim that a baseline execution contains a keyed session witness.
    fn check_baseline_replay(&self, peer: &NetworkPeer, session: Hash, height: u64) -> Result<()> {
        let (ok, destination) = self.replay_row(peer, session, height, height)?;
        ensure!(
            !ok && !destination.try_exists()?,
            "baseline replay produced Stock evidence"
        );
        Ok(())
    }

    fn replay_row(
        &self,
        peer: &NetworkPeer,
        session: Hash,
        height: u64,
        tip: u64,
    ) -> Result<(bool, PathBuf)> {
        // The offline command excludes both Kura and the default snapshot
        // directory derived from it. A not-yet-created snapshot directory
        // cannot be resolved through the macOS /var symlink by that check.
        let store = peer.kura_store_dir().canonicalize()?;
        let home = store.parent().ok_or_else(|| eyre!("no peer home"))?;
        let destination = self.policy.path().canonicalize()?.join("replayed-row");
        let mut command =
            iroha_fs::ProcessCommand::new(executable("TEST_NETWORK_BIN_IROHAD", "iroha3d_pq")?)?;
        command
            .current_dir(home)
            .env("KURA_STORE_DIR", &store)
            .env("IROHA_SKIP_BIND_CHECKS", "1")
            .arg("--config")
            .arg(home.join("run-1-config.toml"))
            .args(["--check-replay", "--recover-stock-row"])
            .arg(format!("{height}:{}", hex::encode(session.as_ref())))
            .arg("--stock-row-output")
            .arg(&destination);
        let output = integration_tests::process::output_with_timeout(command, self.replay_timeout)?;
        let stdout = String::from_utf8(output.stdout)?;
        let report: norito::json::Value = norito::json::from_json(
            stdout
                .lines()
                .rev()
                .find(|line| line.trim_start().starts_with('{'))
                .ok_or_else(|| {
                    eyre!(
                        "missing Stock replay report: {}",
                        String::from_utf8_lossy(&output.stderr)
                    )
                })?,
        )?;
        ensure!(
            report["outcome"].as_str() == Some("matched")
                && report["replayed_to"].as_u64() == Some(tip),
            "unexpected offline replay result: {report:?}"
        );
        Ok((output.status.success(), destination))
    }

    fn verifier(
        pins: &StockFinalityPolicyV1,
        export: &PrivateDirectory,
    ) -> Result<SumeragiPqVerifierV1> {
        let genesis = iroha_data_model::block::decode_framed_signed_block(&pins.genesis)?;
        let mut verifier = SumeragiPqVerifierV1::new(
            &genesis,
            pins.network,
            &pins.chain,
            pins.initial.clone(),
            pins.initial_keys.clone(),
        )?;
        let proof = export.read(
            "genesis-proof.norito",
            PqArchivedDecisionV1::MAX_NATIVE_BYTES,
        )?;
        verifier.verify_genesis(&norito::decode_canonical_with_limits(
            &proof,
            norito::canonical_decode_limits(proof.len()),
        )?)?;
        Ok(verifier)
    }

    fn verify(&self, through: u64, replica: usize) -> Result<()> {
        // Verify every independently gathered execution certificate with an
        // unprivileged reader. Switch replicas after restart, preserving
        // the original pages even when the new peer used different quorums.
        let policy = self
            .policy
            .read("policy.norito", StockFinalityPolicyV1::MAX_POLICY_BYTES)?;
        let pins: StockFinalityPolicyV1 = norito::decode_canonical_with_limits(
            &policy,
            norito::canonical_decode_limits(policy.len()),
        )?;
        let mut digest = None;
        for root in &self.roots {
            let export = root.open_child("export")?;
            let mut verifier = Self::verifier(&pins, &export)?;
            for height in 2..=through {
                PqArchivedDecisionV1::read(export.open_child("archive")?.path(), height)?
                    .verify(&mut verifier)?;
            }
            let actual = verifier
                .tip_digest()
                .copied()
                .ok_or_else(|| eyre!("missing authenticated history"))?;
            ensure!(
                digest.replace(actual).is_none_or(|prior| prior == actual),
                "validators disagree on Stock lineage"
            );
        }
        launch(
            Command::new(&self.cli)
                .args(["history", "--policy"])
                .arg(self.policy.path().join("policy.norito"))
                .arg("--export")
                .arg(self.roots[replica].path().join("export"))
                .args(["--height", &through.to_string(), "--mirror"])
                .arg(self.public.path()),
        )?;
        let published = self
            .public
            .open_child(hex::encode(self.network.as_bytes()))?;
        let mut reader = StockHistoryV1::new(&policy, self.network, None)?;
        for h in 1..=through {
            let bytes = published.read(
                format!("history-{h}.stock"),
                StockFinalityPolicyV1::MAX_EVIDENCE_BYTES + 8,
            )?;
            ensure!(
                bytes.starts_with(&h.to_be_bytes()) && reader.advance(&bytes[8..], through)? == h,
                "unverified published history"
            );
        }
        Ok(())
    }
}
