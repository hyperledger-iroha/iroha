//! `iroha app sorafs private-read`: publish, follow and use the governed relay directory.
//!
//! `evidence` is for the publisher. Relays and readers run `update` before the directory
//! expires. `fetch` reads one object through three relays and has no direct mode.
use super::{reward_finality::pinned_verifier, *};
use eyre::ensure;
use iroha_data_model::{
    block::consensus::SumeragiRootScope, sumeragi_finality::SumeragiFinalityCheckpoint,
};
use iroha_deploy::verify::{
    finality::{FinalitySource, FinalityVerifier},
    http::HttpFinalitySource,
};
use iroha_torii_shared::resource_names_state::decode_unverified_native_resource_names_state_v1;
use sorafs_orchestrator::{
    OrchestratorConfig,
    soranet::{
        DirectoryArchive, DirectoryEvidence, DirectoryHead, MAX_DIRECTORY_EVIDENCE_BYTES,
        PrivateReader,
        circuit::{
            quic::{MAX_ROOTS_BYTES, ReadConnector, client_endpoint, resolve, tls_roots},
            single_file_plan,
        },
    },
};
use std::time::Instant;

const MAX_HEAD_BYTES: usize = 1024 * 1024;
const MAX_SNAPSHOT_BYTES: usize = 8 * 1024 * 1024;
const MAX_PLAN_BYTES: usize = 16 * 1024 * 1024;
/// Connections of finished circuits stay open for a moment. No two circuits overlap.
const MAX_OPEN_CONNECTIONS: NonZeroUsize = NonZeroUsize::new(64).unwrap();
const CLOSE_TIMEOUT: Duration = Duration::from_secs(1);

#[derive(clap::Subcommand, Debug)]
pub enum PrivateReadCommand {
    /// Collect the certified evidence of an approved directory for distribution (publisher).
    Evidence(EvidenceArgs),
    /// Verify directory evidence and record it for this host's relay or reader.
    Update(UpdateArgs),
    /// Read a public object through three relays. Never contacts a gateway or Torii.
    Fetch(PrivateFetchArgs),
}
impl Run for PrivateReadCommand {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        match self {
            Self::Evidence(args) => args.run(context),
            Self::Update(args) => args.run(context),
            Self::Fetch(args) => args.run(context),
        }
    }
}

#[derive(clap::Args, Debug)]
pub struct EvidenceArgs {
    /// Approved head written by `directory head --out`.
    #[arg(long, value_name = "PATH")]
    head: PathBuf,
    /// Guard directory snapshot that the head names.
    #[arg(long, value_name = "PATH")]
    snapshot: PathBuf,
    /// New file for the evidence.
    #[arg(long, value_name = "PATH")]
    output: PathBuf,
}

#[derive(clap::Args, Debug)]
pub struct UpdateArgs {
    /// Evidence file from the publisher or any mirror.
    #[arg(long, value_name = "PATH")]
    evidence: PathBuf,
    /// Owner-private archive of verified publications (`private_read.directory_path` of a relay).
    #[arg(long, value_name = "DIR")]
    archive: PathBuf,
    /// Canonical finality checkpoint that starts a new archive. An archive with a
    /// publication continues from its own checkpoint.
    #[arg(long, value_name = "PATH", requires = "checkpoint_blake3")]
    trusted_checkpoint: Option<PathBuf>,
    /// Independently pinned lowercase BLAKE3 digest of that checkpoint file.
    #[arg(long, value_name = "HEX", requires = "trusted_checkpoint")]
    checkpoint_blake3: Option<String>,
}

#[derive(clap::Args, Debug)]
pub struct PrivateFetchArgs {
    /// Manifest digest from a trusted source, such as the pin registry of the chain.
    #[arg(long, value_name = "HEX")]
    manifest_id: String,
    /// Canonical manifest with that digest.
    #[arg(long, value_name = "PATH")]
    manifest: PathBuf,
    /// Chunk plan of the single file in the manifest (`sorafs.chunk_fetch_plan.v1` JSON).
    #[arg(long, value_name = "PATH")]
    plan: PathBuf,
    /// Archive that `private-read update` maintains.
    #[arg(long, value_name = "DIR")]
    archive: PathBuf,
    /// Owner-private state of this reader: its directory checkpoint and entry guards.
    /// Keep it, because a new state shows this host's address to other guards.
    #[arg(long, value_name = "DIR")]
    state: PathBuf,
    /// PEM certificates of the authorities that certify relay TLS names.
    #[arg(long, value_name = "PATH")]
    tls_roots: PathBuf,
    /// Entry guards to keep. The second is used only while the first is unreachable.
    #[arg(long, value_name = "COUNT", default_value_t = 2, value_parser = clap::value_parser!(u8).range(1..=4))]
    guards: u8,
    /// New owner-only file for the verified content.
    #[arg(long, value_name = "PATH")]
    output: PathBuf,
}

