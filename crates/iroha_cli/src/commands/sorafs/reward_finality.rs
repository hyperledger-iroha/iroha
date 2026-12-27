//! Native authorization for live treasury submissions. Offline reports grant no spending authority.
use super::*;
use eyre::ensure;
use iroha_data_model::{
    block::consensus::SumeragiRootScope,
    sumeragi_finality::{
        MAX_FINALITY_CHECKPOINT_BYTES, MAX_WORLD_STATE_SNAPSHOT_BYTES_V1,
        SumeragiFinalityCheckpoint, WorldStateSnapshotV1,
    },
};
use iroha_deploy::verify::{
    finality::{AttestationOutcome, AttestationQuorum, FinalityVerifier, MAX_OBSERVATION_PEERS},
    http::HttpFinalitySource,
};
use iroha_model_base::peer::PeerId;
use sorafs_orchestrator::{soranet::DirectoryProof, treasury::PayoutOutcome};
use std::{num::NonZeroU64, time::Instant};

/// Independent native finality inputs used only for a live transfer.
#[derive(Debug, Default, clap::Args)]
pub struct RewardFinalityArgs {
    /// Independently retained canonical native Sumeragi checkpoint.
    #[arg(
        long,
        value_name = "PATH",
        required_if_eq("submit_transfer", "true"),
        requires = "submit_transfer"
    )]
    trusted_checkpoint: Option<PathBuf>,
    /// Independently pinned lowercase BLAKE3 digest of the checkpoint file.
    #[arg(
        long,
        value_name = "HEX",
        required_if_eq("submit_transfer", "true"),
        requires = "submit_transfer"
    )]
    checkpoint_blake3: Option<String>,
    /// Complete canonical WorldStateSnapshotV1 at the current certified tip.
    #[arg(
        long,
        value_name = "PATH",
        required_if_eq("submit_transfer", "true"),
        requires = "submit_transfer"
    )]
    world_snapshot: Option<PathBuf>,
    /// Repeat for the selected validators. Only public endpoints are used.
    #[arg(
        long,
        value_name = "BLS_KEY=URL",
        required_if_eq("submit_transfer", "true"),
        requires = "submit_transfer"
    )]
    finality_peer: Vec<String>,
}

fn read_proof(path: Option<&Path>, maximum: usize, label: &str) -> Result<Vec<u8>> {
    let path = path.ok_or_else(|| eyre!("live relay payouts require {label}"))?;
    let mut file = fs::File::open(path).wrap_err_with(|| format!("opening {label}"))?;
    ensure!(
        file.metadata()?.is_file(),
        "expected a regular file for {label}"
    );
    crate::read_cli_input_bounded(&mut file, maximum, label)
}

fn require_exact_tip(quorum: &AttestationQuorum) -> Result<()> {
    // Deployment observations can count a lagging node. A payment additionally
    // needs a fresh quorum at this exact certified decision.
    let matching = quorum
        .peers
        .iter()
        .filter(|(_, outcome)| {
            matches!(
                outcome, AttestationOutcome::Verified(tip)
                    if tip.height == quorum.height && tip.block_hash == quorum.block_hash
            )
        })
        .count();
    ensure!(
        matching >= quorum.required && quorum.height.get() >= 2,
        "no fresh validator quorum at the exact reward budget tip"
    );
    Ok(())
}

/// One non-serializable batch. Ledger publication must finish within the observation deadline.
pub(super) struct AuthorizedSubmission {
    transfers: Vec<InstructionBox>,
    deadline: Instant,
    certified_height: u64,
    ledger_time_ms: u64,
}

impl AuthorizedSubmission {
    pub(super) fn into_parts(self) -> Result<(Vec<InstructionBox>, Instant, u64, u64)> {
        ensure!(
            Instant::now() < self.deadline,
            "reward authority observation expired before preparation"
        );
        Ok((
            self.transfers,
            self.deadline,
            self.certified_height,
            self.ledger_time_ms,
        ))
    }
}

/// Open the independently pinned Global checkpoint for the configured network.
pub(super) fn pinned_verifier(
    checkpoint: Option<&Path>,
    checkpoint_blake3: Option<&str>,
    config: &iroha::config::Config,
) -> Result<FinalityVerifier> {
    let bytes = read_proof(
        checkpoint,
        MAX_FINALITY_CHECKPOINT_BYTES,
        "--trusted-checkpoint",
    )?;
    ensure!(
        checkpoint_blake3 == Some(blake3::hash(&bytes).to_hex().as_str()),
        "reward checkpoint differs from the independent --checkpoint-blake3 pin"
    );
    let checkpoint = SumeragiFinalityCheckpoint::decode_canonical(&bytes)?;
    let verifier =
        FinalityVerifier::from_checkpoint(checkpoint, config.network_id, config.chain.as_str())?;
    ensure!(
        verifier.root_scope()? == SumeragiRootScope::Global,
        "reward authority requires the Global root"
    );
    Ok(verifier)
}

