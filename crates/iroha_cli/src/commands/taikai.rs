//! Taikai publisher tooling.
//!
//! Provides helpers for bundling broadcast segments into deterministic CAR archives and Norito
//! envelopes so downstream services can index and publish them without re-deriving ingest metadata.
use super::da_common::{DaPublisher, metadata_map_to_extra, parse_fec_scheme, parse_storage_class};
use crate::cli_output::print_with_optional_text;
use crate::{CliOutputFormat, Run, RunContext};
mod delivery;
mod publication;
mod watch;
use clap::ValueEnum;
use eyre::{Result, WrapErr, eyre};
use iroha::{
    config::Config,
    da::{self, DaIngestParams},
    data_model::{
        da::types::{
            BlobCodec, BlobDigest, ErasureProfile, ExtraMetadata, GovernanceTag, RetentionPolicy,
            StorageTicketId,
        },
        taikai::{
            CEK_ROTATION_RECEIPT_VERSION_V1, CekRotationReceiptV1,
            REPLICATION_PROOF_TOKEN_VERSION_V1, ReplicationProofTokenV1, TaikaiAudioLayout,
            TaikaiCodec, TaikaiEventId, TaikaiRenditionId, TaikaiResolution, TaikaiStreamId,
            TaikaiTrackMetadata,
        },
    },
};
use iroha_crypto::HashOf;
use iroha_data_model::{
    Level,
    isi::Log,
    taikai::TaikaiStreamBindingV1,
    transaction::{FeeChargeKind, FeePaymentIntent, SignedTransaction},
};
use iroha_fs::FileMetadata;
use iroha_model_base::metadata::Metadata;
use iroha_model_base::name::Name;
use iroha_model_base::topology::LaneId;
use norito::{
    NoritoSerialize,
    json::{self, JsonSerialize, Map, Value},
};
use rand::{
    RngExt, SeedableRng,
    rand_core::TryCryptoRng,
    rngs::{StdRng, SysRng},
};
use sorafs_car::{
    taikai::{
        BundleRequest, BundleSummary, bundle_segment, load_extra_metadata,
        validate_distinct_artifact_paths,
    },
    taikai_bundle,
};
use std::{
    collections::{HashMap, HashSet},
    env,
    fmt::Write as _,
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    str::FromStr,
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
const DEFAULT_LADDER_PRESETS_JSON: &str =
    include_str!("../../../../fixtures/taikai/ladder_presets.json");
const MAX_TAIKAI_POLICY_OUTPUT_SNAPSHOT_BYTES: u64 = 4 * 1024 * 1024;
#[derive(clap::Subcommand, Debug)]
pub enum Command {
    /// Open a stream with a paid, signed transaction. Use its hash for publication.
    OpenStream(OpenStreamArgs),
    /// Bundle a Taikai segment into a CAR archive and Norito envelope.
    Bundle(BundleArgs),
    /// Emit a CEK rotation receipt for a Taikai stream.
    CekRotate(CekRotateArgs),
    /// Generate a replication proof token (RPT) attestation.
    RptAttest(RptAttestArgs),
    /// Taikai ingest helpers (watchers, automation).
    #[command(subcommand)]
    Ingest(IngestCommand),
}
impl Run for Command {
    #[allow(clippy::too_many_lines)]
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        match self {
            Command::OpenStream(args) => args.run(context),
            Command::Bundle(args) => args.run(context),
            Command::CekRotate(args) => args.run(context),
            Command::RptAttest(args) => args.run(context),
            Command::Ingest(cmd) => cmd.run(context),
        }
    }
}
#[derive(clap::Subcommand, Debug)]
#[allow(clippy::large_enum_variant)]
pub enum IngestCommand {
    /// Watch a directory for CMAF fragments and bundle them into CAR + Norito artifacts.
    Watch(IngestWatchArgs),
    /// Prototype edge receiver that emits CMAF fragments and drift logs for the watcher.
    Edge(IngestEdgeArgs),
}
impl Run for IngestCommand {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        match self {
            Self::Watch(args) => args.run(context),
            Self::Edge(args) => args.run(context),
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum CliTrackKind {
    Video,
    Audio,
    Data,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum EdgeProtocol {
    Srt,
    Rtmp,
}
impl EdgeProtocol {
    fn as_str(self) -> &'static str {
        match self {
            EdgeProtocol::Srt => "srt",
            EdgeProtocol::Rtmp => "rtmp",
        }
    }
    fn slug(self) -> &'static str {
        self.as_str()
    }
}
/// An ordinary fee-paying transaction binds the publisher to its chosen event, stream and lane.
#[derive(clap::Args, Debug)]
pub struct OpenStreamArgs {
    /// Broadcast event within the signing account's namespace.
    #[arg(long)]
    pub event_id: String,
    /// Stream within this event.
    #[arg(long)]
    pub stream_id: String,
    /// DA lane for all renditions of the new stream.
    #[arg(long, default_value_t = 0)]
    pub da_lane: u32,
}

impl OpenStreamArgs {
    fn require_paid_intent(intent: &FeePaymentIntent) -> Result<()> {
        eyre::ensure!(
            intent
                .charge_limits()
                .iter()
                .any(|limit| limit.kind == FeeChargeKind::Nexus && !limit.max_amount.is_zero()),
            "opening a Taikai stream requires a positive Nexus transaction fee"
        );
        Ok(())
    }

    fn submission_notice(hash: &impl std::fmt::Display) -> String {
        format!(
            "submitting the opening transaction {hash}. If this command stops before it reports the result, look up this transaction first. Its fee may be paid, and another opening costs another fee"
        )
    }

