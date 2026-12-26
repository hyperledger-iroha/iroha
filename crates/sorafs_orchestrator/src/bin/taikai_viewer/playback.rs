//! Authenticate publisher-signed segments and stage an aligned local CMAF/HLS presentation.
//!
//! The caller pins the publisher and stream-opening transaction independently of the media.
//! This consumer does not attest payment, replication or the current on-chain authority state.

use super::{ParsedArgs, SegmentInput, StagedOutput, read_bounded_regular_file};
use iroha_crypto::PublicKey;
use iroha_data_model::{
    account::AccountId,
    da::{
        manifest::DaManifestV1,
        types::{BlobClass, BlobDigest, ExtraMetadata, MetadataEncryption, MetadataVisibility},
    },
    taikai::{
        TaikaiEventId, TaikaiRenditionId, TaikaiSegmentEnvelopeV1, TaikaiSegmentSigningBodyV1,
        TaikaiSegmentSigningManifestV1, TaikaiStreamBindingV1, TaikaiStreamId, TaikaiTrackKind,
        TaikaiTrackMetadata,
    },
};
use sorafs_car::verifier::VerifiedCanonicalCarV1;
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write as _,
    num::NonZeroUsize,
    path::{Path, PathBuf},
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
type Track = (TaikaiEventId, TaikaiStreamId, TaikaiRenditionId);

#[derive(Default)]
pub(super) struct Options {
    pub(super) publisher: Option<PublicKey>,
    pub(super) stream: Option<TaikaiStreamBindingV1>,
    pub(super) da_chunk_size: Option<u32>,
    pub(super) live_window: Option<NonZeroUsize>,
    pub(super) output: Option<PathBuf>,
    /// Operator-pinned initialization digests and files, keyed by rendition.
    pub(super) initializers: BTreeMap<String, ([u8; 32], PathBuf)>,
}

impl Options {
    pub(super) fn add_init(&mut self, arg: &str) -> Result<()> {
        let mut parts = arg.splitn(3, '=');
        let (Some(rendition), Some(hash), Some(path)) = (parts.next(), parts.next(), parts.next())
        else {
            return Err("--init requires RENDITION=BLAKE3_HEX=PATH".into());
        };
        if rendition.is_empty() || path.is_empty() || self.initializers.contains_key(rendition) {
            return Err("empty or duplicate --init rendition/path".into());
        }
        let mut digest = [0u8; 32];
        hex::decode_to_slice(hash, &mut digest)?;
        self.initializers
            .insert(rendition.to_string(), (digest, path.into()));
        Ok(())
    }

    pub(super) fn validate(&self, args: &ParsedArgs) -> Result<()> {
        let signed = self.publisher.is_some();
        if signed != self.stream.is_some() {
            return Err(
                "--publisher-key and --stream-transaction-hash must be pinned together".into(),
            );
        }
        if self.output.is_some() && !signed {
            return Err("HLS playback requires a pinned publisher and stream transaction".into());
        }
        if self.output.is_none() && (!self.initializers.is_empty() || self.live_window.is_some()) {
            return Err("--init and --live-window require --hls-out".into());
        }
        if signed
            && (args.rebuffer_events != 0
                || args.cek_receipt.is_some()
                || args.cek_fetch_ms.is_some()
                || args.pq_health.is_some()
                || !args.alerts.is_empty())
        {
            return Err(
                "synthetic telemetry is only permitted in offline fixture verification".into(),
            );
        }
        for segment in &args.segments {
            if segment.shards.is_some() && !signed {
                return Err(
                    "shard repair requires a pinned publisher and stream transaction".into(),
                );
            }
            if segment.ssm.is_some() != signed || segment.manifest.is_some() != signed {
                return Err("signed playback requires a manifest and SSM for every segment and both independent pins".into());
            }
        }
        Ok(())
    }

