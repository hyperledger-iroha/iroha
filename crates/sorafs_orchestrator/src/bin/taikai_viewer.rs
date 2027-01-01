//! Play a paid Taikai stream from its storage operators, or verify local artifacts.
//!
//! The viewer turns verified CMAF fragments into HLS. The publisher and the stream are
//! pinned independently of the media, so no operator has to be trusted. Unpinned input is
//! limited to offline consistency checks and synthetic telemetry.
#![allow(unexpected_cfgs)]
#[path = "taikai_viewer/hls.rs"]
mod hls;
#[path = "taikai_viewer/live.rs"]
mod live;
#[path = "taikai_viewer/playback.rs"]
mod playback;
#[path = "taikai_viewer/remote.rs"]
mod remote;
use iroha_data_model::da::manifest::DaManifestV1;
use iroha_data_model::taikai::{
    CEK_ROTATION_RECEIPT_VERSION_V1, CekRotationReceiptV1, TaikaiEventId, TaikaiSegmentEnvelopeV1,
    TaikaiStreamId,
};
use iroha_fs::FileMetadata;
use iroha_telemetry::metrics::Metrics;
use norito::{
    decode_from_bytes, json,
    json::{Map, Value},
};
use rand::{rand_core::TryRng, rngs::SysRng};
#[cfg(unix)]
use sorafs_car::platform_no_follow_flag;
use sorafs_car::taikai::{
    DEFAULT_DA_CHUNK_SIZE, MAX_TAIKAI_CAR_BYTES, validate_distinct_artifact_paths,
    validate_track_metadata, verify_taikai_car_retained,
};
use sorafs_car::taikai_publication::TAIKAI_ANCHOR_ENVELOPE_MAX_BYTES;
use sorafs_car::{ensure_output_parent_dir, set_no_follow_flag};
#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;
use std::{
    collections::HashMap,
    env,
    ffi::OsString,
    fs, io,
    io::Read,
    path::{Path, PathBuf},
    time::{Instant, SystemTime, UNIX_EPOCH},
};
const USAGE: &str = "\
Play or save a published stream. Nothing but the two pins is trusted.
  taikai_viewer --operator TORII_URL [--operator TORII_URL ...]
                --publisher-key KEY --stream-transaction-hash HASH --hls-out DIRECTORY
                [--live-window COUNT] [--exit-after-idle SECS] | --recording [--allow-gaps]
                [--init RENDITION=BLAKE3_HEX=PATH ...] [--metrics-out PATH] [--summary-out PATH]
  Live playback keeps the newest COUNT fragments (default 6) in DIRECTORY, which must be
  empty or hold the same stream. It runs until it is stopped, or until no fragment arrives
  for SECS seconds. Up to five minutes in which no operator answers do not count. --recording saves everything that the operators still retain. It fails if
  a fragment cannot be recovered from any of them, unless --allow-gaps marks it as a gap.

Verify local artifacts, repair lost ones and package a complete recording.
  taikai_viewer --segment envelope=PATH,car=PATH[,backup=PATH|shards=DIR][,manifest=PATH,ssm=PATH] [--segment ...]
                [--publisher-key KEY --stream-transaction-hash HASH] [--da-chunk-size BYTES]
                [--hls-out DIRECTORY] [--init RENDITION=BLAKE3_HEX=PATH ...]
                [--cluster LABEL] [--lane LABEL]
                [--rebuffer-events N] [--pq-health PCT] [--cek-receipt PATH] [--cek-fetch-ms N]
                [--alert ALERTNAME ...] [--metrics-out PATH] [--summary-out PATH]
  shards=DIR requires signed playback and a private Taikai source directory.
";
const TAIKAI_VIEWER_CEK_RECEIPT_MAX_BYTES: usize = 256 * 1024;

#[derive(Debug, Default)]
struct SegmentInput {
    manifest: Option<PathBuf>,
    ssm: Option<PathBuf>,
    backup: Option<PathBuf>,
    shards: Option<PathBuf>,
    envelope: PathBuf,
    car: PathBuf,
}
#[derive(Debug, Default)]
struct StreamStats {
    segments: u64,
    rebuffer_events: u64,
}
fn main() {
    if let Err(err) = run() {
        eprintln!("taikai_viewer: {err}");
        std::process::exit(1);
    }
}
fn run() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let args = parse_args()?;
    run_with_args(args)
}
fn run_with_args(args: ParsedArgs) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    if args.segments.is_empty() && args.remote.operators.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "at least one --operator or --segment entry is required",
        )
        .into());
    }
    args.playback.validate(&args)?;
    preflight_output_collisions(&args)?;
    if !args.remote.operators.is_empty() {
        return remote::run(args);
    }
    let started = Instant::now();
    let mut timeline = playback::Timeline::default();
    let mut repaired = 0_u64;
    let mut first_verified_us = None;
    let metrics = Metrics::default();
    let mut summaries: Vec<Value> = Vec::new();
    let mut stream_stats: HashMap<(TaikaiEventId, TaikaiStreamId), StreamStats> = HashMap::new();
    let mut stream_order: Vec<(TaikaiEventId, TaikaiStreamId)> = Vec::new();
    let mut viewed_streams: Vec<(TaikaiEventId, TaikaiStreamId)> = Vec::new();
    for segment in &args.segments {
        let envelope = load_envelope(&segment.envelope)?;
        let manifest = args.playback.authenticate(segment, &envelope)?;
        if manifest.is_some()
            && let Some((event, stream)) = viewed_streams.first()
            && (event != &envelope.event_id || stream != &envelope.stream_id)
        {
            return Err("a pinned Taikai opening must cover a single event and stream".into());
        }
        let width = manifest
            .as_ref()
            .map(|m| m.chunk_size)
            .or(args.playback.da_chunk_size)
            .unwrap_or(DEFAULT_DA_CHUNK_SIZE);
        let mut path = segment.car.as_path();
        let mut retried = false;
        let mut parity_read = None;
        loop {
            let bytes = if retried && segment.shards.is_some() {
                let manifest = manifest
                    .as_ref()
                    .ok_or("shard repair requires a signed manifest")?;
                let (bytes, count) = recover_car(path, &envelope, manifest)?;
                parity_read = Some(count);
                Ok(bytes)
            } else {
                read_bounded_regular_file(path, "Taikai CAR", MAX_TAIKAI_CAR_BYTES)
            };
            let result = match &bytes {
                Ok(bytes) => validate_car(&envelope, bytes, path, width, manifest.as_ref()),
                Err(err) => Err(io::Error::new(err.kind(), err.to_string()).into()),
            };
            match result {
                Ok(verified) => {
                    first_verified_us.get_or_insert_with(|| {
                        u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX)
                    });
                    // Without an output directory only the timestamps matter.
                    let mut payload = Vec::new();
                    if args.playback.output.is_some() {
                        verified.payload_reader().read_to_end(&mut payload)?;
                    }
                    let digest = verified.payload_digest();
                    timeline.push(&envelope, &payload, digest, &args.playback)?;
                    if retried {
                        repaired += 1;
                    }
                    break;
                }
                Err(error) => {
                    if !retried
                        && let Some(backup) =
                            segment.backup.as_deref().or(segment.shards.as_deref())
                    {
                        retried = true;
                        path = backup;
                        continue;
                    }
                    return Err(error);
                }
            }
        }
        if !viewed_streams.iter().any(|(event_id, stream_id)| {
            event_id == &envelope.event_id && stream_id == &envelope.stream_id
        }) {
            viewed_streams.push((envelope.event_id.clone(), envelope.stream_id.clone()));
        }
        let render_name = envelope.rendition_id.to_string();
        let stream = envelope.stream_id.to_string();
        let stream_key = (envelope.event_id.clone(), envelope.stream_id.clone());
        if !stream_stats.contains_key(&stream_key) {
            stream_order.push(stream_key.clone());
        }
        let stats = stream_stats.entry(stream_key).or_default();
        stats.segments += 1;
        let ingest = &envelope.ingest;
        let instrumentation = &envelope.instrumentation;
        let mut entry = Map::new();
        entry.insert("event".into(), Value::from(envelope.event_id.to_string()));
        entry.insert("stream".into(), Value::from(stream));
        entry.insert("rendition".into(), Value::from(render_name));
        entry.insert("sequence".into(), Value::from(envelope.segment_sequence));
        let source = Value::from(path.to_string_lossy().into_owned());
        if let Some(count) = parity_read {
            entry.insert("car_path".into(), Value::Null);
            entry.insert("shards_path".into(), source);
            entry.insert("parity_shards_read".into(), Value::from(count));
        } else {
            entry.insert("car_path".into(), source);
        }
        entry.insert("repaired".into(), Value::from(retried));
        entry.insert("da_chunk_size".into(), Value::from(width));
        entry.insert(
            "car_digest_hex".into(),
            Value::from(hex::encode(ingest.car.car_digest.as_bytes())),
        );
        entry.insert(
            "car_size_bytes".into(),
            Value::from(ingest.car.car_size_bytes),
        );
        entry.insert(
            "chunk_count".into(),
            Value::from(u64::from(ingest.chunk_count)),
        );
        if let Some(latency) = instrumentation.encoder_to_ingest_latency_ms {
            entry.insert("encoder_to_ingest_latency_ms".into(), Value::from(latency));
        }
        if let Some(drift) = instrumentation.live_edge_drift_ms {
            entry.insert("live_edge_drift_ms".into(), Value::from(drift));
        }
        summaries.push(Value::Object(entry));
    }
    let mut staged_outputs = Vec::new();
    let recording = timeline.finish(&args.playback, false, &mut staged_outputs)?;
    let mut stream_name_counts: HashMap<TaikaiStreamId, usize> = HashMap::new();
    for (_, stream_id) in stream_stats.keys() {
        *stream_name_counts.entry(stream_id.clone()).or_default() += 1;
    }
    if let Some(first_stream) = stream_order.first()
        && let Some(first_stats) = stream_stats.get_mut(first_stream)
    {
        first_stats.rebuffer_events = args.rebuffer_events;
        if args.rebuffer_events > 0 {
            let stream_label = metric_stream_label(first_stream, &stream_name_counts);
            metrics.inc_taikai_viewer_rebuffer(&args.cluster, &stream_label, args.rebuffer_events);
        }
    }
    // An external HLS player owns playback telemetry. Locally verified fragments
    // do not imply any decodes, switches, rebuffer events or viewing time.
    if args.playback.publisher.is_none() {
        for (stream_key, stats) in &stream_stats {
            let stream_label = metric_stream_label(stream_key, &stream_name_counts);
            metrics.inc_taikai_viewer_segments(&args.cluster, &stream_label, stats.segments);
        }
    }
    if let Some(health) = args.pq_health {
        metrics.set_taikai_viewer_pq_health(&args.cluster, health);
    }
    let mut cek_summary: Option<Map> = None;
    if let Some(path) = args.cek_receipt.as_ref() {
        let observation = read_cek_receipt(path)?;
        if !viewed_streams.iter().any(|(event_id, stream_id)| {
            event_id == &observation.receipt.event_id && stream_id == &observation.receipt.stream_id
        }) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "CEK rotation receipt {} targets {}/{} which is absent from the viewed segments",
                    path.display(),
                    observation.receipt.event_id,
                    observation.receipt.stream_id
                ),
            )
            .into());
        }
        let measured_ms = observation.measured_ms;
        let age_seconds = observation.age_seconds;
        let applied_ms = args.cek_fetch_ms.unwrap_or(measured_ms);
        metrics.observe_taikai_viewer_cek_fetch_duration(&args.cluster, &args.lane, applied_ms);
        metrics.set_taikai_viewer_cek_rotation_age(&args.lane, age_seconds);
        let mut cek = Map::new();
        cek.insert(
            "path".into(),
            Value::from(path.to_string_lossy().into_owned()),
        );
        cek.insert(
            "event".into(),
            Value::from(observation.receipt.event_id.to_string()),
        );
        cek.insert(
            "stream".into(),
            Value::from(observation.receipt.stream_id.to_string()),
        );
        cek.insert("duration_ms".into(), Value::from(u64::from(applied_ms)));
        cek.insert(
            "measured_duration_ms".into(),
            Value::from(u64::from(measured_ms)),
        );
        cek.insert("rotation_age_seconds".into(), Value::from(age_seconds));
        cek_summary = Some(cek);
    }
    for alertname in &args.alerts {
        metrics.inc_taikai_viewer_alert_firing(&args.cluster, alertname);
    }
    let mut metrics_text = metrics.try_to_string()?;
    let first_verified_us = first_verified_us.unwrap_or_default();
    if args.playback.publisher.is_some() {
        metrics_text.push_str(&format!(
            "\ntaikai_viewer_publisher_verified_segments_total {}\n",
            summaries.len()
        ));
    }
    metrics_text.push_str(&format!(
        "\ntaikai_viewer_first_verified_microseconds {first_verified_us}\ntaikai_viewer_repaired_segments_total {repaired}\n"
    ));
    let summary_text = if args.summary_out.is_some() {
        let mut root = Map::new();
        root.insert("cluster".into(), Value::from(args.cluster));
        root.insert("lane".into(), Value::from(args.lane));
        let mode = if args.playback.publisher.is_some() {
            "pinned_publisher"
        } else {
            "offline_fixture"
        };
        root.insert("verification".into(), Value::from(mode));
        root.insert("first_verified_us".into(), Value::from(first_verified_us));
        root.insert("repaired_segments".into(), Value::from(repaired));
        root.insert(
            "max_track_skew_us".into(),
            Value::from(recording.max_skew_micros),
        );
        if let Some(health) = args.pq_health {
            root.insert("pq_health_percent".into(), Value::from(health));
        }
        root.insert(
            "rebuffer_events_applied".into(),
            Value::from(args.rebuffer_events),
        );
        if let Some(cek) = cek_summary {
            root.insert("cek".into(), Value::Object(cek));
        }
        if let Some(path) = args.metrics_out.as_ref() {
            root.insert(
                "metrics_out".into(),
                Value::from(path.to_string_lossy().into_owned()),
            );
        }
        if !args.alerts.is_empty() {
            root.insert(
                "alerts".into(),
                Value::Array(args.alerts.iter().cloned().map(Value::from).collect()),
            );
        }
        root.insert("segments".into(), Value::Array(summaries));
        Some(json::to_json_pretty(&Value::Object(root))?)
    } else {
        None
    };

    if let Some(path) = args.metrics_out.as_ref() {
        staged_outputs.push(StagedOutput::prepare(
            path,
            "metrics output",
            metrics_text.as_bytes(),
        )?);
    }
    if let (Some(path), Some(rendered)) = (args.summary_out.as_ref(), summary_text.as_ref()) {
        staged_outputs.push(StagedOutput::prepare(
            path,
            "summary output",
            rendered.as_bytes(),
        )?);
    }
    publish_staged_outputs(staged_outputs)?;
    if args.metrics_out.is_none() {
        println!("{metrics_text}");
    }
    Ok(())
}
fn metric_stream_label(
    stream: &(TaikaiEventId, TaikaiStreamId),
    stream_name_counts: &HashMap<TaikaiStreamId, usize>,
) -> String {
    if stream_name_counts
        .get(&stream.1)
        .copied()
        .unwrap_or_default()
        > 1
    {
        // `Name` reserves `@`, so the scoped label cannot collide with an ordinary stream name.
        format!("{}@{}", stream.0, stream.1)
    } else {
        stream.1.to_string()
    }
}
struct OutputVersion {
    metadata: FileMetadata,
    digest: blake3::Hash,
}