    fn metadata(&self, mut metadata: Metadata) -> Result<Metadata> {
        let event = parse_name(&self.event_id, "event-id")?;
        let stream = parse_name(&self.stream_id, "stream-id")?;
        eyre::ensure!(
            metadata
                .insert("taikai.event_id".parse()?, event.as_ref())
                .is_none()
                && metadata
                    .insert("taikai.stream_id".parse()?, stream.as_ref())
                    .is_none()
                && metadata
                    .insert("taikai.lane_id".parse()?, self.da_lane)
                    .is_none(),
            "stream identification metadata is reserved for taikai open-stream"
        );
        Ok(metadata)
    }
}
impl Run for OpenStreamArgs {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        eyre::ensure!(
            !context.input_instructions() && !context.output_instructions(),
            "taikai open-stream requires a single paid transaction"
        );
        let metadata =
            self.metadata(context.transaction_metadata().cloned().unwrap_or_default())?;
        let client = crate::BlockingClient::from_client(context.client_from_config()?)?;
        let (transaction, quote) = crate::quote_and_sign_transaction(
            &client,
            [Log::new(Level::INFO, "Taikai stream opened".to_owned())].into(),
            context.transaction_fee_payment()?,
            metadata,
        )?;
        Self::require_paid_intent(transaction.fee_payment_intent())?;
        if matches!(context.output_format(), CliOutputFormat::Text) {
            crate::print_fee_quote_text(context, &quote)?;
        }
        // Whoever stops this command during the wait must not pay again without looking.
        eprintln!("{}", Self::submission_notice(&transaction.hash()));
        let hash = client.submit_transaction_and_wait(&transaction)?;
        match context.output_format() {
            CliOutputFormat::Json => context.print_data(&crate::json_utils::json_object(
                crate::transaction_submission_receipt_fields(hash, &transaction, &quote)?,
            )?),
            CliOutputFormat::Text => {
                context.println(format_args!("Taikai stream transaction {hash}"))
            }
        }
    }
}
#[derive(clap::Args, Debug)]
pub struct BundleArgs {
    /// Path to the CMAF fragment or segment payload to ingest.
    #[arg(long, value_name = "PATH")]
    pub payload: PathBuf,
    /// Where to write the generated `CARv2` archive.
    #[arg(long, value_name = "PATH")]
    pub car_out: PathBuf,
    /// Where to write the Norito-encoded Taikai segment envelope.
    #[arg(long, value_name = "PATH")]
    pub envelope_out: PathBuf,
    /// Optional path for a JSON file containing the time/CID index keys.
    #[arg(long, value_name = "PATH")]
    pub indexes_out: Option<PathBuf>,
    /// Optional path for the ingest metadata JSON map consumed by `/v1/da/ingest`.
    #[arg(long, value_name = "PATH")]
    pub ingest_metadata_out: Option<PathBuf>,
    /// Identifier of the Taikai event.
    #[arg(long, value_name = "NAME")]
    pub event_id: String,
    /// Logical stream identifier within the event.
    #[arg(long, value_name = "NAME")]
    pub stream_id: String,
    /// Rendition identifier (ladder rung).
    #[arg(long, value_name = "NAME")]
    pub rendition_id: String,
    /// Track kind carried by the segment.
    #[arg(long, value_enum)]
    pub track_kind: CliTrackKind,
    /// Codec identifier (`avc-high`, `hevc-main10`, `av1-main`, `aac-lc`, `opus`, or `custom:<name>`).
    #[arg(long)]
    pub codec: String,
    /// Average bitrate in kilobits per second.
    #[arg(long, value_name = "KBPS")]
    pub bitrate_kbps: u32,
    /// Video resolution (`WIDTHxHEIGHT`). Required for `video` tracks.
    #[arg(long)]
    pub resolution: Option<String>,
    /// Audio layout (`mono`, `stereo`, `5.1`, `7.1`, or `custom:<channels>`). Required for `audio` tracks.
    #[arg(long)]
    pub audio_layout: Option<String>,
    /// Monotonic segment sequence number.
    #[arg(long)]
    pub segment_sequence: u64,
    /// Presentation timestamp (start) in microseconds since stream origin.
    #[arg(long)]
    pub segment_start_pts: u64,
    /// Presentation duration in microseconds.
    #[arg(long)]
    pub segment_duration: u32,
    /// Wall-clock reference (Unix milliseconds) when the segment was finalised.
    #[arg(long)]
    pub wallclock_unix_ms: u64,
    /// Deterministic manifest hash emitted by the ingest pipeline (hex).
    #[arg(long, value_name = "HEX")]
    pub manifest_hash: String,
    /// Fixed DA source chunk size from the manifest, in bytes.
    #[arg(long, default_value_t = 262_144)]
    pub da_chunk_size: u32,
    /// Storage ticket identifier assigned by the orchestrator (hex).
    #[arg(long, value_name = "HEX")]
    pub storage_ticket: String,
    /// Optional encoder-to-ingest latency in milliseconds.
    #[arg(long)]
    pub ingest_latency_ms: Option<u32>,
    /// Optional live-edge drift measurement in milliseconds (negative = stream ahead of ingest).
    #[arg(long)]
    pub live_edge_drift_ms: Option<i32>,
    /// Optional identifier for the ingest node that sealed the segment.
    #[arg(long)]
    pub ingest_node_id: Option<String>,
    /// Optional JSON file describing additional metadata entries.
    #[arg(long, value_name = "PATH")]
    pub metadata_json: Option<PathBuf>,
}
impl Run for BundleArgs {
    #[allow(clippy::too_many_lines)]
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        let manifest_hash = parse_blob_digest(&self.manifest_hash, "manifest-hash")?;
        let storage_ticket =
            StorageTicketId::new(parse_hex_32(&self.storage_ticket, "storage-ticket")?);
        let event_name = parse_name(&self.event_id, "event-id")?;
        let stream_name = parse_name(&self.stream_id, "stream-id")?;
        let rendition_name = parse_name(&self.rendition_id, "rendition-id")?;
        let track = build_track_metadata(&self)?;
        let extra_metadata = match &self.metadata_json {
            Some(path) => Some(load_extra_metadata(path)?),
            None => None,
        };
        let summary = bundle_segment(&BundleRequest {
            payload_path: &self.payload,
            da_chunk_size: self.da_chunk_size,
            payload_bytes: None,
            car_out: &self.car_out,
            envelope_out: &self.envelope_out,
            indexes_out: self.indexes_out.as_deref(),
            ingest_metadata_out: self.ingest_metadata_out.as_deref(),
            manifest_hash,
            storage_ticket,
            event_id: TaikaiEventId::new(event_name),
            stream_id: TaikaiStreamId::new(stream_name),
            rendition_id: TaikaiRenditionId::new(rendition_name),
            track,
            segment_sequence: self.segment_sequence,
            segment_start_pts: self.segment_start_pts,
            segment_duration: self.segment_duration,
            wallclock_unix_ms: self.wallclock_unix_ms,
            ingest_latency_ms: self.ingest_latency_ms,
            live_edge_drift_ms: self.live_edge_drift_ms,
            ingest_node_id: self.ingest_node_id.clone(),
            extra_metadata,
        })?;
        let summary_value = build_bundle_summary_value(&summary);
        let text = render_bundle_summary_text(&summary);
        print_with_optional_text(context, Some(text), &summary_value)
    }
}
#[derive(clap::Args, Debug)]
pub struct IngestEdgeArgs {
    /// Path to a sample fragment payload (treated as CMAF bytes).
    #[arg(long, value_name = "PATH")]
    pub payload: PathBuf,
    /// Optional output root; defaults to `./artifacts/taikai/ingest_edge_run_<timestamp>/`.
    #[arg(long, value_name = "PATH")]
    pub output_root: Option<PathBuf>,
    /// Number of fragments to emit into the watcher source directory.
    #[arg(long, default_value_t = 4)]
    pub segments: u64,
    /// Presentation timestamp (start) in microseconds for the first emitted segment.
    #[arg(long, value_name = "MICROS", default_value_t = 0)]
    pub first_segment_pts: u64,
    /// Interval between segments in milliseconds (controls PTS and wallclock spacing).
    #[arg(long, value_name = "MILLIS", default_value_t = 2_000)]
    pub segment_interval_ms: u64,
    /// Base drift in milliseconds applied to every segment (positive = ingest behind live edge).
    #[arg(long, value_name = "MILLIS", default_value_t = 0)]
    pub drift_ms: i32,
    /// Jitter window in milliseconds applied around the base drift.
    #[arg(long, value_name = "MILLIS", default_value_t = 0)]
    pub drift_jitter_ms: u32,
    /// Optional RNG seed for drift jitter so CI runs stay deterministic.
    #[arg(long, value_name = "SEED")]
    pub drift_seed: Option<u64>,
    /// Optional Unix timestamp for the first emitted segment; defaults to now.
    #[arg(long, value_name = "UNIX_MS")]
    pub start_unix_ms: Option<u64>,
    /// Optional identifier for the ingest edge node recorded in drift logs.
    #[arg(long)]
    pub ingest_node_id: Option<String>,
    /// Protocol label attached to the emitted fragments.
    #[arg(long, value_enum, default_value_t = EdgeProtocol::Srt)]
    pub protocol: EdgeProtocol,
}
impl Run for IngestEdgeArgs {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        if self.segments == 0 {
            return Err(eyre!("--segments must be greater than zero"));
        }
        if self.segment_interval_ms == 0 {
            return Err(eyre!("--segment-interval-ms must be greater than zero"));
        }
        let payload_path = self
            .payload
            .canonicalize()
            .wrap_err_with(|| format!("failed to access payload `{}`", self.payload.display()))?;
        let payload = fs::read(&payload_path).wrap_err_with(|| {
            format!(
                "failed to read payload bytes from `{}`",
                payload_path.display()
            )
        })?;
        if payload.is_empty() {
            return Err(eyre!(
                "payload `{}` is empty; provide a CMAF fragment to seed the watcher",
                payload_path.display()
            ));
        }
        let layout = EdgeOutputLayout::new(self.output_root.clone())?;
        let mut rng = build_edge_rng(self.drift_seed)?;
        let start_unix_ms = match self.start_unix_ms {
            Some(value) => value,
            None => unix_timestamp_ms()?,
        };
        let mut drift_stats = DriftAccumulator::new();
        let mut log_writer = EdgeLogWriter::create(&layout.log_path)?;
        for sequence in 0..self.segments {
            let fragment = layout.fragment_path(self.protocol, sequence);
            fs::write(&fragment, &payload)
                .wrap_err_with(|| format!("failed to write fragment `{}`", fragment.display()))?;
            let pts_increment = self
                .segment_interval_ms
                .checked_mul(1_000)
                .ok_or_else(|| eyre!("segment interval overflowed when deriving PTS"))?;
            let pts = self
                .first_segment_pts
                .checked_add(
                    sequence
                        .checked_mul(pts_increment)
                        .ok_or_else(|| eyre!("segment PTS calculation overflowed"))?,
                )
                .ok_or_else(|| eyre!("segment PTS overflowed"))?;
            let wallclock_unix_ms = start_unix_ms
                .checked_add(
                    sequence
                        .checked_mul(self.segment_interval_ms)
                        .ok_or_else(|| eyre!("wallclock calculation overflowed"))?,
                )
                .ok_or_else(|| eyre!("wallclock calculation overflowed"))?;
            let drift_ms = jittered_drift(self.drift_ms, self.drift_jitter_ms, &mut rng);
            drift_stats.record(drift_ms);
            let entry = EdgeLogEntry {
                fragment,
                protocol: self.protocol,
                sequence,
                segment_start_pts: pts,
                wallclock_unix_ms,
                drift_ms,
                ingest_node_id: self.ingest_node_id.clone(),
            };
            log_writer.write_entry(&entry)?;
        }
        let summary = drift_stats
            .into_summary(self.protocol, self.segments, payload.len(), start_unix_ms)
            .with_output(&layout, self.first_segment_pts, self.segment_interval_ms)
            .with_node(self.ingest_node_id.as_deref());
        summary.write(&layout.drift_summary_path)?;
        let summary_value = build_edge_output_value(&summary, &layout.drift_summary_path);
        let text = render_edge_summary_text(
            &summary,
            &layout.drift_summary_path,
            self.drift_ms,
            self.drift_jitter_ms,
        );
        print_with_optional_text(context, Some(text), &summary_value)
    }
}
#[derive(clap::Args, Debug)]
pub struct IngestWatchArgs {
    /// Directory that receives CMAF fragments (e.g., `.m4s` files).
    #[arg(long, value_name = "PATH")]
    pub source_dir: PathBuf,
    /// Output root. Paid streams default to a stable directory named by the opening hash.
    #[arg(long, value_name = "PATH")]
    pub output_root: Option<PathBuf>,
    /// Optional NDJSON summary file containing one entry per processed segment.
    #[arg(long, value_name = "PATH")]
    pub summary_out: Option<PathBuf>,
    /// Identifier of the Taikai event.
    #[arg(long, value_name = "NAME")]
    pub event_id: String,
    /// Logical stream identifier within the event.
    #[arg(long, value_name = "NAME")]
    pub stream_id: String,
    /// Rendition identifier (ladder rung).
    #[arg(long, value_name = "NAME")]
    pub rendition_id: String,
    /// CMAF segment duration in microseconds (defaults to 2 s).
    #[arg(long, value_name = "MICROS", default_value_t = 2_000_000)]
    pub segment_duration: u32,
    /// Presentation timestamp (start) in microseconds for the first processed segment.
    #[arg(long, value_name = "MICROS", default_value_t = 0)]
    pub first_segment_pts: u64,
    /// First media sequence of this rendition, independent of DA ordering.
    #[arg(long, default_value_t = 0)]
    pub sequence_start: u64,
    /// First DA sequence for a new journal, shared by every rendition.
    #[arg(long, default_value_t = 0)]
    pub da_sequence_start: u64,
    /// Shared durable journal directory for all rendition watchers of this stream.
    #[arg(long, value_name = "PATH")]
    pub da_journal_dir: Option<PathBuf>,
    /// Exact hash returned by taikai open-stream. Without it offline output is a draft.
    #[arg(long, value_name = "HASH", required_if_eq("publish_da", "true"))]
    pub stream_transaction_hash: Option<HashOf<SignedTransaction>>,
    /// Seal each window of this many fragments per rendition (1 to 120, starting at sequence 0).
    #[arg(long, value_name = "COUNT", requires = "stream_transaction_hash")]
    pub checkpoint_segments: Option<u64>,
    /// All renditions in each routing manifest, comma-separated. Defaults to this rendition.
    #[arg(
        long,
        value_delimiter = ',',
        value_name = "NAMES",
        requires = "checkpoint_segments"
    )]
    pub checkpoint_renditions: Vec<String>,
    /// Optional Norito JSON DA rent policy matching the node's configuration.
    #[arg(long, value_name = "PATH")]
    pub da_rent_policy: Option<PathBuf>,
    /// Optional ladder preset identifier (see `fixtures/taikai/ladder_presets.json`).
    #[arg(long)]
    pub ladder_preset: Option<String>,
    /// Optional override path for the ladder preset JSON catalog.
    #[arg(long, value_name = "PATH")]
    pub ladder_presets: Option<PathBuf>,
    /// Override for the track kind when not using a preset.
    #[arg(long, value_enum)]
    pub track_kind: Option<CliTrackKind>,
    /// Override for the codec identifier.
    #[arg(long)]
    pub codec: Option<String>,
    /// Override for the average bitrate in kilobits per second.
    #[arg(long)]
    pub bitrate_kbps: Option<u32>,
    /// Override for the video resolution (`WIDTHxHEIGHT`).
    #[arg(long)]
    pub resolution: Option<String>,
    /// Override for the audio layout (`mono`, `stereo`, etc.).
    #[arg(long)]
    pub audio_layout: Option<String>,
    /// Optional encoder-to-ingest latency in milliseconds (computed from file timestamps when omitted).
    #[arg(long)]
    pub ingest_latency_ms: Option<u32>,
    /// Optional identifier for the ingest node that sealed the segment.
    #[arg(long)]
    pub ingest_node_id: Option<String>,
    /// Optional JSON file describing additional metadata entries to attach to each envelope.
    #[arg(long, value_name = "PATH")]
    pub metadata_json: Option<PathBuf>,
    /// File extensions to watch (repeat the flag to add more).
    #[arg(long = "match-ext", value_name = "EXT", default_value = "m4s")]
    pub match_ext: Vec<String>,
    /// Optional limit on the number of processed segments before exiting.
    #[arg(long, value_name = "COUNT")]
    pub max_segments: Option<u64>,
    /// Exit once this file exists and every fragment in the source directory is published.
    /// The encoder creates it after its last fragment.
    #[arg(long, value_name = "PATH")]
    pub end_file: Option<PathBuf>,
    /// Poll interval in milliseconds between directory scans.
    #[arg(long, value_name = "MILLIS", default_value_t = 50)]
    pub poll_interval_ms: u64,
    /// Drift warning threshold in milliseconds.
    #[arg(long, value_name = "MILLIS", default_value_t = 1500)]
    pub drift_warn_ms: u64,
    /// Lane identifier supplied in DA ingest requests (default: 0 / single-lane).
    #[arg(long = "da-lane", default_value_t = 0)]
    pub da_lane: u32,
    /// Epoch for offline drafts. A paid opening transaction derives its own epoch.
    #[arg(long, conflicts_with = "stream_transaction_hash")]
    pub da_epoch: Option<u64>,
    /// Codec label recorded in DA ingest requests (default `taikai.cmaf`).
    #[arg(long = "da-blob-codec", default_value = "taikai.cmaf")]
    pub da_blob_codec: String,
    /// Shard size in bytes for DA ingest requests. Without this option each fragment gets
    /// the smallest size from 16 KiB to 256 KiB that needs a single erasure-coding stripe,
    /// so small fragments do not pay for large parity shards.
    #[arg(long = "da-chunk-size", value_name = "BYTES")]
    pub da_chunk_size: Option<u32>,
    /// Number of data shards for the erasure profile (default 10).
    #[arg(long = "da-data-shards", default_value_t = 10)]
    pub da_data_shards: u16,
    /// Number of parity shards for the erasure profile (default 2).
    #[arg(long = "da-parity-shards", default_value_t = 2)]
    pub da_parity_shards: u16,
    /// Chunk alignment (chunks per availability slice).
    #[arg(long = "da-chunk-alignment", default_value_t = 10)]
    pub da_chunk_alignment: u16,
    /// FEC scheme label (`rs12_10`, `rswin14_10`, `rs18_14`, `custom:<id>`).
    #[arg(long = "da-fec-scheme", default_value = "rs12_10")]
    pub da_fec_scheme: String,
    /// Hot retention in seconds for new segments. Must match the operators' Taikai policy.
    #[arg(long = "da-hot-retention-secs", default_value_t = 3_600)]
    pub da_hot_retention_secs: u64,
    /// Cold retention in seconds for new segments. Must match the operators' Taikai policy.
    #[arg(long = "da-cold-retention-secs", default_value_t = 3_600)]
    pub da_cold_retention_secs: u64,
    /// Required replica count for DA retention.
    #[arg(long = "da-required-replicas", default_value_t = 5)]
    pub da_required_replicas: u16,
    /// Storage class label for DA retention (`hot`, `warm`, `cold`).
    #[arg(long = "da-storage-class", default_value = "hot")]
    pub da_storage_class: String,
    /// Label of the retention policy (default `da.taikai.live`). It names a storage policy and
    /// grants nothing. Anyone may publish to a stream they opened.
    #[arg(long = "da-governance-tag", default_value = "da.taikai.live")]
    pub da_governance_tag: String,
    /// Toggle automatic publishing to `/v1/da/ingest` using the CLI config.
    #[arg(long = "publish-da")]
    pub publish_da: bool,
    /// Override the Torii DA ingest endpoint (defaults to `$TORII/v1/da/ingest`).
    #[arg(long = "da-endpoint", value_name = "URL")]
    pub da_endpoint: Option<String>,
    /// Trusted Torii receipt public key for DA publication.
    #[arg(long, value_name = "PUBLIC_KEY", required_if_eq("publish_da", "true"))]
    pub operator_public_key: Option<iroha_crypto::PublicKey>,
    /// Also pin every fragment at this Torii origin. Repeat for up to eight distinct operators.
    #[arg(long, value_name = "PUBLIC_KEY=ORIGIN", requires = "publish_da")]
    pub mirror: Vec<String>,
    /// Report a fragment as published once this many operators hold it. Defaults to all of them.
    /// With a lower number the stream continues without an operator that falls behind.
    /// Use the same number for every rendition of a stream.
    #[arg(long, value_name = "COUNT", requires = "publish_da")]
    pub min_operators: Option<usize>,
    /// CMAF initialization segment to sign with every fragment, so players need no other source.
    #[arg(long, value_name = "PATH")]
    pub init_segment: Option<PathBuf>,
    /// Signed fragments of the whole stream that may wait for an operator before the watcher stops
    /// reading media. An optional operator that misses this many is given up. The default is
    /// about 100 s of three renditions, longer than one request may hang.
    #[arg(long, value_name = "COUNT", default_value_t = 192)]
    pub max_backlog: usize,
    /// End without waiting for operators beyond --min-operators, because another watcher of
    /// this rendition follows at once. It delivers what they still miss.
    #[arg(long, requires = "min_operators")]
    pub more_follows: bool,
    /// Keep local copies of the media (CAR and request) for this many published fragments only.
    /// Manifests, signatures, receipts and pins always stay. Keeps every copy by default.
    #[arg(long, value_name = "COUNT", requires = "publish_da")]
    pub keep_media: Option<usize>,
    /// Delete each source file as soon as the signed fragment is saved in the journal. An encoder
    /// must not delete files itself, because a track that misses one shifts against the others.
    #[arg(long)]
    pub delete_source: bool,
    /// Exit after this many seconds without the required acknowledgements, or at a checkpoint that
    /// another rendition does not reach. Restarting the same command continues with the exact
    /// signed requests. Zero keeps retrying.
    #[arg(long, value_name = "SECS", default_value_t = 600)]
    pub retry_secs: u64,
}
#[derive(clap::Args, Debug)]
pub struct CekRotateArgs {
    /// Identifier of the Taikai event.
    #[arg(long, value_name = "NAME")]
    pub event_id: String,
    /// Stream identifier within the event.
    #[arg(long, value_name = "NAME")]
    pub stream_id: String,
    /// Named custody-provider profile, for example `software:prod`.
    #[arg(long)]
    pub kms_profile: String,
    /// Label of the new wrap key supplied by the selected provider.
    #[arg(long)]
    pub new_wrap_key_label: String,
    /// Optional label for the previously active wrap key.
    #[arg(long)]
    pub previous_wrap_key_label: Option<String>,
    /// Segment sequence where the new CEK becomes active.
    #[arg(long, value_name = "SEQ")]
    pub effective_segment: u64,
    /// Optional HKDF salt (hex). Generated randomly when omitted.
    #[arg(long, value_name = "HEX")]
    pub hkdf_salt: Option<String>,
    /// Optional Unix timestamp override for the issued-at field.
    #[arg(long)]
    pub issued_at_unix: Option<u64>,
    /// Optional operator or governance notes.
    #[arg(long)]
    pub notes: Option<String>,
    /// Path to the Norito-encoded receipt output.
    #[arg(long, value_name = "PATH")]
    pub out: PathBuf,
    /// Optional JSON summary output path.
    #[arg(long, value_name = "PATH")]
    pub json_out: Option<PathBuf>,
}
impl Run for CekRotateArgs {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        let event_name = parse_name(&self.event_id, "event-id")?;
        let stream_name = parse_name(&self.stream_id, "stream-id")?;
        validate_policy_output_paths(
            "CEK receipt output",
            &self.out,
            "CEK receipt JSON output",
            self.json_out.as_deref(),
            &[],
        )?;
        let hkdf_salt = build_cek_hkdf_salt(self.hkdf_salt.as_deref())?;
        let issued_at_unix = match self.issued_at_unix {
            Some(value) => value,
            None => current_unix_timestamp()
                .wrap_err("failed to read system clock for issued-at timestamp")?,
        };
        let receipt = CekRotationReceiptV1 {
            schema_version: CEK_ROTATION_RECEIPT_VERSION_V1,
            event_id: TaikaiEventId::new(event_name),
            stream_id: TaikaiStreamId::new(stream_name),
            kms_profile: self.kms_profile,
            new_wrap_key_label: self.new_wrap_key_label,
            previous_wrap_key_label: self.previous_wrap_key_label,
            hkdf_salt,
            effective_segment_sequence: self.effective_segment,
            issued_at_unix,
            notes: self.notes,
        };
        receipt
            .validate()
            .wrap_err("invalid CEK rotation receipt")?;
        write_policy_artifacts(
            &self.out,
            self.json_out.as_deref(),
            "cek rotation receipt",
            &receipt,
        )?;
        let output =
            build_receipt_output_value("receipt", &receipt, &self.out, self.json_out.as_deref())?;
        let text = render_receipt_text(
            "Taikai CEK rotation receipt generated",
            "receipt_out",
            &self.out,
            self.json_out.as_deref(),
        );
        print_with_optional_text(context, Some(text), &output)
    }
}
#[derive(clap::Args, Debug)]
pub struct RptAttestArgs {
    /// Identifier of the Taikai event.
    #[arg(long, value_name = "NAME")]
    pub event_id: String,
    /// Stream identifier within the event.
    #[arg(long, value_name = "NAME")]
    pub stream_id: String,
    /// Rendition identifier (ladder rung).
    #[arg(long, value_name = "NAME")]
    pub rendition_id: String,
    /// Path to the GAR JWS payload (used for digest computation).
    #[arg(long, value_name = "PATH")]
    pub gar: PathBuf,
    /// Path to the CEK rotation receipt referenced by the rollout.
    #[arg(long, value_name = "PATH")]
    pub cek_receipt: PathBuf,
    /// Path to the rollout evidence bundle (directory or single archive).
    #[arg(long, value_name = "PATH")]
    pub bundle: PathBuf,
    /// Output path for the Norito-encoded RPT.
    #[arg(long, value_name = "PATH")]
    pub out: PathBuf,
    /// Optional JSON summary output path.
    #[arg(long, value_name = "PATH")]
    pub json_out: Option<PathBuf>,
    /// Optional attestation validity start (Unix seconds).
    #[arg(long)]
    pub valid_from_unix: Option<u64>,
    /// Optional attestation validity end (Unix seconds).
    #[arg(long)]
    pub valid_until_unix: Option<u64>,
    /// Optional telemetry labels to embed in the attestation (repeatable).
    #[arg(long = "policy-label", value_name = "LABEL")]
    pub policy_labels: Vec<String>,
    /// Optional governance notes or ticket reference.
    #[arg(long)]
    pub notes: Option<String>,
}
impl Run for RptAttestArgs {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        let event_name = parse_name(&self.event_id, "event-id")?;
        let stream_name = parse_name(&self.stream_id, "stream-id")?;
        let rendition_name = parse_name(&self.rendition_id, "rendition-id")?;
        let event_id = TaikaiEventId::new(event_name);
        let stream_id = TaikaiStreamId::new(stream_name);
        validate_policy_output_paths(
            "RPT output",
            &self.out,
            "RPT JSON output",
            self.json_out.as_deref(),
            &[
                ("GAR input", self.gar.as_path()),
                ("CEK receipt input", self.cek_receipt.as_path()),
                ("distribution bundle input", self.bundle.as_path()),
            ],
        )?;
        let gar_digest = taikai_bundle::file_digest(&self.gar, "policy input")
            .wrap_err_with(|| format!("failed to hash GAR `{}`", self.gar.display()))?;
        let cek_receipt_digest =
            validate_cek_receipt_binding(&self.cek_receipt, &event_id, &stream_id)?;
        let bundle_digest = taikai_bundle::bundle_digest_v1(&self.bundle)
            .wrap_err_with(|| format!("failed to hash bundle `{}`", self.bundle.display()))?;
        let policy_labels = normalize_labels(&self.policy_labels, "policy-label")?;
        let now = current_unix_timestamp()
            .wrap_err("failed to read system clock for RPT valid_from/valid_until defaults")?;
        let (valid_from, valid_until) =
            resolve_rpt_validity_window(now, self.valid_from_unix, self.valid_until_unix)?;
        let rpt = ReplicationProofTokenV1 {
            schema_version: REPLICATION_PROOF_TOKEN_VERSION_V1,
            event_id,
            stream_id,
            rendition_id: TaikaiRenditionId::new(rendition_name),
            gar_digest,
            cek_receipt_digest,
            distribution_bundle_digest: bundle_digest,
            policy_labels,
            valid_from_unix: valid_from,
            valid_until_unix: valid_until,
            notes: self.notes,
        };
        rpt.validate().wrap_err("invalid replication proof token")?;
        write_policy_artifacts(
            &self.out,
            self.json_out.as_deref(),
            "replication proof token",
            &rpt,
        )?;
        let output = build_receipt_output_value("rpt", &rpt, &self.out, self.json_out.as_deref())?;
        let text = render_receipt_text(
            "Taikai replication proof token generated",
            "rpt_out",
            &self.out,
            self.json_out.as_deref(),
        );
        print_with_optional_text(context, Some(text), &output)
    }
}
fn parse_name(value: &str, field: &str) -> Result<Name> {
    Name::from_str(value).map_err(|err| eyre!("invalid {field} `{value}`: {err}"))
}
fn parse_blob_digest(value: &str, field: &str) -> Result<BlobDigest> {
    let bytes = parse_hex_32(value, field)?;
    Ok(BlobDigest::new(bytes))
}
fn parse_hex_32(value: &str, field: &str) -> Result<[u8; 32]> {
    let trimmed = value.strip_prefix("0x").unwrap_or(value);
    let bytes =
        hex::decode(trimmed).map_err(|err| eyre!("invalid {field} hex `{value}`: {err}"))?;
    if bytes.len() != 32 {
        return Err(eyre!(
            "{field} must contain 32 bytes (64 hex chars), got {} bytes",
            bytes.len()
        ));
    }
    let mut out = [0u8; 32];
    out.copy_from_slice(&bytes);
    Ok(out)
}
fn build_cek_hkdf_salt(explicit: Option<&str>) -> Result<[u8; 32]> {
    let salt = explicit.map_or_else(random_cek_hkdf_salt, |hex| parse_hex_32(hex, "hkdf-salt"))?;
    if salt.iter().all(|byte| *byte == 0) {
        return Err(eyre!("hkdf-salt must not be all zero"));
    }
    Ok(salt)
}
fn random_cek_hkdf_salt() -> Result<[u8; 32]> {
    random_cek_hkdf_salt_with_rng(&mut SysRng)
}
fn random_cek_hkdf_salt_with_rng<R: TryCryptoRng>(rng: &mut R) -> Result<[u8; 32]> {
    let mut salt = [0u8; 32];
    rng.try_fill_bytes(&mut salt)
        .map_err(|err| eyre!("failed to generate Taikai CEK HKDF salt random bytes: {err}"))?;
    Ok(salt)
}
fn validate_policy_output_paths(
    primary_label: &str,
    primary: &Path,
    json_label: &str,
    json: Option<&Path>,
    inputs: &[(&str, &Path)],
) -> Result<()> {
    if let Some(json) = json {
        validate_distinct_artifact_paths(&[(primary_label, primary), (json_label, json)])?;
    }
    for &(input_label, input) in inputs {
        validate_distinct_artifact_paths(&[(primary_label, primary), (input_label, input)])?;
        if let Some(json) = json {
            validate_distinct_artifact_paths(&[(json_label, json), (input_label, input)])?;
        }
    }
    Ok(())
}
fn write_policy_artifacts<T: NoritoSerialize + JsonSerialize>(
    primary: &Path,
    json: Option<&Path>,
    label: &str,
    value: &T,
) -> Result<()> {
    let bytes = norito::to_bytes(value)
        .wrap_err_with(|| format!("failed to encode {label} as canonical Norito framing"))?;
    let rendered = json
        .map(|_| {
            norito::json::to_json_pretty(value)
                .map_err(|err| eyre!("failed to render {label} JSON: {err}"))
        })
        .transpose()?;
    let json_label = format!("{label} JSON");
    let mut artifacts = vec![PolicyArtifactBytes {
        target: primary,
        label,
        bytes: &bytes,
    }];
    if let (Some(path), Some(rendered)) = (json, rendered.as_ref()) {
        artifacts.push(PolicyArtifactBytes {
            target: path,
            label: &json_label,
            bytes: rendered.as_bytes(),
        });
    }
    publish_policy_artifacts_with_hook(&artifacts, || Ok(()))
}

