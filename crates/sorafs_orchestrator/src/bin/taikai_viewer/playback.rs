//! Authenticate publisher-signed segments and stage an aligned local CMAF/HLS presentation.
//!
//! The caller pins the publisher and stream-opening transaction independently of the media.
//! This consumer does not attest payment, replication or the current on-chain authority state.

use super::{
    ParsedArgs, SegmentInput, StagedOutput,
    hls::{self, Media, Presentation, Rendition, Slot},
    read_bounded_regular_file,
};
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
use sorafs_car::taikai_publication::{MAX_INIT_SEGMENT_BYTES, META_TAIKAI_INIT_SEGMENT};
use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
    num::NonZeroUsize,
    path::PathBuf,
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;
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
        if self.output.is_none() && !self.initializers.is_empty() {
            return Err("--init requires --hls-out".into());
        }
        let remote = !args.remote.operators.is_empty();
        if remote {
            if !signed || self.output.is_none() {
                return Err(
                    "--operator requires --publisher-key, --stream-transaction-hash and --hls-out"
                        .into(),
                );
            }
            if !args.segments.is_empty() || self.da_chunk_size.is_some() {
                return Err("--segment and --da-chunk-size describe local files and cannot be combined with --operator".into());
            }
        } else if args.remote.recording || args.remote.exit_after_idle.is_some() {
            return Err("--recording and --exit-after-idle require --operator".into());
        }
        if self.live_window.is_some() && (!remote || args.remote.recording) {
            return Err("--live-window requires --operator and excludes --recording".into());
        }
        if args.remote.recording && args.remote.exit_after_idle.is_some() {
            return Err("--exit-after-idle applies to live playback only".into());
        }
        if args.remote.allow_gaps && !args.remote.recording {
            return Err("--allow-gaps requires --recording".into());
        }
        // Players start three fragments before the end. The upper bound keeps the state small.
        if self
            .live_window
            .is_some_and(|window| !(3..=300).contains(&window.get()))
        {
            return Err("--live-window must be between 3 and 300 fragments".into());
        }
        if args
            .remote
            .exit_after_idle
            .is_some_and(|idle| idle > std::time::Duration::from_secs(86_400))
        {
            return Err("--exit-after-idle must not exceed 86400 seconds".into());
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

    /// The initialization segment of a fragment. The signed envelope carries it. A pinned
    /// `--init` file supplies one that the publisher left out, and checks one that is there.
    pub(super) fn initializer<'a>(
        &self,
        envelope: &'a TaikaiSegmentEnvelopeV1,
    ) -> Result<Cow<'a, [u8]>> {
        let id = envelope.rendition_id.to_string();
        let pinned = self.initializers.get(&id);
        if let Some(init) = signed_init(&envelope.metadata)? {
            if pinned.is_some_and(|(digest, _)| blake3::hash(init).as_bytes() != digest) {
                return Err(format!(
                    "the signed CMAF initializer of `{id}` differs from its --init pin"
                )
                .into());
            }
            return Ok(Cow::Borrowed(init));
        }
        let (digest, path) = pinned.ok_or_else(|| {
            format!("`{id}` was published without --init-segment; add --init {id}=BLAKE3_HEX=PATH")
        })?;
        let init = read_bounded_regular_file(path, "CMAF initializer", 8 * 1024 * 1024)?;
        if init.is_empty() || blake3::hash(&init).as_bytes() != digest {
            return Err("CMAF initializer differs from pinned digest".into());
        }
        Ok(Cow::Owned(init))
    }
}

