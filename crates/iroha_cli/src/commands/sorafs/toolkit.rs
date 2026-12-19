//! Local SoraFS artifact compilation, validation, signing and archive packaging.

pub mod bootstrap;
pub mod instruction;
pub mod provision;
pub mod validation;

use super::ensure_parent_dir;
use crate::{Run, RunContext};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use eyre::{Result, WrapErr as _, eyre};
use hex::{decode, encode};
use iroha_crypto::{HybridPublicKey, HybridSuite};
use kotodama_lang::{
    driver::{
        BuildDriver, LinkedSourceBuildRequest, PublishLayout, PublishMode, SourceBuildRequest,
    },
    session::CompilerSession,
};
use norito::json::{Map, Value};
use rand::rngs::SysRng;
use sorafs_car::{
    CarBuildPlan, CarChunk, CarStreamingWriter, CarWriteStats,
    fetch_plan::{TOOLKIT_PACK_REPORT_SCHEMA_V1, try_chunk_fetch_specs_to_json},
    payload_verifier::por_commitment,
    streaming_input::{SourceCarInput, SourcePayloadReader},
};
use sorafs_manifest::{
    ChunkingProfileV1, DagCodecId, GovernanceProofs, ManifestBuilder, ManifestV1, PinPolicy,
    StorageClass as ManifestStorageClass, chunker_registry,
    hybrid_envelope::{HybridPayloadEnvelopeV1, encrypt_payload},
};
use std::{
    fs,
    io::{self, Read, Seek as _, Write as _},
    path::{Path, PathBuf},
};
use tiny_keccak::{Hasher as _, Sha3};

/// Local compiler and archive operations.
#[derive(clap::Subcommand, Debug)]
pub enum Command {
    /// Prepare, sign or assemble a local SoraFS all-four-validator repair certificate.
    Repair {
        /// Independent I105 account chain discriminant for public JSON (Taira: 369).
        #[arg(long, global = true, default_value_t = 753)]
        account_chain_discriminant: u16,
        /// Offline repair operation.
        #[command(subcommand)]
        command: bootstrap::Command,
    },
    /// Prepare ordinary provider provisioning and signed public artifacts offline.
    Provision {
        /// Independent I105 account chain discriminant for public JSON (Taira: 369).
        #[arg(long, global = true, default_value_t = 753)]
        account_chain_discriminant: u16,
        /// Offline provisioning operation.
        #[command(subcommand)]
        command: provision::Command,
    },
    /// Compile a Kotodama source into an IVM artifact for publication.
    Compile(CompileArgs),
    /// Package a payload into a CAR and manifest bundle.
    Pack(PackArgs),
    /// Prepare one offline instruction as transaction-stdin JSON.
    #[command(subcommand)]
    Instruction(instruction::Command),
    /// Validate local adverts, orders, proofs, governance and fixture bundles.
    #[command(subcommand)]
    Validate(validation::Command),
    /// Sign an advert, order, orderbook payload or governance node.
    Sign(validation::SignArgs),
    /// Verify a release signature, or explicitly sign a development release.
    ReleaseManifest(validation::ReleaseManifestArgs),
    /// Verify release evidence against independently pinned policy and trust inputs.
    ReleaseManifestReceipt(validation::release_manifest_receipt::Args),
    /// Verify final-promotion signing evidence against independent custody and state trust.
    FinalPromotionReceipt(validation::final_promotion_receipt::Args),
}

impl Run for Command {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        match self {
            Self::Compile(args) => args.run(context),
            Self::Pack(args) => args.run(context),
            command => {
                let status = command.run_artifact().map_err(|error| eyre!(error))?;
                if status == std::process::ExitCode::SUCCESS {
                    Ok(())
                } else {
                    Err(eyre!("artifact validation failed"))
                }
            }
        }
    }
}

impl Command {
    /// Whether this command runs before any client configuration is loaded.
    pub(crate) fn is_artifact_tool(&self) -> bool {
        matches!(
            self,
            Self::Repair { .. }
                | Self::Provision { .. }
                | Self::Instruction(_)
                | Self::Validate(_)
                | Self::Sign(_)
                | Self::ReleaseManifest(_)
                | Self::ReleaseManifestReceipt(_)
                | Self::FinalPromotionReceipt(_)
        )
    }

    /// Execute the artifact operation with its documented validation exit status.
    pub(crate) fn run_artifact(
        self,
    ) -> std::result::Result<std::process::ExitCode, validation::CliError> {
        match self {
            Self::Repair {
                account_chain_discriminant,
                command,
            } => {
                let _account_context =
                    iroha_data_model::account::address::ChainDiscriminantGuard::enter(
                        account_chain_discriminant,
                    );
                command.run()
            }
            Self::Provision {
                account_chain_discriminant,
                command,
            } => {
                let _account_context =
                    iroha_data_model::account::address::ChainDiscriminantGuard::enter(
                        account_chain_discriminant,
                    );
                command.run()
            }
            Self::Instruction(command) => Ok(command.run()),
            Self::Validate(command) => command.run(),
            Self::Sign(args) => validation::run_sign(args),
            Self::ReleaseManifest(args) => validation::run_release_manifest(args),
            Self::ReleaseManifestReceipt(args) => {
                validation::release_manifest_receipt::run(&(args))
            }
            Self::FinalPromotionReceipt(args) => validation::final_promotion_receipt::run(&(args)),
            Self::Compile(_) | Self::Pack(_) => Err(validation::CliError::Config(
                "compile and pack are separate toolkit operations".to_owned(),
            )),
        }
    }
}

/// Inputs and outputs for a locally compiled publication artifact.
#[derive(clap::Args, Debug)]
pub struct CompileArgs {
    /// Kotodama source path, or `-` to read source from stdin.
    #[arg(long, value_name = "PATH")]
    pub source: PathBuf,
    /// Boundary for relative includes and imports; defaults to the source file's directory.
    #[arg(long, value_name = "DIRECTORY")]
    pub source_root: Option<PathBuf>,
    /// Output path for the IVM `.to` artifact.
    #[arg(long, value_name = "PATH")]
    pub bytecode_out: PathBuf,
    /// Also write the artifact summary as JSON to this path.
    #[arg(long, value_name = "PATH")]
    pub json_out: Option<PathBuf>,
}

#[derive(Debug, norito::json::JsonSerialize, norito::json::JsonDeserialize)]
struct CompileSummary {
    bytecode_path: String,
    bytecode_len: u64,
    bytecode_blake3_hex: String,
    abi_version: u64,
    source_kind: String,
    source_path: Option<String>,
}

impl CompileSummary {
    fn from_artifact(path: &Path, artifact: &[u8], source_path: Option<String>) -> Result<Self> {
        // The SoraFS build uses CompilerSession::default() for both files and stdin.
        let parsed = ivm::ProgramMetadata::parse(artifact)
            .wrap_err("compiler produced an invalid IVM artifact")?;
        Ok(Self {
            bytecode_path: path.display().to_string(),
            bytecode_len: artifact.len() as u64,
            bytecode_blake3_hex: encode(blake3::hash(artifact).as_bytes()),
            abi_version: u64::from(parsed.metadata.abi_version),
            source_kind: if source_path.is_some() {
                "file"
            } else {
                "stdin"
            }
            .to_owned(),
            source_path,
        })
    }
}