/// Read clients for the `BLS_KEY=URL` endpoints. Every response still has to verify.
pub(super) fn peer_source(
    finality_peer: &[String],
    config: &iroha::config::Config,
    verifier: &FinalityVerifier,
    deadline: Instant,
) -> Result<HttpFinalitySource> {
    // Do not retarget treasury credentials or transaction signing keys to read endpoints.
    let reader = iroha_crypto::KeyPair::try_random()?;
    let mut peers = Vec::with_capacity(finality_peer.len());
    for peer in finality_peer {
        let (key, url) = peer
            .split_once('=')
            .ok_or_else(|| eyre!("expected --finality-peer BLS_KEY=URL"))?;
        let id = PeerId::new(key.parse()?);
        let read_config = crate::client_config_with_defaults(
            config.chain.clone(),
            config.network_id,
            reader.clone(),
            config.account_chain_discriminant,
            url.parse()?,
        );
        peers.push((id, Client::builder(read_config).build()?));
    }
    Ok(HttpFinalitySource::new(
        config.network_id,
        NonZeroU64::new(verifier.checkpoint().height())
            .ok_or_else(|| eyre!("zero checkpoint height"))?,
        peers.iter().map(|(_, client)| client.clone()).collect(),
        peers,
        deadline,
        verifier.root_scope()?,
    )?)
}

impl RewardFinalityArgs {
    fn verifier(&self, config: &iroha::config::Config) -> Result<FinalityVerifier> {
        pinned_verifier(
            self.trusted_checkpoint.as_deref(),
            self.checkpoint_blake3.as_deref(),
            config,
        )
    }

    /// A live payment needs a fresh quorum of attestations, not only proof retrieval.
    fn source(
        &self,
        config: &iroha::config::Config,
        verifier: &FinalityVerifier,
        deadline: Instant,
    ) -> Result<HttpFinalitySource> {
        ensure!(
            (verifier.committee_size().quorum()..=MAX_OBSERVATION_PEERS)
                .contains(&self.finality_peer.len()),
            "supply a bounded quorum of --finality-peer endpoints"
        );
        peer_source(&self.finality_peer, config, verifier, deadline)
    }