fn read(path: &Path, maximum: usize, label: &str) -> Result<Vec<u8>> {
    let mut file = fs::File::open(path)
        .wrap_err_with(|| format!("cannot open the {label} `{}`", path.display()))?;
    ensure!(
        file.metadata()?.is_file(),
        "the {label} `{}` is not a regular file",
        path.display()
    );
    crate::read_cli_input_bounded(&mut file, maximum, label)
}

/// Publish a complete file under a new name, or nothing.
fn save(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    };
    let mut staged = tempfile::NamedTempFile::new_in(parent)?;
    staged.write_all(bytes)?;
    staged.as_file().sync_all()?;
    staged
        .persist_noclobber(path)
        .wrap_err_with(|| format!("cannot create `{}`", path.display()))?;
    #[cfg(unix)]
    fs::File::open(parent)?.sync_all()?;
    Ok(())
}

fn unix_now() -> Result<i64> {
    Ok(SystemTime::now()
        .duration_since(UNIX_EPOCH)?
        .as_secs()
        .try_into()?)
}

fn open_archive(path: &Path, config: &crate::Config) -> Result<DirectoryArchive> {
    DirectoryArchive::open(path, config.network_id, config.chain.as_str())
        .wrap_err("cannot open the directory archive")
}

impl Run for EvidenceArgs {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        let head = DirectoryHead::decode(&read(&self.head, MAX_HEAD_BYTES, "directory head")?)?;
        let snapshot = read(&self.snapshot, MAX_SNAPSHOT_BYTES, "directory snapshot")?;
        head.check(&snapshot, unix_now()?)
            .wrap_err("the snapshot does not belong to the head or is not valid now")?;
        let client = context.client_from_config()?;
        let mut challenge = [0; 32];
        SysRng
            .try_fill_bytes(&mut challenge)
            .map_err(|error| eyre!("cannot generate the World challenge: {error}"))?;
        let served = client
            .get_native_resource_names_state_wire(challenge, SumeragiRootScope::Global)
            .wrap_err("cannot read the World; the account needs CanReadCertifiedOriginals")?;
        let served = decode_unverified_native_resource_names_state_v1(&served)?;
        let height = served.attestation.body.finality_proof.height();
        let parameters = client.get_parameters()?;
        let approved = head.parameter()?;
        ensure!(
            parameters.custom().get(approved.id()) == Some(&approved),
            "the chain does not hold the commitment of this head"
        );
        let evidence =
            DirectoryEvidence::new(height, &served.world_snapshot, parameters, &head, snapshot)
                .wrap_err("the chain parameters changed after the World was read; try again")?;
        save(&self.output, &evidence.encode()?)?;
        context.print_data(&norito::json!({
            "epoch": (head.epoch),
            "height": height,
            "output": (self.output.display().to_string()),
        }))
    }
}

impl UpdateArgs {
    /// Continue from the checkpoint that the archive holds, or start with the pinned one.
    fn verifier(
        &self,
        held: Option<SumeragiFinalityCheckpoint>,
        config: &crate::Config,
    ) -> Result<FinalityVerifier> {
        match (held, &self.trusted_checkpoint) {
            (Some(checkpoint), None) => Ok(FinalityVerifier::from_checkpoint(
                checkpoint,
                config.network_id,
                config.chain.as_str(),
            )?),
            (None, Some(path)) => {
                pinned_verifier(Some(path), self.checkpoint_blake3.as_deref(), config)
            }
            (Some(_), Some(_)) => Err(eyre!(
                "this archive continues from its own checkpoint; omit --trusted-checkpoint"
            )),
            (None, None) => Err(eyre!(
                "a new archive needs --trusted-checkpoint and --checkpoint-blake3"
            )),
        }
    }
}