struct PolicyArtifactBytes<'a> {
    target: &'a Path,
    label: &'a str,
    bytes: &'a [u8],
}

#[derive(Debug)]
struct StagedPolicyArtifact {
    path: Option<PathBuf>,
}

#[derive(Debug)]
struct PolicyOutputSnapshot {
    backup: StagedPolicyArtifact,
    target_metadata: FileMetadata,
}

impl StagedPolicyArtifact {
    fn publish(&mut self, target: &Path) -> std::io::Result<()> {
        let path = self.path.as_ref().expect("staged artifact is unpublished");
        atomic_replace_policy_artifact(path, target)?;
        self.path = None;
        Ok(())
    }

    fn restore(&mut self, target: &Path) -> std::io::Result<()> {
        self.publish(target)
    }

    fn set_permissions(&self, permissions: fs::Permissions) -> std::io::Result<()> {
        let path = self.path.as_ref().expect("staged artifact is unpublished");
        let mut options = OpenOptions::new();
        options.write(true);
        set_policy_no_follow(&mut options);
        let file = options.open(path)?;
        let metadata = FileMetadata::of(&file)?;
        if policy_metadata_is_symlink_or_reparse(&metadata) || !metadata.is_file() {
            return Err(std::io::Error::other(
                "staged policy artifact is not a direct regular file",
            ));
        }
        file.set_permissions(permissions)?;
        file.sync_all()
    }

    fn metadata(&self) -> std::io::Result<FileMetadata> {
        let path = self.path.as_ref().expect("staged artifact is unpublished");
        let metadata = FileMetadata::symlink_metadata(path)?;
        if policy_metadata_is_symlink_or_reparse(&metadata) || !metadata.is_file() {
            return Err(std::io::Error::other(
                "staged policy artifact is not a direct regular file",
            ));
        }
        Ok(metadata)
    }
}

#[cfg(unix)]
fn atomic_replace_policy_artifact(staged: &Path, target: &Path) -> std::io::Result<()> {
    fs::rename(staged, target)
}

#[cfg(windows)]
fn windows_policy_wide_path(path: &Path) -> std::io::Result<Vec<u16>> {
    use std::os::windows::ffi::OsStrExt as _;
    let mut wide = path.as_os_str().encode_wide().collect::<Vec<_>>();
    if wide.contains(&0) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "policy artifact path contains an interior NUL",
        ));
    }
    wide.push(0);
    Ok(wide)
}

#[cfg(windows)]
#[link(name = "kernel32")]
#[allow(unsafe_code)]
unsafe extern "system" {
    #[link_name = "MoveFileExW"]
    fn move_policy_artifact_file(
        existing_path: *const u16,
        replacement_path: *const u16,
        flags: u32,
    ) -> i32;
}

#[cfg(windows)]
#[allow(unsafe_code)]
fn atomic_replace_policy_artifact(staged: &Path, target: &Path) -> std::io::Result<()> {
    const MOVEFILE_REPLACE_EXISTING: u32 = 0x0000_0001;
    const MOVEFILE_WRITE_THROUGH: u32 = 0x0000_0008;
    let staged_wide = windows_policy_wide_path(staged)?;
    let target_wide = windows_policy_wide_path(target)?;
    // SAFETY: both buffers are NUL-terminated and remain alive for the call.
    // The staging file lives beside the target, so the move stays on one volume.
    let succeeded = unsafe {
        move_policy_artifact_file(
            staged_wide.as_ptr(),
            target_wide.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    };
    if succeeded == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(not(any(unix, windows)))]
fn atomic_replace_policy_artifact(_staged: &Path, _target: &Path) -> std::io::Result<()> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "atomic policy artifact replacement is unsupported on this platform",
    ))
}

impl Drop for StagedPolicyArtifact {
    fn drop(&mut self) {
        if let Some(path) = self.path.take() {
            let _ = fs::remove_file(path);
        }
    }
}

fn publish_policy_artifacts_with_hook<F>(
    artifacts: &[PolicyArtifactBytes<'_>],
    before_publish: F,
) -> Result<()>
where
    F: FnOnce() -> Result<()>,
{
    publish_policy_artifacts_with_hooks(artifacts, before_publish, |_| Ok(()))
}

fn publish_policy_artifacts_with_hooks<F, G>(
    artifacts: &[PolicyArtifactBytes<'_>],
    before_publish: F,
    mut before_artifact_publish: G,
) -> Result<()>
where
    F: FnOnce() -> Result<()>,
    G: FnMut(usize) -> Result<()>,
{
    for artifact in artifacts {
        validate_policy_output_target(artifact.target, artifact.label)?;
    }

    let mut staged = Vec::with_capacity(artifacts.len());
    for artifact in artifacts {
        staged.push(stage_policy_artifact(
            artifact.target,
            artifact.label,
            artifact.bytes,
        )?);
    }

    before_publish()?;
    for artifact in artifacts {
        validate_policy_output_target(artifact.target, artifact.label)?;
    }

    let mut backups = Vec::with_capacity(artifacts.len());
    for (index, artifact) in artifacts.iter().enumerate() {
        backups.push(snapshot_policy_output(
            artifact.target,
            artifact.label,
            &mut staged[index],
        )?);
    }
    let mut published_metadata = (0..artifacts.len()).map(|_| None).collect::<Vec<_>>();

    let mut published = 0;
    for (index, artifact) in artifacts.iter().enumerate() {
        let mut staged_metadata = None;
        let publish_result = before_artifact_publish(index)
            .and_then(|()| {
                revalidate_policy_output_snapshot(
                    artifact.target,
                    artifact.label,
                    backups[index].as_ref(),
                )
            })
            .and_then(|()| {
                staged_metadata = Some(staged[index].metadata().wrap_err_with(|| {
                    format!(
                        "failed to inspect staged {} before publication",
                        artifact.label
                    )
                })?);
                staged[index]
                    .publish(artifact.target)
                    .map_err(eyre::Report::from)
            })
            .and_then(|()| {
                published_metadata[index] = Some(verify_policy_artifact_publication(
                    artifact.target,
                    artifact.label,
                    staged_metadata
                        .as_ref()
                        .expect("published artifact has staged metadata"),
                )?);
                Ok(())
            })
            .and_then(|()| sync_policy_output_parent(artifact.target).map_err(eyre::Report::from));
        if let Err(error) = publish_result {
            if staged[index].path.is_none() {
                published += 1;
            }
            let rollback_error =
                rollback_policy_artifacts(artifacts, &mut backups, &published_metadata, published);
            let mut message = format!(
                "failed to atomically publish {} `{}`: {error}",
                artifact.label,
                artifact.target.display()
            );
            if let Err(rollback_error) = rollback_error {
                let _ = write!(message, "; rollback also failed: {rollback_error}");
            }
            return Err(eyre!(message));
        }
        published += 1;
    }
    Ok(())
}

fn rollback_policy_artifacts(
    artifacts: &[PolicyArtifactBytes<'_>],
    backups: &mut [Option<PolicyOutputSnapshot>],
    published_metadata: &[Option<FileMetadata>],
    published: usize,
) -> Result<()> {
    let mut failures = Vec::new();
    for index in (0..published).rev() {
        let target = artifacts[index].target;
        let result = published_metadata[index].as_ref().ok_or_else(|| {
            std::io::Error::other("published file identity could not be established")
        });
        let result = result
            .and_then(|metadata| {
                revalidate_policy_artifact_before_rollback(target, artifacts[index].label, metadata)
                    .map_err(|error| std::io::Error::other(error.to_string()))
            })
            .and_then(|()| match backups[index].as_mut() {
                Some(snapshot) => snapshot.backup.restore(target),
                None => fs::remove_file(target),
            })
            .and_then(|()| sync_policy_output_parent(target));
        if let Err(error) = result {
            failures.push(format!("`{}`: {error}", target.display()));
        }
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(eyre!(
            "failed to restore policy artifact outputs: {}",
            failures.join(", ")
        ))
    }
}

fn verify_policy_artifact_publication(
    path: &Path,
    label: &str,
    staged_metadata: &FileMetadata,
) -> Result<FileMetadata> {
    let metadata = FileMetadata::symlink_metadata(path)
        .wrap_err_with(|| format!("failed to inspect published {label} `{}`", path.display()))?;
    if policy_metadata_is_symlink_or_reparse(&metadata) || !metadata.is_file() {
        return Err(eyre!(
            "published {label} `{}` is not a direct regular file",
            path.display()
        ));
    }
    if !policy_metadata_denotes_same_file(staged_metadata, &metadata) {
        return Err(eyre!(
            "published {label} `{}` does not denote the staged replacement",
            path.display()
        ));
    }
    Ok(metadata)
}

fn revalidate_policy_artifact_before_rollback(
    path: &Path,
    label: &str,
    published_metadata: &FileMetadata,
) -> Result<()> {
    let metadata = FileMetadata::symlink_metadata(path).wrap_err_with(|| {
        format!(
            "failed to revalidate published {label} `{}` before rollback",
            path.display()
        )
    })?;
    if policy_metadata_is_symlink_or_reparse(&metadata)
        || !metadata.is_file()
        || !policy_input_metadata_state_unchanged(published_metadata, &metadata)
    {
        return Err(eyre!(
            "published {label} `{}` no longer denotes the unchanged file published by this transaction; refusing rollback",
            path.display()
        ));
    }
    Ok(())
}

fn snapshot_policy_output(
    path: &Path,
    label: &str,
    replacement: &mut StagedPolicyArtifact,
) -> Result<Option<PolicyOutputSnapshot>> {
    snapshot_policy_output_with_hooks(path, label, replacement, || Ok(()), || Ok(()))
}

#[cfg(test)]
fn snapshot_policy_output_with_hook<F>(
    path: &Path,
    label: &str,
    replacement: &mut StagedPolicyArtifact,
    before_read: F,
) -> Result<Option<PolicyOutputSnapshot>>
where
    F: FnOnce() -> Result<()>,
{
    snapshot_policy_output_with_hooks(path, label, replacement, || Ok(()), before_read)
}

fn open_policy_snapshot(path: &Path) -> std::io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true);
    set_policy_no_follow(&mut options);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt as _;
        options.share_mode(0x1); // FILE_SHARE_READ keeps the original bytes stable.
    }
    options.open(path)
}

#[allow(clippy::too_many_lines)]
fn snapshot_policy_output_with_hooks<F, G>(
    path: &Path,
    label: &str,
    replacement: &mut StagedPolicyArtifact,
    before_open: F,
    before_read: G,
) -> Result<Option<PolicyOutputSnapshot>>
where
    F: FnOnce() -> Result<()>,
    G: FnOnce() -> Result<()>,
{
    let path_metadata = match FileMetadata::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(eyre!(
                "failed to inspect existing {label} `{}`: {error}",
                path.display()
            ));
        }
    };
    if policy_metadata_is_symlink_or_reparse(&path_metadata) || !path_metadata.is_file() {
        return Err(eyre!(
            "{label} `{}` must be a regular file and must not be a symlink",
            path.display()
        ));
    }
    before_open()?;

    let mut file = open_policy_snapshot(path)
        .wrap_err_with(|| format!("failed to open existing {label} `{}`", path.display()))?;
    let opened_metadata = FileMetadata::of(&file)
        .wrap_err_with(|| format!("failed to inspect opened {label} `{}`", path.display()))?;
    if policy_metadata_is_symlink_or_reparse(&opened_metadata) || !opened_metadata.is_file() {
        return Err(eyre!(
            "{label} `{}` changed to a non-regular file while preparing output",
            path.display()
        ));
    }
    ensure_same_policy_input_state(
        &path_metadata,
        &opened_metadata,
        path,
        label,
        "while it was being opened for a rollback snapshot",
    )?;
    let advertised_len = opened_metadata.len();
    if advertised_len > MAX_TAIKAI_POLICY_OUTPUT_SNAPSHOT_BYTES {
        return Err(eyre!(
            "existing {label} `{}` exceeds the {}-byte rollback snapshot limit",
            path.display(),
            MAX_TAIKAI_POLICY_OUTPUT_SNAPSHOT_BYTES
        ));
    }
    let capacity = usize::try_from(advertised_len).expect("bounded snapshot length fits usize");
    let mut bytes = Vec::with_capacity(capacity);
    before_read()?;
    {
        let mut limited = (&mut file).take(MAX_TAIKAI_POLICY_OUTPUT_SNAPSHOT_BYTES + 1);
        limited.read_to_end(&mut bytes).wrap_err_with(|| {
            format!("failed to snapshot existing {label} `{}`", path.display())
        })?;
    }
    let bytes_read = u64::try_from(bytes.len()).expect("bounded snapshot length fits u64");
    if bytes_read > MAX_TAIKAI_POLICY_OUTPUT_SNAPSHOT_BYTES {
        return Err(eyre!(
            "existing {label} `{}` grew beyond the {}-byte rollback snapshot limit while reading",
            path.display(),
            MAX_TAIKAI_POLICY_OUTPUT_SNAPSHOT_BYTES
        ));
    }
    let final_opened_metadata = FileMetadata::of(&file).wrap_err_with(|| {
        format!(
            "failed to re-inspect opened {label} `{}` after snapshotting",
            path.display()
        )
    })?;
    let final_path_metadata = FileMetadata::symlink_metadata(path).wrap_err_with(|| {
        format!(
            "failed to re-inspect existing {label} `{}` after snapshotting",
            path.display()
        )
    })?;
    if policy_metadata_is_symlink_or_reparse(&final_opened_metadata)
        || !final_opened_metadata.is_file()
        || policy_metadata_is_symlink_or_reparse(&final_path_metadata)
        || !final_path_metadata.is_file()
        || final_opened_metadata.len() != advertised_len
        || final_path_metadata.len() != advertised_len
        || bytes_read != advertised_len
    {
        return Err(eyre!(
            "existing {label} `{}` changed length or file type while it was being snapshotted (advertised {advertised_len} bytes, read {bytes_read} bytes, final opened length {} bytes, final path length {} bytes)",
            path.display(),
            final_opened_metadata.len(),
            final_path_metadata.len()
        ));
    }
    ensure_same_policy_input_state(
        &opened_metadata,
        &final_opened_metadata,
        path,
        label,
        "while it was being snapshotted",
    )?;
    ensure_same_policy_input_state(
        &final_opened_metadata,
        &final_path_metadata,
        path,
        label,
        "before its rollback snapshot was staged",
    )?;

    let staged = stage_policy_artifact(path, &format!("{label} rollback snapshot"), &bytes)?;
    let permissions = final_path_metadata.permissions();
    staged
        .set_permissions(permissions.clone())
        .wrap_err_with(|| {
            format!(
                "failed to preserve rollback permissions for {label} `{}`",
                path.display()
            )
        })?;
    replacement.set_permissions(permissions).wrap_err_with(|| {
        format!(
            "failed to preserve replacement permissions for {label} `{}`",
            path.display()
        )
    })?;
    Ok(Some(PolicyOutputSnapshot {
        backup: staged,
        target_metadata: final_path_metadata,
    }))
}