fn changed_output(path: &Path) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        format!(
            "viewer output `{}` changed during publication",
            path.display()
        ),
    )
}

fn require_output_version(path: &Path, file: &fs::File, expected: &FileMetadata) -> io::Result<()> {
    for current in [
        FileMetadata::of(file)?,
        FileMetadata::symlink_metadata(path)?,
    ] {
        if !current.is_file()
            || bounded_input_metadata_is_indirect(&current)
            || current.links() != expected.links()
            || !bounded_input_metadata_unchanged(expected, &current)
        {
            return Err(changed_output(path));
        }
    }
    Ok(())
}

impl OutputVersion {
    /// Reopen only during the operation, so long recordings do not exhaust descriptors.
    fn verify(&self, path: &Path) -> io::Result<fs::File> {
        let mut file = open_bounded_input(path)?;
        require_output_version(path, &file, &self.metadata)?;
        let mut digest = blake3::Hasher::new();
        digest.update_reader(file.by_ref().take(self.metadata.len()))?;
        if digest.count() != self.metadata.len() || digest.finalize() != self.digest {
            return Err(changed_output(path));
        }
        require_output_version(path, &file, &self.metadata)?;
        Ok(file)
    }
}

struct StagedOutput {
    target_path: PathBuf,
    temporary_path: Option<PathBuf>,
    label: String,
    version: OutputVersion,
}
impl StagedOutput {
    fn prepare(path: &Path, label: &str, bytes: &[u8]) -> io::Result<Self> {
        Self::from_reader(path, label, bytes)
    }
    fn from_reader(path: &Path, label: &str, reader: impl Read) -> io::Result<Self> {
        Self::stage(path, label, reader, None)
    }
    /// Stage media or a playlist. It is public and is usually served by another user.
    fn prepare_public(path: &Path, label: &str, bytes: &[u8]) -> io::Result<Self> {
        #[cfg(unix)]
        let permissions = Some(std::os::unix::fs::PermissionsExt::from_mode(0o644));
        #[cfg(not(unix))]
        let permissions = None;
        Self::stage(path, label, bytes, permissions)
    }
    fn stage(
        path: &Path,
        label: &str,
        mut reader: impl Read,
        permissions: Option<fs::Permissions>,
    ) -> io::Result<Self> {
        use std::io::Write as _;

        validate_output_path(path)?;
        ensure_output_parent_dir(path)?;
        validate_output_path(path)?;
        let (temporary_path, mut file) = create_temporary_output(path, label)?;
        // Hash the incoming bytes, never a later read from the staging path.
        // Files can be waiting on disk for the rest of a long recording.
        let mut digest = blake3::Hasher::new();
        let result = (|| {
            let mut buffer = [0_u8; 16 * 1024];
            loop {
                let n = match reader.read(&mut buffer) {
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                    result => result?,
                };
                if n == 0 {
                    break;
                }
                file.write_all(&buffer[..n])?;
                digest.update(&buffer[..n]);
            }
            if let Some(permissions) = permissions {
                file.set_permissions(permissions)?;
            }
            file.sync_all()?;
            FileMetadata::of(&file)
        })();
        drop(file);
        let metadata = result.map_err(|err| {
            let _ = fs::remove_file(&temporary_path);
            io::Error::new(
                err.kind(),
                format!("failed to write {label} `{}`: {err}", path.display()),
            )
        })?;
        if let Err(err) = validate_output_path(path) {
            let _ = fs::remove_file(&temporary_path);
            return Err(err);
        }
        let output = Self {
            target_path: path.to_path_buf(),
            temporary_path: Some(temporary_path),
            label: label.to_owned(),
            version: OutputVersion {
                metadata,
                digest: digest.finalize(),
            },
        };
        if output.version.metadata.len() != digest.count() || output.version.metadata.links() != 1 {
            return Err(changed_output(path));
        }
        Ok(output)
    }
    fn validate_target(&self) -> io::Result<()> {
        validate_output_path(&self.target_path)
    }
    fn publish(&mut self, expected: Option<&OutputVersion>) -> io::Result<()> {
        self.validate_target()?;
        let Some(temporary_path) = self.temporary_path.as_ref() else {
            return Err(io::Error::other(format!(
                "{} `{}` has no staged temporary file",
                self.label,
                self.target_path.display()
            )));
        };
        let file = self.version.verify(temporary_path)?;
        let result = if let Some(previous) = expected {
            let destination = previous.verify(&self.target_path)?;
            require_output_version(temporary_path, &file, &self.version.metadata)?;
            require_output_version(&self.target_path, &destination, &previous.metadata)?;
            fs::rename(temporary_path, &self.target_path)
        } else {
            // No previous destination was snapshotted. Never replace a late arrival.
            tempfile::TempPath::try_from_path(temporary_path)?
                .persist_noclobber(&self.target_path)
                .map_err(|error| error.error)
        };
        result.map_err(|err| {
            io::Error::new(
                err.kind(),
                format!(
                    "failed to atomically publish {} `{}`: {err}",
                    self.label,
                    self.target_path.display()
                ),
            )
        })?;
        self.temporary_path = None;
        // Renaming can update ctime. Identity, length and modification time
        // must still match the staging handle, and the link must name it.
        let published = FileMetadata::symlink_metadata(&self.target_path)?;
        if published.identity() != self.version.metadata.identity()
            || published.links() != 1
            || published.len() != self.version.metadata.len()
            || published.modified()? != self.version.metadata.modified()?
        {
            return Err(changed_output(&self.target_path));
        }
        require_output_version(&self.target_path, &file, &published)?;
        self.version.metadata = published;
        Ok(())
    }
}
impl Drop for StagedOutput {
    fn drop(&mut self) {
        if let Some(path) = self.temporary_path.take() {
            let _ = fs::remove_file(path);
        }
    }
}
fn publish_staged_outputs(staged: Vec<StagedOutput>) -> io::Result<()> {
    publish_staged_outputs_with_hook(staged, |_, _| Ok(()))
}
fn publish_staged_outputs_with_hook<F>(
    mut staged: Vec<StagedOutput>,
    mut before_publish: F,
) -> io::Result<()>
where
    F: FnMut(usize, &mut StagedOutput) -> io::Result<()>,
{
    for output in &staged {
        output.validate_target()?;
    }
    let mut backups = Vec::with_capacity(staged.len());
    for output in &staged {
        backups.push(snapshot_output(output)?);
    }

    for index in 0..staged.len() {
        let previous = backups[index].as_ref().map(|backup| &backup.original);
        let result = before_publish(index, &mut staged[index])
            .and_then(|()| staged[index].publish(previous));
        if let Err(err) = result {
            let published = index + usize::from(staged[index].temporary_path.is_none());
            let rollback_error = rollback_outputs(&staged, &mut backups, published);
            let mut message = format!(
                "failed to publish output transaction at {} `{}`: {err}",
                staged[index].label,
                staged[index].target_path.display()
            );
            if let Err(rollback_error) = rollback_error {
                message.push_str(&format!("; rollback also failed: {rollback_error}"));
            }
            return Err(io::Error::new(err.kind(), message));
        }
    }
    Ok(())
}
struct OutputSnapshot {
    original: OutputVersion,
    backup: StagedOutput,
}

fn snapshot_output(output: &StagedOutput) -> io::Result<Option<OutputSnapshot>> {
    snapshot_output_with_hook(output, || Ok(()))
}