    pub(super) fn authenticate(
        &self,
        segment: &SegmentInput,
        envelope: &TaikaiSegmentEnvelopeV1,
    ) -> Result<Option<DaManifestV1>> {
        let (Some(publisher), Some(stream), Some(manifest_path), Some(ssm_path)) = (
            &self.publisher,
            self.stream,
            &segment.manifest,
            &segment.ssm,
        ) else {
            if self.publisher.is_none()
                && self.stream.is_none()
                && segment.manifest.is_none()
                && segment.ssm.is_none()
            {
                return Ok(None);
            }
            return Err("incomplete Taikai signing inputs".into());
        };
        let bytes = read_bounded_regular_file(
            manifest_path,
            "Taikai DA manifest",
            DaManifestV1::MAX_ENCODED_BYTES,
        )?;
        let ssm = read_bounded_regular_file(ssm_path, "Taikai signing manifest", 256 * 1024)?;
        let manifest = authenticate_bytes(envelope, &bytes, &ssm, publisher, stream)?;
        if self
            .da_chunk_size
            .is_some_and(|size| size != manifest.chunk_size)
        {
            return Err("explicit DA chunk width differs from the signed manifest".into());
        }
        Ok(Some(manifest))
    }
}

fn bound_stream(metadata: &ExtraMetadata, stream: &TaikaiStreamBindingV1) -> bool {
    let mut entries = metadata
        .items
        .iter()
        .filter(|entry| entry.key == "taikai.stream_transaction");
    let Some(entry) = entries.next() else {
        return false;
    };
    entries.next().is_none()
        && entry.visibility == MetadataVisibility::Public
        && matches!(entry.encryption, MetadataEncryption::None)
        && entry.value == stream.transaction_hash.to_string().as_bytes()
}

fn authenticate_bytes(
    envelope: &TaikaiSegmentEnvelopeV1,
    manifest_bytes: &[u8],
    ssm_bytes: &[u8],
    publisher: &PublicKey,
    stream: TaikaiStreamBindingV1,
) -> Result<DaManifestV1> {
    let ssm: TaikaiSegmentSigningManifestV1 = norito::decode_from_bytes(ssm_bytes)?;
    let body = &ssm.body;
    if norito::to_bytes(&ssm)? != ssm_bytes
        || body.version != TaikaiSegmentSigningBodyV1::VERSION
        || body.signed_unix_ms == 0
        || &body.publisher_key != publisher
        || body.publisher_account != AccountId::new(publisher.clone())
        || body.stream != stream
    {
        return Err("invalid Taikai signing manifest or publisher/stream pin mismatch".into());
    }
    ssm.signature.verify(publisher, body)?;
    if body.segment_envelope_hash
        != BlobDigest::from_hash(blake3::hash(&norito::to_bytes(envelope)?))
        || body.manifest_hash != envelope.ingest.manifest_hash
        || body.manifest_hash != BlobDigest::from_hash(blake3::hash(manifest_bytes))
        || body.car_digest != envelope.ingest.car.car_digest
        || body.segment_sequence != envelope.segment_sequence
        || !bound_stream(&envelope.metadata, &stream)
    {
        return Err("segment or DA manifest does not match the publisher signature".into());
    }
    let manifest = DaManifestV1::decode_canonical(manifest_bytes)?;
    if manifest.version != DaManifestV1::VERSION
        || manifest.blob_class != BlobClass::TaikaiSegment
        || manifest.issued_at_unix == 0
        || manifest.epoch != stream.epoch()
        || !bound_stream(&manifest.metadata, &stream)
        || manifest.storage_ticket != envelope.ingest.storage_ticket
        || manifest.chunk_root != envelope.ingest.chunk_root
    {
        return Err("DA manifest does not match the Taikai stream and envelope".into());
    }
    Ok(manifest)
}

#[derive(Default)]
pub(super) struct Timeline {
    tracks: BTreeMap<Track, Rendition>,
}

struct Rendition {
    track: TaikaiTrackMetadata,
    fragments: BTreeMap<u64, Fragment>,
}

struct Fragment {
    start: u64,
    end: u64,
    bytes: u64,
    uri: String,
    media: Option<StagedOutput>,
}

