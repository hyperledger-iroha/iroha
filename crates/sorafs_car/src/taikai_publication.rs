//! Shared construction of the bytes signed by Taikai producers and checked by Torii.
use crate::{CarBuildPlan, CarWriter, ChunkStore};
use iroha_data_model::{
    da::{compute_sample_window, prelude::*},
    sorafs::pin_registry::StorageClass,
    taikai::*,
};
use iroha_model_base::name::Name;
use reqwest::StatusCode;
use std::{
    io,
    str::FromStr,
    time::{Duration, Instant},
};
/// Maximum framed segment envelope shared by publishers, the anchor spool and playback.
pub const TAIKAI_ANCHOR_ENVELOPE_MAX_BYTES: usize = 256 * 1024;
/// Canonical `taikai.event_id` metadata key.
pub const META_TAIKAI_EVENT_ID: &str = "taikai.event_id";
/// Canonical `taikai.stream_id` metadata key.
pub const META_TAIKAI_STREAM_ID: &str = "taikai.stream_id";
/// Canonical `taikai.rendition_id` metadata key.
pub const META_TAIKAI_RENDITION_ID: &str = "taikai.rendition_id";
/// Canonical `taikai.track.kind` metadata key.
pub const META_TAIKAI_TRACK_KIND: &str = "taikai.track.kind";
/// Canonical `taikai.track.codec` metadata key.
pub const META_TAIKAI_TRACK_CODEC: &str = "taikai.track.codec";
/// Canonical `taikai.track.bitrate_kbps` metadata key.
pub const META_TAIKAI_TRACK_BITRATE: &str = "taikai.track.bitrate_kbps";
/// Canonical `taikai.track.resolution` metadata key.
pub const META_TAIKAI_TRACK_RESOLUTION: &str = "taikai.track.resolution";
/// Canonical `taikai.track.audio_layout` metadata key.
pub const META_TAIKAI_TRACK_AUDIO_LAYOUT: &str = "taikai.track.audio_layout";
/// Canonical `taikai.segment.sequence` metadata key.
pub const META_TAIKAI_SEGMENT_SEQUENCE: &str = "taikai.segment.sequence";
/// Canonical `taikai.segment.start_pts` metadata key.
pub const META_TAIKAI_SEGMENT_START: &str = "taikai.segment.start_pts";
/// Canonical `taikai.segment.duration` metadata key.
pub const META_TAIKAI_SEGMENT_DURATION: &str = "taikai.segment.duration";
/// Canonical `taikai.wallclock_unix_ms` metadata key.
pub const META_TAIKAI_WALLCLOCK_MS: &str = "taikai.wallclock_unix_ms";
/// Canonical `taikai.instrumentation.ingest_latency_ms` metadata key.
pub const META_TAIKAI_INGEST_LATENCY_MS: &str = "taikai.instrumentation.ingest_latency_ms";
/// Canonical `taikai.instrumentation.live_edge_drift_ms` metadata key.
pub const META_TAIKAI_LIVE_EDGE_DRIFT_MS: &str = "taikai.instrumentation.live_edge_drift_ms";
/// Canonical `taikai.instrumentation.ingest_node_id` metadata key.
pub const META_TAIKAI_INGEST_NODE_ID: &str = "taikai.instrumentation.ingest_node_id";
/// Public metadata key with the raw CMAF initialization segment of a rendition.
/// The envelope carries it, so the publisher's segment signature covers it.
pub const META_TAIKAI_INIT_SEGMENT: &str = "taikai.init_segment";
/// Largest CMAF initialization segment that one fragment may carry.
pub const MAX_INIT_SEGMENT_BYTES: usize = 64 * 1024;
/// Canonical `taikai.ssm` metadata key.
pub const META_TAIKAI_SSM: &str = "taikai.ssm";
/// Canonical `taikai.trm` metadata key.
pub const META_TAIKAI_TRM: &str = "taikai.trm";
/// Canonical `taikai.availability_class` metadata key.
pub const META_TAIKAI_AVAILABILITY_CLASS: &str = "taikai.availability_class";
/// Canonical `taikai.replication.replicas` metadata key.
pub const META_TAIKAI_REPLICATION_REPLICAS: &str = "taikai.replication.replicas";
/// Canonical `taikai.replication.storage_class` metadata key.
pub const META_TAIKAI_REPLICATION_STORAGE: &str = "taikai.replication.storage_class";
/// Canonical `taikai.replication.hot_retention_secs` metadata key.
pub const META_TAIKAI_REPLICATION_HOT_SECS: &str = "taikai.replication.hot_retention_secs";
/// Canonical `taikai.replication.cold_retention_secs` metadata key.
pub const META_TAIKAI_REPLICATION_COLD_SECS: &str = "taikai.replication.cold_retention_secs";
/// Canonical `da.proof.tier` metadata key.
pub const META_DA_PROOF_TIER: &str = "da.proof.tier";
/// Canonical `da.proof.pdp.sample_window` metadata key.
pub const META_DA_PDP_SAMPLE_WINDOW: &str = "da.proof.pdp.sample_window";
/// Canonical `da.proof.potr.sample_window` metadata key.
pub const META_DA_POTR_SAMPLE_WINDOW: &str = "da.proof.potr.sample_window";