fn snapshot_output_with_hook(
    output: &StagedOutput,
    after_copy: impl FnOnce() -> io::Result<()>,
) -> io::Result<Option<OutputSnapshot>> {
    let metadata = match FileMetadata::symlink_metadata(&output.target_path) {
        Ok(metadata) => metadata,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(err) => {
            return Err(io::Error::new(
                err.kind(),
                format!(
                    "failed to inspect existing {} `{}`: {err}",
                    output.label,
                    output.target_path.display()
                ),
            ));
        }
    };
    if bounded_input_metadata_is_indirect(&metadata) || !metadata.is_file() {
        return Err(io::Error::other(format!(
            "{} `{}` must be a regular file and must not be a symlink",
            output.label,
            output.target_path.display()
        )));
    }
    let mut file = open_bounded_input(&output.target_path).map_err(|err| {
        io::Error::new(
            err.kind(),
            format!(
                "failed to open existing {} `{}`: {err}",
                output.label,
                output.target_path.display()
            ),
        )
    })?;
    require_output_version(&output.target_path, &file, &metadata)?;
    let snapshot_label = format!("{} rollback snapshot", output.label);
    let backup = StagedOutput::stage(
        &output.target_path,
        &snapshot_label,
        file.by_ref().take(metadata.len()),
        Some(metadata.permissions()),
    )?;
    after_copy()?;
    require_output_version(&output.target_path, &file, &metadata)?;
    if backup.version.metadata.len() != metadata.len() {
        return Err(changed_output(&output.target_path));
    }
    Ok(Some(OutputSnapshot {
        original: OutputVersion {
            metadata,
            digest: backup.version.digest,
        },
        backup,
    }))
}
fn rollback_outputs(
    staged: &[StagedOutput],
    backups: &mut [Option<OutputSnapshot>],
    published: usize,
) -> io::Result<()> {
    let mut failures = Vec::new();
    for index in (0..published).rev() {
        let target = &staged[index].target_path;
        let version = &staged[index].version;
        let result = match backups[index].as_mut() {
            Some(snapshot) => snapshot.backup.publish(Some(version)),
            None => version
                .verify(target)
                .and_then(|_file| fs::remove_file(target)),
        };
        if let Err(err) = result {
            failures.push(format!("`{}`: {err}", target.display()));
        }
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "failed to restore viewer outputs: {}",
            failures.join(", ")
        )))
    }
}
/// Replace one small output file.
fn write_output_bytes(path: &Path, label: &str, bytes: &[u8]) -> io::Result<()> {
    publish_staged_outputs(vec![StagedOutput::prepare(path, label, bytes)?])
}
/// Whether [`create_temporary_output`] could have made this name.
fn is_temporary_output(name: &std::ffi::OsStr) -> bool {
    name.to_str()
        .and_then(|name| name.strip_prefix('.')?.rsplit_once(".tmp-"))
        .is_some_and(|(target, nonce)| {
            !target.is_empty()
                && nonce.len() == 32
                && nonce
                    .bytes()
                    .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
        })
}
/// Own a recording directory and remove what a killed recording has left in it. The files
/// would otherwise be stored together with the next recording.
///
/// # Errors
/// Refuses a directory that another recording is still using.
#[cfg(unix)]
fn claim_recording_directory(path: &Path) -> io::Result<fs::File> {
    fs::create_dir_all(path)?;
    let directory = fs::File::open(path)?;
    directory.try_lock().map_err(|_| {
        io::Error::new(
            io::ErrorKind::ResourceBusy,
            format!(
                "another recording is already writing to `{}`",
                path.display()
            ),
        )
    })?;
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        if is_temporary_output(&entry.file_name()) && entry.file_type()?.is_file() {
            fs::remove_file(entry.path())?;
        }
    }
    Ok(directory)
}
fn create_temporary_output(path: &Path, label: &str) -> io::Result<(PathBuf, fs::File)> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let file_name = path.file_name().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{label} path `{}` has no file name", path.display()),
        )
    })?;
    for _ in 0..16 {
        let mut nonce = [0_u8; 16];
        SysRng.try_fill_bytes(&mut nonce).map_err(|err| {
            io::Error::other(format!(
                "failed to generate temporary name for {label} `{}`: {err}",
                path.display()
            ))
        })?;
        let mut temporary_name = OsString::from(".");
        temporary_name.push(file_name);
        temporary_name.push(".tmp-");
        temporary_name.push(hex::encode(nonce));
        let temporary_path = parent.join(temporary_name);
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        options.mode(0o600);
        set_no_follow_flag(&mut options);
        match options.open(&temporary_path) {
            Ok(file) => return Ok((temporary_path, file)),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(err) => {
                return Err(io::Error::new(
                    err.kind(),
                    format!(
                        "failed to create temporary {label} beside `{}`: {err}",
                        path.display()
                    ),
                ));
            }
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        format!(
            "failed to allocate a unique temporary {label} beside `{}`",
            path.display()
        ),
    ))
}
fn validate_output_path(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => {
            if metadata.file_type().is_symlink() {
                return Err(io::Error::other(format!(
                    "output `{}` must not be a symlink",
                    path.display()
                )));
            }
            if !metadata.is_file() {
                return Err(io::Error::other(format!(
                    "output `{}` must be a regular file",
                    path.display()
                )));
            }
            if metadata.permissions().readonly() {
                return Err(io::Error::other(format!(
                    "output `{}` must be writable",
                    path.display()
                )));
            }
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
        Err(err) => {
            return Err(io::Error::new(
                err.kind(),
                format!("failed to inspect output `{}`: {err}", path.display()),
            ));
        }
    }
    if let Some(parent) = path.parent() {
        for ancestor in std::iter::once(parent).chain(parent.ancestors().skip(1)) {
            if ancestor.as_os_str().is_empty() {
                continue;
            }
            match fs::symlink_metadata(ancestor) {
                Ok(metadata) => {
                    if metadata.file_type().is_symlink() {
                        return Err(io::Error::other(format!(
                            "output parent `{}` must not be a symlink",
                            ancestor.display()
                        )));
                    }
                    if !metadata.is_dir() {
                        return Err(io::Error::other(format!(
                            "output parent `{}` must be a directory",
                            ancestor.display()
                        )));
                    }
                }
                Err(err) if err.kind() == io::ErrorKind::NotFound => {}
                Err(err) => {
                    return Err(io::Error::new(
                        err.kind(),
                        format!(
                            "failed to inspect output parent `{}`: {err}",
                            ancestor.display()
                        ),
                    ));
                }
            }
        }
    }
    Ok(())
}
#[cfg(any(target_os = "linux", target_os = "android"))]
fn platform_nonblocking_read_flag() -> i32 {
    0o4000
}
#[cfg(all(
    unix,
    not(any(target_os = "linux", target_os = "android")),
    any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly"
    )
))]
fn platform_nonblocking_read_flag() -> i32 {
    0x4
}
#[cfg(all(
    unix,
    not(any(
        target_os = "linux",
        target_os = "android",
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly"
    ))
))]
fn platform_nonblocking_read_flag() -> i32 {
    0
}
#[cfg(unix)]
fn open_bounded_input(path: &Path) -> io::Result<fs::File> {
    let no_follow = platform_no_follow_flag();
    let nonblocking = platform_nonblocking_read_flag();
    if no_follow == 0 || nonblocking == 0 {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "secure direct-file input opens are unavailable on this Unix target",
        ));
    }
    let mut options = fs::OpenOptions::new();
    options.read(true).custom_flags(no_follow | nonblocking);
    options.open(path)
}
#[cfg(windows)]
fn open_bounded_input(path: &Path) -> io::Result<fs::File> {
    use std::os::windows::fs::OpenOptionsExt as _;
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    let mut options = fs::OpenOptions::new();
    options
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    options.open(path)
}
#[cfg(not(any(unix, windows)))]
fn open_bounded_input(_path: &Path) -> io::Result<fs::File> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "secure direct-file input opens are unavailable on this platform",
    ))
}
fn bounded_input_metadata_is_indirect(metadata: &fs::Metadata) -> bool {
    if metadata.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt as _;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;
        return metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0;
    }
    #[cfg(not(windows))]
    false
}
fn bounded_input_metadata_same_identity(left: &FileMetadata, right: &FileMetadata) -> bool {
    left.identity() == right.identity()
}
/// The change time is left out, because backups, indexers and macOS move it without touching
/// the content. Whoever restores the other times still meets the digests and signatures.
#[cfg(unix)]
fn bounded_input_metadata_unchanged(left: &FileMetadata, right: &FileMetadata) -> bool {
    use std::os::unix::fs::MetadataExt as _;
    bounded_input_metadata_same_identity(left, right)
        && left.len() == right.len()
        && left.mtime() == right.mtime()
        && left.mtime_nsec() == right.mtime_nsec()
}
#[cfg(windows)]
fn bounded_input_metadata_unchanged(left: &FileMetadata, right: &FileMetadata) -> bool {
    use std::os::windows::fs::MetadataExt as _;
    bounded_input_metadata_same_identity(left, right)
        && left.file_size() == right.file_size()
        && left.last_write_time() == right.last_write_time()
        && left.creation_time() == right.creation_time()
}
#[cfg(not(any(unix, windows)))]
fn bounded_input_metadata_unchanged(_left: &FileMetadata, _right: &FileMetadata) -> bool {
    false
}
fn unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|now| u64::try_from(now.as_millis()).ok())
        .unwrap_or_default()
}
fn load_envelope(
    path: &Path,
) -> Result<TaikaiSegmentEnvelopeV1, Box<dyn std::error::Error + Send + Sync>> {
    decode_envelope(&read_bounded_regular_file(
        path,
        "Taikai segment envelope",
        TAIKAI_ANCHOR_ENVELOPE_MAX_BYTES,
    )?)
}
fn decode_envelope(
    bytes: &[u8],
) -> Result<TaikaiSegmentEnvelopeV1, Box<dyn std::error::Error + Send + Sync>> {
    if bytes.len() > TAIKAI_ANCHOR_ENVELOPE_MAX_BYTES {
        return Err("the Taikai envelope is too large".into());
    }
    let envelope: TaikaiSegmentEnvelopeV1 = decode_from_bytes(bytes)
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err.to_string()))?;
    if envelope.version != TaikaiSegmentEnvelopeV1::VERSION {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "unsupported Taikai segment envelope version {} (expected {})",
                envelope.version,
                TaikaiSegmentEnvelopeV1::VERSION
            ),
        )
        .into());
    }
    if norito::to_bytes(&envelope)? != bytes {
        return Err("noncanonical Taikai envelope frame".into());
    }
    validate_envelope(&envelope)?;
    Ok(envelope)
}
fn validate_envelope(envelope: &TaikaiSegmentEnvelopeV1) -> io::Result<()> {
    validate_track_metadata(&envelope.track).map_err(|err| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("invalid Taikai track metadata: {err}"),
        )
    })?;
    let duration = envelope.segment_duration.as_micros();
    if duration == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Taikai segment duration must be greater than zero",
        ));
    }
    envelope
        .segment_start_pts
        .as_micros()
        .checked_add(u64::from(duration))
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "Taikai segment presentation interval overflows u64",
            )
        })?;
    Ok(())
}
// The publisher's authenticated manifest is the only shard inventory.
// Rebuild the same canonical CAR in memory and submit it to validate_car,
// keeping both the damaged CAR and the source directory read-only.
fn recover_car(
    path: &Path,
    envelope: &TaikaiSegmentEnvelopeV1,
    manifest: &DaManifestV1,
) -> Result<(Vec<u8>, u64), Box<dyn std::error::Error + Send + Sync>> {
    let size = usize::try_from(envelope.ingest.car.car_size_bytes)?;
    if size > MAX_TAIKAI_CAR_BYTES || envelope.ingest.car.car_size_bytes < manifest.total_size {
        return Err("invalid signed Taikai CAR size for shard repair".into());
    }
    let source = iroha_fs::PrivateDirectory::open(path)?;
    if source.read("manifest.blake3", 32)?.as_slice() != envelope.ingest.manifest_hash.as_bytes() {
        return Err("shard directory does not match the signed Taikai manifest".into());
    }
    let mut parity_read = 0;
    let payload = sorafs_car::da_recovery::recover_payload(manifest, |chunk| {
        let bytes = source.read_optional(
            format!("chunk_{:05}.bin", chunk.index),
            chunk.length as usize,
        )?;
        if chunk.parity && bytes.is_some() {
            parity_read += 1;
        }
        Ok(bytes.map(|bytes| bytes.to_vec()))
    })?;
    let plan = sorafs_car::CarBuildPlan::single_file(&payload)?;
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(size)?;
    bytes.resize(size, 0);
    let stats = sorafs_car::CarWriter::new(&plan, &payload)?.write_to(bytes.as_mut_slice())?;
    if stats.car_size != envelope.ingest.car.car_size_bytes {
        return Err("recovered CAR differs from the signed length".into());
    }
    Ok((bytes, parity_read))
}

fn validate_car<'a>(
    envelope: &TaikaiSegmentEnvelopeV1,
    car_bytes: &'a [u8],
    path: &Path,
    da_chunk_size: u32,
    manifest: Option<&DaManifestV1>,
) -> Result<
    sorafs_car::verifier::VerifiedCanonicalCarV1<'a>,
    Box<dyn std::error::Error + Send + Sync>,