fn revalidate_policy_output_snapshot(
    path: &Path,
    label: &str,
    snapshot: Option<&PolicyOutputSnapshot>,
) -> Result<()> {
    let metadata = match FileMetadata::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound && snapshot.is_none() => {
            return Ok(());
        }
        Err(error) => {
            return Err(eyre!(
                "failed to revalidate {label} `{}` before publication: {error}",
                path.display()
            ));
        }
    };
    let Some(snapshot) = snapshot else {
        return Err(eyre!(
            "{label} `{}` appeared after output preflight and will not be overwritten",
            path.display()
        ));
    };
    if policy_metadata_is_symlink_or_reparse(&metadata) || !metadata.is_file() {
        return Err(eyre!(
            "{label} `{}` changed to an indirect or non-regular file before publication",
            path.display()
        ));
    }
    ensure_same_policy_input_state(
        &snapshot.target_metadata,
        &metadata,
        path,
        label,
        "after its rollback snapshot and before publication",
    )
}

fn validate_policy_output_target(path: &Path, label: &str) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => {
            if policy_metadata_is_symlink_or_reparse(&metadata) {
                return Err(eyre!(
                    "{label} `{}` must not be a symlink or reparse point",
                    path.display()
                ));
            }
            if !metadata.is_file() {
                return Err(eyre!("{label} `{}` must be a regular file", path.display()));
            }
            if metadata.permissions().readonly() {
                return Err(eyre!("{label} `{}` must be writable", path.display()));
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(eyre!(
                "failed to inspect {label} `{}`: {error}",
                path.display()
            ));
        }
    }

    let parent = policy_output_parent(path);
    for ancestor in std::iter::once(parent).chain(parent.ancestors().skip(1)) {
        if ancestor.as_os_str().is_empty() {
            continue;
        }
        match fs::symlink_metadata(ancestor) {
            Ok(metadata) => {
                if policy_metadata_is_symlink_or_reparse(&metadata) {
                    return Err(eyre!(
                        "{label} parent `{}` must not be a symlink or reparse point",
                        ancestor.display()
                    ));
                }
                if !metadata.is_dir() {
                    return Err(eyre!(
                        "{label} parent `{}` must be a directory",
                        ancestor.display()
                    ));
                }
            }
            Err(error) => {
                return Err(eyre!(
                    "failed to inspect {label} parent `{}`: {error}",
                    ancestor.display()
                ));
            }
        }
    }
    Ok(())
}

fn stage_policy_artifact(path: &Path, label: &str, bytes: &[u8]) -> Result<StagedPolicyArtifact> {
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let parent = policy_output_parent(path);
    for _ in 0..128 {
        let sequence = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let staged_path = parent.join(format!(
            ".taikai-policy-{}-{sequence}.tmp",
            std::process::id()
        ));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        set_policy_no_follow(&mut options);
        let mut file = match options.open(&staged_path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => {
                return Err(eyre!(
                    "failed to create staging file for {label} `{}`: {error}",
                    path.display()
                ));
            }
        };
        let staged = StagedPolicyArtifact {
            path: Some(staged_path),
        };
        let metadata = file.metadata().wrap_err_with(|| {
            format!(
                "failed to inspect staging file for {label} `{}`",
                path.display()
            )
        })?;
        if !metadata.is_file() {
            return Err(eyre!(
                "staging path for {label} `{}` is not a regular file",
                path.display()
            ));
        }
        file.write_all(bytes)
            .wrap_err_with(|| format!("failed to stage {label} output `{}`", path.display()))?;
        file.sync_all().wrap_err_with(|| {
            format!("failed to sync staged {label} output `{}`", path.display())
        })?;
        drop(file);
        return Ok(staged);
    }
    Err(eyre!(
        "failed to allocate a unique staging file for {label} `{}`",
        path.display()
    ))
}

fn policy_output_parent(path: &Path) -> &Path {
    path.parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}

#[cfg(unix)]
fn sync_policy_output_parent(path: &Path) -> std::io::Result<()> {
    File::open(policy_output_parent(path))?.sync_all()
}

#[cfg(not(unix))]
fn sync_policy_output_parent(_path: &Path) -> std::io::Result<()> {
    Ok(())
}

#[cfg(unix)]
fn set_policy_no_follow(options: &mut OpenOptions) {
    use std::os::unix::fs::OpenOptionsExt as _;
    options.custom_flags(i32::from_ne_bytes(
        (rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::CLOEXEC | rustix::fs::OFlags::NONBLOCK)
            .bits()
            .to_ne_bytes(),
    ));
}

#[cfg(windows)]
fn set_policy_no_follow(options: &mut OpenOptions) {
    use std::os::windows::fs::OpenOptionsExt as _;
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
}

#[cfg(not(any(unix, windows)))]
fn set_policy_no_follow(_options: &mut OpenOptions) {}
fn current_unix_timestamp() -> Result<u64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .map_err(|err| eyre!("clock drifted before UNIX_EPOCH: {err}"))
}
fn resolve_rpt_validity_window(
    now: u64,
    valid_from: Option<u64>,
    valid_until: Option<u64>,
) -> Result<(u64, u64)> {
    let valid_from = valid_from.unwrap_or(now);
    let valid_until = match valid_until {
        Some(value) => value,
        None => valid_from.checked_add(86_400).ok_or_else(|| {
            eyre!("valid-from ({valid_from}) is too large for the default window")
        })?,
    };
    if valid_until <= valid_from {
        return Err(eyre!(
            "valid-until ({valid_until}) must be greater than valid-from ({valid_from})"
        ));
    }
    Ok((valid_from, valid_until))
}

fn ensure_same_policy_input_state(
    expected: &FileMetadata,
    opened: &FileMetadata,
    path: &Path,
    label: &str,
    operation: &str,
) -> Result<()> {
    if !policy_input_metadata_state_unchanged(expected, opened) {
        return Err(eyre!("{label} `{}` changed {operation}", path.display()));
    }
    Ok(())
}

#[cfg(unix)]
fn policy_input_metadata_state_unchanged(left: &FileMetadata, right: &FileMetadata) -> bool {
    use std::os::unix::fs::MetadataExt as _;
    policy_metadata_denotes_same_file(left, right)
        && left.len() == right.len()
        && left.mode() == right.mode()
        && left.mtime() == right.mtime()
        && left.mtime_nsec() == right.mtime_nsec()
        && left.ctime() == right.ctime()
        && left.ctime_nsec() == right.ctime_nsec()
}

#[cfg(windows)]
fn policy_input_metadata_state_unchanged(left: &FileMetadata, right: &FileMetadata) -> bool {
    use std::os::windows::fs::MetadataExt as _;
    policy_metadata_denotes_same_file(left, right)
        && left.file_size() == right.file_size()
        && left.file_attributes() == right.file_attributes()
        && left.last_write_time() == right.last_write_time()
        && left.creation_time() == right.creation_time()
}

#[cfg(not(any(unix, windows)))]
fn policy_input_metadata_state_unchanged(_left: &FileMetadata, _right: &FileMetadata) -> bool {
    false
}

fn policy_metadata_denotes_same_file(left: &FileMetadata, right: &FileMetadata) -> bool {
    left.identity() == right.identity()
}

fn policy_metadata_is_symlink_or_reparse(metadata: &fs::Metadata) -> bool {
    if metadata.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt as _;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        return metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0;
    }
    #[cfg(not(windows))]
    false
}