/// Canonical envelope, always using the DA source geometry for the PoR fields.
pub fn canonical_envelope(
    manifest: &DaManifestV1,
    manifest_hash: BlobDigest,
    chunk_store: &ChunkStore,
    canonical_payload: &[u8],
    chunking_observer: Option<&dyn Fn(Duration)>,
) -> Result<TaikaiSegmentEnvelopeV1, (StatusCode, String)> {
    let metadata = &manifest.metadata;
    let event_id = TaikaiEventId::new(parse_name(metadata, META_TAIKAI_EVENT_ID)?);
    let stream_id = TaikaiStreamId::new(parse_name(metadata, META_TAIKAI_STREAM_ID)?);
    let rendition_id = TaikaiRenditionId::new(parse_name(metadata, META_TAIKAI_RENDITION_ID)?);
    let track_kind = TaikaiTrackKind::from_str(require_utf8(metadata, META_TAIKAI_TRACK_KIND)?)
        .map_err(|err| parse_error(META_TAIKAI_TRACK_KIND, &(err)))?;
    let codec = TaikaiCodec::from_str(require_utf8(metadata, META_TAIKAI_TRACK_CODEC)?)
        .map_err(|err| parse_error(META_TAIKAI_TRACK_CODEC, &(err)))?;
    let bitrate = parse_u32(
        require_utf8(metadata, META_TAIKAI_TRACK_BITRATE)?,
        META_TAIKAI_TRACK_BITRATE,
    )?;
    if bitrate == 0 {
        return Err(bad_request(
            META_TAIKAI_TRACK_BITRATE,
            "must be greater than zero",
        ));
    }
    let track = match track_kind {
        TaikaiTrackKind::Video => {
            let resolution_str = require_utf8(metadata, META_TAIKAI_TRACK_RESOLUTION)?;
            let resolution = TaikaiResolution::from_str(resolution_str)
                .map_err(|err| parse_error(META_TAIKAI_TRACK_RESOLUTION, &(err)))?;
            if !matches!(
                codec,
                TaikaiCodec::AvcHigh
                    | TaikaiCodec::HevcMain10
                    | TaikaiCodec::Av1Main
                    | TaikaiCodec::Custom(_)
            ) {
                return Err(bad_request(
                    META_TAIKAI_TRACK_CODEC,
                    "codec is not valid for a video track; expected AV1/AVC/HEVC or custom",
                ));
            }
            TaikaiTrackMetadata::video(codec, bitrate, resolution)
        }
        TaikaiTrackKind::Audio => {
            let layout_str = require_utf8(metadata, META_TAIKAI_TRACK_AUDIO_LAYOUT)?;
            let layout = TaikaiAudioLayout::from_str(layout_str)
                .map_err(|err| parse_error(META_TAIKAI_TRACK_AUDIO_LAYOUT, &(err)))?;
            if !matches!(
                codec,
                TaikaiCodec::AacLc | TaikaiCodec::Opus | TaikaiCodec::Custom(_)
            ) {
                return Err(bad_request(
                    META_TAIKAI_TRACK_CODEC,
                    "codec is not valid for an audio track; expected AAC/Opus or custom",
                ));
            }
            TaikaiTrackMetadata::audio(codec, bitrate, layout)
        }
        TaikaiTrackKind::Data => TaikaiTrackMetadata::data(codec, bitrate),
    };
    if matches!(track.kind, TaikaiTrackKind::Video) && track.resolution.is_none() {
        return Err((
            StatusCode::BAD_REQUEST,
            format!("metadata entry `{META_TAIKAI_TRACK_RESOLUTION}` is required for video tracks"),
        ));
    }
    if matches!(track.kind, TaikaiTrackKind::Audio) && track.audio_layout.is_none() {
        return Err((
            StatusCode::BAD_REQUEST,
            format!(
                "metadata entry `{META_TAIKAI_TRACK_AUDIO_LAYOUT}` is required for audio tracks"
            ),
        ));
    }
    let segment_sequence = parse_u64(
        require_utf8(metadata, META_TAIKAI_SEGMENT_SEQUENCE)?,
        META_TAIKAI_SEGMENT_SEQUENCE,
    )?;
    let segment_start_pts = parse_u64(
        require_utf8(metadata, META_TAIKAI_SEGMENT_START)?,
        META_TAIKAI_SEGMENT_START,
    )?;
    let segment_duration = parse_u32(
        require_utf8(metadata, META_TAIKAI_SEGMENT_DURATION)?,
        META_TAIKAI_SEGMENT_DURATION,
    )?;
    if segment_duration == 0 {
        return Err(bad_request(
            META_TAIKAI_SEGMENT_DURATION,
            "must be greater than zero",
        ));
    }
    let wallclock_unix_ms = parse_u64(
        require_utf8(metadata, META_TAIKAI_WALLCLOCK_MS)?,
        META_TAIKAI_WALLCLOCK_MS,
    )?;
    let chunk_count: u32 = chunk_store
        .chunks()
        .len()
        .try_into()
        .map_err(|_| internal_error("chunk count exceeds supported range".into()))?;
    let chunking_started = Instant::now();
    let plan = CarBuildPlan::single_file(canonical_payload)
        .map_err(|err| internal_error(format!("failed to derive CAR plan: {err}")))?;
    let mut sink = io::sink();
    let stats = CarWriter::new(&plan, canonical_payload)
        .map_err(|err| internal_error(format!("failed to initialise CAR writer: {err}")))?
        .write_to(&mut sink)
        .map_err(|err| internal_error(format!("failed to compute CAR digests: {err}")))?;
    if let Some(observer) = chunking_observer {
        observer(chunking_started.elapsed());
    }
    let car_digest = BlobDigest::from_hash(stats.car_archive_digest);
    let car_pointer = TaikaiCarPointer::new(
        format!("b{}", encode_base32_lower(&stats.car_cid)),
        car_digest,
        stats.car_size,
    );
    let ingest_pointer = TaikaiIngestPointer::new(
        manifest_hash,
        manifest.storage_ticket,
        manifest.chunk_root,
        chunk_count,
        car_pointer,
    );
    let mut envelope = TaikaiSegmentEnvelopeV1::new(
        event_id,
        stream_id,
        rendition_id,
        track,
        segment_sequence,
        SegmentTimestamp::new(segment_start_pts),
        SegmentDuration::new(segment_duration),
        wallclock_unix_ms,
        ingest_pointer,
    );
    if let Some(latency_str) = optional_utf8(metadata, META_TAIKAI_INGEST_LATENCY_MS)? {
        let latency = parse_u32(latency_str, META_TAIKAI_INGEST_LATENCY_MS)?;
        envelope.instrumentation.encoder_to_ingest_latency_ms = Some(latency);
    }
    let live_edge_drift_ms =
        if let Some(drift_str) = optional_utf8(metadata, META_TAIKAI_LIVE_EDGE_DRIFT_MS)? {
            Some(parse_i32(drift_str, META_TAIKAI_LIVE_EDGE_DRIFT_MS)?)
        } else {
            None
        };
    if let Some(drift) = live_edge_drift_ms {
        envelope.instrumentation.live_edge_drift_ms = Some(drift);
    }
    if let Some(node_id) = optional_utf8(metadata, META_TAIKAI_INGEST_NODE_ID)?
        && !node_id.trim().is_empty()
    {
        envelope.instrumentation.ingest_node_id = Some(node_id.trim().to_owned());
    }

    envelope
        .segment_start_pts
        .as_micros()
        .checked_add(u64::from(segment_duration))
        .ok_or_else(|| bad_request(META_TAIKAI_SEGMENT_START, "presentation interval overflow"))?;
    // Wire-visible extension entries are carried verbatim. Canonical track and
    // derived policy fields have typed owners and never appear twice.
    envelope.metadata.items.extend(
        metadata
            .items
            .iter()
            .filter(|item| {
                !matches!(
                    item.key.as_str(),
                    META_TAIKAI_EVENT_ID
                        | META_TAIKAI_STREAM_ID
                        | META_TAIKAI_RENDITION_ID
                        | META_TAIKAI_TRACK_KIND
                        | META_TAIKAI_TRACK_CODEC
                        | META_TAIKAI_TRACK_BITRATE
                        | META_TAIKAI_TRACK_RESOLUTION
                        | META_TAIKAI_TRACK_AUDIO_LAYOUT
                        | META_TAIKAI_SEGMENT_SEQUENCE
                        | META_TAIKAI_SEGMENT_START
                        | META_TAIKAI_SEGMENT_DURATION
                        | META_TAIKAI_WALLCLOCK_MS
                        | META_TAIKAI_INGEST_LATENCY_MS
                        | META_TAIKAI_LIVE_EDGE_DRIFT_MS
                        | META_TAIKAI_INGEST_NODE_ID
                        | META_TAIKAI_AVAILABILITY_CLASS
                        | META_TAIKAI_REPLICATION_REPLICAS
                        | META_TAIKAI_REPLICATION_STORAGE
                        | META_TAIKAI_REPLICATION_HOT_SECS
                        | META_TAIKAI_REPLICATION_COLD_SECS
                        | META_DA_PROOF_TIER
                        | META_DA_PDP_SAMPLE_WINDOW
                        | META_DA_POTR_SAMPLE_WINDOW
                        | META_TAIKAI_SSM
                        | META_TAIKAI_TRM
                )
            })
            .cloned(),
    );
    Ok(envelope)
}
fn parse_u64(value: &str, key: &str) -> Result<u64, (StatusCode, String)> {
    value
        .trim()
        .parse::<u64>()
        .map_err(|err| bad_request(key, format!("invalid integer `{value}`: {err}")))
}
/// Parse an unsigned media counter from exactly one public metadata entry.
pub fn parse_u64_metadata(
    metadata: &ExtraMetadata,
    key: &str,
) -> Result<u64, (StatusCode, String)> {
    parse_u64(require_utf8(metadata, key)?, key)
}
fn parse_u32(value: &str, key: &str) -> Result<u32, (StatusCode, String)> {
    value
        .trim()
        .parse::<u32>()
        .map_err(|err| bad_request(key, format!("invalid integer `{value}`: {err}")))
}
fn parse_i32(value: &str, key: &str) -> Result<i32, (StatusCode, String)> {
    value
        .trim()
        .parse::<i32>()
        .map_err(|err| bad_request(key, format!("invalid integer `{value}`: {err}")))
}
/// Parse a required media identifier with the canonical name syntax.
pub fn parse_name(metadata: &ExtraMetadata, key: &str) -> Result<Name, (StatusCode, String)> {
    let value = require_utf8(metadata, key)?;
    Name::from_str(value.trim())
        .map_err(|err| bad_request(key, format!("invalid Name `{value}`: {err}")))
}
/// Read one public, unencrypted UTF-8 field, rejecting repeated keys.
pub fn require_utf8<'a>(
    metadata: &'a ExtraMetadata,
    key: &str,
) -> Result<&'a str, (StatusCode, String)> {
    let entry = metadata_entry(metadata, key)?;
    std::str::from_utf8(&entry.value).map_err(|_| bad_request(key, "value must be valid UTF-8"))
}
fn optional_utf8<'a>(
    metadata: &'a ExtraMetadata,
    key: &str,
) -> Result<Option<&'a str>, (StatusCode, String)> {
    let Some(entry) = unique_metadata_entry(metadata, key)? else {
        return Ok(None);
    };
    validate_metadata_entry(entry).map_err(|message| bad_request(key, message))?;
    let value = std::str::from_utf8(&entry.value)
        .map_err(|_| bad_request(key, "value must be valid UTF-8"))?;
    Ok(Some(value))
}
fn metadata_entry<'a>(
    metadata: &'a ExtraMetadata,
    key: &str,
) -> Result<&'a MetadataEntry, (StatusCode, String)> {
    let entry = unique_metadata_entry(metadata, key)?.ok_or_else(|| {
        (
            StatusCode::BAD_REQUEST,
            format!("metadata entry `{key}` is required for Taikai segments"),
        )
    })?;
    validate_metadata_entry(entry).map_err(|message| bad_request(key, message))?;
    Ok(entry)
}
fn unique_metadata_entry<'a>(
    metadata: &'a ExtraMetadata,
    key: &str,
) -> Result<Option<&'a MetadataEntry>, (StatusCode, String)> {
    let mut matching = metadata.items.iter().filter(|entry| entry.key == key);
    let first = matching.next();
    if matching.next().is_some() {
        return Err(bad_request(key, "metadata entry must appear at most once"));
    }
    Ok(first)
}
/// Reject encrypted or private typed media fields.
pub fn validate_metadata_entry(entry: &MetadataEntry) -> Result<(), String> {
    if entry.visibility != MetadataVisibility::Public {
        return Err("must use public visibility".into());
    }
    if !matches!(entry.encryption, MetadataEncryption::None) {
        return Err("must not be encrypted".into());
    }
    Ok(())
}
/// Identify the metadata field that failed validation.
pub fn bad_request(key: &str, message: impl Into<String>) -> (StatusCode, String) {
    (
        StatusCode::BAD_REQUEST,
        format!("invalid Taikai metadata `{key}`: {}", message.into()),
    )
}
fn parse_error(key: &str, err: &TaikaiParseError) -> (StatusCode, String) {
    bad_request(key, err.to_string())
}
/// Report a local archive or encoding failure.
pub fn internal_error(message: String) -> (StatusCode, String) {
    (StatusCode::INTERNAL_SERVER_ERROR, message)
}
/// Encode CID bytes in unpadded lowercase base32.
pub fn encode_base32_lower(data: &[u8]) -> String {
    const ALPHABET: &[u8; 32] = b"abcdefghijklmnopqrstuvwxyz234567";
    if data.is_empty() {
        return String::new();
    }
    let mut acc = 0u32;
    let mut bits = 0u32;
    let capacity = data.len().saturating_mul(8).div_ceil(5);
    let mut out = Vec::with_capacity(capacity);
    for &byte in data {
        acc = (acc << 8) | u32::from(byte);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            let index = ((acc >> bits) & 0x1f) as usize;
            out.push(ALPHABET[index]);
        }
    }
    if bits > 0 {
        let index = ((acc << (5 - bits)) & 0x1f) as usize;
        out.push(ALPHABET[index]);
    }
    let mut encoded = String::with_capacity(out.len());
    for byte in out {
        encoded.push(char::from(byte));
    }
    encoded
}
/// Bind the effective availability, replication and sampling policies to the manifest.
pub fn apply_taikai_ingest_tags(
    metadata: &mut ExtraMetadata,
    availability: Option<TaikaiAvailabilityClass>,
    retention: &RetentionPolicy,
    payload_len: u64,
) {
    let availability_class =
        availability.unwrap_or_else(|| TaikaiAvailabilityClass::from(retention.storage_class));
    upsert_metadata(
        metadata,
        META_TAIKAI_AVAILABILITY_CLASS,
        availability_label(availability_class),
    );
    upsert_metadata(
        metadata,
        META_DA_PROOF_TIER,
        storage_class_label(retention.storage_class),
    );
    upsert_metadata(
        metadata,
        META_TAIKAI_REPLICATION_REPLICAS,
        retention.required_replicas.to_string(),
    );
    upsert_metadata(
        metadata,
        META_TAIKAI_REPLICATION_STORAGE,
        storage_class_label(retention.storage_class),
    );
    upsert_metadata(
        metadata,
        META_TAIKAI_REPLICATION_HOT_SECS,
        retention.hot_retention_secs.to_string(),
    );
    upsert_metadata(
        metadata,
        META_TAIKAI_REPLICATION_COLD_SECS,
        retention.cold_retention_secs.to_string(),
    );
    let sample_window = compute_sample_window(payload_len);
    upsert_metadata(
        metadata,
        META_DA_PDP_SAMPLE_WINDOW,
        sample_window.to_string(),
    );
    upsert_metadata(
        metadata,
        META_DA_POTR_SAMPLE_WINDOW,
        sample_window.to_string(),
    );
}
fn upsert_metadata(metadata: &mut ExtraMetadata, key: &str, value: impl Into<Vec<u8>>) {
    metadata.items.retain(|entry| entry.key != key);
    metadata.items.push(MetadataEntry::new(
        key,
        value.into(),
        MetadataVisibility::Public,
    ));
}
fn availability_label(class: TaikaiAvailabilityClass) -> &'static str {
    match class {
        TaikaiAvailabilityClass::Hot => "hot",
        TaikaiAvailabilityClass::Warm => "warm",
        TaikaiAvailabilityClass::Cold => "cold",
    }
}
fn storage_class_label(class: StorageClass) -> &'static str {
    match class {
        StorageClass::Hot => "hot",
        StorageClass::Warm => "warm",
        StorageClass::Cold => "cold",
    }
}