impl CompileArgs {
    fn compile(&self, mut stdin: impl Read) -> Result<CompileSummary> {
        let (source, source_name, source_path) = if self.source == Path::new("-") {
            let mut source = String::new();
            stdin
                .read_to_string(&mut source)
                .wrap_err("failed to read Kotodama source from stdin")?;
            (source, "<stdin>".to_owned(), None)
        } else {
            let source = fs::read_to_string(&self.source).wrap_err_with(|| {
                format!("failed to read Kotodama source `{}`", self.source.display())
            })?;
            let name = self.source.display().to_string();
            (source, name.clone(), Some(name))
        };
        let layout = PublishLayout::for_artifact(self.bytecode_out.clone(), None, None)
            .map_err(|error| eyre!(error))?;
        if source_path.is_some() {
            let source = fs::canonicalize(&self.source)?;
            for output in [&self.bytecode_out, &layout.manifest] {
                if source == output_identity(output)? {
                    return Err(eyre!(
                        "compiler output must not replace the Kotodama source"
                    ));
                }
            }
        }
        if let Some(summary) = &self.json_out {
            let summary = output_identity(summary)?;
            for protected in [&self.bytecode_out, &layout.manifest] {
                if summary == output_identity(protected)? {
                    return Err(eyre!("JSON summary must not replace a compiler output"));
                }
            }
            if source_path.is_some() && summary == fs::canonicalize(&self.source)? {
                return Err(eyre!("JSON summary must not replace the Kotodama source"));
            }
        }
        let driver = BuildDriver::for_current_executable(CompilerSession::default())
            .map_err(|error| eyre!(error))?;
        let output = if self.source == Path::new("-") {
            if self.source_root.is_some() {
                return Err(eyre!("--source-root requires a file input"));
            }
            driver.build_source(SourceBuildRequest {
                source,
                source_name,
                profile: "sorafs".to_owned(),
                layout,
                mode: PublishMode::Write,
            })
        } else {
            let physical = self.source.canonicalize()?;
            let default_root = self
                .source
                .parent()
                .filter(|parent| !parent.as_os_str().is_empty())
                .unwrap_or_else(|| Path::new("."))
                .canonicalize()?;
            let root = self.source_root.as_deref().unwrap_or(&default_root);
            let loaded = kotodama_lang::driver::load_source_project(
                &physical,
                root,
                &std::collections::BTreeMap::new(),
            )
            .map_err(|error| eyre!(error))?;
            for input in loaded.source_paths.values() {
                for output in [&self.bytecode_out, &layout.manifest] {
                    if input == &output_identity(output)? {
                        return Err(eyre!(
                            "compiler output must not replace a Kotodama source file"
                        ));
                    }
                }
                if let Some(summary) = &self.json_out
                    && input == &output_identity(summary)?
                {
                    return Err(eyre!(
                        "JSON summary must not replace a Kotodama source file"
                    ));
                }
            }
            driver.build_project(LinkedSourceBuildRequest {
                source_name: loaded
                    .graph
                    .as_source()
                    .expect("source loader returns a source graph")
                    .root
                    .source_name
                    .clone(),
                graph: match loaded.graph {
                    kotodama_lang::driver::LoadedProjectGraph::Source(graph) => graph,
                    kotodama_lang::driver::LoadedProjectGraph::Package(_) => {
                        unreachable!("source loader returns a source graph")
                    }
                },
                profile: "sorafs".into(),
                layout,
                mode: PublishMode::Write,
            })
        }
        .map_err(|error| eyre!(error))?;
        CompileSummary::from_artifact(&self.bytecode_out, &output.artifact, source_path)
    }
}

impl Run for CompileArgs {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        let summary = self.compile(io::stdin().lock())?;
        if let Some(path) = &self.json_out {
            ensure_parent_dir(path)?;
            let bytes = norito::json::to_vec_pretty(&summary)?;
            let mut output = tempfile::NamedTempFile::new_in(
                path.parent()
                    .filter(|p| !p.as_os_str().is_empty())
                    .unwrap_or_else(|| Path::new(".")),
            )?;
            output.write_all(&bytes)?;
            output.persist(path).wrap_err_with(|| {
                format!("failed to write artifact summary `{}`", path.display())
            })?;
        }
        context.print_data(&summary)
    }
}

fn output_identity(path: &Path) -> Result<PathBuf> {
    ensure_parent_dir(path)?;
    if path.exists() {
        return fs::canonicalize(path).map_err(Into::into);
    }
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let name = path
        .file_name()
        .ok_or_else(|| eyre!("output path must name a file"))?;
    Ok(fs::canonicalize(parent)?.join(name))
}

/// Archive, manifest, and optional hybrid-envelope publication outputs.
#[derive(clap::Args, Debug)]
pub struct PackArgs {
    /// Absolute Unix-second deadline for paid pin retention. Core registers or
    /// approves the manifest only when this is more than 24 hours (86 400 s) after
    /// that block's time, because its automatic replication order must end first;
    /// pack refuses a deadline within 24 hours of now.
    #[arg(long = "pin-retention-epoch")]
    pub pin_retention_epoch: u64,
    /// Number of provider replicas requested by the manifest.
    #[arg(long = "pin-min-replicas", default_value_t = 3)]
    pub pin_min_replicas: u16,
    /// Payload path (file or directory) to package into a CAR archive.
    pub input: PathBuf,
    /// Path to write the Norito manifest (`.to`). If omitted, no manifest file is emitted.
    #[arg(long = "manifest-out", value_name = "PATH")]
    pub manifest_out: Option<PathBuf>,
    /// Path to write the CAR archive.
    #[arg(long = "car-out", value_name = "PATH")]
    pub car_out: Option<PathBuf>,
    /// Path to write the JSON report (defaults to stdout).
    #[arg(long = "json-out", value_name = "PATH")]
    pub json_out: Option<PathBuf>,
    /// Path to write the hybrid payload envelope (binary).
    #[arg(long = "hybrid-envelope-out", value_name = "PATH")]
    pub hybrid_envelope_out: Option<PathBuf>,
    /// Path to write the hybrid payload envelope (JSON).
    #[arg(long = "hybrid-envelope-json-out", value_name = "PATH")]
    pub hybrid_envelope_json_out: Option<PathBuf>,
    /// Hex-encoded X25519 public key used for hybrid envelope encryption.
    #[arg(long = "hybrid-recipient-x25519", value_name = "HEX")]
    pub hybrid_recipient_x25519: Option<String>,
    /// Hex-encoded Kyber public key used for hybrid envelope encryption.
    #[arg(long = "hybrid-recipient-kyber", value_name = "HEX")]
    pub hybrid_recipient_kyber: Option<String>,
}
impl Run for PackArgs {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        context.println(self.pack()?.trim_end())
    }
}
impl PackArgs {
    /// Package local public assets without loading client configuration or custody keys.
    pub fn run_without_client_config(self, mut output: impl std::io::Write) -> Result<()> {
        output.write_all(self.pack()?.as_bytes())?;
        Ok(())
    }