fn validate_cek_receipt_binding(
    path: &Path,
    event_id: &TaikaiEventId,
    stream_id: &TaikaiStreamId,
) -> Result<[u8; 32]> {
    let mut file = taikai_bundle::open_regular_input(path, "CEK receipt")?;
    let bytes = taikai_bundle::read_policy_document(&mut file, path, "CEK receipt")?;
    let receipt = norito::decode_from_bytes::<CekRotationReceiptV1>(&bytes).map_err(|err| {
        eyre!(
            "failed to decode CEK receipt `{}` as canonical framed Norito: {err}",
            path.display()
        )
    })?;
    receipt
        .validate()
        .wrap_err_with(|| format!("invalid CEK receipt `{}`", path.display()))?;
    if &receipt.event_id != event_id || &receipt.stream_id != stream_id {
        return Err(eyre!(
            "CEK receipt `{}` scope {}/{} does not match RPT scope {}/{}",
            path.display(),
            receipt.event_id,
            receipt.stream_id,
            event_id,
            stream_id
        ));
    }
    Ok(*blake3::hash(&bytes).as_bytes())
}
fn normalize_labels(values: &[String], field: &str) -> Result<Vec<String>> {
    let mut out = Vec::with_capacity(values.len());
    for value in values {
        let trimmed = value.trim();
        if trimmed.is_empty() {
            return Err(eyre!("{field} entries must not be empty"));
        }
        out.push(trimmed.to_string());
    }
    Ok(out)
}
fn build_track_metadata(args: &BundleArgs) -> Result<TaikaiTrackMetadata> {
    track_metadata_from_parts(
        args.track_kind,
        &args.codec,
        args.bitrate_kbps,
        args.resolution.as_deref(),
        args.audio_layout.as_deref(),
    )
}
fn track_metadata_from_parts(
    kind: CliTrackKind,
    codec_label: &str,
    bitrate_kbps: u32,
    resolution: Option<&str>,
    audio_layout: Option<&str>,
) -> Result<TaikaiTrackMetadata> {
    let codec = TaikaiCodec::from_str(codec_label)
        .map_err(|err| eyre!("invalid codec `{codec_label}`: {err}"))?;
    match kind {
        CliTrackKind::Video => {
            ensure_video_codec(&codec)?;
            let resolution_str =
                resolution.ok_or_else(|| eyre!("--resolution is required for video tracks"))?;
            let parsed = TaikaiResolution::from_str(resolution_str)
                .map_err(|err| eyre!("invalid resolution `{resolution_str}`: {err}"))?;
            Ok(TaikaiTrackMetadata::video(
                codec.clone(),
                bitrate_kbps,
                parsed,
            ))
        }
        CliTrackKind::Audio => {
            ensure_audio_codec(&codec)?;
            let layout_str =
                audio_layout.ok_or_else(|| eyre!("--audio-layout is required for audio tracks"))?;
            let layout = TaikaiAudioLayout::from_str(layout_str)
                .map_err(|err| eyre!("invalid audio layout `{layout_str}`: {err}"))?;
            Ok(TaikaiTrackMetadata::audio(
                codec.clone(),
                bitrate_kbps,
                layout,
            ))
        }
        CliTrackKind::Data => Ok(TaikaiTrackMetadata::data(codec.clone(), bitrate_kbps)),
    }
}
#[derive(Clone, Debug)]
struct TrackDescriptor {
    track_kind: CliTrackKind,
    codec: String,
    bitrate_kbps: u32,
    resolution: Option<String>,
    audio_layout: Option<String>,
}
impl TrackDescriptor {
    fn build_metadata(&self) -> Result<TaikaiTrackMetadata> {
        track_metadata_from_parts(
            self.track_kind,
            &self.codec,
            self.bitrate_kbps,
            self.resolution.as_deref(),
            self.audio_layout.as_deref(),
        )
    }
}
fn resolve_track_descriptor(
    args: &IngestWatchArgs,
    store: &LadderPresetStore,
) -> Result<TrackDescriptor> {
    let mut descriptor = if let Some(id) = args.ladder_preset.as_deref() {
        store
            .get(id)
            .cloned()
            .ok_or_else(|| eyre!("unknown ladder preset `{id}`"))?
    } else {
        TrackDescriptor {
            track_kind: args.track_kind.ok_or_else(|| {
                eyre!("--track-kind is required when --ladder-preset is not supplied")
            })?,
            codec: args
                .codec
                .clone()
                .ok_or_else(|| eyre!("--codec is required when --ladder-preset is not supplied"))?,
            bitrate_kbps: args.bitrate_kbps.ok_or_else(|| {
                eyre!("--bitrate-kbps is required when --ladder-preset is not supplied")
            })?,
            resolution: args.resolution.clone(),
            audio_layout: args.audio_layout.clone(),
        }
    };
    if let Some(kind) = args.track_kind {
        descriptor.track_kind = kind;
    }
    if let Some(codec) = &args.codec {
        descriptor.codec.clone_from(codec);
    }
    if let Some(bitrate) = args.bitrate_kbps {
        descriptor.bitrate_kbps = bitrate;
    }
    if let Some(resolution) = &args.resolution {
        descriptor.resolution = Some(resolution.clone());
    }
    if let Some(layout) = &args.audio_layout {
        descriptor.audio_layout = Some(layout.clone());
    }
    Ok(descriptor)
}
struct LadderPresetStore {
    presets: HashMap<String, TrackDescriptor>,
}
impl LadderPresetStore {
    fn load(path: Option<&Path>) -> Result<Self> {
        let contents = if let Some(path) = path {
            fs::read_to_string(path)
                .wrap_err_with(|| format!("failed to read ladder presets `{}`", path.display()))?
        } else {
            DEFAULT_LADDER_PRESETS_JSON.to_owned()
        };
        let presets = parse_ladder_presets_json(&contents)?;
        Ok(Self { presets })
    }
    fn get(&self, id: &str) -> Option<&TrackDescriptor> {
        self.presets.get(id)
    }
}
fn parse_ladder_presets_json(contents: &str) -> Result<HashMap<String, TrackDescriptor>> {
    let value: Value = json::from_str(contents)
        .map_err(|err| eyre!("failed to parse ladder preset JSON: {err}"))?;
    let entries = value
        .get("presets")
        .and_then(Value::as_array)
        .ok_or_else(|| eyre!("ladder preset JSON missing `presets` array"))?;
    let mut presets = HashMap::with_capacity(entries.len());
    for entry in entries {
        let id = entry
            .get("id")
            .and_then(Value::as_str)
            .ok_or_else(|| eyre!("ladder preset entry missing `id` field"))?;
        let track_kind = entry
            .get("track_kind")
            .and_then(Value::as_str)
            .ok_or_else(|| eyre!("ladder preset `{id}` missing `track_kind`"))?;
        let codec = entry
            .get("codec")
            .and_then(Value::as_str)
            .ok_or_else(|| eyre!("ladder preset `{id}` missing `codec`"))?;
        let bitrate = entry
            .get("bitrate_kbps")
            .and_then(Value::as_u64)
            .ok_or_else(|| eyre!("ladder preset `{id}` missing `bitrate_kbps`"))?;
        let track_kind = CliTrackKind::from_str(track_kind, true).map_err(|err| {
            eyre!("ladder preset `{id}` uses invalid track_kind `{track_kind}`: {err}")
        })?;
        let bitrate_kbps = u32::try_from(bitrate)
            .map_err(|_| eyre!("ladder preset `{id}` bitrate exceeds u32 range"))?;
        let resolution = entry
            .get("resolution")
            .and_then(Value::as_str)
            .map(str::to_string);
        let audio_layout = entry
            .get("audio_layout")
            .and_then(Value::as_str)
            .map(str::to_string);
        presets.insert(
            id.to_string(),
            TrackDescriptor {
                track_kind,
                codec: codec.to_string(),
                bitrate_kbps,
                resolution,
                audio_layout,
            },
        );
    }
    Ok(presets)
}
type DaIngestOpts = DaIngestParams;
fn build_da_ingest_opts(args: &IngestWatchArgs) -> Result<DaIngestOpts> {
    let lane_id = LaneId::new(args.da_lane);
    let blob_class = iroha_data_model::da::types::BlobClass::TaikaiSegment;
    let blob_codec = BlobCodec::new(args.da_blob_codec.clone());
    let fec_scheme = parse_fec_scheme(&args.da_fec_scheme)?;
    let erasure_profile = ErasureProfile {
        data_shards: args.da_data_shards,
        parity_shards: args.da_parity_shards,
        row_parity_stripes: 0,
        chunk_alignment: args.da_chunk_alignment,
        fec_scheme,
    };
    let storage_class = parse_storage_class(&args.da_storage_class)?;
    let retention_policy = RetentionPolicy {
        hot_retention_secs: args.da_hot_retention_secs,
        cold_retention_secs: args.da_cold_retention_secs,
        required_replicas: args.da_required_replicas,
        storage_class,
        governance_tag: GovernanceTag::new(args.da_governance_tag.clone()),
    };
    Ok(DaIngestOpts {
        lane_id,
        epoch: args
            .stream_transaction_hash
            .map(|hash| TaikaiStreamBindingV1::new(hash).epoch())
            .unwrap_or_else(|| args.da_epoch.unwrap_or_default()),
        sequence: args.da_sequence_start,
        blob_class,
        blob_codec,
        erasure_profile,
        retention_policy,
        chunk_size: args.da_chunk_size.unwrap_or(MAX_SHARD_BYTES),
        client_blob_id: None,
    })
}
/// Bounds of the automatic shard size. Smaller shards would mostly be file overhead.
const MIN_SHARD_BYTES: u32 = 16 * 1024;
const MAX_SHARD_BYTES: u32 = 256 * 1024;
/// The smallest shard size that puts a fragment into one stripe. Parity shards always have
/// the full size, so a larger one wastes storage at every operator.
fn shard_bytes(payload: usize, data_shards: u16) -> u32 {
    let mut size = MIN_SHARD_BYTES;
    while size < MAX_SHARD_BYTES
        && u64::from(size) * u64::from(data_shards) < u64::try_from(payload).unwrap_or(u64::MAX)
    {
        size *= 2;
    }
    size
}
fn ensure_video_codec(codec: &TaikaiCodec) -> Result<()> {
    match codec {
        TaikaiCodec::AvcHigh
        | TaikaiCodec::HevcMain10
        | TaikaiCodec::Av1Main
        | TaikaiCodec::Custom(_) => Ok(()),
        _ => Err(eyre!(
            "codec `{codec:?}` is not valid for a video track; expected AV1/AVC/HEVC or custom video codec"
        )),
    }
}
fn ensure_audio_codec(codec: &TaikaiCodec) -> Result<()> {
    match codec {
        TaikaiCodec::AacLc | TaikaiCodec::Opus | TaikaiCodec::Custom(_) => Ok(()),
        _ => Err(eyre!(
            "codec `{codec:?}` is not valid for an audio track; expected AAC/Opus or custom audio codec"
        )),
    }
}
struct EdgeOutputLayout {
    fragments_dir: PathBuf,
    log_path: PathBuf,
    drift_summary_path: PathBuf,
}
impl EdgeOutputLayout {
    fn new(explicit: Option<PathBuf>) -> Result<Self> {
        let root = default_ingest_edge_root(explicit)?;
        let fragments_dir = root.join("fragments");
        let logs_dir = root.join("logs");
        let log_path = logs_dir.join("ingest_edge.ndjson");
        let drift_summary_path = logs_dir.join("drift_monitor.json");
        for dir in [&root, &fragments_dir, &logs_dir] {
            fs::create_dir_all(dir)
                .wrap_err_with(|| format!("failed to create `{}`", dir.display()))?;
        }
        Ok(Self {
            fragments_dir,
            log_path,
            drift_summary_path,
        })
    }
    fn fragment_path(&self, protocol: EdgeProtocol, sequence: u64) -> PathBuf {
        self.fragments_dir
            .join(format!("{}_segment_{sequence:06}.m4s", protocol.slug()))
    }
}
fn default_ingest_edge_root(explicit: Option<PathBuf>) -> Result<PathBuf> {
    if let Some(path) = explicit {
        return Ok(path);
    }
    let mut root = env::current_dir().wrap_err("failed to determine current directory")?;
    root.push("artifacts");
    root.push("taikai");
    let stamp = unix_timestamp_ms()? / 1_000;
    root.push(format!("ingest_edge_run_{stamp}"));
    Ok(root)
}
struct EdgeLogEntry {
    fragment: PathBuf,
    protocol: EdgeProtocol,
    sequence: u64,
    segment_start_pts: u64,
    wallclock_unix_ms: u64,
    drift_ms: i32,
    ingest_node_id: Option<String>,
}
struct EdgeLogWriter {
    file: File,
}
impl EdgeLogWriter {
    fn create(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            fs::create_dir_all(parent).wrap_err_with(|| {
                format!(
                    "failed to create ingest edge log directory `{}`",
                    parent.display()
                )
            })?;
        }
        let file = OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .open(path)
            .wrap_err_with(|| format!("failed to create ingest edge log `{}`", path.display()))?;
        Ok(Self { file })
    }
    fn write_entry(&mut self, entry: &EdgeLogEntry) -> Result<()> {
        let value = build_edge_log_value(entry);
        let rendered = norito::json::to_json(&value)
            .map_err(|err| eyre!("failed to render ingest edge log JSON: {err}"))?;
        self.file
            .write_all(rendered.as_bytes())
            .wrap_err("failed to write ingest edge log entry")?;
        self.file
            .write_all(b"\n")
            .wrap_err("failed to finalise ingest edge log entry")?;
        Ok(())
    }
}
struct DriftAccumulator {
    count: u64,
    sum: i128,
    min: i32,
    max: i32,
}
impl DriftAccumulator {
    fn new() -> Self {
        Self {
            count: 0,
            sum: 0,
            min: i32::MAX,
            max: i32::MIN,
        }
    }
    fn record(&mut self, value: i32) {
        self.count = self.count.saturating_add(1);
        self.sum = self.sum.saturating_add(i128::from(value));
        self.min = self.min.min(value);
        self.max = self.max.max(value);
    }
    #[allow(clippy::cast_precision_loss)]
    fn into_summary(
        self,
        protocol: EdgeProtocol,
        segments: u64,
        payload_bytes: usize,
        start_unix_ms: u64,
    ) -> EdgeSummary {
        let drift_avg_ms = if self.count == 0 {
            0.0
        } else {
            self.sum as f64 / self.count as f64
        };
        let drift_min_ms = if self.count == 0 { 0 } else { self.min };
        let drift_max_ms = if self.count == 0 { 0 } else { self.max };
        EdgeSummary {
            protocol,
            segments,
            payload_bytes,
            start_unix_ms,
            first_segment_pts: 0,
            segment_interval_ms: 0,
            fragment_dir: PathBuf::new(),
            log_path: PathBuf::new(),
            drift_min_ms,
            drift_max_ms,
            drift_avg_ms,
            ingest_node_id: None,
        }
    }
}
struct EdgeSummary {
    protocol: EdgeProtocol,
    segments: u64,
    payload_bytes: usize,
    start_unix_ms: u64,
    first_segment_pts: u64,
    segment_interval_ms: u64,
    fragment_dir: PathBuf,
    log_path: PathBuf,
    drift_min_ms: i32,
    drift_max_ms: i32,
    drift_avg_ms: f64,
    ingest_node_id: Option<String>,
}
impl EdgeSummary {
    fn with_output(
        mut self,
        layout: &EdgeOutputLayout,
        first_segment_pts: u64,
        segment_interval_ms: u64,
    ) -> Self {
        self.fragment_dir.clone_from(&layout.fragments_dir);
        self.log_path.clone_from(&layout.log_path);
        self.first_segment_pts = first_segment_pts;
        self.segment_interval_ms = segment_interval_ms;
        self
    }
    fn with_node(mut self, node: Option<&str>) -> Self {
        self.ingest_node_id = node.map(ToOwned::to_owned);
        self
    }
    fn write(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            fs::create_dir_all(parent).wrap_err_with(|| {
                format!(
                    "failed to create ingest edge summary directory `{}`",
                    parent.display()
                )
            })?;
        }
        let rendered = norito::json::to_json_pretty(&build_edge_summary_value(self))
            .map_err(|err| eyre!("failed to render ingest edge summary JSON: {err}"))?;
        fs::write(path, rendered.as_bytes()).wrap_err_with(|| {
            format!(
                "failed to write ingest edge summary file `{}`",
                path.display()
            )
        })?;
        Ok(())
    }
}
fn build_edge_rng(seed: Option<u64>) -> Result<StdRng> {
    seed.map_or_else(
        || {
            StdRng::try_from_rng(&mut rand::rngs::SysRng)
                .map_err(|err| eyre!("failed to seed Taikai edge drift RNG from OS entropy: {err}"))
        },
        |seed| Ok(StdRng::seed_from_u64(seed)),
    )
}
fn jittered_drift<R: RngExt + ?Sized>(base: i32, jitter_ms: u32, rng: &mut R) -> i32 {
    if jitter_ms == 0 {
        return base;
    }
    let jitter_clamped = i32::try_from(jitter_ms.min(i32::MAX as u32)).unwrap_or(i32::MAX);
    let offset = rng.random_range(-jitter_clamped..=jitter_clamped);
    base.saturating_add(offset)
}
fn unix_timestamp_ms() -> Result<u64> {
    let now = SystemTime::now();
    let duration = now
        .duration_since(UNIX_EPOCH)
        .map_err(|err| eyre!("clock drifted before UNIX_EPOCH: {err}"))?;
    u64::try_from(duration.as_millis()).map_err(|_| eyre!("wallclock timestamp exceeds u64::MAX"))
}
fn build_edge_log_value(entry: &EdgeLogEntry) -> Value {
    let mut map = Map::new();
    map.insert(
        "fragment".into(),
        Value::from(path_to_string(&entry.fragment)),
    );
    map.insert(
        "protocol".into(),
        Value::from(entry.protocol.as_str().to_string()),
    );
    map.insert("sequence".into(), Value::from(entry.sequence));
    map.insert(
        "segment_start_pts".into(),
        Value::from(entry.segment_start_pts),
    );
    map.insert(
        "wallclock_unix_ms".into(),
        Value::from(entry.wallclock_unix_ms),
    );
    map.insert("drift_ms".into(), Value::from(entry.drift_ms));
    map.insert(
        "ingest_node_id".into(),
        optional_string_value(entry.ingest_node_id.as_deref()),
    );
    Value::Object(map)
}
fn build_edge_summary_value(summary: &EdgeSummary) -> Value {
    let mut map = Map::new();
    map.insert(
        "protocol".into(),
        Value::from(summary.protocol.as_str().to_string()),
    );
    map.insert("segments".into(), Value::from(summary.segments));
    map.insert(
        "payload_bytes".into(),
        Value::from(u64::try_from(summary.payload_bytes).unwrap_or(u64::MAX)),
    );
    map.insert("start_unix_ms".into(), Value::from(summary.start_unix_ms));
    map.insert(
        "first_segment_pts".into(),
        Value::from(summary.first_segment_pts),
    );
    map.insert(
        "segment_interval_ms".into(),
        Value::from(summary.segment_interval_ms),
    );
    map.insert("drift_min_ms".into(), Value::from(summary.drift_min_ms));
    map.insert("drift_max_ms".into(), Value::from(summary.drift_max_ms));
    map.insert("drift_avg_ms".into(), Value::from(summary.drift_avg_ms));
    map.insert(
        "fragment_dir".into(),
        Value::from(path_to_string(&summary.fragment_dir)),
    );
    map.insert(
        "ingest_edge_log".into(),
        Value::from(path_to_string(&summary.log_path)),
    );
    map.insert(
        "ingest_node_id".into(),
        optional_string_value(summary.ingest_node_id.as_deref()),
    );
    Value::Object(map)
}
struct IngestOutputLayout {
    root: PathBuf,
    car_dir: PathBuf,
    envelope_dir: PathBuf,
    indexes_dir: PathBuf,
    metadata_dir: PathBuf,
    da_request_dir: PathBuf,
    da_receipt_dir: PathBuf,
}
impl IngestOutputLayout {
    fn new(explicit: Option<PathBuf>) -> Result<Self> {
        let requested = default_ingest_root(explicit)?;
        // A retry may spell the same output directory differently. Use the
        // retained absolute path so the reserved summary entry is reproducible.
        let root = iroha_fs::OwnerDirectory::open_or_create(&requested)
            .wrap_err_with(|| format!("failed to create `{}`", requested.display()))?
            .path()
            .to_owned();
        let layout = Self::at(root);
        for dir in [
            &layout.car_dir,
            &layout.envelope_dir,
            &layout.indexes_dir,
            &layout.metadata_dir,
            &layout.da_request_dir,
            &layout.da_receipt_dir,
        ] {
            iroha_fs::OwnerDirectory::open_or_create(dir)
                .wrap_err_with(|| format!("failed to create `{}`", dir.display()))?;
        }
        Ok(layout)
    }
    /// Name the directories of an existing output root without creating anything.
    fn at(root: PathBuf) -> Self {
        Self {
            car_dir: root.join("car"),
            envelope_dir: root.join("envelopes"),
            indexes_dir: root.join("indexes"),
            metadata_dir: root.join("ingest_metadata"),
            da_request_dir: root.join("da_requests"),
            da_receipt_dir: root.join("da_receipts"),
            root,
        }
    }
    fn allocate_paths(&self, source: &Path, sequence: u64, da_sequence: u64) -> IngestOutputPaths {
        let stem = source
            .file_stem()
            .and_then(|value| value.to_str())
            .filter(|value| !value.is_empty())
            .map_or_else(|| "segment".to_string(), sanitize_slug);
        // Keep the longest suffix and both sequence numbers within a 255-byte
        // filesystem component. Sanitization produces ASCII only.
        let stem = &stem[..stem.len().min(180)];
        let slug = format!("{stem}_{sequence:020}_{da_sequence:020}");
        IngestOutputPaths {
            slug: slug.clone(),
            car: self.car_dir.join(format!("{slug}.car")),
            envelope: self.envelope_dir.join(format!("{slug}.to")),
            indexes: self.indexes_dir.join(format!("{slug}.json")),
            metadata: self.metadata_dir.join(format!("{slug}.da.json")),
        }
    }
    fn allocate_da_paths(&self, slug: &str) -> DaRequestPaths {
        DaRequestPaths {
            manifest: self.da_request_dir.join(format!("{slug}.manifest.norito")),
            manifest_json: self.da_request_dir.join(format!("{slug}.manifest.json")),
            ssm: self.da_request_dir.join(format!("{slug}.ssm.norito")),
            trm: self.da_request_dir.join(format!("{slug}.trm.norito")),
            request: self.da_request_dir.join(format!("{slug}.request.norito")),
        }
    }
    /// The receipt and pin authorization of one operator. The primary operator is index zero.
    fn operator_paths(&self, slug: &str, index: u32) -> (PathBuf, PathBuf) {
        let prefix = if index == 0 {
            slug.to_owned()
        } else {
            format!("{slug}.m{index}")
        };
        (
            self.da_receipt_dir.join(format!("{prefix}.receipt.norito")),
            self.da_receipt_dir.join(format!("{prefix}.pin.norito")),
        )
    }
}
struct IngestOutputPaths {
    slug: String,
    car: PathBuf,
    envelope: PathBuf,
    indexes: PathBuf,
    metadata: PathBuf,
}
struct DaRequestPaths {
    manifest: PathBuf,
    manifest_json: PathBuf,
    ssm: PathBuf,
    trm: PathBuf,
    request: PathBuf,
}
fn default_ingest_root(explicit: Option<PathBuf>) -> Result<PathBuf> {
    if let Some(path) = explicit {
        return Ok(path);
    }
    let mut root = env::current_dir().wrap_err("failed to determine current directory")?;
    root.push("artifacts");
    root.push("taikai");
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|err| eyre!("clock drifted before UNIX_EPOCH: {err}"))?
        .as_secs();
    root.push(format!("ingest_run_{stamp}"));
    Ok(root)
}
fn sanitize_slug(value: &str) -> String {
    value
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_') {
                ch
            } else {
                '_'
            }
        })
        .collect()
}
struct DriftAnchors {
    pts_anchor: u64,
    wallclock_anchor_ms: u128,
}
impl DriftAnchors {
    fn new(pts_anchor: u64) -> Result<Self> {
        let wallclock_anchor_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|err| eyre!("clock drifted before UNIX_EPOCH: {err}"))?
            .as_millis();
        Ok(Self {
            pts_anchor,
            wallclock_anchor_ms,
        })
    }
    fn measure(&self, segment_pts: u64, actual_ms: u128) -> i128 {
        let delta_pts = segment_pts.saturating_sub(self.pts_anchor);
        let expected_ms = self.wallclock_anchor_ms + u128::from(delta_pts) / 1_000;
        let actual_i = i128::try_from(actual_ms).unwrap_or(i128::MAX);
        let expected_i = i128::try_from(expected_ms).unwrap_or(i128::MAX);
        actual_i - expected_i
    }
}
struct IngestSummary {
    payload_path: PathBuf,
    bundle: BundleSummary,
    drift_ms: i128,
    live_edge_drift_ms: i32,
    da_request_path: PathBuf,
    manifest_path: PathBuf,
    manifest_json_path: PathBuf,
    ssm_path: Option<PathBuf>,
    trm_path: Option<PathBuf>,
    da_sequence: u64,
    stream_transaction: Option<HashOf<SignedTransaction>>,
    operators: Vec<OperatorProof>,
    operators_expected: usize,
    published_unix_ms: Option<u64>,
    slug: String,
    manifest_hash: BlobDigest,
    storage_ticket: StorageTicketId,
    sequence: u64,
    segment_start_pts: u64,
    segment_duration: u32,
    wallclock_unix_ms: u64,
    ingest_latency_ms: Option<u32>,
    ingest_node_id: Option<String>,
}
/// Verified evidence that one operator published a fragment.
struct OperatorProof {
    primary: bool,
    public_key: String,
    receipt: PathBuf,
    authorization: PathBuf,
    source_expires_at_unix: u64,
    acknowledged_unix_ms: u64,
}

impl OperatorProof {
    fn to_value(&self) -> Value {
        Value::Object(Map::from_iter([
            (
                "operator_public_key".into(),
                Value::from(self.public_key.clone()),
            ),
            ("primary".into(), Value::from(self.primary)),
            (
                "da_receipt".into(),
                Value::from(path_to_string(&self.receipt)),
            ),
            (
                "pin_authorization".into(),
                Value::from(path_to_string(&self.authorization)),
            ),
            (
                "source_expires_at_unix".into(),
                Value::from(self.source_expires_at_unix),
            ),
            (
                "acknowledged_unix_ms".into(),
                Value::from(self.acknowledged_unix_ms),
            ),
        ]))
    }
}

/// The journal reserves one append position before writing a summary line.
/// A retry may only finish the same line in the same file.
#[derive(Debug, norito::codec::Encode, norito::codec::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_cli::taikai::publication::SummaryPosition")]
struct SummaryPosition {
    offset: u64,
    /// The kind and number of the file. Its volume can get another number at the next boot.
    file: (u8, [u8; 16]),
}