/// Signed media is charged on byte-time, independently of the DA blob minimum.
pub fn media_rent(
    policy: &DaRentPolicyV1,
    bytes: u64,
    retention: &RetentionPolicy,
) -> Result<DaRentQuote, DaRentError> {
    policy.quote_media(
        bytes,
        retention
            .hot_retention_secs
            .max(retention.cold_retention_secs),
    )
}

/// Prepare the exact manifest and signed envelope before Torii admission.
///
/// # Errors
/// Rejects invalid fragment geometry, mutable metadata, or invalid media descriptors.
#[cfg(feature = "da-ipa")]
pub fn prepare_publication(
    request: &DaIngestRequest,
    issued_at_unix: u64,
    rent_policy: &DaRentPolicyV1,
) -> eyre::Result<(DaManifestV1, TaikaiSegmentEnvelopeV1)> {
    use crate::da_commitments::{
        build_chunk_commitments, ipa_commitment_from_chunks, manifest_stripe_layout_fields,
    };
    use eyre::{ensure, eyre};
    ensure!(issued_at_unix != 0, "Taikai issuance time must be positive");
    ensure!(
        request.blob_class == BlobClass::TaikaiSegment
            && request.compression == Compression::Identity,
        "expected an uncompressed Taikai segment"
    );
    ensure!(
        request.total_size == request.payload.len() as u64
            && request.payload_hash == BlobDigest::from_hash(blake3::hash(&request.payload)),
        "payload differs from signed intent"
    );
    sorafs_manifest::da::validate_source_geometry(request.total_size, request.chunk_size)?;
    ensure!(
        request.erasure_profile.parity_shards >= 2,
        "expected at least two parity shards"
    );
    let mut metadata = request.metadata.clone();
    for item in &metadata.items {
        ensure!(item.key != "taikai.cache_hint", "retired Taikai metadata");
        ensure!(
            !matches!(item.visibility, MetadataVisibility::GovernanceOnly)
                || !matches!(item.encryption, MetadataEncryption::None),
            "private metadata must be encrypted before signing"
        );
    }
    metadata
        .items
        .retain(|e| !matches!(e.key.as_str(), META_TAIKAI_SSM | META_TAIKAI_TRM));
    apply_taikai_ingest_tags(
        &mut metadata,
        None,
        &request.retention_policy,
        request.total_size,
    );
    let mut store = ChunkStore::with_profile(crate::da_payload::chunk_profile_for_request(
        request.chunk_size,
    ));
    store.ingest_bytes(&request.payload)?;
    let fail = |(_, msg): (StatusCode, String)| eyre!(msg);
    let chunks = build_chunk_commitments(request, &store, &request.payload).map_err(fail)?;
    let (total_stripes, shards_per_stripe) =
        manifest_stripe_layout_fields(store.chunks().len(), &request.erasure_profile)
            .map_err(fail)?;
    let ipa_commitment = ipa_commitment_from_chunks(&chunks).map_err(fail)?;
    let mut manifest = DaManifestV1 {
        version: DaManifestV1::VERSION,
        client_blob_id: request.client_blob_id,
        lane_id: request.lane_id,
        epoch: request.epoch,
        blob_class: request.blob_class,
        codec: request.codec.clone(),
        blob_hash: BlobDigest::from_hash(*store.payload_digest()),
        chunk_root: BlobDigest::new(*store.por_tree().root()),
        storage_ticket: StorageTicketId::default(),
        total_size: request.total_size,
        chunk_size: request.chunk_size,
        total_stripes,
        shards_per_stripe,
        erasure_profile: request.erasure_profile,
        retention_policy: request.retention_policy.clone(),
        rent_quote: media_rent(rent_policy, request.total_size, &request.retention_policy)?,
        chunks,
        ipa_commitment,
        metadata,
        issued_at_unix: 0,
    };
    manifest.storage_ticket =
        StorageTicketId::from_hash(blake3::hash(&norito::to_bytes(&manifest)?));
    manifest.issued_at_unix = issued_at_unix;
    let encoded = norito::to_bytes(&manifest)?;
    ensure!(
        encoded.len() <= DaManifestV1::MAX_ENCODED_BYTES,
        "Taikai manifest exceeds DA limit"
    );
    let envelope = canonical_envelope(
        &manifest,
        BlobDigest::from_hash(blake3::hash(&encoded)),
        &store,
        &request.payload,
        None,
    )
    .map_err(fail)?;
    Ok((manifest, envelope))
}