    #[allow(clippy::too_many_lines)]
    fn pack(self) -> Result<String> {
        let PackArgs {
            pin_retention_epoch,
            pin_min_replicas,
            input,
            manifest_out,
            car_out,
            json_out,
            hybrid_envelope_out,
            hybrid_envelope_json_out,
            hybrid_recipient_x25519,
            hybrid_recipient_kyber,
        } = self;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .wrap_err("system clock precedes Unix epoch")?
            .as_secs();
        // Core builds an automatic replication order at registration, or at council
        // approval when that is required; its 24-hour ingest deadline must precede
        // the retention epoch.
        let minimum = now.saturating_add(u64::from(
            iroha_data_model::sorafs::pin_registry::SORAFS_AUTO_REPLICATION_ORDER_INGEST_DEADLINE_SECS_V1,
        ));
        if pin_retention_epoch <= minimum || pin_min_replicas == 0 {
            return Err(eyre!(
                "pin retention must be a future absolute Unix deadline more than 24 hours away (Core refuses an earlier one at registration) and replicas must be positive"
            ));
        }
        validate_pack_outputs(
            &input,
            &[
                car_out.as_deref(),
                manifest_out.as_deref(),
                hybrid_envelope_out.as_deref(),
                hybrid_envelope_json_out.as_deref(),
                json_out.as_deref().filter(|path| *path != Path::new("-")),
            ],
        )?;
        let descriptor = chunker_registry::default_descriptor();
        // The source is read in bounded passes; its payload is never held in memory.
        let SourceCarInput {
            plan, mut payload, ..
        } = SourceCarInput::open(&input, descriptor.profile)
            .wrap_err_with(|| format!("failed to plan payload `{}`", input.display()))?;
        let (por_root, _) = por_commitment(&plan, &mut payload)
            .wrap_err("failed to derive the PoR commitment of the CAR plan")?;
        payload
            .rewind()
            .wrap_err("failed to rewind the planned payload")?;
        let car_stats = write_pack_car(car_out.as_ref(), &plan, &mut payload)?;
        if car_stats.chunk_profile != descriptor.profile {
            return Err(eyre!("computed CAR used unexpected chunking profile"));
        }
        let root_cid = car_stats
            .root_cids
            .first()
            .cloned()
            .ok_or_else(|| eyre!("CAR emission produced no root CID"))?;
        let car_archive_digest = *car_stats.car_archive_digest.as_bytes();
        let produce_hybrid_envelope = hybrid_envelope_out.is_some()
            || hybrid_envelope_json_out.is_some()
            || hybrid_recipient_x25519.is_some()
            || hybrid_recipient_kyber.is_some();
        let mut metadata: Vec<(String, String)> = Vec::new();
        let hybrid_recipient = if produce_hybrid_envelope {
            let x25519_hex = hybrid_recipient_x25519.as_deref().ok_or_else(|| {
                eyre!("hybrid manifest envelopes require --hybrid-recipient-x25519")
            })?;
            let kyber_hex = hybrid_recipient_kyber.as_deref().ok_or_else(|| {
                eyre!("hybrid manifest envelopes require --hybrid-recipient-kyber")
            })?;
            let x25519_bytes =
                decode(x25519_hex).wrap_err("invalid hex for --hybrid-recipient-x25519")?;
            let kyber_bytes =
                decode(kyber_hex).wrap_err("invalid hex for --hybrid-recipient-kyber")?;
            ensure_metadata_entry(&mut metadata, "manifest.requires_envelope", "true");
            let suite_label = HybridSuite::X25519MlKem768ChaCha20Poly1305.to_string();
            ensure_metadata_entry(&mut metadata, "manifest.hybrid_suite", &suite_label);
            Some(
                HybridPublicKey::from_bytes(&x25519_bytes, &kyber_bytes)
                    .wrap_err("invalid hybrid recipient key material")?,
            )
        } else {
            None
        };
        let chunk_profile = ChunkingProfileV1::from_descriptor(descriptor);
        let chunk_digest_sha3 = compute_chunk_digest_sha3(&plan.chunks);
        let mut builder = ManifestBuilder::new()
            .root_cid(root_cid.clone())
            .dag_codec(DagCodecId(car_stats.dag_codec))
            .chunking_profile(chunk_profile.clone())
            .chunk_digest_sha3_256(chunk_digest_sha3)
            .por_root(por_root)
            .content_length(plan.content_length)
            .car_digest(car_archive_digest)
            .car_size(car_stats.car_size)
            .pin_policy(PinPolicy {
                min_replicas: pin_min_replicas,
                storage_class: ManifestStorageClass::Hot,
                retention_epoch: pin_retention_epoch,
            })
            .governance(GovernanceProofs::default());
        if !metadata.is_empty() {
            builder = builder.extend_metadata(metadata);
        }
        let manifest = builder.build().wrap_err("failed to build manifest")?;
        let manifest_bytes = manifest.encode().wrap_err("failed to encode manifest")?;
        let manifest_digest = manifest
            .digest()
            .wrap_err("failed to compute manifest digest")?;
        let manifest_filename = manifest_out.as_ref().and_then(|path| {
            path.file_name()
                .map(|name| name.to_string_lossy().into_owned())
        });
        let hybrid_output = if let Some(recipient) = hybrid_recipient {
            let aad = build_hybrid_manifest_aad(
                &manifest_digest,
                chunk_digest_sha3,
                manifest_filename.as_deref(),
            );
            let mut rng = SysRng;
            let envelope = encrypt_payload(&manifest_bytes, &aad, &recipient, &mut rng)
                .wrap_err("failed to encrypt hybrid payload envelope")?;
            let envelope_bytes =
                norito::to_bytes(&envelope).wrap_err("failed to encode hybrid payload envelope")?;
            Some(HybridEnvelopeArtefact {
                envelope,
                bytes: envelope_bytes,
                aad,
            })
        } else {
            None
        };
        if let Some(path) = manifest_out.as_ref() {
            ensure_parent_dir(path)?;
            fs::write(path, &manifest_bytes)
                .wrap_err_with(|| format!("failed to write manifest to `{}`", path.display()))?;
        }
        if let Some(hybrid) = hybrid_output.as_ref() {
            if let Some(path) = hybrid_envelope_out.as_ref() {
                ensure_parent_dir(path)?;
                fs::write(path, &hybrid.bytes).wrap_err_with(|| {
                    format!("failed to write hybrid envelope to `{}`", path.display())
                })?;
            }
            if let Some(path) = hybrid_envelope_json_out.as_ref() {
                ensure_parent_dir(path)?;
                let json_value = norito::json::to_value(&hybrid.envelope)
                    .wrap_err("failed to encode hybrid envelope JSON")?;
                let mut json_string = norito::json::to_string_pretty(&json_value)
                    .wrap_err("failed to render hybrid envelope JSON")?;
                json_string.push('\n');
                fs::write(path, json_string.as_bytes()).wrap_err_with(|| {
                    format!(
                        "failed to write hybrid envelope JSON to `{}`",
                        path.display()
                    )
                })?;
            }
        }
        let mut report = build_pack_report(&PackReportContext {
            profile: &chunk_profile,
            plan: &plan,
            car_stats: &car_stats,
            root_cid: &root_cid,
            manifest: &manifest,
            manifest_bytes: &manifest_bytes,
            manifest_digest: &manifest_digest,
        })?;
        let report_object = report
            .as_object_mut()
            .ok_or_else(|| eyre!("internal error: report root is not a JSON object"))?;
        if let Some(hybrid) = hybrid_output.as_ref() {
            let mut obj = Map::new();
            obj.insert("suite".into(), Value::from(hybrid.envelope.suite.clone()));
            obj.insert(
                "nonce_hex".into(),
                Value::from(encode(hybrid.envelope.nonce)),
            );
            obj.insert(
                "ciphertext_len".into(),
                Value::from(hybrid.envelope.ciphertext.len() as u64),
            );
            obj.insert(
                "ciphertext_blake3".into(),
                Value::from(encode(blake3::hash(&hybrid.envelope.ciphertext).as_bytes())),
            );
            obj.insert("aad_hex".into(), Value::from(encode(&hybrid.aad)));
            obj.insert(
                "encoded_base64".into(),
                Value::from(STANDARD.encode(&hybrid.bytes)),
            );
            if let Some(path) = hybrid_envelope_out.as_ref() {
                obj.insert("binary_out".into(), Value::from(path.display().to_string()));
            }
            if let Some(path) = hybrid_envelope_json_out.as_ref() {
                obj.insert("json_out".into(), Value::from(path.display().to_string()));
            }
            report_object.insert("hybrid_envelope".into(), Value::Object(obj));
        }
        let mut report_string =
            norito::json::to_string_pretty(&report).wrap_err("failed to render JSON report")?;
        if !report_string.ends_with('\n') {
            report_string.push('\n');
        }
        if let Some(path) = json_out.as_ref()
            && path != Path::new("-")
        {
            ensure_parent_dir(path)?;
            fs::write(path, report_string.as_bytes())
                .wrap_err_with(|| format!("failed to write JSON report to `{}`", path.display()))?;
        }
        Ok(report_string)
    }
}
const HYBRID_MANIFEST_AAD_DOMAIN: &[u8] = b"sorafs.hybrid.manifest.v1";
struct HybridEnvelopeArtefact {
    envelope: HybridPayloadEnvelopeV1,
    bytes: Vec<u8>,
    aad: Vec<u8>,
}
struct PackReportContext<'a> {
    profile: &'a ChunkingProfileV1,
    plan: &'a CarBuildPlan,
    car_stats: &'a CarWriteStats,
    root_cid: &'a [u8],
    manifest: &'a ManifestV1,
    manifest_bytes: &'a [u8],
    manifest_digest: &'a blake3::Hash,
}
/// Refuse outputs that would replace the input, land inside a directory input or replace each other.
///
/// This runs before the input is read and creates no directories, so a refused command leaves the
/// payload and every earlier artifact unchanged.
fn validate_pack_outputs(input: &Path, outputs: &[Option<&Path>]) -> Result<()> {
    let source = fs::canonicalize(input)
        .wrap_err_with(|| format!("failed to access `{}`", input.display()))?;
    let mut identities = Vec::new();
    for path in outputs.iter().copied().flatten() {
        let identity = pack_output_identity(path)?;
        if identity.starts_with(&source) {
            return Err(eyre!(
                "pack output `{}` must not replace or be inside the pack input",
                path.display()
            ));
        }
        if identities.contains(&identity) {
            return Err(eyre!(
                "pack output `{}` must not replace another pack output",
                path.display()
            ));
        }
        identities.push(identity);
    }
    Ok(())
}
/// Resolve an output through existing links without creating its missing parent directories.
fn pack_output_identity(path: &Path) -> Result<PathBuf> {
    match fs::canonicalize(path) {
        Ok(identity) => return Ok(identity),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(error)
                .wrap_err_with(|| format!("failed to resolve pack output `{}`", path.display()));
        }
    }
    let name = path
        .file_name()
        .ok_or_else(|| eyre!("pack output `{}` must name a file", path.display()))?;
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    Ok(pack_output_identity(parent)?.join(name))
}
fn write_pack_car(
    car_out: Option<&PathBuf>,
    plan: &CarBuildPlan,
    payload: &mut SourcePayloadReader,
) -> Result<CarWriteStats> {
    let writer = CarStreamingWriter::new(plan);
    if let Some(path) = car_out {
        ensure_parent_dir(path)?;
        let file = fs::File::create(path)
            .wrap_err_with(|| format!("failed to create `{}`", path.display()))?;
        let mut buf = io::BufWriter::new(file);
        let stats = writer
            .write_from_reader(payload, &mut buf)
            .wrap_err("failed to write CAR")?;
        buf.flush()
            .wrap_err_with(|| format!("failed to flush `{}`", path.display()))?;
        Ok(stats)
    } else {
        writer
            .write_from_reader(payload, io::sink())
            .wrap_err("failed to compute CAR metadata")
    }
}
fn ensure_metadata_entry(metadata: &mut Vec<(String, String)>, key: &str, value: &str) {
    if metadata
        .iter()
        .any(|(existing_key, _)| existing_key.eq_ignore_ascii_case(key))
    {
        return;
    }
    metadata.push((key.to_string(), value.to_string()));
}
fn compute_chunk_digest_sha3(chunks: &[CarChunk]) -> [u8; 32] {
    let mut hasher = Sha3::v256();
    for chunk in chunks {
        hasher.update(&chunk.offset.to_le_bytes());
        hasher.update(&u64::from(chunk.length).to_le_bytes());
        hasher.update(&chunk.digest);
    }
    let mut out = [0u8; 32];
    hasher.finalize(&mut out);
    out
}
fn build_hybrid_manifest_aad(
    manifest_digest: &blake3::Hash,
    chunk_digest_sha3: [u8; 32],
    manifest_filename: Option<&str>,
) -> Vec<u8> {
    let mut aad = Vec::with_capacity(
        HYBRID_MANIFEST_AAD_DOMAIN.len()
            + manifest_digest.as_bytes().len()
            + chunk_digest_sha3.len()
            + manifest_filename.map_or(0, |name| 4 + name.len()),
    );
    aad.extend_from_slice(HYBRID_MANIFEST_AAD_DOMAIN);
    aad.extend_from_slice(manifest_digest.as_bytes());
    aad.extend_from_slice(&chunk_digest_sha3);
    if let Some(name) = manifest_filename {
        let name_bytes = name.as_bytes();
        let name_len = u32::try_from(name_bytes.len()).expect("manifest filename length fits u32");
        aad.extend_from_slice(&name_len.to_be_bytes());
        aad.extend_from_slice(name_bytes);
    }
    aad
}
#[allow(clippy::too_many_lines)]
fn build_pack_report(ctx: &PackReportContext<'_>) -> Result<Value> {
    let chunk_digests: Vec<Value> = ctx
        .plan
        .chunks
        .iter()
        .map(|chunk| {
            let mut obj = Map::new();
            obj.insert("offset".into(), Value::from(chunk.offset));
            obj.insert("length".into(), Value::from(chunk.length));
            obj.insert("digest_blake3".into(), Value::from(encode(chunk.digest)));
            Value::Object(obj)
        })
        .collect();
    let chunk_fetch_specs = try_chunk_fetch_specs_to_json(ctx.plan)
        .map_err(|err| eyre!("failed to derive chunk fetch plan: {err}"))?;
    let mut chunking_obj = Map::new();
    chunking_obj.insert(
        "namespace".into(),
        Value::from(ctx.profile.namespace.clone()),
    );
    chunking_obj.insert("name".into(), Value::from(ctx.profile.name.clone()));
    chunking_obj.insert("semver".into(), Value::from(ctx.profile.semver.clone()));
    chunking_obj.insert(
        "handle".into(),
        Value::from(format!(
            "{}.{}@{}",
            ctx.profile.namespace, ctx.profile.name, ctx.profile.semver
        )),
    );
    chunking_obj.insert("profile_id".into(), Value::from(ctx.profile.profile_id.0));
    let alias_values: Vec<Value> = ctx
        .profile
        .aliases
        .iter()
        .cloned()
        .map(Value::from)
        .collect();
    chunking_obj.insert("profile_aliases".into(), Value::Array(alias_values.clone()));
    chunking_obj.insert(
        "min_size".into(),
        Value::from(u64::from(ctx.profile.min_size)),
    );
    chunking_obj.insert(
        "target_size".into(),
        Value::from(u64::from(ctx.profile.target_size)),
    );
    chunking_obj.insert(
        "max_size".into(),
        Value::from(u64::from(ctx.profile.max_size)),
    );
    chunking_obj.insert(
        "break_mask".into(),
        Value::from(format!("0x{:04x}", ctx.profile.break_mask)),
    );
    chunking_obj.insert(
        "multihash_code".into(),
        Value::from(ctx.profile.multihash_code),
    );
    let mut pin_policy_obj = Map::new();
    pin_policy_obj.insert(
        "min_replicas".into(),
        Value::from(u64::from(ctx.manifest.pin_policy.min_replicas)),
    );
    pin_policy_obj.insert(
        "storage_class".into(),
        Value::from(format!("{:?}", ctx.manifest.pin_policy.storage_class)),
    );
    pin_policy_obj.insert(
        "retention_epoch".into(),
        Value::from(ctx.manifest.pin_policy.retention_epoch),
    );
    let alias_claims: Vec<Value> = ctx
        .manifest
        .alias_claims
        .iter()
        .map(|alias| {
            let mut obj = Map::new();
            obj.insert("name".into(), Value::from(alias.name.clone()));
            obj.insert("namespace".into(), Value::from(alias.namespace.clone()));
            obj.insert("proof_hex".into(), Value::from(encode(&alias.proof)));
            Value::Object(obj)
        })
        .collect();
    let metadata_entries: Vec<Value> = ctx
        .manifest
        .metadata
        .iter()
        .map(|entry| {
            let mut obj = Map::new();
            obj.insert("key".into(), Value::from(entry.key.clone()));
            obj.insert("value".into(), Value::from(entry.value.clone()));
            Value::Object(obj)
        })
        .collect();
    let mut manifest_obj = Map::new();
    manifest_obj.insert("version".into(), Value::from(ctx.manifest.version));
    manifest_obj.insert(
        "root_cid_hex".into(),
        Value::from(encode(&ctx.manifest.root_cid)),
    );
    manifest_obj.insert("dag_codec".into(), Value::from(ctx.manifest.dag_codec.0));
    manifest_obj.insert(
        "handle".into(),
        Value::from(format!(
            "{}.{}@{}",
            ctx.profile.namespace, ctx.profile.name, ctx.profile.semver
        )),
    );
    manifest_obj.insert("profile_aliases".into(), Value::Array(alias_values));
    manifest_obj.insert(
        "content_length".into(),
        Value::from(ctx.manifest.content_length),
    );
    manifest_obj.insert(
        "por_root_hex".into(),
        Value::from(encode(ctx.manifest.por_root)),
    );
    manifest_obj.insert(
        "car_digest_hex".into(),
        Value::from(encode(ctx.manifest.car_digest)),
    );
    manifest_obj.insert(
        "car_cid_hex".into(),
        Value::from(encode(&ctx.car_stats.car_cid)),
    );
    manifest_obj.insert("car_size".into(), Value::from(ctx.manifest.car_size));
    manifest_obj.insert("pin_policy".into(), Value::Object(pin_policy_obj));
    manifest_obj.insert(
        "digest_hex".into(),
        Value::from(encode(ctx.manifest_digest.as_bytes())),
    );
    manifest_obj.insert(
        "manifest_hex".into(),
        Value::from(encode(ctx.manifest_bytes)),
    );
    manifest_obj.insert(
        "manifest_len".into(),
        Value::from(ctx.manifest_bytes.len() as u64),
    );
    manifest_obj.insert("alias_claims".into(), Value::Array(alias_claims));
    manifest_obj.insert("metadata".into(), Value::Array(metadata_entries));
    let council_entries: Vec<Value> = ctx
        .manifest
        .governance
        .council_signatures
        .iter()
        .map(|sig| {
            let mut obj = Map::new();
            obj.insert("signer_hex".into(), Value::from(encode(sig.signer)));
            obj.insert("signature_hex".into(), Value::from(encode(&sig.signature)));
            Value::Object(obj)
        })
        .collect();
    manifest_obj.insert("council_signatures".into(), Value::Array(council_entries));
    let mut report_obj = Map::new();
    report_obj.insert("schema".into(), Value::from(TOOLKIT_PACK_REPORT_SCHEMA_V1));
    report_obj.insert("chunking".into(), Value::Object(chunking_obj));
    report_obj.insert("chunk_digests".into(), Value::Array(chunk_digests));
    report_obj.insert("chunk_fetch_specs".into(), chunk_fetch_specs);
    report_obj.insert(
        "payload_digest_hex".into(),
        Value::from(encode(ctx.plan.payload_digest.as_bytes())),
    );
    report_obj.insert("car_size".into(), Value::from(ctx.car_stats.car_size));
    report_obj.insert(
        "car_payload_digest_hex".into(),
        Value::from(encode(ctx.car_stats.car_payload_digest.as_bytes())),
    );
    report_obj.insert(
        "car_archive_digest_hex".into(),
        Value::from(encode(ctx.car_stats.car_archive_digest.as_bytes())),
    );
    report_obj.insert(
        "car_cid_hex".into(),
        Value::from(encode(&ctx.car_stats.car_cid)),
    );
    report_obj.insert("car_root_hex".into(), Value::from(encode(ctx.root_cid)));
    report_obj.insert("dag_codec".into(), Value::from(ctx.car_stats.dag_codec));
    report_obj.insert("manifest".into(), Value::Object(manifest_obj));
    report_obj.insert(
        "manifest_digest_hex".into(),
        Value::from(encode(ctx.manifest_digest.as_bytes())),
    );
    report_obj.insert(
        "manifest_size".into(),
        Value::from(ctx.manifest_bytes.len() as u64),
    );
    report_obj.insert(
        "chunk_count".into(),
        Value::from(ctx.plan.chunks.len() as u64),
    );
    report_obj.insert(
        "por_root_hex".into(),
        Value::from(encode(ctx.manifest.por_root)),
    );
    report_obj.insert(
        "por_chunk_count".into(),
        Value::from(ctx.plan.chunks.len() as u64),
    );
    Ok(Value::Object(report_obj))
}