impl Timeline {
    pub(super) fn push(
        &mut self,
        envelope: &TaikaiSegmentEnvelopeV1,
        car: &VerifiedCanonicalCarV1<'_>,
        output: Option<&Path>,
    ) -> Result<()> {
        let key = (
            envelope.event_id.clone(),
            envelope.stream_id.clone(),
            envelope.rendition_id.clone(),
        );
        let rendition = self.tracks.entry(key).or_insert_with(|| Rendition {
            track: envelope.track.clone(),
            fragments: BTreeMap::new(),
        });
        if rendition.track != envelope.track {
            return Err("rendition metadata changed without a new rendition identity".into());
        }
        let sequence = envelope.segment_sequence;
        let start = envelope.segment_start_pts.as_micros();
        let end = start
            .checked_add(u64::from(envelope.segment_duration.as_micros()))
            .ok_or("Taikai presentation interval overflow")?;
        let uri = format!(
            "media-{}-{sequence}-{}.m4s",
            blake3::hash(envelope.rendition_id.as_name().as_ref().as_bytes()),
            car.payload_digest()
        );
        let media = output
            .map(|directory| {
                StagedOutput::from_reader(
                    &directory.join(&uri),
                    "CMAF fragment",
                    car.payload_reader(),
                )
            })
            .transpose()?;
        let fragment = Fragment {
            start,
            end,
            uri,
            media,
            bytes: car.stats().payload_bytes,
        };
        if rendition.fragments.insert(sequence, fragment).is_some() {
            return Err("duplicate Taikai segment identity".into());
        }
        Ok(())
    }