    pub(super) fn authorize<C: RunContext>(
        &self,
        context: &C,
        state: &mut IncentivesState,
        service: &RelayPayoutService,
        outcomes: &[PayoutOutcome],
    ) -> Result<AuthorizedSubmission> {
        let mut verifier = self.verifier(context.config())?;
        let wire = read_proof(
            self.world_snapshot.as_deref(),
            MAX_WORLD_STATE_SNAPSHOT_BYTES_V1,
            "--world-snapshot",
        )?;
        let snapshot = WorldStateSnapshotV1::decode_bounded_canonical(&wire)?;
        let schema = iroha_core::state::State::select_native_world_schema_v1(snapshot.schema_hash)
            .map_err(eyre::Report::msg)?;
        let config = context.config();
        let deadline = Instant::now()
            .checked_add(config.torii_request_timeout)
            .ok_or_else(|| eyre!("invalid reward authority timeout"))?;
        let source = self.source(config, &verifier, deadline)?;
        let parameters = context
            .client_from_config()?
            .with_request_deadline(deadline)
            .get_parameters()?;
        let mut challenge = [0_u8; 32];
        SysRng
            .try_fill_bytes(&mut challenge)
            .map_err(|err| eyre!("cannot generate reward finality challenge: {err}"))?;
        let observed = verifier.observe(&source, &challenge)?;
        require_exact_tip(&observed)?;
        let tip = verifier.verified_tip()?;
        let world = snapshot.authenticate(&tip)?;
        let checkpoint = service.reward_engine().authorize_submission(
            DirectoryProof {
                network: config.network_id,
                chain: config.chain.as_str(),
                schema,
                minimum_height: observed.height.get(),
                tip: &tip,
                world: &world,
                parameters: &parameters,
            },
            state.submission_checkpoint,
        )?;
        ensure!(
            Instant::now() < deadline,
            "reward authority observation expired"
        );
        state.submission_checkpoint = Some(checkpoint);
        let transfers = outcomes
            .iter()
            .filter_map(|outcome| service.payout_ledger().to_transfer(&outcome.instruction))
            .collect();
        Ok(AuthorizedSubmission {
            transfers,
            deadline,
            certified_height: tip.height(),
            ledger_time_ms: world.block_time_ms(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_data_model::sumeragi_finality::test_fixtures::NativeFinalityFixture;
    use iroha_deploy::verify::finality::AttestedTip;

    #[test]
    fn incentives_finality_expires_before_signing() {
        let expired = AuthorizedSubmission {
            transfers: Vec::new(),
            deadline: Instant::now(),
            certified_height: 2,
            ledger_time_ms: 1,
        };
        assert!(expired.into_parts().is_err());
    }

    #[test]
    fn incentives_submission_requires_treasury_and_explicit_fees_before_preparation() {
        use crate::commands::sorafs::tests::{TestContext, incentives_submission_fixture};
        let context = TestContext::new();
        let state = incentives_submission_fixture();
        let service =
            build_payout_service(&state, state.payouts[0].budget_approval_id.unwrap()).unwrap();
        let mut budget = service.reward_engine().config().clone();
        let transfer = service
            .payout_ledger()
            .to_transfer(&state.payouts[0])
            .unwrap();
        let grant = |transfers| AuthorizedSubmission {
            transfers,
            deadline: Instant::now() + Duration::from_secs(30),
            certified_height: 2,
            ledger_time_ms: 1,
        };
        assert!(reward_submission::prepare(&context, &state, &budget, grant(Vec::new())).is_err());
        budget.treasury_account = context.config().account.clone();
        assert!(
            reward_submission::prepare(&context, &state, &budget, grant(Vec::new()))
                .unwrap()
                .is_none()
        );
        // TestContext has no fee payment and must stop before opening a client.
        let error = reward_submission::prepare(&context, &state, &budget, grant(vec![transfer]))
            .err()
            .unwrap();
        assert!(error.to_string().contains("fee payment"));
        assert!(state.submissions.is_empty());
    }

    #[test]
    fn incentives_finality_requires_an_independent_checkpoint_and_current_quorum() {
        let native = NativeFinalityFixture::new();
        let checkpoint = native.checkpoint();
        let mut config = crate::fallback_config();
        let bytes = checkpoint.encode_canonical().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("checkpoint.nrt");
        fs::write(&path, &bytes).unwrap();
        let mut args = RewardFinalityArgs {
            trusted_checkpoint: Some(path),
            checkpoint_blake3: Some("11".repeat(32)),
            ..RewardFinalityArgs::default()
        };
        assert!(args.verifier(&config).is_err());
        args.checkpoint_blake3 = Some(blake3::hash(&bytes).to_hex().to_string());
        assert!(args.verifier(&config).is_err());
        config.network_id = native.network_id();
        config.chain = native.chain_id().parse().unwrap();
        let verifier = args.verifier(&config).unwrap();
        let deadline = Instant::now() + std::time::Duration::from_secs(30);
        assert!(args.source(&config, &verifier, deadline).is_err());
        let height = checkpoint.tip().block_header.height();
        let block_hash = checkpoint.block_hash();
        let mut quorum = AttestationQuorum {
            height,
            block_hash,
            required: verifier.committee_size().quorum(),
            peers: checkpoint
                .tip()
                .committee
                .iter()
                .enumerate()
                .map(|(i, validator)| {
                    args.finality_peer
                        .push(format!("{}=https://peer{i}.example/", validator.public_key));
                    (
                        PeerId::new(validator.public_key.clone()),
                        AttestationOutcome::Verified(AttestedTip { height, block_hash }),
                    )
                })
                .collect(),
        };
        args.source(&config, &verifier, deadline).unwrap();
        require_exact_tip(&quorum).unwrap();
        quorum.peers[0].1 = AttestationOutcome::Missing;
        require_exact_tip(&quorum).unwrap();
        quorum.peers[1].1 = AttestationOutcome::Verified(AttestedTip {
            height: NonZeroU64::MIN,
            block_hash: native.genesis_proof().block_header.hash(),
        });
        assert_eq!(quorum.verified(), quorum.required);
        assert!(require_exact_tip(&quorum).is_err());
        args.finality_peer[0] = args.finality_peer[1].clone();
        assert!(args.source(&config, &verifier, deadline).is_err());
    }
}