#[cfg(test)]
mod tests {
    use super::super::tests::TestContext;
    use super::*;
    use clap::Parser as _;
    use norito::decode_from_bytes;
    use sorafs_car::CarWriter;
    use sorafs_chunker::ChunkProfile;
    use tempfile::TempDir;

    const SOURCE: &str = include_str!("../../../../kotodama_lang/src/samples/kotodama_swap.ko");

    #[test]
    fn compile_summary_rejects_a_different_host_profile() {
        use kotodama_lang::compiler::{Compiler, CompilerOptions};

        let policy = ivm::SyscallPolicy::AbiV1RuntimeLifecycle;
        let artifact = Compiler::new_with_options(CompilerOptions {
            host_policy: policy,
            ..CompilerOptions::default()
        })
        .compile_source("seiyaku Named { view fn read() authorize(anyone) -> int { 1 } }")
        .unwrap();
        ivm::verify_contract_artifact_for_policy(&artifact, policy).expect("valid named contract");
        assert!(CompileSummary::from_artifact(Path::new("named.to"), &artifact, None).is_err());
    }

    #[test]
    fn compile_file_publishes_exact_artifact_and_matching_summaries() {
        let temp = TempDir::new().expect("temp dir");
        let source = temp.path().join("contract.ko");
        fs::write(&source, SOURCE).expect("source");
        let args = CompileArgs {
            source_root: None,
            source: source.clone(),
            bytecode_out: temp.path().join("contract.to"),
            json_out: Some(temp.path().join("summary.json")),
        };
        let mut context = TestContext::new();
        let expected = CompilerSession::default()
            .build(kotodama_lang::session::CompileRequest {
                source: SOURCE,
                source_name: source.to_str(),
            })
            .expect("reference compilation")
            .artifact;
        args.run(&mut context).expect("compile file");
        let bytes = fs::read(temp.path().join("contract.to")).expect("artifact");
        assert_eq!(bytes, expected);
        let output: Value = norito::json::from_str(&context.outputs()[0]).expect("stdout JSON");
        let saved: Value =
            norito::json::from_slice(&fs::read(temp.path().join("summary.json")).expect("summary"))
                .expect("file JSON");
        assert_eq!(output, saved);
        assert_eq!(output.get("abi_version").and_then(Value::as_u64), Some(1));
        assert_eq!(
            output.get("bytecode_len").and_then(Value::as_u64),
            Some(bytes.len() as u64)
        );
        let digest = encode(blake3::hash(&bytes).as_bytes());
        assert_eq!(
            output.get("bytecode_blake3_hex").and_then(Value::as_str),
            Some(digest.as_str())
        );
        assert_eq!(
            output.get("source_kind").and_then(Value::as_str),
            Some("file")
        );
        assert!(temp.path().join("contract.manifest.json").is_file());
    }