    /// Archives require complete contiguous sequences. A live refresh advertises only
    /// the latest common suffix after a gap, so every selected rendition can switch
    /// at the same boundary and no missing fragment is silently relabelled.
    pub(super) fn finish(self, options: &Options, staged: &mut Vec<StagedOutput>) -> Result<usize> {
        let mut gaps = 0;
        for rendition in self.tracks.values() {
            let mut prev: Option<(u64, u64)> = None;
            for (&sequence, fragment) in &rendition.fragments {
                if let Some((previous, end)) = prev {
                    if fragment.start < end {
                        return Err("Taikai presentation intervals overlap or regress".into());
                    }
                    if sequence - previous != 1 || fragment.start != end {
                        if options.live_window.is_none() {
                            return Err("Taikai archive has a sequence or presentation gap; repair the missing segment before playback".into());
                        }
                        gaps += 1;
                    }
                }
                prev = Some((sequence, fragment.end));
            }
        }
        let Some(output) = options.output.as_deref() else {
            return Ok(gaps);
        };
        let ((event, stream, _), reference) = self
            .tracks
            .first_key_value()
            .ok_or("empty Taikai presentation")?;
        let mut common: BTreeSet<u64> = reference.fragments.keys().copied().collect();
        for ((e, s, _), rendition) in &self.tracks {
            if e != event || s != stream || rendition.track.kind == TaikaiTrackKind::Data {
                return Err("HLS output requires a single audio/video stream".into());
            }
            common.retain(|seq| rendition.fragments.contains_key(seq));
            if options.live_window.is_none() && common.len() != rendition.fragments.len() {
                return Err("archive renditions do not cover the same sequence range".into());
            }
        }
        if options.live_window.is_none() && common.len() != reference.fragments.len() {
            return Err("archive renditions do not cover the same sequence range".into());
        }
        if options.initializers.len() != self.tracks.len() {
            return Err("provide one trusted --init for every HLS rendition".into());
        }
        let last = *common
            .last()
            .ok_or("HLS renditions have no complete segment in common")?;
        let mut first = last;
        let mut discontinuity = false;
        for &sequence in common.iter().rev().skip(1) {
            if sequence + 1 != first
                || reference.fragments[&sequence].end != reference.fragments[&first].start
            {
                discontinuity = true;
                break;
            }
            if options
                .live_window
                .is_some_and(|limit| last - first >= limit.get() as u64 - 1)
            {
                break;
            }
            first = sequence;
        }
        for sequence in first..=last {
            let slot = &reference.fragments[&sequence];
            for rendition in self.tracks.values() {
                let other = &rendition.fragments[&sequence];
                if (slot.start, slot.end) != (other.start, other.end) {
                    return Err("HLS rendition timestamps do not align for switching".into());
                }
            }
        }
        let mut audio = Vec::new();
        let mut video = Vec::new();
        let mut lists = Vec::new();
        for ((_, _, id), mut rendition) in self.tracks {
            let (expected, init_path) = options
                .initializers
                .get(&id.to_string())
                .ok_or("missing trusted rendition initializer")?;
            let init = read_bounded_regular_file(init_path, "CMAF initializer", 8 * 1024 * 1024)?;
            if init.is_empty() || blake3::hash(&init).as_bytes() != expected {
                return Err("CMAF initializer differs from pinned digest".into());
            }
            let label = blake3::hash(id.as_name().as_ref().as_bytes());
            let init_uri = format!("init-{label}-{}.mp4", hex::encode(expected));
            staged.push(StagedOutput::prepare(
                &output.join(&init_uri),
                "CMAF initializer",
                &init,
            )?);
            let mut durations = String::new();
            let mut max_duration = 0;
            let mut peak = u64::from(rendition.track.average_bitrate_kbps) * 1000;
            for (_, fragment) in rendition.fragments.range_mut(first..=last) {
                staged.push(
                    fragment
                        .media
                        .take()
                        .ok_or("missing verified CMAF output")?,
                );
                let duration = fragment.end - fragment.start;
                max_duration = max_duration.max(duration);
                peak = peak.max((fragment.bytes * 8_000_000).div_ceil(duration));
                writeln!(
                    durations,
                    "#EXTINF:{}.{:06},\n{}",
                    duration / 1_000_000,
                    duration % 1_000_000,
                    fragment.uri
                )?;
            }
            let mut list = format!(
                "#EXTM3U\n#EXT-X-VERSION:7\n#EXT-X-TARGETDURATION:{}\n#EXT-X-MEDIA-SEQUENCE:{first}\n",
                max_duration.div_ceil(1_000_000)
            );
            if options.live_window.is_none() {
                list.push_str("#EXT-X-PLAYLIST-TYPE:VOD\n");
            }
            if discontinuity {
                list.push_str("#EXT-X-DISCONTINUITY\n");
            }
            writeln!(list, "#EXT-X-MAP:URI=\"{init_uri}\"")?;
            list.push_str(&durations);
            if options.live_window.is_none() {
                list.push_str("#EXT-X-ENDLIST\n");
            }
            let uri = format!("track-{label}.m3u8");
            lists.push(StagedOutput::prepare(
                &output.join(&uri),
                "HLS media playlist",
                list.as_bytes(),
            )?);
            if let Some(size) = rendition.track.resolution {
                video.push((uri, peak, size));
            } else {
                audio.push((uri, peak));
            }
        }
        let mut master = "#EXTM3U\n#EXT-X-VERSION:7\n".to_string();
        if video.is_empty() {
            for (uri, peak) in audio {
                writeln!(master, "#EXT-X-STREAM-INF:BANDWIDTH={peak}\n{uri}")?;
            }
        } else {
            let mut audio_peak = 0;
            for (index, (uri, peak)) in audio.iter().enumerate() {
                let default = if index == 0 { "YES" } else { "NO" };
                writeln!(
                    master,
                    "#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"audio\",NAME=\"audio-{index}\",DEFAULT={default},AUTOSELECT=YES,URI=\"{uri}\""
                )?;
                audio_peak = audio_peak.max(*peak);
            }
            let group = if audio.is_empty() {
                ""
            } else {
                ",AUDIO=\"audio\""
            };
            for (uri, peak, size) in video {
                writeln!(
                    master,
                    "#EXT-X-STREAM-INF:BANDWIDTH={},RESOLUTION={}x{}{group}\n{uri}",
                    peak + audio_peak,
                    size.width,
                    size.height
                )?;
            }
        }
        staged.extend(lists);
        staged.push(StagedOutput::prepare(
            &output.join("master.m3u8"),
            "HLS master playlist",
            master.as_bytes(),
        )?);
        Ok(gaps)
    }
}