> {
    let (verified, retained) =
        verify_taikai_car_retained(car_bytes, da_chunk_size).map_err(|err| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "CAR canonical verification failed for {}: {err}",
                    path.display()
                ),
            )
        })?;
    if verified.car_pointer.car_digest != envelope.ingest.car.car_digest {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "CAR digest mismatch for {} (expected {}, got {})",
                path.display(),
                hex::encode(envelope.ingest.car.car_digest.as_bytes()),
                hex::encode(verified.car_pointer.car_digest.as_bytes())
            ),
        )
        .into());
    }
    if verified.car_pointer.car_size_bytes != envelope.ingest.car.car_size_bytes {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "CAR size mismatch for {} (expected {} bytes, got {} bytes)",
                path.display(),
                envelope.ingest.car.car_size_bytes,
                verified.car_pointer.car_size_bytes
            ),
        )
        .into());
    }
    if verified.car_pointer.cid_multibase != envelope.ingest.car.cid_multibase {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "CAR CID mismatch for {} (expected {}, got {})",
                path.display(),
                envelope.ingest.car.cid_multibase,
                verified.car_pointer.cid_multibase
            ),
        )
        .into());
    }
    if verified.chunk_root != envelope.ingest.chunk_root {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "DA chunk root mismatch for {} (expected {}, got {})",
                path.display(),
                hex::encode(envelope.ingest.chunk_root.as_bytes()),
                hex::encode(verified.chunk_root.as_bytes())
            ),
        )
        .into());
    }
    if verified.chunk_count != envelope.ingest.chunk_count {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "DA chunk count mismatch for {} (expected {}, got {})",
                path.display(),
                envelope.ingest.chunk_count,
                verified.chunk_count
            ),
        )
        .into());
    }
    if let Some(manifest) = manifest {
        if manifest.total_size != retained.stats().payload_bytes
            || manifest.chunk_size != da_chunk_size
            || manifest.blob_hash.as_bytes() != retained.payload_digest().as_bytes()
        {
            return Err("canonical CAR payload differs from the signed DA manifest".into());
        }
        // Validate the manifest's complete stripe geometry, then compare its source
        // inventory in payload order. Parity shards are absent from the media CAR.
        let plan = sorafs_car::build_plan_from_da_manifest(manifest)?;
        let mut reader = retained.payload_reader();
        for source in &plan.chunks {
            let mut digest = blake3::Hasher::new();
            digest.update_reader(reader.by_ref().take(u64::from(source.length)))?;
            if digest.finalize().as_bytes() != &source.digest {
                return Err("canonical CAR payload differs from the DA source inventory".into());
            }
        }
    }
    Ok(retained)
}
#[derive(Debug)]
struct CekReceiptObservation {
    receipt: CekRotationReceiptV1,
    measured_ms: u32,
    age_seconds: u64,
}
fn read_cek_receipt(
    path: &Path,
) -> Result<CekReceiptObservation, Box<dyn std::error::Error + Send + Sync>> {
    let start = Instant::now();
    let bytes = read_bounded_regular_file(
        path,
        "CEK rotation receipt",
        TAIKAI_VIEWER_CEK_RECEIPT_MAX_BYTES,
    )?;
    let decode_start = Instant::now();
    let receipt: CekRotationReceiptV1 = decode_from_bytes(&bytes)
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err.to_string()))?;
    if receipt.schema_version != CEK_ROTATION_RECEIPT_VERSION_V1 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "unsupported CEK rotation receipt version {} (expected {})",
                receipt.schema_version, CEK_ROTATION_RECEIPT_VERSION_V1
            ),
        )
        .into());
    }
    validate_cek_receipt(&receipt)?;
    let decode_elapsed = decode_start.elapsed();
    let duration_ms = start.elapsed().as_millis();
    let observed_ms = duration_ms.max(decode_elapsed.as_millis());
    let clamped_ms = observed_ms.min(u128::from(u32::MAX)) as u32;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let age = now.saturating_sub(receipt.issued_at_unix);
    Ok(CekReceiptObservation {
        receipt,
        measured_ms: clamped_ms,
        age_seconds: age,
    })
}
fn validate_cek_receipt(receipt: &CekRotationReceiptV1) -> io::Result<()> {
    receipt
        .validate()
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))
}
fn read_bounded_regular_file(path: &Path, label: &str, max_bytes: usize) -> io::Result<Vec<u8>> {
    read_bounded_regular_file_with_post_read(path, label, max_bytes, || {})
}
fn read_bounded_regular_file_with_post_read(
    path: &Path,
    label: &str,
    max_bytes: usize,
    post_read: impl FnOnce(),
) -> io::Result<Vec<u8>> {
    let before = FileMetadata::symlink_metadata(path).map_err(|err| {
        io::Error::new(
            err.kind(),
            format!("failed to inspect {label} `{}`: {err}", path.display()),
        )
    })?;
    if bounded_input_metadata_is_indirect(&before) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{label} `{}` must not be a symlink", path.display()),
        ));
    }
    if !before.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{label} `{}` must be a regular file", path.display()),
        ));
    }
    let max_bytes_u64 = u64::try_from(max_bytes).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{label} byte limit exceeds the platform file-size representation"),
        )
    })?;
    if before.len() > max_bytes_u64 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "{label} `{}` is {} bytes; maximum is {max_bytes}",
                path.display(),
                before.len()
            ),
        ));
    }
    let mut file = open_bounded_input(path).map_err(|err| {
        io::Error::new(
            err.kind(),
            format!("failed to open {label} `{}`: {err}", path.display()),
        )
    })?;
    let opened = FileMetadata::of(&file).map_err(|err| {
        io::Error::new(
            err.kind(),
            format!("failed to inspect {label} `{}`: {err}", path.display()),
        )
    })?;
    if bounded_input_metadata_is_indirect(&opened) || !opened.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{label} `{}` must be a regular file", path.display()),
        ));
    }
    let linked_after_open = FileMetadata::symlink_metadata(path).map_err(|err| {
        io::Error::new(
            err.kind(),
            format!("failed to re-inspect {label} `{}`: {err}", path.display()),
        )
    })?;
    if bounded_input_metadata_is_indirect(&linked_after_open)
        || !linked_after_open.is_file()
        || !bounded_input_metadata_unchanged(&before, &opened)
        || !bounded_input_metadata_unchanged(&opened, &linked_after_open)
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "{label} `{}` changed while it was being opened",
                path.display()
            ),
        ));
    }
    let read_limit = max_bytes_u64.checked_add(1).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{label} byte limit cannot be incremented safely"),
        )
    })?;
    let initial_capacity = usize::try_from(opened.len()).unwrap_or(max_bytes);
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(initial_capacity).map_err(|err| {
        io::Error::other(format!(
            "failed to reserve {initial_capacity} bytes for {label} `{}`: {err}",
            path.display()
        ))
    })?;
    Read::by_ref(&mut file)
        .take(read_limit)
        .read_to_end(&mut bytes)
        .map_err(|err| {
            io::Error::new(
                err.kind(),
                format!("failed to read {label} `{}`: {err}", path.display()),
            )
        })?;
    if bytes.len() > max_bytes {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "{label} `{}` grew beyond the {max_bytes}-byte maximum while being read",
                path.display()
            ),
        ));
    }
    post_read();
    let opened_after_read = FileMetadata::of(&file).map_err(|err| {
        io::Error::new(
            err.kind(),
            format!(
                "failed to re-inspect open {label} `{}`: {err}",
                path.display()
            ),
        )
    })?;
    let linked_after_read = FileMetadata::symlink_metadata(path).map_err(|err| {
        io::Error::new(
            err.kind(),
            format!("failed to re-inspect {label} `{}`: {err}", path.display()),
        )
    })?;
    if bounded_input_metadata_is_indirect(&linked_after_read)
        || !opened_after_read.is_file()
        || !linked_after_read.is_file()
        || !bounded_input_metadata_unchanged(&opened, &opened_after_read)
        || !bounded_input_metadata_unchanged(&opened_after_read, &linked_after_read)
        || u64::try_from(bytes.len()).ok() != Some(opened.len())
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "{label} `{}` changed while it was being read",
                path.display()
            ),
        ));
    }
    Ok(bytes)
}
struct ParsedArgs {
    playback: playback::Options,
    remote: remote::Remote,
    cluster: String,
    lane: String,
    rebuffer_events: u64,
    pq_health: Option<f64>,
    cek_receipt: Option<PathBuf>,
    cek_fetch_ms: Option<u32>,
    metrics_out: Option<PathBuf>,
    summary_out: Option<PathBuf>,
    segments: Vec<SegmentInput>,
    alerts: Vec<String>,
}
fn preflight_output_collisions(args: &ParsedArgs) -> io::Result<()> {
    let mut outputs = Vec::with_capacity(2);
    if let Some(path) = args.metrics_out.as_deref() {
        outputs.push(("metrics output", path));
    }
    if let Some(path) = args.summary_out.as_deref() {
        outputs.push(("summary output", path));
    }

    for (_, output_path) in &outputs {
        validate_output_path(output_path)?;
    }
    if let Some(directory) = args.playback.output.as_deref() {
        validate_output_path(&directory.join("master.m3u8"))?;
        outputs.push(("HLS directory", directory));
    }
    for (index, (left_label, left_path)) in outputs.iter().enumerate() {
        for (right_label, right_path) in &outputs[index + 1..] {
            require_distinct_paths(left_label, left_path, right_label, right_path)?;
        }
    }
    for (output_label, output_path) in outputs {
        for segment in &args.segments {
            require_distinct_paths(
                output_label,
                output_path,
                "segment envelope input",
                &segment.envelope,
            )?;
            require_distinct_paths(output_label, output_path, "segment CAR input", &segment.car)?;
            for (label, path) in [
                ("secondary CAR input", segment.backup.as_deref()),
                ("Taikai shard directory", segment.shards.as_deref()),
                ("DA manifest input", segment.manifest.as_deref()),
                ("SSM input", segment.ssm.as_deref()),
            ] {
                if let Some(path) = path {
                    require_distinct_paths(output_label, output_path, label, path)?;
                }
            }
        }
        for (_, path) in args.playback.initializers.values() {
            require_distinct_paths(output_label, output_path, "CMAF initializer", path)?;
        }
        if let Some(cek_receipt) = args.cek_receipt.as_deref() {
            require_distinct_paths(output_label, output_path, "CEK receipt input", cek_receipt)?;
        }
    }
    Ok(())
}
fn require_distinct_paths(
    left_label: &str,
    left_path: &Path,
    right_label: &str,
    right_path: &Path,
) -> io::Result<()> {
    validate_distinct_artifact_paths(&[(left_label, left_path), (right_label, right_path)])
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidInput, err.to_string()))
}
fn parse_args() -> Result<ParsedArgs, Box<dyn std::error::Error + Send + Sync>> {
    let mut cluster = String::from("local");
    let mut lane = String::from("lane-a");
    let mut rebuffer_events: u64 = 0;
    let mut pq_health = None;
    let mut playback = playback::Options::default();
    let mut remote = remote::Remote::default();
    let mut cek_receipt: Option<PathBuf> = None;
    let mut cek_fetch_ms: Option<u32> = None;
    let mut metrics_out: Option<PathBuf> = None;
    let mut summary_out: Option<PathBuf> = None;
    let mut segments = Vec::new();
    let mut alerts = Vec::new();
    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                println!("{USAGE}");
                std::process::exit(0);
            }
            "--recording" => remote.recording = true,
            "--allow-gaps" => remote.allow_gaps = true,
            "--operator" | "--exit-after-idle" => {
                let value = args
                    .next()
                    .ok_or_else(|| format!("missing value for {arg}"))?;
                if arg == "--operator" {
                    remote.add_operator(&value)?;
                } else {
                    let idle = std::time::Duration::from_secs(value.parse()?);
                    if remote.exit_after_idle.replace(idle).is_some() {
                        return Err(format!("duplicate {arg}").into());
                    }
                }
            }
            "--publisher-key"
            | "--stream-transaction-hash"
            | "--da-chunk-size"
            | "--live-window"
            | "--hls-out"
            | "--init" => {
                let value = args
                    .next()
                    .ok_or_else(|| format!("missing value for {arg}"))?;
                let duplicate = match arg.as_str() {
                    "--publisher-key" => playback.publisher.replace(value.parse()?).is_some(),
                    "--stream-transaction-hash" => playback
                        .stream
                        .replace(iroha_data_model::taikai::TaikaiStreamBindingV1::new(
                            value.parse()?,
                        ))
                        .is_some(),
                    "--da-chunk-size" => playback.da_chunk_size.replace(value.parse()?).is_some(),
                    "--live-window" => playback.live_window.replace(value.parse()?).is_some(),
                    "--hls-out" => playback.output.replace(value.into()).is_some(),
                    _ => {
                        playback.add_init(&value)?;
                        false
                    }
                };
                if duplicate {
                    return Err(format!("duplicate {arg}").into());
                }
            }
            flag if flag.starts_with("--segment=") => {
                let value = flag.trim_start_matches("--segment=");
                segments.push(parse_segment(value)?);
            }
            "--segment" => {
                let value = args.next().ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "--segment requires envelope=...,car=... value",
                    )
                })?;
                segments.push(parse_segment(&value)?);
            }
            flag if flag.starts_with("--cluster=") => {
                cluster = flag.trim_start_matches("--cluster=").to_string()
            }
            "--cluster" => {
                cluster = args.next().ok_or_else(|| {
                    io::Error::new(io::ErrorKind::InvalidInput, "missing cluster")
                })?;
            }
            flag if flag.starts_with("--lane=") => {
                lane = flag.trim_start_matches("--lane=").to_string()
            }
            "--lane" => {
                lane = args
                    .next()
                    .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "missing lane"))?;
            }
            flag if flag.starts_with("--rebuffer-events=") => {
                rebuffer_events = flag
                    .trim_start_matches("--rebuffer-events=")
                    .parse::<u64>()?
            }
            "--rebuffer-events" => {
                rebuffer_events = args
                    .next()
                    .ok_or_else(|| {
                        io::Error::new(
                            io::ErrorKind::InvalidInput,
                            "missing value for --rebuffer-events",
                        )
                    })?
                    .parse::<u64>()?;
            }
            flag if flag.starts_with("--pq-health=") => {
                pq_health = Some(parse_pq_health(flag.trim_start_matches("--pq-health="))?);
            }
            "--pq-health" => {
                let value = args.next().ok_or_else(|| {
                    io::Error::new(io::ErrorKind::InvalidInput, "missing --pq-health value")
                })?;
                pq_health = Some(parse_pq_health(&value)?);
            }
            flag if flag.starts_with("--cek-receipt=") => {
                cek_receipt = Some(PathBuf::from(flag.trim_start_matches("--cek-receipt=")));
            }
            "--cek-receipt" => {
                let value = args.next().ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "missing value for --cek-receipt",
                    )
                })?;
                cek_receipt = Some(PathBuf::from(value));
            }
            flag if flag.starts_with("--cek-fetch-ms=") => {
                cek_fetch_ms = Some(flag.trim_start_matches("--cek-fetch-ms=").parse::<u32>()?);
            }
            "--cek-fetch-ms" => {
                let value = args.next().ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "missing value for --cek-fetch-ms",
                    )
                })?;
                cek_fetch_ms = Some(value.parse::<u32>()?);
            }
            flag if flag.starts_with("--metrics-out=") => {
                metrics_out = Some(PathBuf::from(flag.trim_start_matches("--metrics-out=")));
            }
            "--metrics-out" => {
                let value = args.next().ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "missing path for --metrics-out",
                    )
                })?;
                metrics_out = Some(PathBuf::from(value));
            }
            flag if flag.starts_with("--summary-out=") => {
                summary_out = Some(PathBuf::from(flag.trim_start_matches("--summary-out=")));
            }
            "--summary-out" => {
                let value = args.next().ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "missing path for --summary-out",
                    )
                })?;
                summary_out = Some(PathBuf::from(value));
            }
            flag if flag.starts_with("--alert=") => {
                alerts.push(flag.trim_start_matches("--alert=").to_string());
            }
            "--alert" => {
                let value = args.next().ok_or_else(|| {
                    io::Error::new(io::ErrorKind::InvalidInput, "missing value for --alert")
                })?;
                alerts.push(value);
            }
            unknown => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("unrecognised argument `{unknown}`\n\n{USAGE}"),
                )
                .into());
            }
        }
    }
    Ok(ParsedArgs {
        playback,
        remote,
        cluster,
        lane,
        rebuffer_events,
        pq_health,
        cek_receipt,
        cek_fetch_ms,
        metrics_out,
        summary_out,
        segments,
        alerts,
    })
}
fn parse_pq_health(raw: &str) -> Result<f64, io::Error> {
    let value = raw.parse::<f64>().map_err(|err| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("invalid --pq-health percentage `{raw}`: {err}"),
        )
    })?;
    if !(0.0..=100.0).contains(&value) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("--pq-health percentage must be finite and within 0..=100, got `{raw}`"),
        ));
    }
    Ok(value)
}
fn parse_segment(raw: &str) -> Result<SegmentInput, Box<dyn std::error::Error + Send + Sync>> {
    let mut envelope = None;
    let mut car = None;
    let mut manifest = None;
    let mut ssm = None;
    let mut backup = None;
    let mut shards = None;
    for part in raw.split(',') {
        let (component, value) = part.split_once('=').ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("invalid segment component `{part}`; expected NAME=PATH"),
            )
        })?;
        if value.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("segment component `{component}` requires a non-empty path"),
            )
            .into());
        }
        match component {
            "manifest" | "ssm" | "backup" | "shards" => {
                let slot = match component {
                    "manifest" => &mut manifest,
                    "ssm" => &mut ssm,
                    "shards" => &mut shards,
                    _ => &mut backup,
                };
                if slot.replace(PathBuf::from(value)).is_some() {
                    return Err(format!("duplicate {component} component").into());
                }
            }
            "envelope" => {
                if envelope.replace(PathBuf::from(value)).is_some() {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "segment contains duplicate envelope=PATH components",
                    )
                    .into());
                }
            }
            "car" => {
                if car.replace(PathBuf::from(value)).is_some() {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "segment contains duplicate car=PATH components",
                    )
                    .into());
                }
            }
            unknown => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("unknown segment component `{unknown}`"),
                )
                .into());
            }
        }
    }
    let envelope = envelope.ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "segment missing envelope=PATH component",
        )
    })?;
    let car = car.ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "segment missing car=PATH component",
        )
    })?;
    if backup.is_some() && shards.is_some() {
        return Err("choose either backup or shards for segment repair".into());
    }
    Ok(SegmentInput {
        envelope,
        car,
        manifest,
        ssm,
        backup,
        shards,
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    use blake3::hash as blake3_hash;
    use iroha_data_model::{
        da::types::{BlobDigest, StorageTicketId},
        taikai::{
            SegmentDuration, SegmentTimestamp, TaikaiCarPointer, TaikaiCodec, TaikaiEventId,
            TaikaiIngestPointer, TaikaiRenditionId, TaikaiResolution, TaikaiStreamId,
            TaikaiTrackMetadata,
        },
    };
    use iroha_model_base::name::Name;
    use sorafs_car::{CarWriter, ingest_single_file};
    use std::str::FromStr;
    use tempfile::{TempDir, tempdir};
    pub(super) fn canonical_tempdir() -> (TempDir, PathBuf) {
        let temp = tempdir().expect("tempdir");
        let path = temp.path().canonicalize().expect("canonical tempdir");
        (temp, path)
    }
    pub(super) fn sample_envelope(car_bytes: &[u8]) -> TaikaiSegmentEnvelopeV1 {
        let track = TaikaiTrackMetadata::video(
            TaikaiCodec::AvcHigh,
            8_000,
            TaikaiResolution::new(1_920, 1_080),
        );
        let ingest = TaikaiIngestPointer::new(
            BlobDigest::new([0x11; 32]),
            StorageTicketId::new([0x22; 32]),
            BlobDigest::new([0x33; 32]),
            1,
            TaikaiCarPointer::new(
                "bafy-test-car",
                BlobDigest::new(blake3_hash(car_bytes).into()),
                u64::try_from(car_bytes.len()).expect("fixture length fits in u64"),
            ),
        );
        TaikaiSegmentEnvelopeV1::new(
            TaikaiEventId::new(Name::from_str("soranet-demo").expect("event name")),
            TaikaiStreamId::new(Name::from_str("primary").expect("stream name")),
            TaikaiRenditionId::new(Name::from_str("1080p-main").expect("rendition name")),
            track,
            1,
            SegmentTimestamp::new(0),
            SegmentDuration::new(2_000_000),
            1_726_000_000_000,
            ingest,
        )
    }
    fn canonical_car_fixture(payload: &[u8]) -> (Vec<u8>, TaikaiSegmentEnvelopeV1) {
        let ingest = ingest_single_file(payload).expect("build canonical CAR plan");
        let mut car_bytes = Vec::new();
        CarWriter::new(&ingest.plan, payload)
            .expect("canonical CAR writer")
            .write_to(&mut car_bytes)
            .expect("write canonical CAR");
        let verified = sorafs_car::taikai::verify_taikai_car(&car_bytes, DEFAULT_DA_CHUNK_SIZE)
            .expect("verify fixture CAR");
        let mut envelope = sample_envelope(&car_bytes);
        envelope.ingest.car = verified.car_pointer;
        envelope.ingest.chunk_root = verified.chunk_root;
        envelope.ingest.chunk_count = verified.chunk_count;
        (car_bytes, envelope)
    }
    fn parsed_args_fixture(temp_path: &Path) -> ParsedArgs {
        ParsedArgs {
            cluster: "local".to_owned(),
            lane: "lane-a".to_owned(),
            rebuffer_events: 0,
            pq_health: None,
            playback: playback::Options::default(),
            remote: remote::Remote::default(),
            cek_receipt: Some(temp_path.join("rotation.norito")),
            cek_fetch_ms: None,
            metrics_out: None,
            summary_out: None,
            segments: vec![SegmentInput {
                envelope: temp_path.join("segment.norito"),
                car: temp_path.join("segment.car"),
                ..SegmentInput::default()
            }],
            alerts: Vec::new(),
        }
    }
    fn signed_presentation(dir: &Path, tracks: &[&str]) -> ParsedArgs {
        signed_presentation_for(dir, tracks, "soranet-demo", "primary", false)
    }

    pub(super) type SignedFragment = (
        iroha_data_model::da::ingest::DaIngestRequest,
        DaManifestV1,
        TaikaiSegmentEnvelopeV1,
        iroha_data_model::taikai::TaikaiSegmentSigningManifestV1,
    );

    /// Sign one fragment the way a publisher does. `source` supplies identity and timing.
    pub(super) fn sign_fragment(
        key: &iroha_crypto::KeyPair,
        stream: iroha_data_model::taikai::TaikaiStreamBindingV1,
        source: &TaikaiSegmentEnvelopeV1,
        payload: Vec<u8>,
        da_sequence: u64,
        init: Option<&[u8]>,
    ) -> SignedFragment {
        use iroha_crypto::{Hash, HashOf, SignatureOf};
        use iroha_data_model::{
            NetworkId,
            account::AccountId,
            da::prelude::*,
            taikai::{TaikaiSegmentSigningBodyV1, TaikaiSegmentSigningManifestV1},
        };
        use iroha_model_base::topology::LaneId;
        use sorafs_car::{
            taikai::{IngestMetadataParams, build_ingest_metadata},
            taikai_publication::{META_TAIKAI_INIT_SEGMENT, prepare_publication},
        };

        let fields = build_ingest_metadata(&IngestMetadataParams {
            event_id: &source.event_id,
            stream_id: &source.stream_id,
            rendition_id: &source.rendition_id,
            track: &source.track,
            segment_sequence: source.segment_sequence,
            segment_start_pts: source.segment_start_pts.as_micros(),
            segment_duration: source.segment_duration.as_micros(),
            wallclock_unix_ms: source.wallclock_unix_ms,
            ingest_latency_ms: None,
            live_edge_drift_ms: None,
            ingest_node_id: None,
        })
        .unwrap();
        let mut metadata = ExtraMetadata::default();
        for (name, value) in fields {
            metadata.items.push(MetadataEntry::new(
                name,
                value.as_str().unwrap().as_bytes().to_vec(),
                MetadataVisibility::Public,
            ));
        }
        for (name, value) in [
            (
                "taikai.stream_transaction",
                Some(stream.transaction_hash.to_string().into_bytes()),
            ),
            (META_TAIKAI_INIT_SEGMENT, init.map(<[u8]>::to_vec)),
        ] {
            if let Some(value) = value {
                metadata
                    .items
                    .push(MetadataEntry::new(name, value, MetadataVisibility::Public));
            }
        }
        let digest = BlobDigest::from_hash(blake3_hash(&payload));
        let owner = AccountId::new(key.public_key().clone());
        let request = DaIngestRequestIntentV1 {
            network_id: NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(
                b"network",
            ))),
            owner: owner.clone(),
            client_blob_id: digest,
            lane_id: LaneId::new(0),
            epoch: stream.epoch(),
            sequence: da_sequence,
            blob_class: BlobClass::TaikaiSegment,
            codec: BlobCodec::new("taikai.cmaf"),
            erasure_profile: ErasureProfile::default(),
            retention_policy: RetentionPolicy::default(),
            chunk_size: 1024,
            total_size: payload.len() as u64,
            payload_hash: digest,
            compression: Compression::Identity,
            norito_manifest: None,
            payload,
            metadata,
        }
        .try_sign(key)
        .unwrap();
        let (manifest, envelope) = prepare_publication(
            &request,
            source.wallclock_unix_ms / 1000,
            &DaRentPolicyV1::default(),
        )
        .unwrap();
        let body = TaikaiSegmentSigningBodyV1::new(
            BlobDigest::from_hash(blake3_hash(&norito::to_bytes(&envelope).unwrap())),
            envelope.ingest.manifest_hash,
            envelope.ingest.car.car_digest,
            envelope.segment_sequence,
            owner,
            key.public_key().clone(),
            source.wallclock_unix_ms,
            stream,
        );
        let signature = SignatureOf::try_new(key.private_key(), &body).unwrap();
        let signed = TaikaiSegmentSigningManifestV1::new(body, signature);
        (request, manifest, envelope, signed)
    }

    /// Every data and parity shard by manifest index.
    pub(super) fn shards_of(
        request: &iroha_data_model::da::ingest::DaIngestRequest,
        manifest: &DaManifestV1,
    ) -> std::collections::BTreeMap<u32, Vec<u8>> {
        let mut store = sorafs_car::ChunkStore::with_profile(
            sorafs_car::da_payload::chunk_profile_for_request(request.chunk_size),
        );
        store.ingest_bytes(&request.payload).unwrap();
        let mut shards = std::collections::BTreeMap::new();
        let chunks = sorafs_car::da_commitments::visit_chunk_commitments(
            request,
            &store,
            &request.payload,
            |chunk, bytes| {
                shards.insert(chunk.index, bytes.to_vec());
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(chunks, manifest.chunks);
        shards
    }

    fn signed_presentation_for(
        dir: &Path,
        tracks: &[&str],
        event: &str,
        channel: &str,
        include_shards: bool,
    ) -> ParsedArgs {
        use iroha_crypto::{Algorithm, Hash, HashOf, KeyPair};
        use iroha_data_model::taikai::{TaikaiAudioLayout, TaikaiStreamBindingV1};

        let key = KeyPair::try_from_seed(vec![41; 32], Algorithm::Ed25519).unwrap();
        let stream =
            TaikaiStreamBindingV1::new(HashOf::from_untyped_unchecked(Hash::new(b"opening")));
        let mut args = parsed_args_fixture(dir);
        args.cek_receipt = None;
        args.segments.clear();
        args.playback.publisher = Some(key.public_key().clone());
        args.playback.stream = Some(stream);
        args.playback.output = Some(dir.join("hls"));
        args.metrics_out = Some(dir.join("verified.prom"));
        args.summary_out = Some(dir.join("verified.json"));
        for (index, &id) in tracks.iter().enumerate() {
            // One CAR section spans three fixed-width DA source chunks.
            let payload = vec![index as u8 + 1; 2049];
            let (bytes, mut source) = canonical_car_fixture(&payload);
            source.event_id = TaikaiEventId::new(event.parse().unwrap());
            source.stream_id = TaikaiStreamId::new(channel.parse().unwrap());
            source.rendition_id = TaikaiRenditionId::new(id.parse().unwrap());
            source.track = match id {
                "audio" => {
                    TaikaiTrackMetadata::audio(TaikaiCodec::AacLc, 128, TaikaiAudioLayout::Stereo)
                }
                "720p" => TaikaiTrackMetadata::video(
                    TaikaiCodec::AvcHigh,
                    3000,
                    TaikaiResolution::new(1280, 720),
                ),
                _ => source.track,
            };
            source.segment_sequence = 1;
            source.segment_start_pts = SegmentTimestamp::new(0);
            source.segment_duration = SegmentDuration::new(2_000_000);
            let (request, manifest, envelope, signed) =
                sign_fragment(&key, stream, &source, payload, 80 + index as u64, None);
            assert_eq!(envelope.ingest.chunk_count, 3);
            let encoded = norito::to_bytes(&envelope).unwrap();
            let mut spec = format!(
                "envelope={dir}/{id}.norito,car={dir}/{id}.car,manifest={dir}/{id}.manifest,ssm={dir}/{id}.ssm",
                dir = dir.display()
            );
            if include_shards {
                use iroha_fs::{PrivateDirectory, PublishMode};
                let source =
                    PrivateDirectory::open_or_create(dir.join(format!("{id}.source"))).unwrap();
                source
                    .write_atomic(
                        "manifest.blake3",
                        envelope.ingest.manifest_hash.as_bytes(),
                        PublishMode::CreateNew,
                    )
                    .unwrap();
                for (index, bytes) in shards_of(&request, &manifest) {
                    let name = format!("chunk_{index:05}.bin");
                    source
                        .write_atomic(name, &bytes, PublishMode::CreateNew)
                        .unwrap();
                }
                spec.push_str(&format!(",shards={}", source.path().display()));
            }
            let input = parse_segment(&spec).unwrap();
            fs::write(&input.envelope, encoded).unwrap();
            fs::write(&input.car, bytes).unwrap();
            fs::write(
                input.ssm.as_ref().unwrap(),
                norito::to_bytes(&signed).unwrap(),
            )
            .unwrap();
            fs::write(
                input.manifest.as_ref().unwrap(),
                norito::to_bytes(&manifest).unwrap(),
            )
            .unwrap();
            args.segments.push(input);
            let init = dir.join(format!("{id}.mp4"));
            fs::write(&init, id).unwrap();
            args.playback
                .add_init(&format!(
                    "{id}={}={}",
                    blake3_hash(id.as_bytes()),
                    init.display()
                ))
                .unwrap();
        }
        args
    }

    #[test]
    fn signed_archive_rejects_different_channels_under_the_same_stream_pin() {
        for (event, stream) in [("elsewhere", "primary"), ("soranet-demo", "secondary")] {
            let (_temp, dir) = canonical_tempdir();
            let mut args = signed_presentation(&dir, &["1080p"]);
            let other = signed_presentation_for(&dir, &["720p"], event, stream, false);
            args.playback.output = None;
            args.playback.initializers.clear();
            args.segments.extend(other.segments);
            let error = run_with_args(args).expect_err("mixed signed stream identities");
            assert!(error.to_string().contains("single event and stream"));
            assert!(!dir.join("verified.json").exists());
            assert!(!dir.join("verified.prom").exists());
        }
    }

    #[test]
    fn signed_viewer_repairs_missing_and_corrupt_data_with_private_parity() {
        let (_tmp, dir) = canonical_tempdir();
        let args = signed_presentation_for(&dir, &["720p"], "concert", "main", true);
        let car = args.segments[0].car.clone();
        let shards = args.segments[0].shards.clone().unwrap();
        fs::remove_file(&car).unwrap();
        fs::remove_file(shards.join("chunk_00000.bin")).unwrap();
        fs::write(shards.join("chunk_00001.bin"), [42; 1024]).unwrap();
        run_with_args(args).unwrap();
        let report: Value =
            json::from_slice(&fs::read(dir.join("verified.json")).unwrap()).unwrap();
        assert_eq!(
            report.get("repaired_segments").and_then(Value::as_u64),
            Some(1)
        );
        let entry = &report.get("segments").unwrap().as_array().unwrap()[0];
        assert_eq!(entry.get("car_path"), Some(&Value::Null));
        assert_eq!(
            entry.get("shards_path").and_then(Value::as_str),
            shards.to_str()
        );
        assert!(
            entry
                .get("parity_shards_read")
                .and_then(Value::as_u64)
                .unwrap()
                >= 2
        );
        let hls = dir.join("hls");
        let playlist =
            fs::read_to_string(hls.join(format!("track-{}.m3u8", blake3_hash(b"720p")))).unwrap();
        let fragment = playlist
            .lines()
            .find(|line| line.ends_with(".m4s"))
            .unwrap();
        assert_eq!(fs::read(hls.join(fragment)).unwrap(), vec![1; 2049]);
        assert!(!car.exists());
        assert!(!shards.join("chunk_00000.bin").exists());
        assert_eq!(
            fs::read(shards.join("chunk_00001.bin")).unwrap(),
            vec![42; 1024]
        );
    }

    #[test]
    fn shard_repair_rejects_mismatches_and_never_writes_inside_the_source() {
        let (_tmp, dir) = canonical_tempdir();
        let mut unsigned = parsed_args_fixture(&dir);
        unsigned.segments[0].shards = Some(dir.join("source"));
        assert!(unsigned.playback.validate(&unsigned).is_err());
        for case in ["marker", "insufficient", "collision", "oversized"] {
            let child = dir.join(case);
            fs::create_dir(&child).unwrap();
            let mut args = signed_presentation_for(&child, &["720p"], "concert", "main", true);
            let input = &args.segments[0];
            let shards = input.shards.as_ref().unwrap();
            fs::write(&input.car, b"damaged").unwrap();
            match case {
                "marker" => fs::write(shards.join("manifest.blake3"), [0; 32]).unwrap(),
                "insufficient" => {
                    for entry in fs::read_dir(shards).unwrap() {
                        let path = entry.unwrap().path();
                        if path.extension().is_some_and(|ext| ext == "bin") {
                            fs::remove_file(path).unwrap();
                        }
                    }
                }
                "collision" => args.playback.output = Some(shards.join("hls")),
                _ => fs::write(shards.join("chunk_00000.bin"), [0; 1025]).unwrap(),
            }
            let error = run_with_args(args).expect_err(case);
            if case == "collision" {
                assert!(error.to_string().contains("nested paths"), "{error}");
            }
            assert!(!child.join("verified.json").exists());
            assert!(!child.join("hls/master.m3u8").exists());
        }
    }

    #[test]
    #[cfg(unix)]
    fn shard_repair_rejects_indirect_shards_even_if_bytes_match() {
        let (_tmp, dir) = canonical_tempdir();
        let args = signed_presentation_for(&dir, &["720p"], "concert", "main", true);
        let input = &args.segments[0];
        fs::remove_file(&input.car).unwrap();
        let path = input.shards.as_ref().unwrap().join("chunk_00000.bin");
        let original = dir.join("original");
        fs::rename(&path, &original).unwrap();
        std::os::unix::fs::symlink(&original, &path).unwrap();
        assert!(run_with_args(args).is_err());
        assert!(!dir.join("verified.json").exists());
    }

    #[test]
    fn signed_hls_uses_authenticated_da_width_and_rechecks_repair() {
        let (_tmp, dir) = canonical_tempdir();
        let mut args = signed_presentation(&dir, &["1080p", "720p", "audio"]);
        let input = &mut args.segments[0];
        input.backup = Some(input.car.clone());
        input.car = dir.join("damaged.car");
        fs::write(&input.car, b"truncated").unwrap();
        run_with_args(args).unwrap();
        let metrics = fs::read_to_string(dir.join("verified.prom")).unwrap();
        assert!(metrics.contains("taikai_viewer_repaired_segments_total 1"));
        assert!(metrics.contains("taikai_viewer_publisher_verified_segments_total 3"));
        let hls = dir.join("hls");
        let master = fs::read_to_string(hls.join("master.m3u8")).unwrap();
        assert_eq!(master.matches("#EXT-X-STREAM-INF:").count(), 2);
        assert!(master.contains("TYPE=AUDIO"));
        assert!(master.contains("RESOLUTION=1280x720,AUDIO=\"audio\""));
        assert!(master.contains("RESOLUTION=1920x1080,AUDIO=\"audio\""));
        let track =
            fs::read_to_string(hls.join(format!("track-{}.m3u8", blake3_hash(b"1080p")))).unwrap();
        assert!(track.contains("#EXT-X-MAP:"));
        assert!(track.contains("#EXTINF:2.000000,"));
        assert!(track.ends_with("#EXT-X-ENDLIST\n"));
        let fragment = track.lines().find(|line| line.ends_with(".m4s")).unwrap();
        assert_eq!(fs::read(hls.join(fragment)).unwrap(), vec![1; 2049]);
    }

    #[test]
    fn signed_playback_rejects_unpinned_or_tampered_inputs_before_publication() {
        use iroha_crypto::{Algorithm, Hash, HashOf, KeyPair};
        use iroha_data_model::taikai::{TaikaiSegmentSigningManifestV1, TaikaiStreamBindingV1};
        let (_tmp, dir) = canonical_tempdir();
        let mut args = signed_presentation(&dir, &["1080p"]);
        let input = &args.segments[0];
        let mut envelope = load_envelope(&input.envelope).unwrap();
        let publisher = args.playback.publisher.take();
        assert!(args.playback.validate(&args).is_err());
        args.playback.publisher = Some(
            KeyPair::try_from_seed(vec![42; 32], Algorithm::Ed25519)
                .unwrap()
                .public_key()
                .clone(),
        );
        assert!(args.playback.authenticate(input, &envelope).is_err());
        args.playback.publisher = publisher;
        let stream = args.playback.stream.replace(TaikaiStreamBindingV1::new(
            HashOf::from_untyped_unchecked(Hash::new(b"other")),
        ));
        assert!(args.playback.authenticate(input, &envelope).is_err());
        args.playback.stream = stream;
        args.playback.da_chunk_size = Some(2048);
        assert!(args.playback.authenticate(input, &envelope).is_err());
        args.playback.da_chunk_size = None;
        args.pq_health = Some(100.);
        assert!(args.playback.validate(&args).is_err());
        args.pq_health = None;
        envelope.segment_sequence += 1;
        assert!(args.playback.authenticate(input, &envelope).is_err());
        envelope.segment_sequence -= 1;
        let mut manifest = args
            .playback
            .authenticate(input, &envelope)
            .unwrap()
            .unwrap();
        manifest.chunks[0].commitment = iroha_data_model::da::types::ChunkDigest::new([0; 32]);
        let car = fs::read(&input.car).unwrap();
        let error = validate_car(&envelope, &car, &input.car, 1024, Some(&manifest))
            .map(drop)
            .unwrap_err();
        assert!(error.to_string().contains("source inventory"));
        let path = input.ssm.as_ref().unwrap();
        let mut signed: TaikaiSegmentSigningManifestV1 =
            norito::decode_from_bytes(&fs::read(path).unwrap()).unwrap();
        signed.body.signed_unix_ms += 1;
        fs::write(path, norito::to_bytes(&signed).unwrap()).unwrap();
        run_with_args(args).unwrap_err();
        assert!(!dir.join("hls/master.m3u8").exists());
        assert!(!dir.join("verified.prom").exists());
    }

    #[test]
    fn a_recording_rejects_gaps_and_restarts_decoding_with_a_new_initializer() {
        let (_tmp, dir) = canonical_tempdir();
        let (car, envelope) = canonical_car_fixture(b"media");
        let (_, verified) = verify_taikai_car_retained(&car, DEFAULT_DA_CHUNK_SIZE).unwrap();
        let options = playback::Options {
            output: Some(dir.join("hls")),
            ..Default::default()
        };
        // Each fragment carries its own signed initializer.
        let timeline = |fragments: &[(&str, u64, u64, &str)]| {
            let mut result = playback::Timeline::default();
            for (id, sequence, pts, init) in fragments {
                let mut e = envelope.clone();
                e.rendition_id = TaikaiRenditionId::new(id.parse().unwrap());
                e.segment_sequence = *sequence;
                e.segment_start_pts = SegmentTimestamp::new(*pts);
                e.metadata
                    .items
                    .push(iroha_data_model::da::types::MetadataEntry::new(
                        "taikai.init_segment",
                        init.as_bytes().to_vec(),
                        iroha_data_model::da::types::MetadataVisibility::Public,
                    ));
                result
                    .push(&e, b"media", verified.payload_digest(), &options)
                    .unwrap();
            }
            result.finish(&options, false, &mut Vec::new())
        };
        let step = u64::from(envelope.segment_duration.as_micros());
        for broken in [
            // A missing sequence number and a hole in the timeline.
            [("v", 1, 0, "a"), ("v", 3, step, "a")],
            [("v", 1, 0, "a"), ("v", 2, step + 1, "a")],
            // Renditions with other timestamps or another range.
            [("v", 1, 0, "a"), ("w", 1, 1, "a")],
            [("v", 1, 0, "a"), ("w", 2, step, "a")],
        ] {
            timeline(&broken).unwrap_err();
        }
        let whole = [
            ("v", 1, 0, "a"),
            ("v", 2, step, "a"),
            ("v", 3, 2 * step, "b"),
        ];
        assert_eq!(timeline(&whole).unwrap().slots, 3);

        let mut staged = Vec::new();
        let mut result = playback::Timeline::default();
        let mut pinned = playback::Options {
            output: Some(dir.join("hls")),
            ..Default::default()
        };
        let init = dir.join("init.mp4");
        fs::write(&init, b"init").unwrap();
        let mut e = envelope.clone();
        e.rendition_id = TaikaiRenditionId::new("v".parse().unwrap());
        let push = |result: &mut playback::Timeline, options: &playback::Options| {
            result.push(&e, b"media", verified.payload_digest(), options)
        };
        // Without a signed initializer the operator has to pin one.
        push(&mut result, &pinned).unwrap_err();
        pinned
            .add_init(&format!("v={}={}", blake3_hash(b"init"), init.display()))
            .unwrap();
        push(&mut result, &pinned).unwrap();
        result.finish(&pinned, false, &mut staged).unwrap();
        publish_staged_outputs(staged).unwrap();
        let track = fs::read_to_string(dir.join("hls").join(hls::track_uri("v"))).unwrap();
        assert!(track.contains(&format!(
            "#EXT-X-MAP:URI=\"{}\"",
            hls::init_uri("v", b"init")
        )));
        assert!(track.ends_with("#EXT-X-ENDLIST\n"));
    }
    fn sample_cek_receipt() -> CekRotationReceiptV1 {
        CekRotationReceiptV1 {
            schema_version: CEK_ROTATION_RECEIPT_VERSION_V1,
            event_id: TaikaiEventId::new(Name::from_str("soranet-demo").expect("event name")),
            stream_id: TaikaiStreamId::new(Name::from_str("primary").expect("stream name")),
            kms_profile: "test-kms".to_owned(),
            new_wrap_key_label: "wrap-v2".to_owned(),
            previous_wrap_key_label: Some("wrap-v1".to_owned()),
            hkdf_salt: [0x44; 32],
            effective_segment_sequence: 1,
            issued_at_unix: 1_726_000_000,
            notes: None,
        }
    }
    #[test]
    fn parse_segment_rejects_unknown_duplicate_and_empty_components() {
        for (raw, expected) in [
            ("envelope=a,car=b,extra=c", "unknown segment component"),
            ("envelope=a,envelope=b,car=c", "duplicate envelope=PATH"),
            ("envelope=a,car=b,car=c", "duplicate car=PATH"),
            ("envelope=a,car=b,ssm=c,ssm=d", "duplicate ssm"),
            ("envelope=a,car=b,backup=c,backup=d", "duplicate backup"),
            ("envelope=a,car=b,shards=c,shards=d", "duplicate shards"),
            (
                "envelope=a,car=b,backup=c,shards=d",
                "either backup or shards",
            ),
            ("envelope=a,car=b,manifest=", "requires a non-empty path"),
            ("envelope=,car=b", "requires a non-empty path"),
            ("envelope=a,car", "expected NAME=PATH"),
        ] {
            let error = parse_segment(raw).expect_err("malformed segment input must be rejected");
            assert!(
                error.to_string().contains(expected),
                "unexpected error for `{raw}`: {error}"
            );
        }
    }
    #[test]
    fn write_output_bytes_creates_parent_and_writes_all_bytes() {
        let (_temp, temp_path) = canonical_tempdir();
        let output_path = temp_path.join("nested").join("metrics.prom");
        write_output_bytes(&output_path, "metrics output", b"metric 1\n").expect("write metrics");
        assert_eq!(fs::read(&output_path).expect("read output"), b"metric 1\n");
    }
    #[cfg(unix)]
    #[test]
    fn write_output_bytes_atomically_replaces_hard_link_without_mutating_alias() {
        let (_temp, temp_path) = canonical_tempdir();
        let alias_path = temp_path.join("existing-alias.prom");
        let output_path = temp_path.join("metrics.prom");
        fs::write(&alias_path, b"old metric\n").expect("write existing alias");
        fs::hard_link(&alias_path, &output_path).expect("hard-link output fixture");

        write_output_bytes(&output_path, "metrics output", b"new metric\n")
            .expect("atomically replace output");

        assert_eq!(
            fs::read(&output_path).expect("read new output"),
            b"new metric\n"
        );
        assert_eq!(
            fs::read(&alias_path).expect("read preserved alias"),
            b"old metric\n",
            "in-place truncation would corrupt every hard-link alias"
        );
    }
    #[cfg(unix)]
    #[test]
    fn staged_media_replacement_aborts_and_restores_previous_presentation() {
        use std::os::unix::fs::symlink;

        for attack in ["overwrite", "replace", "link"] {
            let (_temp, dir) = canonical_tempdir();
            let first = dir.join("first.m4s");
            let second = dir.join("second.m4s");
            let master = dir.join("master.m3u8");
            let substitute = dir.join("substitute.m4s");
            fs::write(&substitute, b"tampered").unwrap();
            for path in [&first, &second, &master] {
                fs::write(path, b"previous").unwrap();
            }
            let staged = [&first, &second, &master]
                .map(|path| StagedOutput::prepare(path, "HLS output", b"verified").unwrap());
            publish_staged_outputs_with_hook(staged.into(), |index, output| {
                if index == 1 {
                    let path = output.temporary_path.as_ref().unwrap();
                    match attack {
                        "overwrite" => fs::write(path, b"tampered")?,
                        "replace" => fs::rename(&substitute, path)?,
                        _ => {
                            fs::remove_file(path)?;
                            symlink(&substitute, path)?;
                        }
                    }
                }
                Ok(())
            })
            .expect_err("must not publish a substituted stage");
            for path in [&first, &second, &master] {
                assert_eq!(fs::read(path).unwrap(), b"previous");
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn snapshot_rejects_growth_or_path_replacement_while_copying() {
        for replace in [false, true] {
            let (_temp, dir) = canonical_tempdir();
            let target = dir.join("master.m3u8");
            fs::write(&target, b"previous").unwrap();
            let staged = StagedOutput::prepare(&target, "master playlist", b"verified").unwrap();
            let snapshot = snapshot_output_with_hook(&staged, || {
                if replace {
                    fs::write(dir.join("other"), b"previous")?;
                    fs::rename(dir.join("other"), &target)
                } else {
                    fs::write(&target, b"previous-plus-new-bytes")
                }
            });
            assert!(matches!(snapshot, Err(error) if error.kind() == io::ErrorKind::InvalidData));
            drop(staged);
            assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        }
    }

    #[cfg(unix)]
    #[test]
    fn publication_preserves_changed_or_new_destination_after_snapshot() {
        for action in ["create", "replace", "modify", "remove"] {
            let (_temp, dir) = canonical_tempdir();
            let target = dir.join("master.m3u8");
            if action != "create" {
                fs::write(&target, b"previous").unwrap();
            }
            let staged = StagedOutput::prepare(&target, "master playlist", b"verified").unwrap();
            publish_staged_outputs_with_hook(vec![staged], |_, _| match action {
                "remove" => fs::remove_file(&target),
                "replace" => {
                    fs::write(dir.join("other"), b"previous")?;
                    fs::rename(dir.join("other"), &target)
                }
                _ => fs::write(&target, b"external"),
            })
            .expect_err("a destination changed after its snapshot");
            match action {
                "remove" => assert!(!target.exists()),
                "replace" => assert_eq!(fs::read(target).unwrap(), b"previous"),
                _ => assert_eq!(fs::read(target).unwrap(), b"external"),
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn rollback_never_deletes_or_overwrites_a_concurrent_edit() {
        for target_existed in [false, true] {
            for replace in [false, true] {
                let (_temp, dir) = canonical_tempdir();
                let target = dir.join("first.m4s");
                if target_existed {
                    fs::write(&target, b"previous").unwrap();
                }
                let staged = vec![
                    StagedOutput::prepare(&target, "media", b"verified").unwrap(),
                    StagedOutput::prepare(&dir.join("master.m3u8"), "master", b"new").unwrap(),
                ];
                let error = publish_staged_outputs_with_hook(staged, |index, _| {
                    if index == 0 {
                        return Ok(());
                    }
                    if replace {
                        fs::write(dir.join("other"), b"verified")?;
                        fs::rename(dir.join("other"), &target)?;
                    } else {
                        fs::write(&target, b"external")?;
                    }
                    Err(io::Error::other("injected publication failure"))
                })
                .expect_err("master publication was interrupted");
                assert!(error.to_string().contains("rollback also failed"));
                let expected = if replace { b"verified" } else { b"external" };
                assert_eq!(fs::read(target).unwrap(), expected);
                assert!(!dir.join("master.m3u8").exists());
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn publish_staged_outputs_rolls_back_after_second_rename_failure() {
        let (_temp, temp_path) = canonical_tempdir();
        for target_existed in [false, true] {
            let case_dir = temp_path.join(if target_existed { "existing" } else { "new" });
            fs::create_dir(&case_dir).expect("create case directory");
            let metrics_path = case_dir.join("metrics.prom");
            let summary_path = case_dir.join("summary.json");
            if target_existed {
                fs::write(&metrics_path, b"old metrics\n").expect("write old metrics");
            }
            fs::write(&summary_path, b"old summary\n").expect("write old summary");
            let staged = vec![
                StagedOutput::prepare(&metrics_path, "metrics output", b"new metrics\n")
                    .expect("stage metrics"),
                StagedOutput::prepare(&summary_path, "summary output", b"new summary\n")
                    .expect("stage summary"),
            ];

            let error = publish_staged_outputs_with_hook(staged, |index, output| {
                if index == 1 {
                    fs::remove_file(
                        output
                            .temporary_path
                            .as_ref()
                            .expect("second output remains staged"),
                    )?;
                }
                Ok(())
            })
            .expect_err("missing second staged file must fail its rename");
            assert_eq!(error.kind(), io::ErrorKind::NotFound);
            if target_existed {
                assert_eq!(
                    fs::read(&metrics_path).expect("read restored metrics"),
                    b"old metrics\n"
                );
            } else {
                assert!(
                    !metrics_path.exists(),
                    "rollback must remove a newly created earlier output"
                );
            }
            assert_eq!(
                fs::read(&summary_path).expect("read untouched summary"),
                b"old summary\n"
            );
        }
    }
    #[cfg(unix)]
    #[test]
    fn write_output_bytes_rejects_symlink_output() {
        let (_temp, temp_path) = canonical_tempdir();
        let target_path = temp_path.join("target.prom");
        fs::write(&target_path, b"unchanged\n").expect("write target");
        let output_path = temp_path.join("metrics.prom");
        std::os::unix::fs::symlink(&target_path, &output_path).expect("create symlink");
        let err = write_output_bytes(&output_path, "metrics output", b"replace")
            .expect_err("reject symlink output");
        let message = err.to_string();
        assert!(
            message.contains("must not be a symlink"),
            "unexpected error: {message}"
        );
        assert_eq!(fs::read(&target_path).expect("read target"), b"unchanged\n");
    }
    #[cfg(unix)]
    #[test]
    fn write_output_bytes_rejects_read_only_output() {
        let (_temp, temp_path) = canonical_tempdir();
        let output_path = temp_path.join("metrics.prom");
        fs::write(&output_path, b"unchanged\n").expect("write output fixture");
        let mut permissions = fs::metadata(&output_path)
            .expect("inspect output fixture")
            .permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&output_path, permissions).expect("make output read-only");

        let error = write_output_bytes(&output_path, "metrics output", b"replacement")
            .expect_err("read-only output must be rejected");
        assert!(
            error.to_string().contains("must be writable"),
            "unexpected error: {error}"
        );
        assert_eq!(
            fs::read(&output_path).expect("read preserved output"),
            b"unchanged\n"
        );
    }
    #[cfg(unix)]
    #[test]
    fn write_output_bytes_rejects_symlink_parent() {
        let (_temp, temp_path) = canonical_tempdir();
        let real_dir = temp_path.join("real");
        fs::create_dir(&real_dir).expect("create real dir");
        let linked_dir = temp_path.join("linked");
        std::os::unix::fs::symlink(&real_dir, &linked_dir).expect("create symlink");
        let output_path = linked_dir.join("summary.json");
        let err = write_output_bytes(&output_path, "summary output", b"replace")
            .expect_err("reject symlink parent");
        let message = err.to_string();
        assert!(
            message.contains("parent") && message.contains("must not be a symlink"),
            "unexpected error: {message}"
        );
        assert!(
            !real_dir.join("summary.json").exists(),
            "symlink parent should not receive output"
        );
    }
    #[cfg(unix)]
    #[test]
    fn write_output_bytes_rejects_unix_socket_output() {
        let (_temp, temp_path) = canonical_tempdir();
        let output_path = temp_path.join("metrics.sock");
        let _listener =
            std::os::unix::net::UnixListener::bind(&output_path).expect("bind fixture Unix socket");
        let err = write_output_bytes(&output_path, "metrics output", b"replace")
            .expect_err("reject Unix socket output");
        let message = err.to_string();
        assert!(
            message.contains("must be a regular file"),
            "unexpected error: {message}"
        );
    }
    #[cfg(unix)]
    #[test]
    fn run_preflights_bad_summary_before_writing_metrics() {
        let (_temp, temp_path) = canonical_tempdir();
        let mut args = parsed_args_fixture(&temp_path);
        let metrics_path = temp_path.join("metrics.prom");
        let summary_path = temp_path.join("summary.sock");
        let _listener =
            std::os::unix::net::UnixListener::bind(&summary_path).expect("bind summary socket");
        args.metrics_out = Some(metrics_path.clone());
        args.summary_out = Some(summary_path);

        let error = run_with_args(args).expect_err("bad summary output must fail preflight");
        assert!(
            error.to_string().contains("must be a regular file"),
            "unexpected error: {error}"
        );
        assert!(
            !metrics_path.exists(),
            "metrics must not be written before all outputs pass preflight"
        );
    }
    #[cfg(unix)]
    #[test]
    fn run_stages_every_output_before_publishing_metrics() {
        let (_temp, temp_path) = canonical_tempdir();
        let (car_bytes, envelope) = canonical_car_fixture(b"viewer staging payload");
        let envelope_path = temp_path.join("segment.norito");
        let car_path = temp_path.join("segment.car");
        fs::write(
            &envelope_path,
            norito::to_bytes(&envelope).expect("encode envelope"),
        )
        .expect("write envelope");
        fs::write(&car_path, car_bytes).expect("write CAR");

        let metrics_path = temp_path.join("metrics.prom");
        fs::write(&metrics_path, b"preserve existing metrics\n").expect("write old metrics");
        // The target itself fits the common Unix NAME_MAX, but its hidden temporary name does
        // not. This forces a deterministic failure only after the metrics file has been staged.
        let summary_path = temp_path.join("s".repeat(255));
        let mut args = parsed_args_fixture(&temp_path);
        args.cek_receipt = None;
        args.metrics_out = Some(metrics_path.clone());
        args.summary_out = Some(summary_path.clone());

        run_with_args(args).expect_err("second output staging must fail");
        assert_eq!(
            fs::read(&metrics_path).expect("read preserved metrics"),
            b"preserve existing metrics\n",
            "no output may be published until every target is staged"
        );
        assert!(!summary_path.exists());
        let leaked_metrics_temp = fs::read_dir(&temp_path)
            .expect("read tempdir")
            .filter_map(Result::ok)
            .any(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".metrics.prom.tmp-")
            });
        assert!(
            !leaked_metrics_temp,
            "failed staging must clean prior temps"
        );
    }
    #[test]
    fn output_preflight_rejects_normalized_output_aliases() {
        let (_temp, temp_path) = canonical_tempdir();
        let mut args = parsed_args_fixture(&temp_path);
        args.metrics_out = Some(temp_path.join("viewer.out"));
        args.summary_out = Some(temp_path.join("nested").join("..").join("viewer.out"));

        let error = preflight_output_collisions(&args)
            .expect_err("normalized metrics and summary aliases must be rejected");
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
        let message = error.to_string();
        assert!(
            message.contains("metrics output")
                && message.contains("summary output")
                && message.contains("must use distinct paths"),
            "unexpected error: {message}"
        );
    }
    #[test]
    fn output_preflight_rejects_every_input_path() {
        let (_temp, temp_path) = canonical_tempdir();
        let mut args = parsed_args_fixture(&temp_path);
        let collisions = [
            ("segment envelope input", args.segments[0].envelope.clone()),
            ("segment CAR input", args.segments[0].car.clone()),
            (
                "CEK receipt input",
                args.cek_receipt.clone().expect("fixture CEK receipt"),
            ),
        ];
        for (input_label, input_path) in collisions {
            args.metrics_out = Some(input_path);
            let error = preflight_output_collisions(&args)
                .expect_err("output collision with an input must be rejected");
            let message = error.to_string();
            assert!(
                message.contains("metrics output") && message.contains(input_label),
                "unexpected error: {message}"
            );
        }
    }
    #[cfg(unix)]
    #[test]
    fn run_rejects_hard_link_output_alias_before_writing() {
        let (_temp, temp_path) = canonical_tempdir();
        let mut args = parsed_args_fixture(&temp_path);
        let input_path = args.segments[0].envelope.clone();
        fs::write(&input_path, b"preserve envelope input").expect("write envelope input");
        let output_alias = temp_path.join("metrics.prom");
        fs::hard_link(&input_path, &output_alias).expect("create hard-link output alias");
        args.metrics_out = Some(output_alias.clone());

        let error = run_with_args(args).expect_err("hard-link input alias must be rejected");
        assert!(
            error.to_string().contains("must use distinct paths"),
            "unexpected error: {error}"
        );
        assert_eq!(
            fs::read(&input_path).expect("read preserved input"),
            b"preserve envelope input"
        );
        assert_eq!(
            fs::read(&output_alias).expect("read preserved alias"),
            b"preserve envelope input"
        );
    }
    #[test]
    fn load_envelope_rejects_unsupported_version() {
        let (_temp, temp_path) = canonical_tempdir();
        let mut envelope = sample_envelope(b"car");
        envelope.version = TaikaiSegmentEnvelopeV1::VERSION + 1;
        let path = temp_path.join("unsupported-envelope.norito");
        fs::write(&path, norito::to_bytes(&envelope).expect("encode envelope"))
            .expect("write envelope");
        let error = load_envelope(&path).expect_err("unsupported envelope must be rejected");
        assert!(
            error
                .to_string()
                .contains("unsupported Taikai segment envelope version"),
            "unexpected error: {error}"
        );
    }
    #[test]
    fn load_envelope_rejects_oversized_file_before_decode() {
        let (_temp, temp_path) = canonical_tempdir();
        let path = temp_path.join("oversized-envelope.norito");
        let file = fs::File::create(&path).expect("create sparse envelope");
        file.set_len(u64::try_from(TAIKAI_ANCHOR_ENVELOPE_MAX_BYTES + 1).expect("limit fits u64"))
            .expect("size sparse envelope");

        let error = load_envelope(&path).expect_err("oversized envelope must be rejected");

        assert!(
            error.to_string().contains("maximum is 262144"),
            "unexpected error: {error}"
        );
    }
    #[test]
    fn bounded_input_native_identity_distinguishes_equal_bytes_and_tracks_aliases() {
        let (_temp, temp_path) = canonical_tempdir();
        let first = temp_path.join("first.car");
        let second = temp_path.join("second.car");
        let alias = temp_path.join("alias.car");
        fs::write(&first, b"public-car").unwrap();
        fs::write(&second, b"public-car").unwrap();
        let before = FileMetadata::symlink_metadata(&first).unwrap();
        let opened = FileMetadata::of(&open_bounded_input(&first).unwrap()).unwrap();
        assert!(bounded_input_metadata_unchanged(&before, &opened));
        assert!(!bounded_input_metadata_same_identity(
            &before,
            &FileMetadata::symlink_metadata(&second).unwrap(),
        ));
        fs::hard_link(&first, &alias).unwrap();
        assert!(bounded_input_metadata_same_identity(
            &before,
            &FileMetadata::symlink_metadata(&alias).unwrap(),
        ));
        // The new link moved the change time of the file, but not its content.
        assert!(bounded_input_metadata_unchanged(
            &before,
            &FileMetadata::symlink_metadata(&first).unwrap(),
        ));
        assert_eq!(
            read_bounded_regular_file(&first, "CAR", 32).unwrap(),
            b"public-car"
        );
        fs::write(&first, b"changed-public-car").unwrap();
        assert!(!bounded_input_metadata_unchanged(
            &opened,
            &FileMetadata::symlink_metadata(&first).unwrap(),
        ));
    }

    #[cfg(unix)]
    #[test]
    fn bounded_input_rejects_symlinks() {
        let (_temp, temp_path) = canonical_tempdir();
        let target = temp_path.join("target.car");
        fs::write(&target, b"car").expect("write target");
        let link = temp_path.join("linked.car");
        std::os::unix::fs::symlink(&target, &link).expect("create input symlink");

        let error = read_bounded_regular_file(&link, "Taikai CAR", 16)
            .expect_err("input symlink must be rejected");

        assert!(
            error.to_string().contains("must not be a symlink"),
            "unexpected error: {error}"
        );
    }
    #[cfg(unix)]
    #[test]
    fn bounded_input_rejects_fifo_without_opening_it() {
        let (_temp, temp_path) = canonical_tempdir();
        let fifo = temp_path.join("segment.fifo");
        let status = std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .expect("run mkfifo");
        assert!(status.success(), "mkfifo must create the test input");

        let error = read_bounded_regular_file(&fifo, "Taikai CAR", 16)
            .expect_err("FIFO input must be rejected without waiting for a writer");

        assert!(
            error.to_string().contains("must be a regular file"),
            "unexpected error: {error}"
        );
    }
    #[test]
    fn bounded_input_rejects_in_place_size_change_during_read() {
        let (_temp, temp_path) = canonical_tempdir();
        let path = temp_path.join("changing.car");
        fs::write(&path, b"original").expect("write original input");

        let error = read_bounded_regular_file_with_post_read(&path, "Taikai CAR", 32, || {
            fs::write(&path, b"x").expect("shrink input after read");
        })
        .expect_err("an in-place size change must invalidate the read");

        assert!(
            error
                .to_string()
                .contains("changed while it was being read"),
            "unexpected error: {error}"
        );
    }
    #[test]
    fn bounded_input_rejects_same_length_content_change_during_read() {
        let (_temp, temp_path) = canonical_tempdir();
        let path = temp_path.join("mutating.car");
        fs::write(&path, b"original").expect("write original input");
        let file = fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .expect("open original input");
        file.set_times(
            fs::FileTimes::new().set_modified(UNIX_EPOCH + std::time::Duration::from_secs(1)),
        )
        .expect("set stable old modification time");
        drop(file);

        let error = read_bounded_regular_file_with_post_read(&path, "Taikai CAR", 32, || {
            fs::write(&path, b"mutated!").expect("mutate input without changing its length");
        })
        .expect_err("a same-length in-place mutation must invalidate the read");

        assert!(
            error
                .to_string()
                .contains("changed while it was being read"),
            "unexpected error: {error}"
        );
    }
    #[test]
    fn bounded_input_rejects_same_length_path_replacement_during_read() {
        let (_temp, temp_path) = canonical_tempdir();
        let path = temp_path.join("replaced.car");
        let moved = temp_path.join("original.car");
        fs::write(&path, b"original").expect("write original input");

        let error = read_bounded_regular_file_with_post_read(&path, "Taikai CAR", 32, || {
            fs::rename(&path, &moved).expect("move original input");
            fs::write(&path, b"replaced").expect("publish same-length replacement");
        })
        .expect_err("a same-length path replacement must invalidate the read");

        assert!(
            error
                .to_string()
                .contains("changed while it was being read"),
            "unexpected error: {error}"
        );
    }
    #[test]
    fn load_envelope_rejects_semantically_invalid_metadata() {
        let (_temp, temp_path) = canonical_tempdir();
        let mut envelope = sample_envelope(b"car");
        envelope.segment_duration = SegmentDuration::new(0);
        let path = temp_path.join("zero-duration-envelope.norito");
        fs::write(&path, norito::to_bytes(&envelope).expect("encode envelope"))
            .expect("write envelope");
        let error = load_envelope(&path).expect_err("zero-duration envelope must be rejected");
        assert!(
            error
                .to_string()
                .contains("duration must be greater than zero"),
            "unexpected error: {error}"
        );

        envelope.segment_duration = SegmentDuration::new(1);
        envelope.track.average_bitrate_kbps = 0;
        fs::write(&path, norito::to_bytes(&envelope).expect("encode envelope"))
            .expect("write envelope");
        let error = load_envelope(&path).expect_err("zero-bitrate envelope must be rejected");
        assert!(
            error
                .to_string()
                .contains("bitrate must be greater than zero"),
            "unexpected error: {error}"
        );
    }
    #[test]
    fn read_cek_receipt_rejects_unsupported_version() {
        let (_temp, temp_path) = canonical_tempdir();
        let mut receipt = sample_cek_receipt();
        receipt.schema_version = CEK_ROTATION_RECEIPT_VERSION_V1 + 1;
        let path = temp_path.join("unsupported-cek-receipt.norito");
        fs::write(&path, norito::to_bytes(&receipt).expect("encode receipt"))
            .expect("write receipt");
        let error = read_cek_receipt(&path).expect_err("unsupported receipt must be rejected");
        assert!(
            error
                .to_string()
                .contains("unsupported CEK rotation receipt version"),
            "unexpected error: {error}"
        );
    }
    #[test]
    fn read_cek_receipt_rejects_oversized_file_before_decode() {
        let (_temp, temp_path) = canonical_tempdir();
        let path = temp_path.join("oversized-cek-receipt.norito");
        let file = fs::File::create(&path).expect("create sparse CEK receipt");
        file.set_len(
            u64::try_from(TAIKAI_VIEWER_CEK_RECEIPT_MAX_BYTES + 1).expect("limit fits u64"),
        )
        .expect("size sparse CEK receipt");

        let error = read_cek_receipt(&path).expect_err("oversized CEK receipt must be rejected");

        assert!(
            error.to_string().contains("maximum is 262144"),
            "unexpected error: {error}"
        );
    }
    #[test]
    fn read_cek_receipt_rejects_malformed_fields() {
        let (_temp, temp_path) = canonical_tempdir();
        let path = temp_path.join("malformed-cek-receipt.norito");
        let mut receipt = sample_cek_receipt();
        receipt.new_wrap_key_label = " ".to_owned();
        fs::write(&path, norito::to_bytes(&receipt).expect("encode receipt"))
            .expect("write receipt");
        let error = read_cek_receipt(&path).expect_err("blank wrap-key label must be rejected");
        assert!(error.to_string().contains("new_wrap_key_label"));

        receipt.new_wrap_key_label = "wrap-v2".to_owned();
        receipt.hkdf_salt = [0; 32];
        fs::write(&path, norito::to_bytes(&receipt).expect("encode receipt"))
            .expect("write receipt");
        let error = read_cek_receipt(&path).expect_err("zero HKDF salt must be rejected");
        assert!(error.to_string().contains("HKDF salt"));
    }
    #[test]
    fn run_rejects_cek_receipt_for_unviewed_stream() {
        let (_temp, temp_path) = canonical_tempdir();
        let (car_bytes, envelope) = canonical_car_fixture(b"canonical viewer payload");
        let envelope_path = temp_path.join("segment.norito");
        let car_path = temp_path.join("segment.car");
        let receipt_path = temp_path.join("rotation.norito");
        fs::write(
            &envelope_path,
            norito::to_bytes(&envelope).expect("encode envelope"),
        )
        .expect("write envelope");
        fs::write(&car_path, car_bytes).expect("write CAR");
        let mut receipt = sample_cek_receipt();
        receipt.event_id =
            TaikaiEventId::new(Name::from_str("different-event").expect("event name"));
        fs::write(
            &receipt_path,
            norito::to_bytes(&receipt).expect("encode receipt"),
        )
        .expect("write receipt");
        let args = parsed_args_fixture(&temp_path);

        let error = run_with_args(args).expect_err("unrelated CEK receipt must be rejected");
        assert!(
            error
                .to_string()
                .contains("absent from the viewed segments"),
            "unexpected error: {error}"
        );
    }
    #[test]
    fn run_rejects_duplicate_segment_identity() {
        let (_temp, temp_path) = canonical_tempdir();
        let (first_car, first_envelope) = canonical_car_fixture(b"first duplicate payload");
        let (second_car, second_envelope) = canonical_car_fixture(b"second duplicate payload");
        let first_envelope_path = temp_path.join("first.norito");
        let first_car_path = temp_path.join("first.car");
        let second_envelope_path = temp_path.join("second.norito");
        let second_car_path = temp_path.join("second.car");
        fs::write(
            &first_envelope_path,
            norito::to_bytes(&first_envelope).expect("encode first envelope"),
        )
        .expect("write first envelope");
        fs::write(&first_car_path, first_car).expect("write first CAR");
        fs::write(
            &second_envelope_path,
            norito::to_bytes(&second_envelope).expect("encode second envelope"),
        )
        .expect("write second envelope");
        fs::write(&second_car_path, second_car).expect("write second CAR");
        let metrics_path = temp_path.join("metrics.prom");
        let mut args = parsed_args_fixture(&temp_path);
        args.cek_receipt = None;
        args.metrics_out = Some(metrics_path.clone());
        args.segments = vec![
            SegmentInput {
                envelope: first_envelope_path,
                car: first_car_path,
                ..SegmentInput::default()
            },
            SegmentInput {
                envelope: second_envelope_path,
                car: second_car_path,
                ..SegmentInput::default()
            },
        ];

        let error = run_with_args(args).expect_err("duplicate identity must be rejected");

        assert!(
            error
                .to_string()
                .contains("duplicate Taikai segment identity"),
            "unexpected error: {error}"
        );
        assert!(
            !metrics_path.exists(),
            "invalid input must fail before publishing metrics"
        );
    }
    #[test]
    fn run_rejects_oversized_car_before_verification() {
        let (_temp, temp_path) = canonical_tempdir();
        let envelope = sample_envelope(b"unused CAR bytes");
        let envelope_path = temp_path.join("segment.norito");
        fs::write(
            &envelope_path,
            norito::to_bytes(&envelope).expect("encode envelope"),
        )
        .expect("write envelope");
        let car_path = temp_path.join("oversized.car");
        let file = fs::File::create(&car_path).expect("create sparse CAR");
        file.set_len(u64::try_from(MAX_TAIKAI_CAR_BYTES + 1).expect("limit fits u64"))
            .expect("size sparse CAR");
        let mut args = parsed_args_fixture(&temp_path);
        args.cek_receipt = None;
        args.segments = vec![SegmentInput {
            envelope: envelope_path,
            car: car_path,
            ..SegmentInput::default()
        }];

        let error = run_with_args(args).expect_err("oversized CAR must be rejected");

        assert!(
            error
                .to_string()
                .contains(&format!("maximum is {MAX_TAIKAI_CAR_BYTES}")),
            "unexpected error: {error}"
        );
    }
    #[test]
    fn run_scopes_colliding_stream_names_by_event_in_metrics() {
        let (_temp, temp_path) = canonical_tempdir();
        let (first_car, first_envelope) = canonical_car_fixture(b"first event payload");
        let (second_car, mut second_envelope) = canonical_car_fixture(b"second event payload");
        second_envelope.event_id =
            TaikaiEventId::new(Name::from_str("second-event").expect("event name"));
        let first_envelope_path = temp_path.join("first.norito");
        let first_car_path = temp_path.join("first.car");
        let second_envelope_path = temp_path.join("second.norito");
        let second_car_path = temp_path.join("second.car");
        fs::write(
            &first_envelope_path,
            norito::to_bytes(&first_envelope).expect("encode first envelope"),
        )
        .expect("write first envelope");
        fs::write(&first_car_path, first_car).expect("write first CAR");
        fs::write(
            &second_envelope_path,
            norito::to_bytes(&second_envelope).expect("encode second envelope"),
        )
        .expect("write second envelope");
        fs::write(&second_car_path, second_car).expect("write second CAR");
        let metrics_path = temp_path.join("metrics.prom");
        let mut args = parsed_args_fixture(&temp_path);
        args.cek_receipt = None;
        args.rebuffer_events = 3;
        args.metrics_out = Some(metrics_path.clone());
        args.segments = vec![
            SegmentInput {
                envelope: first_envelope_path,
                car: first_car_path,
                ..SegmentInput::default()
            },
            SegmentInput {
                envelope: second_envelope_path,
                car: second_car_path,
                ..SegmentInput::default()
            },
        ];

        run_with_args(args).expect("colliding stream names are scoped by event");

        let metrics = fs::read_to_string(metrics_path).expect("read metrics");
        assert!(
            metrics.contains("stream=\"soranet-demo@primary\"} 1"),
            "first event stream missing: {metrics}"
        );
        assert!(
            metrics.contains("stream=\"second-event@primary\"} 1"),
            "second event stream missing: {metrics}"
        );
        assert!(
            metrics.contains("stream=\"soranet-demo@primary\"} 3"),
            "rebuffer count must target the first event-scoped stream: {metrics}"
        );
        assert!(
            !metrics.contains("stream=\"primary\"}"),
            "ambiguous unscoped stream label must not be emitted: {metrics}"
        );
    }
    #[test]
    fn pq_health_requires_finite_percentage() {
        assert_eq!(parse_pq_health("0").expect("lower bound"), 0.0);
        assert_eq!(parse_pq_health("100").expect("upper bound"), 100.0);
        for invalid in ["NaN", "inf", "-0.1", "100.1"] {
            let error = parse_pq_health(invalid).expect_err("invalid percentage");
            assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
        }
    }
    #[test]
    fn validate_car_rejects_noncanonical_bytes_with_matching_outer_commitments() {
        let car_bytes = b"not a canonical CARv2 archive";
        let envelope = sample_envelope(car_bytes);
        let error = validate_car(
            &envelope,
            car_bytes,
            Path::new("noncanonical.car"),
            DEFAULT_DA_CHUNK_SIZE,
            None,
        )
        .map(drop)
        .expect_err("noncanonical archive must be rejected");
        assert!(
            error.to_string().contains("canonical verification failed"),
            "unexpected error: {error}"
        );
    }
    #[test]
    fn validate_car_matches_every_envelope_commitment() {
        let (car_bytes, envelope) = canonical_car_fixture(b"canonical Taikai viewer payload");
        let path = Path::new("canonical.car");
        validate_car(&envelope, &car_bytes, path, DEFAULT_DA_CHUNK_SIZE, None)
            .map(drop)
            .expect("canonical commitments match");

        let mut wrong_digest = envelope.clone();
        wrong_digest.ingest.car.car_digest = BlobDigest::new([0xAA; 32]);
        let error = validate_car(&wrong_digest, &car_bytes, path, DEFAULT_DA_CHUNK_SIZE, None)
            .map(drop)
            .expect_err("digest mismatch");
        assert!(error.to_string().contains("CAR digest mismatch"));

        let mut wrong_size = envelope.clone();
        wrong_size.ingest.car.car_size_bytes = wrong_size
            .ingest
            .car
            .car_size_bytes
            .checked_add(1)
            .expect("fixture CAR size can increment");
        let error = validate_car(&wrong_size, &car_bytes, path, DEFAULT_DA_CHUNK_SIZE, None)
            .map(drop)
            .expect_err("size mismatch");
        assert!(error.to_string().contains("CAR size mismatch"));

        let mut wrong_cid = envelope.clone();
        wrong_cid.ingest.car.cid_multibase = "binvalid".to_owned();
        let error = validate_car(&wrong_cid, &car_bytes, path, DEFAULT_DA_CHUNK_SIZE, None)
            .map(drop)
            .expect_err("CID mismatch");
        assert!(error.to_string().contains("CAR CID mismatch"));

        let mut wrong_root = envelope.clone();
        wrong_root.ingest.chunk_root = BlobDigest::new([0xBB; 32]);
        let error = validate_car(&wrong_root, &car_bytes, path, DEFAULT_DA_CHUNK_SIZE, None)
            .map(drop)
            .expect_err("chunk root mismatch");
        assert!(error.to_string().contains("DA chunk root mismatch"));

        let mut wrong_count = envelope;
        wrong_count.ingest.chunk_count = wrong_count
            .ingest
            .chunk_count
            .checked_add(1)
            .expect("fixture chunk count can increment");
        let error = validate_car(&wrong_count, &car_bytes, path, DEFAULT_DA_CHUNK_SIZE, None)
            .map(drop)
            .expect_err("chunk count mismatch");
        assert!(error.to_string().contains("DA chunk count mismatch"));
    }
}