    #[test]
    fn compile_stdin_reports_its_origin_and_rejects_invalid_source_without_artifacts() {
        let temp = TempDir::new().expect("temp dir");
        let args = CompileArgs {
            source_root: None,
            source: "-".into(),
            bytecode_out: temp.path().join("contract.to"),
            json_out: None,
        };
        assert!(args.compile(b"invalid Kotodama source".as_slice()).is_err());
        assert!(!args.bytecode_out.exists());
        let summary = args.compile(SOURCE.as_bytes()).expect("compile stdin");
        assert_eq!(summary.source_kind, "stdin");
        assert_eq!(summary.source_path, None);
        assert_eq!(summary.abi_version, 1);
        assert_eq!(
            summary.bytecode_path,
            args.bytecode_out.display().to_string()
        );
        let expected = CompilerSession::default()
            .build(kotodama_lang::session::CompileRequest {
                source: SOURCE,
                source_name: Some("<stdin>"),
            })
            .expect("reference")
            .artifact;
        assert_eq!(fs::read(&args.bytecode_out).expect("artifact"), expected);
    }

    #[test]
    fn compile_summary_cannot_overwrite_source_artifact_or_manifest() {
        let temp = TempDir::new().expect("temp dir");
        let source = temp.path().join("contract.ko");
        fs::write(&source, SOURCE).expect("source");
        let bytecode_out = temp.path().join("contract.to");
        for name in ["contract.ko", "contract.to", "contract.manifest.json"] {
            let args = CompileArgs {
                source_root: None,
                source: source.clone(),
                bytecode_out: bytecode_out.clone(),
                json_out: Some(temp.path().join(name)),
            };
            assert!(
                args.compile(io::empty())
                    .expect_err("conflicting outputs")
                    .to_string()
                    .contains("must not replace")
            );
            assert!(!bytecode_out.exists());
            assert_eq!(
                fs::read_to_string(&source).expect("preserved source"),
                SOURCE
            );
        }
    }