/// Verify every certificate up to the block of the evidence. `source` opens one bounded
/// page of them. An invented height ends at the first block that no node can serve.
fn certify<S: FinalitySource>(
    verifier: &mut FinalityVerifier,
    height: u64,
    mut source: impl FnMut(&FinalityVerifier) -> Result<S>,
) -> Result<()> {
    let held = verifier.checkpoint().height();
    ensure!(
        height >= held,
        "this evidence is for block {height}, but block {held} is already verified"
    );
    let target = NonZeroU64::new(height).ok_or_else(|| eyre!("the evidence names no block"))?;
    while verifier.checkpoint().height() < height {
        verifier.catch_up(&source(verifier)?, target)?;
    }
    Ok(())
}

impl Run for UpdateArgs {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        let evidence = read(
            &self.evidence,
            MAX_DIRECTORY_EVIDENCE_BYTES,
            "directory evidence",
        )?;
        let evidence = DirectoryEvidence::decode(&evidence)?;
        let height = evidence.height();
        let config = context.config();
        let archive = open_archive(&self.archive, config)?;
        let mut verifier = self.verifier(archive.checkpoint()?, config)?;
        let client = context.client_from_config()?;
        certify(&mut verifier, height, |verifier| {
            let deadline = Instant::now()
                .checked_add(config.torii_request_timeout)
                .ok_or_else(|| eyre!("invalid Torii request timeout"))?;
            Ok(HttpFinalitySource::new(
                config.network_id,
                NonZeroU64::new(verifier.checkpoint().height())
                    .ok_or_else(|| eyre!("zero checkpoint height"))?,
                vec![client.clone()],
                Vec::new(),
                deadline,
                verifier.root_scope()?,
            )?)
        })?;
        let epoch = archive
            .record(verifier.checkpoint(), evidence, unix_now()?)
            .wrap_err("the evidence was refused")?;
        context.print_data(&norito::json!({ "epoch": epoch, "height": height }))
    }
}

impl PrivateFetchArgs {
    fn object(&self) -> Result<([u8; 32], CarBuildPlan)> {
        let id = parse_digest_hex(&self.manifest_id)
            .map_err(|error| eyre!("invalid --manifest-id: {error}"))?;
        let manifest = read(
            &self.manifest,
            sorafs_manifest::MAX_MANIFEST_ENCODED_BYTES,
            "manifest",
        )?;
        ensure!(
            *blake3::hash(&manifest).as_bytes() == id,
            "the manifest does not have the digest --manifest-id"
        );
        let plan = single_file_plan(&manifest, &read(&self.plan, MAX_PLAN_BYTES, "chunk plan")?)
            .wrap_err("the chunk plan does not describe the single file of the manifest")?;
        Ok((id, plan))
    }
}

impl PrivateFetchArgs {
    async fn fetch(&self, config: &crate::Config) -> Result<Vec<u8>> {
        // Refuses an unqualified transport before anything is read or enrolled.
        let endpoint = client_endpoint()?;
        let (id, plan) = self.object()?;
        ensure!(
            !self.output.try_exists()?,
            "`{}` already exists",
            self.output.display()
        );
        let roots = tls_roots(&read(
            &self.tls_roots,
            MAX_ROOTS_BYTES,
            "TLS authority file",
        )?)?;
        let connector = ReadConnector::new(
            endpoint.clone(),
            roots,
            NonZeroUsize::MIN,
            MAX_OPEN_CONNECTIONS,
        )?;
        let guards = NonZeroUsize::new(self.guards.into())
            .ok_or_else(|| eyre!("--guards must be positive"))?;
        let mut reader =
            PrivateReader::open(&self.state, open_archive(&self.archive, config)?, guards)
                .wrap_err("cannot open the reader state")?;
        let content = reader
            .read(
                &OrchestratorConfig::default()
                    .with_transport_policy(TransportPolicy::SoranetStrict),
                &plan,
                id,
                |target| connector.connect(target, resolve),
            )
            .await
            .wrap_err("the private read failed")?;
        // Let the last close frame leave.
        let _ = tokio::time::timeout(CLOSE_TIMEOUT, endpoint.wait_idle()).await;
        Ok(content)
    }
}

impl Run for PrivateFetchArgs {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        let content = Runtime::new()?.block_on(self.fetch(context.config()))?;
        save(&self.output, &content)?;
        context.print_data(&norito::json!({
            "manifest_id": (self.manifest_id),
            "bytes": (content.len()),
            "output": (self.output.display().to_string()),
        }))
    }
}

#[cfg(test)]
#[path = "private_read/tests.rs"]
mod tests;