fn signed_init(metadata: &ExtraMetadata) -> Result<Option<&[u8]>> {
    let mut entries = metadata
        .items
        .iter()
        .filter(|entry| entry.key == META_TAIKAI_INIT_SEGMENT);
    let Some(entry) = entries.next() else {
        return Ok(None);
    };
    if entries.next().is_some()
        || entry.visibility != MetadataVisibility::Public
        || !matches!(entry.encryption, MetadataEncryption::None)
        || entry.value.is_empty()
        || entry.value.len() > MAX_INIT_SEGMENT_BYTES
    {
        return Err("the envelope carries an invalid CMAF initializer".into());
    }
    Ok(Some(&entry.value))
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

pub(super) fn authenticate_bytes(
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

/// Local fragments in presentation order.
#[derive(Default)]
pub(super) struct Timeline {
    tracks: BTreeMap<Track, Recorded>,
}

struct Recorded {
    track: TaikaiTrackMetadata,
    codec: Option<String>,
    fragments: BTreeMap<u64, Fragment>,
    inits: BTreeMap<String, Vec<u8>>,
}

struct Fragment {
    start: u64,
    end: u64,
    media: Option<(Media, StagedOutput)>,
}

/// Facts of a finished recording.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Recording {
    pub(super) slots: u64,
    pub(super) max_skew_micros: u64,
}

impl Timeline {
    /// Add one verified payload and stage it if there is an output directory.
    pub(super) fn push(
        &mut self,
        envelope: &TaikaiSegmentEnvelopeV1,
        payload: &[u8],
        digest: blake3::Hash,
        options: &Options,
    ) -> Result<()> {
        let key = (
            envelope.event_id.clone(),
            envelope.stream_id.clone(),
            envelope.rendition_id.clone(),
        );
        let recorded = self.tracks.entry(key).or_insert_with(|| Recorded {
            track: envelope.track.clone(),
            codec: None,
            fragments: BTreeMap::new(),
            inits: BTreeMap::new(),
        });
        if recorded.track != envelope.track {
            return Err("rendition metadata changed without a new rendition identity".into());
        }
        let sequence = envelope.segment_sequence;
        let start = envelope.segment_start_pts.as_micros();
        let end = start
            .checked_add(u64::from(envelope.segment_duration.as_micros()))
            .ok_or("Taikai presentation interval overflow")?;
        let media = options
            .output
            .as_deref()
            .map(|directory| -> Result<_> {
                let id = envelope.rendition_id.to_string();
                let init = options.initializer(envelope)?;
                let (media, codec) = hls::describe(&id, sequence, start, &init, payload, digest);
                recorded.codec = recorded.codec.take().or(codec);
                recorded
                    .inits
                    .entry(media.init.clone())
                    .or_insert_with(|| init.into_owned());
                let path = directory.join(&media.uri);
                let staged = StagedOutput::prepare_public(&path, "CMAF fragment", payload)?;
                Ok((media, staged))
            })
            .transpose()?;
        let fragment = Fragment { start, end, media };
        if recorded.fragments.insert(sequence, fragment).is_some() {
            return Err("duplicate Taikai segment identity".into());
        }
        Ok(())
    }

    /// Check that every rendition is contiguous and, with an output directory, write one
    /// complete presentation in which all renditions cover the same slots. `allow_gaps`
    /// lists a missing fragment as a gap instead of failing.
    pub(super) fn finish(
        self,
        options: &Options,
        allow_gaps: bool,
        staged: &mut Vec<StagedOutput>,
    ) -> Result<Recording> {
        for recorded in self.tracks.values() {
            let mut previous: Option<(u64, u64)> = None;
            for (&sequence, fragment) in &recorded.fragments {
                if let Some((last, end)) = previous {
                    if fragment.start < end {
                        return Err("Taikai presentation intervals overlap or regress".into());
                    }
                    let follows = sequence - last == 1;
                    if !follows && !allow_gaps || follows && fragment.start != end {
                        return Err("Taikai recording has a sequence or presentation gap; repair the missing segment before playback".into());
                    }
                }
                previous = Some((sequence, fragment.end));
            }
        }
        let Some(output) = options.output.as_deref() else {
            return Ok(Recording::default());
        };
        let ((event, stream, _), _) = self
            .tracks
            .first_key_value()
            .ok_or("empty Taikai presentation")?;
        let mut spans = BTreeMap::new();
        for ((e, s, _), recorded) in &self.tracks {
            if e != event || s != stream || recorded.track.kind == TaikaiTrackKind::Data {
                return Err("HLS output requires a single audio/video stream".into());
            }
            for (&sequence, fragment) in &recorded.fragments {
                let span = (fragment.start, fragment.end);
                if *spans.entry(sequence).or_insert(span) != span {
                    return Err("HLS rendition timestamps do not align for switching".into());
                }
            }
        }
        if !allow_gaps
            && self
                .tracks
                .values()
                .any(|recorded| recorded.fragments.len() != spans.len())
        {
            return Err("recorded renditions do not cover the same sequence range".into());
        }
        let mut slots = hls::contiguous_slots(&spans)?;
        let mut renditions = BTreeMap::new();
        let mut inits = BTreeSet::new();
        for ((_, _, id), recorded) in self.tracks {
            let id = id.to_string();
            let mut previous: Option<Media> = None;
            let mut fragments = recorded.fragments;
            for slot in &mut slots {
                let Some(fragment) = fragments.remove(&slot.sequence) else {
                    continue;
                };
                let (media, output) = fragment.media.ok_or("missing verified CMAF output")?;
                slot.discontinuity |= previous
                    .as_ref()
                    .is_some_and(|previous| hls::restarts(previous, &media));
                previous = Some(media.clone());
                slot.media.insert(id.clone(), media);
                staged.push(output);
            }
            for (uri, init) in recorded.inits {
                if inits.insert(uri.clone()) {
                    let path = output.join(uri);
                    staged.push(StagedOutput::prepare_public(
                        &path,
                        "CMAF initializer",
                        &init,
                    )?);
                }
            }
            renditions.insert(
                id,
                Rendition {
                    track: recorded.track,
                    codec: recorded.codec,
                },
            );
        }
        let lists = Presentation {
            renditions: &renditions,
            slots: &slots,
            discontinuities: 0,
            target_secs: slots.iter().map(hls::target_secs).max().unwrap_or(1),
            recording: true,
            ended: true,
        }
        .playlists()?;
        for (name, text) in lists {
            staged.push(StagedOutput::prepare_public(
                &output.join(name),
                "HLS playlist",
                text.as_bytes(),
            )?);
        }
        Ok(Recording {
            slots: slots.len() as u64,
            max_skew_micros: slots
                .iter()
                .filter_map(Slot::skew_micros)
                .max()
                .unwrap_or(0),
        })
    }
}