    #[test]
    fn compiler_outputs_cannot_replace_the_source() {
        let temp = TempDir::new().expect("temp dir");
        for source_name in ["contract.to", "contract.manifest.json"] {
            let source = temp.path().join(source_name);
            fs::write(&source, SOURCE).expect("source");
            let args = CompileArgs {
                source_root: None,
                source: source.clone(),
                bytecode_out: temp.path().join("contract.to"),
                json_out: None,
            };
            assert!(
                args.compile(io::empty())
                    .expect_err("source collision")
                    .to_string()
                    .contains("must not replace")
            );
            assert_eq!(
                fs::read_to_string(&source).expect("preserved source"),
                SOURCE
            );
            fs::remove_file(source).expect("remove fixture");
        }
    }

    #[cfg(unix)]
    #[test]
    fn compiler_output_collision_resolves_symlink_directories() {
        let temp = TempDir::new().expect("temp dir");
        let physical = temp.path().join("physical");
        fs::create_dir(&physical).expect("directory");
        let alias = temp.path().join("alias");
        std::os::unix::fs::symlink(&physical, &alias).expect("alias");
        let source = physical.join("contract.to");
        fs::write(&source, SOURCE).expect("source");
        let args = CompileArgs {
            source_root: None,
            source: source.clone(),
            bytecode_out: alias.join("contract.to"),
            json_out: None,
        };
        assert!(
            args.compile(io::empty())
                .expect_err("aliased source collision")
                .to_string()
                .contains("must not replace")
        );
        assert_eq!(
            fs::read_to_string(&source).expect("preserved source"),
            SOURCE
        );
    }

    #[test]
    fn toolkit_is_local_and_has_one_compiler_argument_surface() {
        let command = [
            "iroha",
            "--machine",
            "app",
            "sorafs",
            "toolkit",
            "compile",
            "--source",
            "-",
            "--bytecode-out",
            "contract.to",
        ];
        let parsed = crate::Args::try_parse_from(command).expect("parse compiler");
        assert!(parsed.command.allows_fallback_config());
        assert!(parsed.command.allows_fallback_config_in_machine_mode());
        for rejected in ["--abi-version=1", "--summary-out=summary.json"] {
            assert!(crate::Args::try_parse_from(command.into_iter().chain([rejected])).is_err());
        }
    }