struct IngestSummaryLog {
    path: PathBuf,
    file: File,
}
impl IngestSummaryLog {
    fn create(path: &Path) -> Result<Self> {
        let parent = iroha_fs::OwnerDirectory::open_or_create(policy_output_parent(path))?;
        validate_policy_output_target(path, "Taikai ingest summary")?;
        let mut options = OpenOptions::new();
        options.create(true).read(true).append(true);
        set_policy_no_follow(&mut options);
        let file = options
            .open(path)
            .wrap_err_with(|| format!("failed to open ingest summary `{}`", path.display()))?;
        iroha_fs::FileSnapshot::of(&file, false)?;
        file.sync_all()?;
        parent.sync()?;
        Ok(Self {
            path: path.to_owned(),
            file,
        })
    }

    fn identity(&self) -> Result<(u8, [u8; 16])> {
        let (kind, _, number) = iroha_fs::FileIdentity::of(&self.file)?.local_parts();
        Ok((kind, number))
    }

    fn require_original(&self, position: &SummaryPosition) -> Result<()> {
        let parent = iroha_fs::OwnerDirectory::open(policy_output_parent(&self.path))?;
        let name = self
            .path
            .file_name()
            .ok_or_else(|| eyre!("missing summary filename"))?;
        parent.require_same_regular_file(name, &self.file)?;
        eyre::ensure!(
            self.identity()? == position.file,
            "Taikai summary file changed during publication"
        );
        Ok(())
    }

    fn position(&self) -> Result<SummaryPosition> {
        let position = SummaryPosition {
            offset: self.file.metadata()?.len(),
            file: self.identity()?,
        };
        self.require_original(&position)?;
        if position.offset != 0 {
            let mut end = [0];
            iroha_fs::read_exact_at(&self.file, &mut end, position.offset - 1)?;
            eyre::ensure!(
                end == *b"\n",
                "summary ends in a different incomplete publication"
            );
        }
        Ok(position)
    }

    /// Whether an entry reserved at `position` can be finished in this file. A new file can get
    /// the number of a removed one, but it does not reach that far.
    fn holds(&self, position: &SummaryPosition) -> Result<bool> {
        Ok(self.identity()? == position.file && self.file.metadata()?.len() >= position.offset)
    }

    fn write_entry(&mut self, line: &[u8], position: &SummaryPosition) -> Result<()> {
        self.file.lock()?;
        let result = self.append_entry(line, position);
        self.file.unlock()?;
        result
    }