    #[test]
    fn toolkit_pack_requires_explicit_future_pin_deadline() {
        let base = ["iroha", "app", "sorafs", "toolkit", "pack", "unopened-path"];
        assert!(crate::Args::try_parse_from(base).is_err());
        assert!(
            crate::Args::try_parse_from(base.into_iter().chain([
                "--pin-retention-epoch",
                "4000000000",
                "--pin-min-replicas",
                "3"
            ]))
            .is_ok()
        );
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock after Unix epoch")
            .as_secs();
        for (pin_retention_epoch, pin_min_replicas) in
            [(86_400, 3), (now + 3_600, 3), (4_000_000_000, 0)]
        {
            let args = PackArgs {
                pin_retention_epoch,
                pin_min_replicas,
                input: PathBuf::from("unopened-path"),
                manifest_out: None,
                car_out: None,
                json_out: None,
                hybrid_envelope_out: None,
                hybrid_envelope_json_out: None,
                hybrid_recipient_x25519: None,
                hybrid_recipient_kyber: None,
            };
            assert!(
                args.pack()
                    .unwrap_err()
                    .to_string()
                    .contains("future absolute Unix")
            );
        }
        // Two days out passes the policy check; only the absent input then refuses.
        let accepted = PackArgs {
            pin_retention_epoch: now + 2 * 86_400,
            pin_min_replicas: 3,
            input: PathBuf::from("unopened-path"),
            manifest_out: None,
            car_out: None,
            json_out: None,
            hybrid_envelope_out: None,
            hybrid_envelope_json_out: None,
            hybrid_recipient_x25519: None,
            hybrid_recipient_kyber: None,
        };
        let error = accepted.pack().unwrap_err().to_string();
        assert!(!error.contains("future absolute Unix"), "{error}");
    }

    #[test]
    fn toolkit_pack_emits_manifest_and_report() {
        let temp = TempDir::new().expect("temp dir");
        let payload_path = temp.path().join("payload.bin");
        fs::write(&payload_path, b"payload-bytes").expect("write payload");
        let manifest_path = temp.path().join("manifest.to");
        let car_path = temp.path().join("payload.car");
        let json_path = temp.path().join("report.json");
        let args = PackArgs {
            pin_retention_epoch: 4_000_000_000,
            pin_min_replicas: 3,
            input: payload_path,
            manifest_out: Some(manifest_path.clone()),
            car_out: Some(car_path.clone()),
            json_out: Some(json_path.clone()),
            hybrid_envelope_out: None,
            hybrid_envelope_json_out: None,
            hybrid_recipient_x25519: None,
            hybrid_recipient_kyber: None,
        };
        let mut stdout = Vec::new();
        args.run_without_client_config(&mut stdout)
            .expect("credential-free pack");
        let manifest_bytes = fs::read(&manifest_path).expect("read manifest");
        let manifest: ManifestV1 = decode_from_bytes(&manifest_bytes).expect("decode manifest");
        assert_eq!(manifest.content_length, 13);
        assert_eq!(manifest.pin_policy.min_replicas, 3);
        assert_eq!(manifest.pin_policy.retention_epoch, 4_000_000_000);
        let car_bytes = fs::read(&car_path).expect("read CAR archive");
        assert_eq!(manifest.car_size, car_bytes.len() as u64);
        let archive_digest = *blake3::hash(&car_bytes).as_bytes();
        let archive_digest_hex = hex::encode(archive_digest);
        assert_eq!(
            manifest.car_digest, archive_digest,
            "manifest must bind every byte of the canonical CARv2 archive"
        );
        let report_bytes = fs::read(&json_path).expect("read report");
        assert_eq!(
            stdout, report_bytes,
            "local pack prints the exact report without a client context"
        );
        let report: Value = norito::json::from_slice(&report_bytes).expect("decode report");
        // A metadata-only pass over the same source derives the published statistics.
        let mut source = SourceCarInput::open(
            &temp.path().join("payload.bin"),
            chunker_registry::default_descriptor().profile,
        )
        .expect("plan source");
        let stats = write_pack_car(None, &source.plan, &mut source.payload)
            .expect("metadata-only CAR pass");
        assert_eq!(stats.car_size, car_bytes.len() as u64);
        assert_eq!(*stats.car_archive_digest.as_bytes(), archive_digest);
        assert_eq!(
            report.get("car_archive_digest_hex").and_then(Value::as_str),
            Some(archive_digest_hex.as_str())
        );
        assert_eq!(
            report
                .get("manifest")
                .and_then(|manifest| manifest.get("car_digest_hex"))
                .and_then(Value::as_str),
            Some(archive_digest_hex.as_str())
        );
        assert_ne!(
            report.get("car_payload_digest_hex").and_then(Value::as_str),
            Some(archive_digest_hex.as_str()),
            "CARv1 payload-section digest must remain diagnostic-only"
        );
        let digest_hex = hex::encode(manifest.digest().expect("manifest digest").as_bytes());
        assert_eq!(
            report.get("manifest_digest_hex").and_then(Value::as_str),
            Some(digest_hex.as_str())
        );
        let por_root_hex = hex::encode(manifest.por_root);
        assert_eq!(
            report.get("por_root_hex").and_then(Value::as_str),
            Some(por_root_hex.as_str())
        );
        assert_eq!(
            report
                .get("manifest")
                .and_then(|manifest| manifest.get("por_root_hex"))
                .and_then(Value::as_str),
            Some(por_root_hex.as_str())
        );
    }
    #[test]
    fn toolkit_pack_directory_matches_explicit_file_archive() {
        let temp = TempDir::new().expect("temp dir");
        let site = temp.path().join("site");
        fs::create_dir_all(site.join("assets")).expect("site directory");
        let entries = vec![
            sorafs_car::FileEntry {
                path: vec!["index.html".into()],
                data: b"<html>directory toolkit</html>".to_vec(),
            },
            sorafs_car::FileEntry {
                path: vec!["assets".into(), "app.js".into()],
                data: b"console.log('directory');".to_vec(),
            },
            sorafs_car::FileEntry {
                path: vec!["empty.txt".into()],
                data: Vec::new(),
            },
        ];
        for entry in &entries {
            let path = entry
                .path
                .iter()
                .fold(site.clone(), |path, part| path.join(part));
            fs::write(path, &entry.data).expect("fixture file");
        }
        let (plan, payload) = CarBuildPlan::from_files(entries).expect("explicit reference plan");
        let mut expected_archive = Vec::new();
        let stats = CarWriter::new(&plan, &payload)
            .expect("reference writer")
            .write_to(&mut expected_archive)
            .expect("reference archive");
        let manifest_path = temp.path().join("manifest.to");
        let car_path = temp.path().join("payload.car");
        let report_path = temp.path().join("report.json");
        let args = PackArgs {
            pin_retention_epoch: 4_000_000_000,
            pin_min_replicas: 3,
            input: site,
            manifest_out: Some(manifest_path.clone()),
            car_out: Some(car_path.clone()),
            json_out: Some(report_path.clone()),
            hybrid_envelope_out: None,
            hybrid_envelope_json_out: None,
            hybrid_recipient_x25519: None,
            hybrid_recipient_kyber: None,
        };
        let mut stdout = Vec::new();
        args.run_without_client_config(&mut stdout)
            .expect("credential-free directory pack");
        let manifest: ManifestV1 =
            decode_from_bytes(&fs::read(manifest_path).expect("manifest bytes"))
                .expect("canonical manifest");
        assert_eq!(fs::read(car_path).expect("archive bytes"), expected_archive);
        assert_eq!(manifest.root_cid, stats.root_cids[0]);
        assert_eq!(manifest.car_size, expected_archive.len() as u64);
        assert_eq!(
            manifest.car_digest,
            *blake3::hash(&expected_archive).as_bytes()
        );
        assert_eq!(manifest.content_length, payload.len() as u64);
        assert_eq!(
            manifest.chunk_digest_sha3_256,
            compute_chunk_digest_sha3(&plan.chunks)
        );
        assert_eq!(
            manifest.por_root,
            sorafs_car::compute_por_root(&payload, &plan).expect("reference PoR")
        );
        let report_bytes = fs::read(report_path).expect("report bytes");
        assert_eq!(stdout, report_bytes);
        let report: Value = norito::json::from_slice(&report_bytes).expect("report");
        let expected = hex::encode(manifest.car_digest);
        assert_eq!(
            report.get("car_archive_digest_hex").and_then(Value::as_str),
            Some(expected.as_str())
        );
    }
    fn plain_pack_args(input: PathBuf) -> PackArgs {
        PackArgs {
            pin_retention_epoch: 4_000_000_000,
            pin_min_replicas: 3,
            input,
            manifest_out: None,
            car_out: None,
            json_out: None,
            hybrid_envelope_out: None,
            hybrid_envelope_json_out: None,
            hybrid_recipient_x25519: None,
            hybrid_recipient_kyber: None,
        }
    }
    #[test]
    fn toolkit_pack_outputs_cannot_replace_the_payload_or_each_other() {
        let temp = TempDir::new().expect("temp dir");
        let payload = temp.path().join("payload.bin");
        fs::write(&payload, b"payload-bytes").expect("write payload");
        let missing = temp.path().join("not-created");
        for (car_out, json_out) in [
            (payload.clone(), missing.join("report.json")),
            (missing.join("artifact"), missing.join("artifact")),
        ] {
            let mut args = plain_pack_args(payload.clone());
            args.car_out = Some(car_out);
            args.json_out = Some(json_out);
            let error = args.pack().expect_err("conflicting outputs").to_string();
            assert!(error.contains("must not replace"), "{error}");
            assert_eq!(
                fs::read(&payload).expect("preserved payload"),
                b"payload-bytes"
            );
            assert!(!missing.exists(), "a refused pack creates no directories");
        }
        let mut args = plain_pack_args(payload);
        args.car_out = Some(missing.join("payload.car"));
        args.json_out = Some(missing.join("report.json"));
        args.pack().expect("distinct outputs in a new directory");
        assert!(missing.join("payload.car").is_file());
        assert!(missing.join("report.json").is_file());
    }
    #[test]
    fn toolkit_pack_outputs_cannot_land_inside_a_directory_input() {
        let temp = TempDir::new().expect("temp dir");
        let site = temp.path().join("site");
        fs::create_dir(&site).expect("site directory");
        fs::write(site.join("index.html"), b"<html></html>").expect("site file");
        let mut args = plain_pack_args(site.clone());
        args.car_out = Some(site.join("new").join("site.car"));
        let error = args
            .pack()
            .expect_err("output inside the input")
            .to_string();
        assert!(error.contains("inside the pack input"), "{error}");
        assert!(!site.join("new").exists());
        // A sibling that only shares the directory's name prefix stays valid.
        let mut args = plain_pack_args(site);
        args.car_out = Some(temp.path().join("site.car"));
        args.pack().expect("sibling output");
        assert!(temp.path().join("site.car").is_file());
    }
    #[cfg(unix)]
    #[test]
    fn toolkit_pack_output_collisions_resolve_symlinks() {
        let temp = TempDir::new().expect("temp dir");
        let site = temp.path().join("site");
        fs::create_dir(&site).expect("site directory");
        let page = site.join("index.html");
        fs::write(&page, b"<html></html>").expect("site file");
        let directory_alias = temp.path().join("alias");
        std::os::unix::fs::symlink(&site, &directory_alias).expect("directory alias");
        let file_alias = temp.path().join("alias.car");
        std::os::unix::fs::symlink(&page, &file_alias).expect("file alias");
        for car_out in [directory_alias.join("site.car"), file_alias] {
            let mut args = plain_pack_args(site.clone());
            args.car_out = Some(car_out);
            let error = args.pack().expect_err("aliased output").to_string();
            assert!(error.contains("inside the pack input"), "{error}");
        }
        assert_eq!(fs::read(&page).expect("preserved page"), b"<html></html>");
        assert_eq!(fs::read_dir(&site).expect("site entries").count(), 1);
    }
    #[test]
    fn hybrid_manifest_aad_appends_filename() {
        let digest = blake3::hash(b"manifest");
        let chunk_digest = [0x11; 32];
        let aad = build_hybrid_manifest_aad(&digest, chunk_digest, Some("manifest.to"));
        let name_len_offset = HYBRID_MANIFEST_AAD_DOMAIN.len() + 32 + 32;
        let length_bytes: [u8; 4] = aad[name_len_offset..name_len_offset + 4]
            .try_into()
            .expect("length bytes");
        let length = u32::from_be_bytes(length_bytes);
        assert_eq!(length as usize, "manifest.to".len());
        assert_eq!(&aad[name_len_offset + 4..], b"manifest.to");
    }
    #[test]
    fn chunk_digest_sha3_matches_manual_hash() {
        let payload = b"hello-world".to_vec();
        let plan =
            CarBuildPlan::single_file_with_profile(&payload, ChunkProfile::DEFAULT).expect("plan");
        let computed = compute_chunk_digest_sha3(&plan.chunks);
        let mut hasher = Sha3::v256();
        for chunk in &plan.chunks {
            hasher.update(&chunk.offset.to_le_bytes());
            hasher.update(&u64::from(chunk.length).to_le_bytes());
            hasher.update(&chunk.digest);
        }
        let mut expected = [0u8; 32];
        hasher.finalize(&mut expected);
        assert_eq!(computed, expected);
    }
    #[test]
    fn ensure_metadata_entry_dedupes_case_insensitive() {
        let mut metadata = vec![("manifest.requires_envelope".to_string(), "true".to_string())];
        ensure_metadata_entry(&mut metadata, "Manifest.Requires_Envelope", "false");
        assert_eq!(metadata.len(), 1);
        ensure_metadata_entry(&mut metadata, "manifest.hybrid_suite", "suite");
        assert_eq!(metadata.len(), 2);
    }
}