    fn append_entry(&mut self, line: &[u8], position: &SummaryPosition) -> Result<()> {
        self.require_original(position)?;
        let len = self.file.metadata()?.len();
        let written = len
            .checked_sub(position.offset)
            .ok_or_else(|| eyre!("Taikai summary was truncated during publication"))?;
        let prefix_len = usize::try_from(written.min(u64::try_from(line.len())?))?;
        if prefix_len != 0 {
            let mut prefix = vec![0; prefix_len];
            iroha_fs::read_exact_at(&self.file, &mut prefix, position.offset)?;
            eyre::ensure!(
                line.starts_with(&prefix),
                "another publication occupies the reserved summary position"
            );
        }
        // Never truncate a possibly unrelated line. Complete only the exact
        // missing suffix and repeat the durability fence after an uncertain sync.
        self.file.write_all(&line[prefix_len..])?;
        self.file.sync_all()?;
        self.require_original(position)?;
        Ok(())
    }
}
fn summary_line(summary: &IngestSummary) -> Result<Vec<u8>> {
    let mut line = norito::json::to_vec(&build_ingest_summary_value(summary))?;
    line.push(b'\n');
    Ok(line)
}
fn build_ingest_summary_value(summary: &IngestSummary) -> Value {
    let mut map = Map::new();
    map.insert(
        "payload".into(),
        Value::from(path_to_string(&summary.payload_path)),
    );
    map.insert("slug".into(), Value::from(summary.slug.clone()));
    map.insert("da_sequence".into(), Value::from(summary.da_sequence));
    map.insert(
        "da_chunk_size".into(),
        Value::from(summary.bundle.da_chunk_size),
    );
    map.insert(
        "stream_transaction".into(),
        summary
            .stream_transaction
            .map_or(Value::Null, |hash| Value::from(hash.to_string())),
    );
    map.insert(
        "draft".into(),
        Value::from(summary.stream_transaction.is_none()),
    );
    map.insert(
        "status".into(),
        Value::from(
            match (&summary.stream_transaction, summary.operators.is_empty()) {
                (None, _) => "draft",
                (Some(_), true) => "signed",
                (Some(_), false) => "published",
            },
        ),
    );
    map.insert(
        "car".into(),
        Value::from(path_to_string(&summary.bundle.car_out)),
    );
    map.insert(
        "envelope".into(),
        Value::from(path_to_string(&summary.bundle.envelope_out)),
    );
    map.insert(
        "indexes".into(),
        optional_path_value(summary.bundle.indexes_out.as_deref()),
    );
    map.insert(
        "ingest_metadata".into(),
        optional_path_value(summary.bundle.ingest_metadata_out.as_deref()),
    );
    map.insert(
        "da_request".into(),
        Value::from(path_to_string(&summary.da_request_path)),
    );
    map.insert(
        "da_manifest".into(),
        Value::from(path_to_string(&summary.manifest_path)),
    );
    map.insert(
        "da_manifest_json".into(),
        Value::from(path_to_string(&summary.manifest_json_path)),
    );
    map.insert(
        "ssm".into(),
        optional_path_value(summary.ssm_path.as_deref()),
    );
    map.insert(
        "trm".into(),
        optional_path_value(summary.trm_path.as_deref()),
    );
    // Only operators whose receipts were verified appear here. A missing operator may still
    // be catching up, so compare the length with `operators_expected`.
    map.insert(
        "operators".into(),
        Value::Array(
            summary
                .operators
                .iter()
                .map(OperatorProof::to_value)
                .collect(),
        ),
    );
    map.insert(
        "operators_expected".into(),
        Value::from(summary.operators_expected as u64),
    );
    map.insert(
        "published_unix_ms".into(),
        summary.published_unix_ms.map_or(Value::Null, Value::from),
    );
    map.insert(
        "manifest_hash".into(),
        Value::from(hex::encode(summary.manifest_hash.as_bytes())),
    );
    map.insert(
        "storage_ticket".into(),
        Value::from(hex::encode(summary.storage_ticket.as_bytes())),
    );
    map.insert(
        "chunk_root".into(),
        Value::from(hex::encode(summary.bundle.chunk_root.as_bytes())),
    );
    map.insert(
        "chunk_count".into(),
        Value::from(summary.bundle.chunk_count),
    );
    map.insert(
        "car_cid_multibase".into(),
        Value::from(summary.bundle.car_pointer.cid_multibase.clone()),
    );
    map.insert(
        "car_digest".into(),
        Value::from(hex::encode(
            summary.bundle.car_pointer.car_digest.as_bytes(),
        )),
    );
    map.insert(
        "car_size_bytes".into(),
        Value::from(summary.bundle.car_pointer.car_size_bytes),
    );
    map.insert("sequence".into(), Value::from(summary.sequence));
    map.insert(
        "segment_start_pts".into(),
        Value::from(summary.segment_start_pts),
    );
    map.insert(
        "segment_duration".into(),
        Value::from(summary.segment_duration),
    );
    map.insert(
        "wallclock_unix_ms".into(),
        Value::from(summary.wallclock_unix_ms),
    );
    map.insert(
        "ingest_latency_ms".into(),
        optional_u32_value(summary.ingest_latency_ms),
    );
    map.insert(
        "live_edge_drift_ms".into(),
        Value::from(summary.live_edge_drift_ms),
    );
    let drift_clamped = summary
        .drift_ms
        .clamp(i128::from(i64::MIN), i128::from(i64::MAX));
    let drift_i64 =
        i64::try_from(drift_clamped).expect("clamp must keep drift_ms within i64 bounds");
    map.insert("drift_ms".into(), Value::from(drift_i64));
    map.insert(
        "ingest_node_id".into(),
        optional_string_value(summary.ingest_node_id.as_deref()),
    );
    Value::Object(map)
}
fn build_bundle_summary_value(summary: &BundleSummary) -> Value {
    let mut map = Map::new();
    map.insert(
        "car_cid_multibase".into(),
        Value::from(summary.car_pointer.cid_multibase.clone()),
    );
    map.insert(
        "car_digest".into(),
        Value::from(hex::encode(summary.car_pointer.car_digest.as_bytes())),
    );
    map.insert(
        "car_size_bytes".into(),
        Value::from(summary.car_pointer.car_size_bytes),
    );
    map.insert(
        "chunk_root".into(),
        Value::from(hex::encode(summary.chunk_root.as_bytes())),
    );
    map.insert("chunk_count".into(), Value::from(summary.chunk_count));
    map.insert("da_chunk_size".into(), Value::from(summary.da_chunk_size));
    map.insert(
        "car_out".into(),
        Value::from(path_to_string(&summary.car_out)),
    );
    map.insert(
        "envelope_out".into(),
        Value::from(path_to_string(&summary.envelope_out)),
    );
    map.insert(
        "indexes_out".into(),
        optional_path_value(summary.indexes_out.as_deref()),
    );
    map.insert(
        "ingest_metadata_out".into(),
        optional_path_value(summary.ingest_metadata_out.as_deref()),
    );
    Value::Object(map)
}
fn build_edge_output_value(summary: &EdgeSummary, drift_summary_path: &Path) -> Value {
    let mut map = match build_edge_summary_value(summary) {
        Value::Object(map) => map,
        _ => Map::new(),
    };
    map.insert(
        "drift_summary".into(),
        Value::from(path_to_string(drift_summary_path)),
    );
    Value::Object(map)
}
fn build_receipt_output_value<T: JsonSerialize>(
    label: &str,
    payload: &T,
    out_path: &Path,
    json_out: Option<&Path>,
) -> Result<Value> {
    let mut map = Map::new();
    let payload_value =
        json::to_value(payload).map_err(|err| eyre!("failed to render {label} JSON: {err}"))?;
    map.insert(label.into(), payload_value);
    map.insert(
        format!("{label}_out"),
        Value::from(path_to_string(out_path)),
    );
    map.insert("json_out".into(), optional_path_value(json_out));
    Ok(Value::Object(map))
}
fn render_bundle_summary_text(summary: &BundleSummary) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "Taikai segment bundle generated");
    let _ = writeln!(
        out,
        "car_cid (multibase): {}",
        summary.car_pointer.cid_multibase
    );
    let _ = writeln!(
        out,
        "car_digest (blake3-256 hex): {}",
        hex::encode(summary.car_pointer.car_digest.as_bytes())
    );
    let _ = writeln!(
        out,
        "car_size_bytes: {}",
        summary.car_pointer.car_size_bytes
    );
    let _ = writeln!(
        out,
        "chunk_root (blake3-256 hex): {}",
        hex::encode(summary.chunk_root.as_bytes())
    );
    let _ = writeln!(out, "chunk_count: {}", summary.chunk_count);
    let _ = writeln!(out, "car_out: {}", summary.car_out.display());
    let _ = writeln!(out, "envelope_out: {}", summary.envelope_out.display());
    if let Some(path) = summary.indexes_out.as_ref() {
        let _ = writeln!(out, "indexes_out: {}", path.display());
    }
    if let Some(path) = summary.ingest_metadata_out.as_ref() {
        let _ = writeln!(out, "ingest_metadata_out: {}", path.display());
    }
    out
}
fn render_edge_summary_text(
    summary: &EdgeSummary,
    drift_summary_path: &Path,
    base_drift: i32,
    jitter_ms: u32,
) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "Taikai ingest edge emitted {segments} fragments to `{dir}` (protocol={proto}, drift={base}ms±{jitter}ms)",
        segments = summary.segments,
        dir = summary.fragment_dir.display(),
        proto = summary.protocol.as_str(),
        base = base_drift,
        jitter = jitter_ms,
    );
    let _ = writeln!(
        out,
        "drift log: {} (summary: {})",
        summary.log_path.display(),
        drift_summary_path.display()
    );
    out
}
fn render_receipt_text(
    header: &str,
    out_label: &str,
    out_path: &Path,
    json_out: Option<&Path>,
) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "{header}");
    let _ = writeln!(out, "{out_label}: {}", out_path.display());
    if let Some(path) = json_out {
        let _ = writeln!(out, "json_out: {}", path.display());
    }
    out
}
fn optional_path_value(path: Option<&Path>) -> Value {
    path.map_or(Value::Null, |p| Value::from(path_to_string(p)))
}
fn optional_u32_value(value: Option<u32>) -> Value {
    value.map_or(Value::Null, Value::from)
}
fn optional_string_value(value: Option<&str>) -> Value {
    value.map_or(Value::Null, |val| Value::from(val.to_string()))
}
fn path_to_string(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}
#[cfg(test)]
mod summary_tests {
    use super::*;
    use iroha::data_model::{
        da::types::{BlobDigest, StorageTicketId},
        taikai::{
            SegmentTimestamp, TaikaiCarPointer, TaikaiCidIndexKey, TaikaiEnvelopeIndexes,
            TaikaiEventId, TaikaiRenditionId, TaikaiStreamId, TaikaiTimeIndexKey,
        },
    };
    use iroha_model_base::name::Name;
    use std::{path::Path, str::FromStr};
    fn sample_bundle_summary() -> BundleSummary {
        let time_key = TaikaiTimeIndexKey {
            event_id: TaikaiEventId::new(Name::from_str("event").unwrap()),
            stream_id: TaikaiStreamId::new(Name::from_str("stream").unwrap()),
            rendition_id: TaikaiRenditionId::new(Name::from_str("rend").unwrap()),
            segment_start_pts: SegmentTimestamp::new(7),
        };
        let cid_key = TaikaiCidIndexKey {
            event_id: TaikaiEventId::new(Name::from_str("event").unwrap()),
            stream_id: TaikaiStreamId::new(Name::from_str("stream").unwrap()),
            rendition_id: TaikaiRenditionId::new(Name::from_str("rend").unwrap()),
            cid_multibase: "bafycarcid".to_string(),
        };
        BundleSummary {
            car_pointer: TaikaiCarPointer::new("bafycarcid", BlobDigest::new([0x11; 32]), 1_024),
            chunk_root: BlobDigest::new([0x22; 32]),
            chunk_count: 4,
            da_chunk_size: 262_144,
            car_out: PathBuf::from("/tmp/out.car"),
            envelope_out: PathBuf::from("/tmp/out.to"),
            indexes: TaikaiEnvelopeIndexes { time_key, cid_key },
            indexes_out: Some(PathBuf::from("/tmp/out.json")),
            ingest_metadata_out: Some(PathBuf::from("/tmp/out.da.json")),
            ingest_metadata: Map::new(),
        }
    }
    #[test]
    fn build_ingest_summary_value_tracks_core_fields() {
        let bundle = sample_bundle_summary();
        let summary = IngestSummary {
            payload_path: PathBuf::from("/tmp/source.m4s"),
            bundle,
            drift_ms: 33,
            live_edge_drift_ms: -7,
            da_request_path: PathBuf::from("/tmp/out.request.norito"),
            manifest_path: PathBuf::from("/tmp/out.manifest.norito"),
            manifest_json_path: PathBuf::from("/tmp/out.manifest.json"),
            ssm_path: None,
            trm_path: None,
            da_sequence: 8,
            stream_transaction: None,
            operators: vec![OperatorProof {
                primary: true,
                public_key: "ed0120AA".into(),
                receipt: PathBuf::from("/tmp/out.receipt.norito"),
                authorization: PathBuf::from("/tmp/out.pin.norito"),
                source_expires_at_unix: 2_000,
                acknowledged_unix_ms: 1_234_667,
            }],
            operators_expected: 2,
            published_unix_ms: Some(1_234_667),
            slug: "segment_00000000000000000000".to_string(),
            manifest_hash: BlobDigest::new([0x33; 32]),
            storage_ticket: StorageTicketId::new([0x44; 32]),
            sequence: 9,
            segment_start_pts: 777,
            segment_duration: 2_000,
            wallclock_unix_ms: 1_234_567,
            ingest_latency_ms: Some(99),
            ingest_node_id: Some("node-a".to_string()),
        };
        let value = build_ingest_summary_value(&summary);
        let map = value
            .as_object()
            .expect("summary value should be a JSON object");
        assert_eq!(
            map.get("payload").and_then(Value::as_str),
            Some("/tmp/source.m4s")
        );
        assert_eq!(
            map.get("slug").and_then(Value::as_str),
            Some("segment_00000000000000000000")
        );
        assert_eq!(map.get("car").and_then(Value::as_str), Some("/tmp/out.car"));
        let [operator] = map.get("operators").unwrap().as_array().unwrap().as_slice() else {
            panic!("expected one verified operator");
        };
        for (field, expected) in [
            ("operator_public_key", "ed0120AA"),
            ("da_receipt", "/tmp/out.receipt.norito"),
            ("pin_authorization", "/tmp/out.pin.norito"),
        ] {
            assert_eq!(operator.get(field).and_then(Value::as_str), Some(expected));
        }
        assert_eq!(operator.get("primary").and_then(Value::as_bool), Some(true));
        assert_eq!(
            operator
                .get("source_expires_at_unix")
                .and_then(Value::as_u64),
            Some(2_000)
        );
        assert_eq!(
            map.get("operators_expected").and_then(Value::as_u64),
            Some(2)
        );
        assert_eq!(
            map.get("published_unix_ms").and_then(Value::as_u64),
            Some(1_234_667)
        );
        let expected_manifest = hex::encode(summary.manifest_hash.as_bytes());
        assert_eq!(
            map.get("manifest_hash").and_then(Value::as_str),
            Some(expected_manifest.as_str())
        );
        let expected_ticket = hex::encode(summary.storage_ticket.as_bytes());
        assert_eq!(
            map.get("storage_ticket").and_then(Value::as_str),
            Some(expected_ticket.as_str())
        );
        assert_eq!(map.get("chunk_count").and_then(Value::as_u64), Some(4));
        assert_eq!(map.get("sequence").and_then(Value::as_u64), Some(9));
        assert_eq!(map.get("da_sequence").and_then(Value::as_u64), Some(8));
        assert_eq!(
            map.get("da_chunk_size").and_then(Value::as_u64),
            Some(262_144)
        );
        assert_eq!(map.get("draft").and_then(Value::as_bool), Some(true));
        assert_eq!(map.get("status").and_then(Value::as_str), Some("draft"));
        assert_eq!(
            map.get("segment_start_pts").and_then(Value::as_u64),
            Some(777)
        );
        assert_eq!(
            map.get("ingest_latency_ms").and_then(Value::as_u64),
            Some(99)
        );
        assert_eq!(
            map.get("live_edge_drift_ms").and_then(Value::as_i64),
            Some(-7)
        );
        assert_eq!(map.get("drift_ms").and_then(Value::as_i64), Some(33));
        assert_eq!(
            map.get("ingest_node_id").and_then(Value::as_str),
            Some("node-a")
        );
    }
    #[test]
    fn build_bundle_summary_value_tracks_paths() {
        let summary = sample_bundle_summary();
        let value = build_bundle_summary_value(&summary);
        let map = value
            .as_object()
            .expect("bundle summary should be a JSON object");
        assert_eq!(
            map.get("car_out").and_then(Value::as_str),
            Some("/tmp/out.car")
        );
        assert_eq!(
            map.get("envelope_out").and_then(Value::as_str),
            Some("/tmp/out.to")
        );
        assert_eq!(
            map.get("indexes_out").and_then(Value::as_str),
            Some("/tmp/out.json")
        );
        assert_eq!(
            map.get("ingest_metadata_out").and_then(Value::as_str),
            Some("/tmp/out.da.json")
        );
    }
    #[test]
    fn render_bundle_summary_text_mentions_outputs() {
        let summary = sample_bundle_summary();
        let text = render_bundle_summary_text(&summary);
        assert!(text.contains("car_out: /tmp/out.car"));
        assert!(text.contains("envelope_out: /tmp/out.to"));
        assert!(text.contains("indexes_out: /tmp/out.json"));
    }
    #[test]
    fn render_edge_summary_text_mentions_paths() {
        let summary = EdgeSummary {
            protocol: EdgeProtocol::Srt,
            segments: 2,
            payload_bytes: 100,
            start_unix_ms: 0,
            first_segment_pts: 0,
            segment_interval_ms: 1000,
            fragment_dir: PathBuf::from("/tmp/fragments"),
            log_path: PathBuf::from("/tmp/drift.log"),
            drift_min_ms: -1,
            drift_max_ms: 1,
            drift_avg_ms: 0.0,
            ingest_node_id: None,
        };
        let text = render_edge_summary_text(&summary, Path::new("/tmp/drift.json"), 0, 5);
        assert!(text.contains("fragments"));
        assert!(text.contains("drift log"));
    }
    #[test]
    fn build_receipt_output_value_tracks_paths() {
        let payload = norito::json!({ "ok": true });
        let value = build_receipt_output_value("receipt", &payload, Path::new("/tmp/out.to"), None)
            .expect("receipt output");
        let map = value.as_object().expect("receipt output object");
        assert_eq!(
            map.get("receipt_out").and_then(Value::as_str),
            Some("/tmp/out.to")
        );
    }
    #[test]
    fn render_receipt_text_includes_json_path() {
        let text = render_receipt_text(
            "Receipt saved",
            "receipt_out",
            Path::new("/tmp/out.to"),
            Some(Path::new("/tmp/out.json")),
        );
        assert!(text.contains("receipt_out: /tmp/out.to"));
        assert!(text.contains("json_out: /tmp/out.json"));
    }
}
fn emit_ingest_summary<C: RunContext>(
    context: &mut C,
    summary: &IngestSummary,
    processed: u64,
    warn_threshold_ms: u64,
) -> Result<()> {
    let receipt_blurb = summary
        .published_unix_ms
        .map(|published| {
            format!(
                " operators={}/{} latency={}ms",
                summary.operators.len(),
                summary.operators_expected,
                published.saturating_sub(summary.wallclock_unix_ms),
            )
        })
        .unwrap_or_default();
    match context.output_format() {
        CliOutputFormat::Json => {
            let summary_value = build_ingest_summary_value(summary);
            context.print_data(&summary_value)?;
        }
        CliOutputFormat::Text => {
            context.println(format_args!(
                "[{processed}] bundled `{}` -> car=`{}` envelope=`{}` chunks={} drift={:+}ms da_request=`{}`{receipt_blurb}",
                summary.payload_path.display(),
                summary.bundle.car_out.display(),
                summary.bundle.envelope_out.display(),
                summary.bundle.chunk_count,
                summary.drift_ms,
                summary.da_request_path.display(),
            ))?;
        }
    }
    let drift_abs = summary.drift_ms.unsigned_abs();
    if drift_abs > u128::from(warn_threshold_ms) {
        context.println(format_args!(
            "warning: ingest drift {:+}ms exceeds threshold {}ms",
            summary.drift_ms, warn_threshold_ms
        ))?;
    }
    Ok(())
}
fn compute_ingest_latency_ms(
    override_value: Option<u32>,
    path: &Path,
    now: SystemTime,
) -> Option<u32> {
    if override_value.is_some() {
        return override_value;
    }
    let metadata = fs::metadata(path).ok()?;
    let modified = metadata.modified().ok()?;
    let duration = now.duration_since(modified).ok()?;
    let millis = duration.as_millis();
    Some(u32::try_from(millis.min(u128::from(u32::MAX))).unwrap())
}
struct ExtensionMatcher {
    extensions: Vec<String>,
}
impl ExtensionMatcher {
    fn new(values: &[String]) -> Result<Self> {
        let mut extensions = Vec::new();
        if values.is_empty() {
            extensions.push("m4s".to_string());
        } else {
            for value in values {
                let trimmed = value.trim();
                if trimmed.is_empty() {
                    return Err(eyre!("match-ext entries must not be empty"));
                }
                extensions.push(trimmed.to_ascii_lowercase());
            }
        }
        Ok(Self { extensions })
    }
    fn matches(&self, path: &Path) -> bool {
        let ext = path
            .extension()
            .and_then(|value| value.to_str())
            .map(str::to_ascii_lowercase);
        ext.is_some_and(|ext| {
            self.extensions
                .iter()
                .any(|candidate| candidate == "*" || candidate == &ext)
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use iroha::data_model::taikai::TaikaiTrackKind;
    use rand::Rng as _;
    use std::{fs, path::Path};

    fn policy_output_tempdir() -> tempfile::TempDir {
        // The writer rejects indirect ancestors; macOS aliases /var to /private/var.
        // Normalize only the fixture root, never an operator-supplied output path.
        let root = std::env::temp_dir()
            .canonicalize()
            .expect("direct temporary fixture root");
        tempfile::Builder::new()
            .prefix("taikai-policy-")
            .tempdir_in(root)
            .expect("direct policy output fixture")
    }

    #[test]
    fn policy_metadata_binds_original_objects_across_names() {
        let temporary = policy_output_tempdir();
        let first = temporary.path().join("first");
        let second = temporary.path().join("second");
        let alias = temporary.path().join("alias");
        fs::write(&first, b"equal policy bytes").unwrap();
        fs::write(&second, b"equal policy bytes").unwrap();
        fs::hard_link(&first, &alias).unwrap();
        let original = FileMetadata::of(&File::open(&first).unwrap()).unwrap();
        let linked = FileMetadata::symlink_metadata(&alias).unwrap();
        let distinct = FileMetadata::symlink_metadata(&second).unwrap();
        assert!(policy_metadata_denotes_same_file(&original, &linked));
        assert!(policy_input_metadata_state_unchanged(&original, &linked));
        assert!(!policy_metadata_denotes_same_file(&original, &distinct));
        assert!(!policy_input_metadata_state_unchanged(&original, &distinct));
        assert!(
            ensure_same_policy_input_state(&original, &distinct, &first, "policy", "during read")
                .is_err()
        );
    }
    #[derive(Debug)]
    struct FailingTryRngError;
    impl std::fmt::Display for FailingTryRngError {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("failing Taikai CEK salt RNG")
        }
    }
    impl std::error::Error for FailingTryRngError {}
    struct FailingTryRng;
    impl rand::rand_core::TryRng for FailingTryRng {
        type Error = FailingTryRngError;
        fn try_next_u32(&mut self) -> Result<u32, Self::Error> {
            Err(FailingTryRngError)
        }
        fn try_next_u64(&mut self) -> Result<u64, Self::Error> {
            Err(FailingTryRngError)
        }
        fn try_fill_bytes(&mut self, _dst: &mut [u8]) -> Result<(), Self::Error> {
            Err(FailingTryRngError)
        }
    }
    impl rand::rand_core::TryCryptoRng for FailingTryRng {}
    #[test]
    fn hex_parser_accepts_32_byte_values() {
        let hex = "aa".repeat(32);
        let digest = parse_blob_digest(&hex, "test").expect("digest");
        assert_eq!(digest.as_bytes(), &[0xaa; 32]);
        assert_eq!(
            parse_hex_32(&format!("0x{hex}"), "test").expect("single prefix"),
            [0xaa; 32]
        );
        assert!(parse_hex_32(&format!("0x0x{hex}"), "test").is_err());
        let err = parse_blob_digest("ff", "test").unwrap_err();
        assert!(err.to_string().contains("64 hex chars"));
    }
    #[test]
    fn rpt_default_validity_window_rejects_timestamp_overflow() {
        let err = resolve_rpt_validity_window(0, Some(u64::MAX), None)
            .expect_err("default RPT validity must not wrap");
        assert!(err.to_string().contains("too large for the default window"));
        assert_eq!(
            resolve_rpt_validity_window(10, None, None).expect("default validity"),
            (10, 86_410)
        );
    }
    #[test]
    fn rpt_outputs_must_not_alias_or_nest_inside_inputs() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let bundle = tmp.path().join("bundle");
        fs::create_dir_all(&bundle).expect("create bundle");
        let out = bundle.join("rpt.to");
        let error = validate_policy_output_paths(
            "RPT output",
            &out,
            "RPT JSON output",
            None,
            &[("distribution bundle input", bundle.as_path())],
        )
        .expect_err("RPT output inside its attested bundle must fail");
        assert!(error.to_string().contains("nested paths"));
        assert!(!out.exists());

        let same = tmp.path().join("same-output");
        let error = validate_policy_output_paths(
            "CEK receipt output",
            &same,
            "CEK receipt JSON output",
            Some(&same),
            &[],
        )
        .expect_err("binary and JSON outputs must differ");
        assert!(error.to_string().contains("distinct paths"));
    }
    #[test]
    fn policy_artifact_writer_preflights_every_target_before_publishing() {
        let tmp = policy_output_tempdir();
        let primary = tmp.path().join("receipt.to");
        let invalid_json = tmp.path().join("receipt.json");
        fs::create_dir(&invalid_json).expect("create invalid JSON target directory");
        let artifacts = [
            PolicyArtifactBytes {
                target: &primary,
                label: "CEK receipt",
                bytes: b"framed-norito",
            },
            PolicyArtifactBytes {
                target: &invalid_json,
                label: "CEK receipt JSON",
                bytes: b"{}",
            },
        ];

        let error = publish_policy_artifacts_with_hook(&artifacts, || Ok(()))
            .expect_err("invalid second target must fail before publication");

        assert!(error.to_string().contains("must be a regular file"));
        assert!(!primary.exists());
    }
    #[test]
    fn policy_artifact_writer_rejects_oversized_existing_snapshot() {
        let tmp = policy_output_tempdir();
        let primary = tmp.path().join("receipt.to");
        File::create(&primary)
            .expect("create existing output")
            .set_len(MAX_TAIKAI_POLICY_OUTPUT_SNAPSHOT_BYTES + 1)
            .expect("size existing output beyond snapshot limit");
        let artifacts = [PolicyArtifactBytes {
            target: &primary,
            label: "CEK receipt",
            bytes: b"replacement",
        }];

        let error = publish_policy_artifacts_with_hook(&artifacts, || Ok(()))
            .expect_err("an oversized existing output must fail before publication");

        assert!(error.to_string().contains("rollback snapshot limit"));
        assert_eq!(
            fs::metadata(&primary)
                .expect("inspect existing output")
                .len(),
            MAX_TAIKAI_POLICY_OUTPUT_SNAPSHOT_BYTES + 1
        );
        assert!(
            fs::read_dir(tmp.path())
                .expect("list output directory")
                .all(|entry| !entry
                    .expect("directory entry")
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".taikai-policy-")),
            "failed publication must clean every staging file"
        );
    }
    #[test]
    fn policy_output_snapshot_rejects_same_length_mutation() {
        const ORIGINAL: &[u8] = b"existing-output";
        const MUTATED: &[u8] = b"EXISTING-OUTPUT";
        assert_eq!(ORIGINAL.len(), MUTATED.len());
        let tmp = policy_output_tempdir();
        let primary = tmp.path().join("receipt.to");
        fs::write(&primary, ORIGINAL).expect("write existing output");
        let mut replacement =
            stage_policy_artifact(&primary, "replacement", b"replacement").expect("stage output");

        let error =
            snapshot_policy_output_with_hook(&primary, "CEK receipt", &mut replacement, || {
                #[cfg(windows)]
                {
                    assert!(OpenOptions::new().write(true).open(&primary).is_err());
                    assert!(fs::rename(&primary, tmp.path().join("moved.to")).is_err());
                    return Err(eyre!(
                        "native mutation refused while it was being snapshotted"
                    ));
                }
                #[cfg(unix)]
                {
                    std::thread::sleep(Duration::from_millis(20));
                    let mut file = OpenOptions::new()
                        .write(true)
                        .truncate(true)
                        .open(&primary)
                        .wrap_err("open existing output for mutation")?;
                    file.write_all(MUTATED).wrap_err("mutate existing output")?;
                    file.sync_all().wrap_err("sync mutated existing output")?;
                    Ok(())
                }
            })
            .expect_err("same-length mutation during snapshotting must fail closed");

        assert!(error.to_string().contains("while it was being snapshotted"));
        #[cfg(unix)]
        assert_eq!(fs::read(&primary).expect("read mutated output"), MUTATED);
        #[cfg(windows)]
        assert_eq!(
            fs::read(&primary).expect("read pinned original output"),
            ORIGINAL
        );
    }
    #[test]
    fn policy_artifact_writer_revalidates_snapshot_before_publish() {
        const ORIGINAL: &[u8] = b"existing-output";
        const MUTATED: &[u8] = b"EXISTING-OUTPUT";
        assert_eq!(ORIGINAL.len(), MUTATED.len());
        let tmp = policy_output_tempdir();
        let primary = tmp.path().join("receipt.to");
        fs::write(&primary, ORIGINAL).expect("write existing output");
        let artifacts = [PolicyArtifactBytes {
            target: &primary,
            label: "RPT",
            bytes: b"replacement",
        }];

        let error = publish_policy_artifacts_with_hooks(
            &artifacts,
            || Ok(()),
            |_| {
                std::thread::sleep(Duration::from_millis(20));
                let mut file = OpenOptions::new()
                    .write(true)
                    .truncate(true)
                    .open(&primary)
                    .wrap_err("open snapshotted output for mutation")?;
                file.write_all(MUTATED)
                    .wrap_err("mutate snapshotted output")?;
                file.sync_all().wrap_err("sync mutated output")?;
                Ok(())
            },
        )
        .expect_err("a target changed after snapshotting must not be overwritten");

        assert!(
            error
                .to_string()
                .contains("after its rollback snapshot and before publication")
        );
        assert_eq!(fs::read(&primary).expect("read concurrent output"), MUTATED);
    }
    #[cfg(any(unix, windows))]
    #[test]
    fn policy_artifact_rollback_preserves_concurrent_replacement() {
        let tmp = policy_output_tempdir();
        let primary = tmp.path().join("receipt.to");
        let json = tmp.path().join("receipt.json");
        let foreign = tmp.path().join("foreign-output");
        fs::write(&foreign, b"foreign replacement").expect("stage foreign replacement");
        let artifacts = [
            PolicyArtifactBytes {
                target: &primary,
                label: "CEK receipt",
                bytes: b"framed-norito",
            },
            PolicyArtifactBytes {
                target: &json,
                label: "CEK receipt JSON",
                bytes: b"{}",
            },
        ];

        let error = publish_policy_artifacts_with_hooks(
            &artifacts,
            || Ok(()),
            |index| {
                if index == 1 {
                    atomic_replace_policy_artifact(&foreign, &primary)
                        .wrap_err("replace first output concurrently")?;
                    return Err(eyre!("injected second-output publish failure"));
                }
                Ok(())
            },
        )
        .expect_err("rollback must not clobber a concurrent replacement");

        let message = error.to_string();
        assert!(message.contains("injected second-output publish failure"));
        assert!(message.contains("rollback also failed"));
        assert!(message.contains("refusing rollback"));
        assert_eq!(
            fs::read(&primary).expect("read concurrent replacement"),
            b"foreign replacement"
        );
        assert!(!json.exists());
    }
    #[cfg(unix)]
    #[test]
    fn policy_output_snapshot_rejects_regular_to_fifo_swap_without_blocking() {
        let tmp = policy_output_tempdir();
        let primary = tmp.path().join("receipt.to");
        fs::write(&primary, b"existing-output").expect("write existing output");
        let mut replacement =
            stage_policy_artifact(&primary, "replacement", b"replacement").expect("stage output");
        let writer_path = primary.clone();
        let unblocker = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(1));
            let mut options = OpenOptions::new();
            options.write(true);
            set_policy_no_follow(&mut options);
            let _ = options.open(writer_path);
        });

        let started = std::time::Instant::now();
        let error = snapshot_policy_output_with_hooks(
            &primary,
            "RPT",
            &mut replacement,
            || {
                fs::remove_file(&primary).wrap_err("remove original output")?;
                let status = std::process::Command::new("mkfifo")
                    .arg(&primary)
                    .status()
                    .wrap_err("run mkfifo")?;
                if !status.success() {
                    return Err(eyre!("mkfifo failed with {status}"));
                }
                Ok(())
            },
            || Ok(()),
        )
        .expect_err("a FIFO substituted during snapshot open must fail closed");
        let elapsed = started.elapsed();
        unblocker.join().expect("join FIFO unblocker");

        assert!(error.to_string().contains("non-regular file"));
        assert!(
            elapsed < Duration::from_millis(900),
            "snapshot open blocked on a substituted FIFO for {elapsed:?}"
        );
    }
    #[cfg(unix)]
    #[test]
    fn policy_artifact_writer_preserves_existing_mode_on_replacement() {
        use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};

        let tmp = policy_output_tempdir();
        let primary = tmp.path().join("receipt.to");
        fs::write(&primary, b"existing-output").expect("write existing output");
        fs::set_permissions(&primary, fs::Permissions::from_mode(0o640))
            .expect("set existing output mode");
        let artifacts = [PolicyArtifactBytes {
            target: &primary,
            label: "RPT",
            bytes: b"replacement",
        }];

        publish_policy_artifacts_with_hook(&artifacts, || Ok(()))
            .expect("publish replacement output");

        assert_eq!(
            fs::read(&primary).expect("read replacement"),
            b"replacement"
        );
        assert_eq!(
            fs::metadata(&primary).expect("inspect replacement").mode() & 0o777,
            0o640
        );
    }
    #[cfg(windows)]
    #[test]
    fn policy_artifact_writer_replaces_existing_output_on_windows() {
        let tmp = policy_output_tempdir();
        let primary = tmp.path().join("receipt.to");
        fs::write(&primary, b"existing-output").expect("write existing output");
        let artifacts = [PolicyArtifactBytes {
            target: &primary,
            label: "RPT",
            bytes: b"replacement",
        }];

        publish_policy_artifacts_with_hook(&artifacts, || Ok(())).expect("replace existing output");

        assert_eq!(
            fs::read(&primary).expect("read replacement"),
            b"replacement"
        );
    }
    #[cfg(windows)]
    #[test]
    fn policy_artifact_writer_rejects_windows_reparse_target() {
        use std::os::windows::fs::symlink_file;

        let tmp = policy_output_tempdir();
        let victim = tmp.path().join("victim");
        let primary = tmp.path().join("receipt.to");
        fs::write(&victim, b"victim-bytes").expect("write victim");
        symlink_file(&victim, &primary).expect("create output reparse point");
        let artifacts = [PolicyArtifactBytes {
            target: &primary,
            label: "RPT",
            bytes: b"replacement",
        }];

        let error = publish_policy_artifacts_with_hook(&artifacts, || Ok(()))
            .expect_err("a reparse output target must fail closed");

        assert!(error.to_string().contains("reparse point"));
        assert_eq!(fs::read(&victim).expect("read victim"), b"victim-bytes");
    }
    #[cfg(unix)]
    #[test]
    fn policy_artifact_writer_rejects_symlink_target_without_following_it() {
        use std::os::unix::fs::symlink;

        let tmp = policy_output_tempdir();
        let victim = tmp.path().join("victim");
        let primary = tmp.path().join("receipt.to");
        let json = tmp.path().join("receipt.json");
        fs::write(&victim, b"victim-bytes").expect("write victim");
        symlink(&victim, &primary).expect("create output symlink");
        let artifacts = [
            PolicyArtifactBytes {
                target: &primary,
                label: "RPT",
                bytes: b"framed-norito",
            },
            PolicyArtifactBytes {
                target: &json,
                label: "RPT JSON",
                bytes: b"{}",
            },
        ];

        let error = publish_policy_artifacts_with_hook(&artifacts, || Ok(()))
            .expect_err("symlink target must fail closed");

        assert!(error.to_string().contains("must not be a symlink"));
        assert_eq!(fs::read(&victim).expect("read victim"), b"victim-bytes");
        assert!(!json.exists());
    }
    #[cfg(unix)]
    #[test]
    fn policy_artifact_writer_rechecks_late_second_target_before_publishing() {
        use std::os::unix::fs::symlink;

        let tmp = policy_output_tempdir();
        let primary = tmp.path().join("receipt.to");
        let json = tmp.path().join("receipt.json");
        let victim = tmp.path().join("victim");
        fs::write(&primary, b"old-primary").expect("write existing primary");
        fs::write(&victim, b"victim-bytes").expect("write victim");
        let artifacts = [
            PolicyArtifactBytes {
                target: &primary,
                label: "CEK receipt",
                bytes: b"new-primary",
            },
            PolicyArtifactBytes {
                target: &json,
                label: "CEK receipt JSON",
                bytes: b"{\"new\":true}",
            },
        ];

        let injected = std::cell::Cell::new(false);
        let error = publish_policy_artifacts_with_hook(&artifacts, || {
            symlink(&victim, &json).wrap_err("create late JSON output symlink")?;
            injected.set(true);
            Ok(())
        })
        .expect_err("late second-output substitution must fail before publication");

        assert!(
            injected.get(),
            "preflight must reach the late-target hook: {error:#}"
        );
        assert!(
            error.to_string().contains("must not be a symlink"),
            "{error:#}"
        );
        assert_eq!(
            fs::read(&primary).expect("read original primary"),
            b"old-primary"
        );
        assert_eq!(fs::read(&victim).expect("read victim"), b"victim-bytes");
        assert!(
            fs::read_dir(tmp.path())
                .expect("list output directory")
                .all(|entry| !entry
                    .expect("directory entry")
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".taikai-policy-")),
            "failed publication must clean every staging file"
        );
    }
    #[cfg(unix)]
    #[test]
    fn policy_artifact_writer_rejects_symlink_parent_before_staging_or_hooks() {
        use std::os::unix::fs::symlink;

        let tmp = policy_output_tempdir();
        let real = tmp.path().join("real");
        let alias = tmp.path().join("alias");
        fs::create_dir(&real).expect("direct output parent");
        validate_policy_output_target(&real.join("receipt.to"), "RPT")
            .expect("direct fixture must pass parent admission");
        symlink(&real, &alias).expect("indirect output parent");
        let target = alias.join("receipt.to");
        let artifacts = [PolicyArtifactBytes {
            target: &target,
            label: "RPT",
            bytes: b"replacement",
        }];
        let hook_reached = std::cell::Cell::new(false);
        let error = publish_policy_artifacts_with_hook(&artifacts, || {
            hook_reached.set(true);
            Ok(())
        })
        .expect_err("an indirect output parent must fail before staging");

        assert!(
            error.to_string().contains("parent")
                && error
                    .to_string()
                    .contains("must not be a symlink or reparse point"),
            "{error:#}",
        );
        assert!(!hook_reached.get());
        assert!(
            fs::read_dir(&real)
                .expect("unchanged real parent")
                .next()
                .is_none(),
            "parent rejection must not stage or publish any output",
        );
    }
    #[test]
    fn cek_receipt_binding_rejects_mismatched_rpt_scope() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let receipt_path = tmp.path().join("cek.to");
        let receipt = CekRotationReceiptV1 {
            schema_version: CEK_ROTATION_RECEIPT_VERSION_V1,
            event_id: TaikaiEventId::new(Name::from_str("other-event").expect("event")),
            stream_id: TaikaiStreamId::new(Name::from_str("stream").expect("stream")),
            kms_profile: "kms/default".to_string(),
            new_wrap_key_label: "wrap-v2".to_string(),
            previous_wrap_key_label: Some("wrap-v1".to_string()),
            hkdf_salt: [0xA5; 32],
            effective_segment_sequence: 7,
            issued_at_unix: 1_700_000_000,
            notes: None,
        };
        fs::write(
            &receipt_path,
            norito::to_bytes(&receipt).expect("encode receipt"),
        )
        .expect("write receipt");
        let event = TaikaiEventId::new(Name::from_str("expected-event").expect("event"));
        let stream = TaikaiStreamId::new(Name::from_str("stream").expect("stream"));

        let error = validate_cek_receipt_binding(&receipt_path, &event, &stream)
            .expect_err("mismatched receipt scope must fail");
        assert!(error.to_string().contains("does not match RPT scope"));
    }
    #[test]
    fn cek_receipt_binding_rejects_oversized_policy_document() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let receipt_path = tmp.path().join("oversized-cek.to");
        File::create(&receipt_path)
            .expect("create oversized receipt")
            .set_len(taikai_bundle::MAX_TAIKAI_POLICY_DOCUMENT_BYTES + 1)
            .expect("size oversized receipt");
        let event = TaikaiEventId::new(Name::from_str("expected-event").expect("event"));
        let stream = TaikaiStreamId::new(Name::from_str("stream").expect("stream"));

        let error = validate_cek_receipt_binding(&receipt_path, &event, &stream)
            .expect_err("oversized CEK receipt must fail before decoding");

        assert!(error.to_string().contains("policy document limit"));
    }
    #[test]
    fn ensure_codec_validation_matches_track_kind() {
        assert!(ensure_video_codec(&TaikaiCodec::Av1Main).is_ok());
        assert!(ensure_video_codec(&TaikaiCodec::AacLc).is_err());
        assert!(ensure_audio_codec(&TaikaiCodec::Opus).is_ok());
        assert!(ensure_audio_codec(&TaikaiCodec::AvcHigh).is_err());
    }
    #[test]
    fn build_track_metadata_enforces_required_fields() {
        let mut base = sample_args();
        let built = build_track_metadata(&base).expect("video track");
        assert_eq!(built.kind, TaikaiTrackKind::Video);
        assert_eq!(built.resolution.unwrap().width, 1920, "resolution width");
        base.resolution = None;
        assert!(build_track_metadata(&base).is_err());
        let mut audio = sample_args();
        audio.track_kind = CliTrackKind::Audio;
        audio.codec = "aac-lc".into();
        audio.resolution = None;
        audio.audio_layout = Some("stereo".into());
        let built_audio = build_track_metadata(&audio).expect("audio track");
        assert_eq!(built_audio.kind, TaikaiTrackKind::Audio);
        assert_eq!(built_audio.audio_layout.unwrap(), TaikaiAudioLayout::Stereo);
        audio.audio_layout = None;
        assert!(build_track_metadata(&audio).is_err());
        let mut data = sample_args();
        data.track_kind = CliTrackKind::Data;
        data.codec = "custom:id3".into();
        data.resolution = None;
        data.audio_layout = None;
        let built_data = build_track_metadata(&data).expect("data track");
        assert_eq!(built_data.kind, TaikaiTrackKind::Data);
        assert!(built_data.resolution.is_none());
    }
    #[test]
    fn ladder_preset_store_exposes_defaults() {
        let store = LadderPresetStore::load(None).expect("store");
        let preset = store
            .get("fhd-1080p-av1")
            .expect("preset missing from catalog");
        assert_eq!(preset.track_kind, CliTrackKind::Video);
        assert_eq!(preset.bitrate_kbps, 8_000);
    }
    #[test]
    fn extension_matcher_filters_extensions() {
        let matcher =
            ExtensionMatcher::new(&["m4s".into(), "cmfv".into()]).expect("matcher config");
        assert!(matcher.matches(Path::new("segment0001.m4s")));
        assert!(matcher.matches(Path::new("demo.cmfv")));
        assert!(!matcher.matches(Path::new("notes.txt")));
    }
    #[test]
    fn sanitize_slug_rewrites_problematic_chars() {
        assert_eq!(sanitize_slug("foo bar#baz"), "foo_bar_baz");
        assert_eq!(sanitize_slug("中継_stream"), "___stream");
    }
    #[test]
    fn ingest_edge_log_writer_emits_ndjson() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let log_path = tmp.path().join("edge.ndjson");
        let fragment = tmp.path().join("segment.m4s");
        let mut writer = EdgeLogWriter::create(&log_path).expect("writer");
        let entry = EdgeLogEntry {
            fragment: fragment.clone(),
            protocol: EdgeProtocol::Rtmp,
            sequence: 3,
            segment_start_pts: 2_000_000,
            wallclock_unix_ms: 1_700_000_123_000,
            drift_ms: -50,
            ingest_node_id: Some("edge-a".to_string()),
        };
        writer.write_entry(&entry).expect("write log");
        let contents = fs::read_to_string(&log_path).expect("log contents");
        let value: Value = json::from_str(contents.trim()).expect("parse log");
        let map = value.as_object().expect("log entry object");
        assert_eq!(
            map.get("fragment").and_then(Value::as_str),
            Some(path_to_string(&fragment).as_str())
        );
        assert_eq!(map.get("protocol").and_then(Value::as_str), Some("rtmp"));
        assert_eq!(map.get("sequence").and_then(Value::as_u64), Some(3));
        assert_eq!(
            map.get("wallclock_unix_ms").and_then(Value::as_u64),
            Some(1_700_000_123_000)
        );
        assert_eq!(map.get("drift_ms").and_then(Value::as_i64), Some(-50));
        assert_eq!(
            map.get("ingest_node_id").and_then(Value::as_str),
            Some("edge-a")
        );
    }
    #[test]
    fn ingest_edge_summary_writes_report() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let layout =
            EdgeOutputLayout::new(Some(tmp.path().join("edge_out"))).expect("layout created");
        let mut acc = DriftAccumulator::new();
        acc.record(-10);
        acc.record(5);
        let summary = acc
            .into_summary(EdgeProtocol::Srt, 2, 11, 1_700_000_000_000)
            .with_output(&layout, 0, 2_000)
            .with_node(Some("node-1"));
        summary
            .write(&layout.drift_summary_path)
            .expect("write summary");
        let contents = fs::read_to_string(&layout.drift_summary_path).expect("summary contents");
        let value: Value = json::from_str(&contents).expect("parse summary");
        let map = value.as_object().expect("summary object");
        assert_eq!(map.get("segments").and_then(Value::as_u64), Some(2));
        assert_eq!(map.get("drift_min_ms").and_then(Value::as_i64), Some(-10));
        assert_eq!(map.get("drift_max_ms").and_then(Value::as_i64), Some(5));
        assert_eq!(
            map.get("ingest_node_id").and_then(Value::as_str),
            Some("node-1")
        );
        assert_eq!(
            map.get("fragment_dir").and_then(Value::as_str),
            Some(path_to_string(&layout.fragments_dir).as_str())
        );
    }
    #[test]
    fn cek_hkdf_salt_accepts_explicit_hex() {
        let salt = build_cek_hkdf_salt(Some(&"ab".repeat(32))).expect("explicit salt");
        assert_eq!(salt, [0xAB; 32]);
    }
    #[test]
    fn cek_hkdf_salt_rejects_explicit_all_zero_value() {
        let err = build_cek_hkdf_salt(Some(&"00".repeat(32)))
            .expect_err("all-zero explicit salt must be rejected");
        assert!(err.to_string().contains("must not be all zero"));
    }
    #[test]
    fn cek_hkdf_salt_random_path_reads_os_entropy() {
        let salt = build_cek_hkdf_salt(None).expect("OS RNG should seed CEK salt RNG");
        assert_eq!(salt.len(), 32);
    }
    #[test]
    fn cek_hkdf_salt_random_path_reports_rng_failure() {
        let err = random_cek_hkdf_salt_with_rng(&mut FailingTryRng)
            .expect_err("RNG failure should surface");
        assert!(err.to_string().contains("Taikai CEK HKDF salt"));
        assert!(err.to_string().contains("failing Taikai CEK salt RNG"));
    }
    #[test]
    fn build_edge_rng_seeded_path_is_deterministic() {
        let mut first = build_edge_rng(Some(42)).expect("seeded edge RNG");
        let mut second = build_edge_rng(Some(42)).expect("seeded edge RNG");
        assert_eq!(first.next_u64(), second.next_u64());
    }
    #[test]
    fn build_edge_rng_unseeded_path_reads_os_entropy() {
        let mut rng = build_edge_rng(None).expect("OS RNG should seed Taikai edge RNG");
        let mut bytes = [0u8; 32];
        rng.fill_bytes(&mut bytes);
    }
    fn sample_args() -> BundleArgs {
        BundleArgs {
            payload: PathBuf::from("payload"),
            car_out: PathBuf::from("car"),
            envelope_out: PathBuf::from("envelope"),
            indexes_out: None,
            ingest_metadata_out: None,
            event_id: "event".into(),
            stream_id: "stream".into(),
            rendition_id: "rendition".into(),
            track_kind: CliTrackKind::Video,
            codec: "av1-main".into(),
            bitrate_kbps: 2_000,
            resolution: Some("1920x1080".into()),
            audio_layout: None,
            segment_sequence: 1,
            segment_start_pts: 0,
            segment_duration: 1_000_000,
            wallclock_unix_ms: 1_700_000_000_000,
            manifest_hash: "aa".repeat(32),
            da_chunk_size: 262_144,
            storage_ticket: "bb".repeat(32),
            ingest_latency_ms: None,
            live_edge_drift_ms: None,
            ingest_node_id: None,
            metadata_json: None,
        }
    }
}
