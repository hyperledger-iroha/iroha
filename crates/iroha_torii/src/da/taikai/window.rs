//! Immutable evidence for pin-authorized Taikai media coordinates.
//!
//! A route's latest pointer alone cannot prove coverage. Admission checks each
//! advertised sequence and rejects omissions of previously pinned renditions.
//! Only the submitting envelope can stand in for its own missing slot.
//! The worker repeats the check using only durable slots and
//! commits the resulting ordered index in the authenticated anchor request.

use std::{io, path::Path};

use iroha_data_model::{
    da::{ingest::DaPinScopeV1, types::BlobDigest},
    taikai::{
        TaikaiAliasBinding, TaikaiCarPointer, TaikaiEventId, TaikaiRenditionId,
        TaikaiRoutingManifestV1, TaikaiSegmentEnvelopeV1, TaikaiStreamId,
    },
};
use iroha_fs::{OwnerDirectory, PrivateDirectory, PublishMode};
use norito::json::{self, Value};

use super::TAIKAI_SPOOL_SUBDIR;

// At most 32 * 120 * 1 KiB of slots in a seal. This leaves space for the
// maximum envelope, signing/routing manifests and indexes within 16 MiB.
const MAX_RENDITIONS: usize = 32;
const MAX_SLOT_BYTES: usize = 1024;
const SLOT_DIRECTORY: &str = "window-slots";
const SLOT_STAGING: &str = "window-staging";
const CONFIRMATIONS: &str = "taikai-published";

/// A closed window no longer needs every CAR pointer. Retain only the identity of
/// each confirmed pin alongside the source lease, so a lost response is recoverable
/// even after both the envelope and the checkpoint evidence have been retired.
pub(super) struct Publication {
    directory: PrivateDirectory,
    name: String,
    digest: [u8; 32],
}

impl Publication {
    pub(super) fn new(
        root: &Path,
        scope: &DaPinScopeV1,
        ssm: &[u8],
        trm: Option<&[u8]>,
    ) -> io::Result<Self> {
        let mut hasher = blake3::Hasher::new_derive_key("iroha.taikai.published-pin.v1");
        hasher.update(&norito::to_bytes(scope).map_err(invalid)?);
        hasher.update(blake3::hash(ssm).as_bytes());
        if let Some(bytes) = trm {
            hasher.update(blake3::hash(bytes).as_bytes());
        }
        Ok(Self {
            directory: PrivateDirectory::open_or_create(root.join(CONFIRMATIONS))?,
            name: hex::encode(scope.storage_ticket.as_bytes()),
            digest: *hasher.finalize().as_bytes(),
        })
    }

    pub(super) fn confirmed(&self) -> io::Result<bool> {
        let Some(bytes) = self
            .directory
            .read_optional(&self.name, self.digest.len())?
        else {
            return Ok(false);
        };
        check_replay(&bytes, &self.digest)?;
        Ok(true)
    }

    pub(super) fn commit(&self) -> io::Result<()> {
        match self
            .directory
            .write_atomic(&self.name, &self.digest, PublishMode::CreateNew)
        {
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => check_replay(
                &self.directory.read(&self.name, self.digest.len())?,
                &self.digest,
            ),
            result => result,
        }
    }
}

/// Only the source quota's finalized-time cleanup owns this removal.
pub(in crate::da) fn release_confirmation(
    root: &OwnerDirectory,
    ticket: &[u8; 32],
) -> io::Result<()> {
    if let Some(dir) = root.open_private_child_optional(CONFIRMATIONS)? {
        let name = hex::encode(ticket);
        if dir.read_optional(&name, 32)?.is_some() {
            dir.remove_private(&name)?;
        }
    }
    Ok(())
}

#[derive(
    Clone, Debug, PartialEq, Eq, norito::derive::JsonSerialize, norito::derive::JsonDeserialize,
)]
#[norito(deny_unknown_fields)]
struct SegmentRecord {
    slot: BlobDigest,
    rendition: String,
    sequence: u64,
    envelope_hash: BlobDigest,
    manifest_hash: BlobDigest,
    car: TaikaiCarPointer,
}

#[derive(norito::derive::JsonSerialize, norito::derive::JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct StoredSegment {
    record: SegmentRecord,
    digest: BlobDigest,
}

#[derive(norito::derive::JsonSerialize)]
struct WindowSeal {
    version: u16,
    trm_hash: BlobDigest,
    root: BlobDigest,
    records: Vec<StoredSegment>,
}

fn invalid(error: impl std::fmt::Display) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, error.to_string())
}

// Each media position has a bounded directory of immutable rendition records.
// The directory itself is the occupancy index. Publishing a record and making
// it discoverable are the same atomic operation.
fn sequence_name(
    alias: &TaikaiAliasBinding,
    event: &TaikaiEventId,
    stream: &TaikaiStreamId,
    sequence: u64,
) -> String {
    let mut hasher = blake3::Hasher::new_derive_key("iroha.taikai.media-position.v1");
    for part in [
        alias.namespace.as_str(),
        alias.name.as_str(),
        event.as_name().as_ref(),
        stream.as_name().as_ref(),
    ] {
        hasher.update(&(part.len() as u64).to_le_bytes());
        hasher.update(part.as_bytes());
    }
    hasher.update(&sequence.to_le_bytes());
    hasher.finalize().to_hex().to_string()
}

fn slot_id(
    alias: &TaikaiAliasBinding,
    event: &TaikaiEventId,
    stream: &TaikaiStreamId,
    rendition: &TaikaiRenditionId,
    sequence: u64,
) -> BlobDigest {
    let mut hasher = blake3::Hasher::new_derive_key("iroha.taikai.media-slot.v1");
    for part in [
        alias.namespace.as_str(),
        alias.name.as_str(),
        event.as_name().as_ref(),
        stream.as_name().as_ref(),
        rendition.as_name().as_ref(),
    ] {
        hasher.update(&(part.len() as u64).to_le_bytes());
        hasher.update(part.as_bytes());
    }
    hasher.update(&sequence.to_le_bytes());
    BlobDigest::from_hash(hasher.finalize())
}

impl SegmentRecord {
    fn from_envelope(
        alias: &TaikaiAliasBinding,
        envelope: &TaikaiSegmentEnvelopeV1,
    ) -> io::Result<Self> {
        if envelope.version != TaikaiSegmentEnvelopeV1::VERSION
            || envelope.segment_sequence == u64::MAX
        {
            return Err(invalid(
                "invalid Taikai segment version or terminal sequence",
            ));
        }
        Ok(Self {
            slot: slot_id(
                alias,
                &envelope.event_id,
                &envelope.stream_id,
                &envelope.rendition_id,
                envelope.segment_sequence,
            ),
            rendition: envelope.rendition_id.to_string(),
            sequence: envelope.segment_sequence,
            envelope_hash: BlobDigest::from_hash(blake3::hash(
                &norito::to_bytes(envelope).map_err(invalid)?,
            )),
            manifest_hash: envelope.ingest.manifest_hash,
            car: envelope.ingest.car.clone(),
        })
    }

    // The slot binds the rendition and sequence. Hash the binary values
    // explicitly so JSON key order and hex rendering are irrelevant.
    fn digest(&self) -> BlobDigest {
        let mut hasher = blake3::Hasher::new_derive_key("iroha.taikai.media-record.v1");
        hasher.update(self.slot.as_bytes());
        hasher.update(self.envelope_hash.as_bytes());
        hasher.update(self.manifest_hash.as_bytes());
        hasher.update(self.car.car_digest.as_bytes());
        hasher.update(&self.car.car_size_bytes.to_le_bytes());
        hasher.update(self.car.cid_multibase.as_bytes());
        BlobDigest::from_hash(hasher.finalize())
    }
}

impl StoredSegment {
    fn new(record: SegmentRecord) -> Self {
        Self {
            digest: record.digest(),
            record,
        }
    }

    fn encode(&self) -> io::Result<Vec<u8>> {
        let bytes = json::to_vec(self).map_err(invalid)?;
        if bytes.len() > MAX_SLOT_BYTES {
            return Err(invalid(
                "Taikai segment evidence exceeds the slot size limit",
            ));
        }
        Ok(bytes)
    }
}

fn slot_name(slot: &BlobDigest) -> String {
    format!("{}.json", hex::encode(slot.as_bytes()))
}

fn spool_path(root: &Path) -> io::Result<std::path::PathBuf> {
    if root.as_os_str().is_empty() {
        return Err(invalid("Taikai segment evidence requires a durable spool"));
    }
    Ok(root.join(TAIKAI_SPOOL_SUBDIR))
}

fn open_slots(spool: &Path) -> io::Result<Option<PrivateDirectory>> {
    match PrivateDirectory::open(spool.join(SLOT_DIRECTORY)) {
        Ok(dir) => Ok(Some(dir)),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err),
    }
}

fn check_replay(existing: &[u8], candidate: &[u8]) -> io::Result<()> {
    if existing != candidate {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "Taikai segment sequence already binds another envelope",
        ));
    }
    Ok(())
}

fn check_slot(position: &PrivateDirectory, name: &str, bytes: &[u8]) -> io::Result<bool> {
    if let Some(existing) = position.read_optional(name, MAX_SLOT_BYTES)? {
        check_replay(&existing, bytes)?;
        return Ok(true);
    }
    if position.entries(MAX_RENDITIONS)?.len() == MAX_RENDITIONS {
        return Err(invalid("too many Taikai renditions at this media sequence"));
    }
    Ok(false)
}

/// Preflight an individual fragment before committing a replay identity.
/// Publication repeats the checks under the stream's lineage lock.
pub(crate) fn validate_segment(
    spool_dir: &Path,
    alias: &TaikaiAliasBinding,
    envelope: &TaikaiSegmentEnvelopeV1,
) -> io::Result<()> {
    let stored = StoredSegment::new(SegmentRecord::from_envelope(alias, envelope)?);
    let bytes = stored.encode()?;
    if let Some(slots) = open_slots(&spool_path(spool_dir)?)?
        && let Some(position) = slots.open_child_optional(sequence_name(
            alias,
            &envelope.event_id,
            &envelope.stream_id,
            envelope.segment_sequence,
        ))?
    {
        check_slot(&position, &slot_name(&stored.record.slot), &bytes)?;
    }
    Ok(())
}

/// Record one pin-authorized segment under the stream's lineage lock.
/// A retry must reproduce the exact envelope even with a different DA nonce.
pub(crate) fn store_segment(
    spool_dir: &Path,
    alias: &TaikaiAliasBinding,
    envelope: &TaikaiSegmentEnvelopeV1,
) -> io::Result<()> {
    let stored = StoredSegment::new(SegmentRecord::from_envelope(alias, envelope)?);
    let bytes = stored.encode()?;
    let spool = spool_path(spool_dir)?;
    let slots = PrivateDirectory::open_or_create(spool.join(SLOT_DIRECTORY))?;
    let position = slots.ensure_child(sequence_name(
        alias,
        &envelope.event_id,
        &envelope.stream_id,
        envelope.segment_sequence,
    ))?;
    let name = slot_name(&stored.record.slot);
    if check_slot(&position, &name, &bytes)? {
        return Ok(());
    }
    write_evidence(
        &spool.join(SLOT_STAGING),
        stored.record.slot.as_bytes()[0],
        &position,
        &name,
        &bytes,
    )
}

/// Whether the record of this fragment still occupies its slot. An acknowledged
/// checkpoint retires every slot that it covers.
pub(super) fn holds_slot(
    spool_dir: &Path,
    alias: &TaikaiAliasBinding,
    envelope: &TaikaiSegmentEnvelopeV1,
) -> io::Result<bool> {
    let Some(slots) = open_slots(&spool_path(spool_dir)?)? else {
        return Ok(false);
    };
    let Some(position) = slots.open_child_optional(sequence_name(
        alias,
        &envelope.event_id,
        &envelope.stream_id,
        envelope.segment_sequence,
    ))?
    else {
        return Ok(false);
    };
    let name = slot_name(&slot_id(
        alias,
        &envelope.event_id,
        &envelope.stream_id,
        &envelope.rendition_id,
        envelope.segment_sequence,
    ));
    Ok(position.read_optional(&name, MAX_SLOT_BYTES)?.is_some())
}

/// Release the slot of a fragment whose retention has expired.
///
/// The caller holds the stream lock and has durably closed this media position.
/// A checkpoint that still claims it is refused for the missing record.
pub(super) fn release_slot(
    spool_dir: &Path,
    alias: &TaikaiAliasBinding,
    envelope: &TaikaiSegmentEnvelopeV1,
) -> io::Result<()> {
    let Some(slots) = open_slots(&spool_path(spool_dir)?)? else {
        return Ok(());
    };
    let Some(position) = slots.open_child_optional(sequence_name(
        alias,
        &envelope.event_id,
        &envelope.stream_id,
        envelope.segment_sequence,
    ))?
    else {
        return Ok(());
    };
    let name = slot_name(&slot_id(
        alias,
        &envelope.event_id,
        &envelope.stream_id,
        &envelope.rendition_id,
        envelope.segment_sequence,
    ));
    if position.read_optional(&name, MAX_SLOT_BYTES)?.is_some() {
        position.remove_private(&name)?;
    }
    if position.entries(MAX_RENDITIONS)?.is_empty() {
        position.remove_empty()?;
    }
    Ok(())
}

/// Publish a bounded immutable record under the caller's stream lock.
pub(super) fn write_evidence(
    staging_root: &Path,
    stripe: u8,
    position: &PrivateDirectory,
    name: &str,
    bytes: &[u8],
) -> io::Result<()> {
    if bytes.len() > MAX_SLOT_BYTES {
        return Err(invalid("oversized Taikai evidence"));
    }
    // Keep interrupted writes out of the occupancy index. The stream lock
    // protects the destination. One of 256 staging locks protects the single
    // unpublished extent, even when different streams share a stripe.
    let staging =
        PrivateDirectory::open_or_create(staging_root)?.ensure_child(format!("{stripe:02x}"))?;
    let lock = staging.open_lock("writer")?;
    lock.lock()?;
    staging.require_same_lock("writer", &lock)?;
    staging.reconcile_atomic_staging(&["writer"], 1, 1, MAX_SLOT_BYTES)?;
    match position.write_atomic_from_staging(&staging, name, bytes, PublishMode::CreateNew) {
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
            check_replay(&position.read(name, MAX_SLOT_BYTES)?, bytes)
        }
        result => result,
    }
}

fn window_position(
    slots: Option<&PrivateDirectory>,
    trm: &TaikaiRoutingManifestV1,
    sequence: u64,
) -> io::Result<Option<PrivateDirectory>> {
    let Some(slots) = slots else {
        return Ok(None);
    };
    slots.open_child_optional(sequence_name(
        &trm.alias_binding,
        &trm.event_id,
        &trm.stream_id,
        sequence,
    ))
}

// Called only for a validated TRM. Inspect up to 120 positions with at most
// 32 children each, without walking the global spool or retaining all handles.
fn check_coverage(
    slots: Option<&PrivateDirectory>,
    trm: &TaikaiRoutingManifestV1,
) -> io::Result<()> {
    use std::{collections::BTreeSet, ffi::OsString};
    for sequence in trm.segment_window.start_sequence..=trm.segment_window.end_sequence {
        let claimed: BTreeSet<OsString> = trm
            .renditions
            .iter()
            .filter(|route| route.ssm_range.contains(sequence))
            .map(|route| {
                OsString::from(slot_name(&slot_id(
                    &trm.alias_binding,
                    &trm.event_id,
                    &trm.stream_id,
                    &route.rendition_id,
                    sequence,
                )))
            })
            .collect();
        if claimed.is_empty() {
            return Err(invalid("Taikai checkpoint has uncovered media sequences"));
        }
        if let Some(position) = window_position(slots, trm, sequence)?
            && position
                .entries(MAX_RENDITIONS)?
                .iter()
                .any(|name| !claimed.contains(name))
        {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!("Taikai checkpoint omits an occupied rendition at sequence {sequence}"),
            ));
        }
    }
    Ok(())
}

/// The caller has verified the signed acknowledgement and established under
/// the stream lock that this window is permanently closed.
/// Never scan or delete unrelated renditions, intervals or streams.
pub(super) fn retire_window(
    spool: &Path,
    trm: &TaikaiRoutingManifestV1,
    seal: &Value,
) -> io::Result<()> {
    trm.validate().map_err(invalid)?;
    if trm.renditions.len() > MAX_RENDITIONS {
        return Err(invalid("too many renditions for retirement"));
    }
    let Some(slots) = open_slots(spool)? else {
        return Ok(());
    };
    check_coverage(Some(&slots), trm)?;
    let mut routes = trm.renditions.iter().collect::<Vec<_>>();
    routes.sort_by_key(|route| &route.rendition_id);
    let records = seal
        .get("records")
        .and_then(Value::as_array)
        .ok_or_else(|| invalid("missing sealed coverage records"))?;
    let mut records = records.iter();
    for route in routes {
        for sequence in route.ssm_range.start_sequence..=route.ssm_range.end_sequence {
            let confirmed = records
                .next()
                .ok_or_else(|| invalid("incomplete signed window"))?;
            let id = slot_id(
                &trm.alias_binding,
                &trm.event_id,
                &trm.stream_id,
                &route.rendition_id,
                sequence,
            );
            let name = slot_name(&id);
            let Some(position) = window_position(Some(&slots), trm, sequence)? else {
                continue;
            };
            let Some(bytes) = position.read_optional(&name, MAX_SLOT_BYTES)? else {
                continue;
            };
            let stored: StoredSegment = json::from_slice(&bytes).map_err(invalid)?;
            if stored.record.slot != id
                || stored.digest != stored.record.digest()
                || stored.record.sequence != sequence
                || stored.record.rendition != route.rendition_id.to_string()
                || stored.encode()?.as_slice() != bytes.as_slice()
                || &json::to_value(&stored).map_err(invalid)? != confirmed
            {
                return Err(invalid("sealed media slot has changed"));
            }
            position.remove_private(name)?;
        }
    }
    for sequence in trm.segment_window.start_sequence..=trm.segment_window.end_sequence {
        if let Some(position) = window_position(Some(&slots), trm, sequence)? {
            position.remove_empty()?;
        }
    }
    Ok(())
}

/// Give up the slots of a checkpoint that can no longer be sealed.
pub(super) fn abandon_window(spool: &Path, trm: &TaikaiRoutingManifestV1) -> io::Result<()> {
    trm.validate().map_err(invalid)?;
    let Some(slots) = open_slots(spool)? else {
        return Ok(());
    };
    for sequence in trm.segment_window.start_sequence..=trm.segment_window.end_sequence {
        if let Some(position) = window_position(Some(&slots), trm, sequence)? {
            for name in position.entries(MAX_RENDITIONS)? {
                position.remove_private(name)?;
            }
            position.remove_empty()?;
        }
    }
    Ok(())
}

/// Check a closing manifest before it can advance alias lineage. This operation
/// never publishes a provisional slot, including on a missing predecessor.
pub(crate) fn validate_window(
    spool_dir: &Path,
    trm: &TaikaiRoutingManifestV1,
    current: &TaikaiSegmentEnvelopeV1,
) -> io::Result<()> {
    build_seal(&spool_path(spool_dir)?, trm, current, false).map(drop)
}

/// Reconstruct the anchor index only from finalized slots. Here `spool` is
/// the worker's Taikai subdirectory, not the parent DA manifest directory.
pub(super) fn seal_for_anchor(
    spool: &Path,
    trm_bytes: &[u8],
    envelope_bytes: &[u8],
) -> io::Result<Value> {
    let trm: TaikaiRoutingManifestV1 = norito::decode_from_bytes(trm_bytes).map_err(invalid)?;
    let current: TaikaiSegmentEnvelopeV1 =
        norito::decode_from_bytes(envelope_bytes).map_err(invalid)?;
    if norito::to_bytes(&trm).map_err(invalid)? != trm_bytes
        || norito::to_bytes(&current).map_err(invalid)? != envelope_bytes
    {
        return Err(invalid("noncanonical Taikai checkpoint artifacts"));
    }
    json::to_value(&build_seal(spool, &trm, &current, true)?).map_err(invalid)
}

fn build_seal(
    spool: &Path,
    trm: &TaikaiRoutingManifestV1,
    current: &TaikaiSegmentEnvelopeV1,
    require_pinned: bool,
) -> io::Result<WindowSeal> {
    if !(1..=MAX_RENDITIONS).contains(&trm.renditions.len()) {
        return Err(invalid("Taikai sealed windows require 1..=32 renditions"));
    }
    trm.validate().map_err(invalid)?;
    if current.event_id != trm.event_id
        || current.stream_id != trm.stream_id
        || current.segment_sequence != trm.segment_window.end_sequence
        || !trm.renditions.iter().any(|route| {
            route.rendition_id == current.rendition_id
                && route.ssm_range.end_sequence == current.segment_sequence
        })
    {
        return Err(invalid(
            "Taikai checkpoint must be submitted by a terminal rendition segment",
        ));
    }
    let closing = SegmentRecord::from_envelope(&trm.alias_binding, current)?;
    let slots = open_slots(spool)?;
    check_coverage(slots.as_ref(), trm)?;
    let trm_hash = BlobDigest::from_hash(blake3::hash(&norito::to_bytes(trm).map_err(invalid)?));
    let mut root = blake3::Hasher::new_derive_key("iroha.taikai.window-seal.v1");
    root.update(trm_hash.as_bytes());
    let mut routes = trm.renditions.iter().collect::<Vec<_>>();
    routes.sort_by_key(|route| &route.rendition_id);
    let mut records = Vec::new();
    for route in routes {
        let rendition = route.rendition_id.to_string();
        for sequence in route.ssm_range.start_sequence..=route.ssm_range.end_sequence {
            let slot = slot_id(
                &trm.alias_binding,
                &trm.event_id,
                &trm.stream_id,
                &route.rendition_id,
                sequence,
            );
            let bytes = window_position(slots.as_ref(), trm, sequence)?
                .map(|dir| dir.read_optional(slot_name(&slot), MAX_SLOT_BYTES))
                .transpose()?
                .flatten();
            let stored = match bytes {
                Some(bytes) => {
                    let stored: StoredSegment =
                        json::from_slice(bytes.as_slice()).map_err(invalid)?;
                    if stored.record.slot != slot
                        || stored.record.rendition != rendition
                        || stored.record.sequence != sequence
                        || stored.record.digest() != stored.digest
                        || stored.encode()?.as_slice() != bytes.as_slice()
                    {
                        return Err(invalid(
                            "Taikai checkpoint slot failed identity or integrity checks",
                        ));
                    }
                    if slot == closing.slot && stored.record != closing {
                        return Err(io::Error::new(
                            io::ErrorKind::AlreadyExists,
                            "Taikai terminal slot conflicts with the submitting envelope",
                        ));
                    }
                    stored
                }
                None if !require_pinned && slot == closing.slot => {
                    let pending = StoredSegment::new(closing.clone());
                    pending.encode()?;
                    pending
                }
                None => {
                    return Err(io::Error::new(
                        io::ErrorKind::NotFound,
                        format!("missing pinned Taikai segment {rendition}/{sequence}"),
                    ));
                }
            };
            if sequence == route.ssm_range.end_sequence
                && (route.latest_car != stored.record.car
                    || route.latest_manifest_hash != stored.record.manifest_hash)
            {
                return Err(invalid(format!(
                    "Taikai checkpoint head differs from {rendition}/{sequence}"
                )));
            }
            root.update(stored.digest.as_bytes());
            records.push(stored);
        }
    }
    Ok(WindowSeal {
        version: 1,
        trm_hash,
        root: BlobDigest::from_hash(root.finalize()),
        records,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_data_model::{
        da::types::StorageTicketId,
        taikai::{
            SegmentDuration, SegmentTimestamp, TaikaiAvailabilityClass, TaikaiCodec,
            TaikaiIngestPointer, TaikaiRenditionRouteV1, TaikaiSegmentWindow, TaikaiTrackMetadata,
        },
    };

    fn envelope(rendition: &str, sequence: u64, id: u8) -> TaikaiSegmentEnvelopeV1 {
        let digest = BlobDigest::new([id; 32]);
        TaikaiSegmentEnvelopeV1::new(
            TaikaiEventId::new("event".parse().unwrap()),
            TaikaiStreamId::new("stream".parse().unwrap()),
            TaikaiRenditionId::new(rendition.parse().unwrap()),
            TaikaiTrackMetadata::data(TaikaiCodec::Custom("fixture".into()), 1_000),
            sequence,
            SegmentTimestamp::new(sequence * 200_000),
            SegmentDuration::new(200_000),
            1,
            TaikaiIngestPointer::new(
                digest,
                StorageTicketId::new([id; 32]),
                digest,
                1,
                TaikaiCarPointer::new(format!("b{id}"), digest, 1_024),
            ),
        )
    }

    fn fixture() -> (TaikaiRoutingManifestV1, [TaikaiSegmentEnvelopeV1; 4]) {
        let segments = [
            envelope("video", 0, 1),
            envelope("audio", 0, 2),
            envelope("audio", 1, 3),
            envelope("video", 1, 4),
        ];
        let window = TaikaiSegmentWindow::new(0, 1);
        let routes = [3, 2]
            .into_iter()
            .map(|idx| {
                let head = &segments[idx];
                TaikaiRenditionRouteV1 {
                    rendition_id: head.rendition_id.clone(),
                    latest_manifest_hash: head.ingest.manifest_hash,
                    latest_car: head.ingest.car.clone(),
                    availability_class: TaikaiAvailabilityClass::Hot,
                    ssm_range: window,
                }
            })
            .collect();
        (
            TaikaiRoutingManifestV1 {
                version: TaikaiRoutingManifestV1::VERSION,
                event_id: segments[0].event_id.clone(),
                stream_id: segments[0].stream_id.clone(),
                segment_window: window,
                renditions: routes,
                alias_binding: TaikaiAliasBinding {
                    namespace: "test".into(),
                    name: "stream".into(),
                    proof: vec![1],
                },
            },
            segments,
        )
    }

    #[test]
    fn taikai_first_window_preflight_creates_no_evidence_or_spool() {
        let dir = tempfile::tempdir().unwrap();
        let (mut trm, segments) = fixture();
        let first = &segments[0];
        trm.segment_window = TaikaiSegmentWindow::new(0, 0);
        trm.renditions.truncate(1);
        trm.renditions[0].ssm_range = trm.segment_window;
        trm.renditions[0].latest_manifest_hash = first.ingest.manifest_hash;
        trm.renditions[0].latest_car = first.ingest.car.clone();
        validate_window(dir.path(), &trm, first).unwrap();
        let spool = spool_path(dir.path()).unwrap();
        assert!(!spool.exists());
        let trm_bytes = norito::to_bytes(&trm).unwrap();
        let first_bytes = norito::to_bytes(first).unwrap();
        assert!(seal_for_anchor(&spool, &trm_bytes, &first_bytes).is_err());
        store_segment(dir.path(), &trm.alias_binding, first).unwrap();
        seal_for_anchor(&spool, &trm_bytes, &first_bytes).unwrap();
        assert!(seal_for_anchor(&spool, &trm_bytes, b"bad envelope").is_err());
        assert!(seal_for_anchor(&spool, b"bad trm", &first_bytes).is_err());
    }

    #[test]
    fn taikai_checkpoint_requires_every_advertised_slot_and_durable_terminal_pin() {
        let dir = tempfile::tempdir().unwrap();
        let spool = spool_path(dir.path()).unwrap();
        let (trm, segments) = fixture();
        let current = &segments[3];
        let anchor = || {
            seal_for_anchor(
                &spool,
                &norito::to_bytes(&trm).unwrap(),
                &norito::to_bytes(current).unwrap(),
            )
        };
        for index in [0, 2] {
            store_segment(dir.path(), &trm.alias_binding, &segments[index]).unwrap();
        }
        let missing = validate_window(dir.path(), &trm, current).unwrap_err();
        assert_eq!(missing.kind(), io::ErrorKind::NotFound);
        assert!(missing.to_string().contains("audio/0"));
        store_segment(dir.path(), &trm.alias_binding, &segments[1]).unwrap();
        validate_window(dir.path(), &trm, current).unwrap();
        assert_eq!(anchor().unwrap_err().kind(), io::ErrorKind::NotFound);
        store_segment(dir.path(), &trm.alias_binding, current).unwrap();
        let seal = anchor().unwrap();
        let records = seal.get("records").and_then(Value::as_array).unwrap();
        assert_eq!(records.len(), 4);
        for (record, idx) in records.iter().zip([1, 2, 0, 3]) {
            let expected = StoredSegment::new(
                SegmentRecord::from_envelope(&trm.alias_binding, &segments[idx]).unwrap(),
            );
            assert_eq!(record, &json::to_value(&expected).unwrap());
        }
        assert_eq!(anchor().unwrap(), seal);
        let different = tempfile::tempdir().unwrap();
        let mut modified = segments.clone();
        modified[1].ingest.car.car_size_bytes += 1;
        for segment in &modified {
            store_segment(different.path(), &trm.alias_binding, segment).unwrap();
        }
        let changed = seal_for_anchor(
            &spool_path(different.path()).unwrap(),
            &norito::to_bytes(&trm).unwrap(),
            &norito::to_bytes(current).unwrap(),
        )
        .unwrap();
        assert_ne!(seal.get("root"), changed.get("root"));
    }

    #[test]
    fn taikai_checkpoint_rejects_uncovered_sequences_wrong_heads_and_nonterminal_segments() {
        let dir = tempfile::tempdir().unwrap();
        let (trm, segments) = fixture();
        for segment in &segments {
            store_segment(dir.path(), &trm.alias_binding, segment).unwrap();
        }
        let valid = |manifest: &TaikaiRoutingManifestV1| {
            validate_window(dir.path(), manifest, &segments[3])
        };
        valid(&trm).unwrap();
        let mut changed = trm.clone();
        changed.renditions[1].latest_car.car_size_bytes += 1;
        assert!(valid(&changed).is_err());
        changed = trm.clone();
        changed.renditions[1].latest_manifest_hash = BlobDigest::default();
        assert!(valid(&changed).is_err());
        changed = trm.clone();
        for route in &mut changed.renditions {
            route.ssm_range.start_sequence = 1;
        }
        assert!(
            valid(&changed)
                .unwrap_err()
                .to_string()
                .contains("uncovered")
        );
        assert!(validate_window(dir.path(), &trm, &segments[0]).is_err());
        changed.renditions.clear();
        assert!(valid(&changed).is_err());
        changed.renditions = vec![trm.renditions[0].clone(); MAX_RENDITIONS + 1];
        assert!(valid(&changed).unwrap_err().to_string().contains("1..=32"));
    }

    #[test]
    fn interrupted_slot_staging_does_not_claim_a_rendition() {
        let dir = tempfile::tempdir().unwrap();
        let (trm, segments) = fixture();
        let first = &segments[0];
        let slot = SegmentRecord::from_envelope(&trm.alias_binding, first)
            .unwrap()
            .slot;
        let stage =
            PrivateDirectory::open_or_create(spool_path(dir.path()).unwrap().join(SLOT_STAGING))
                .unwrap()
                .ensure_child(format!("{:02x}", slot.as_bytes()[0]))
                .unwrap();
        stage.create_lock("writer").unwrap();
        stage
            .write_atomic(".iroha-fs-1-0.tmp", b"partial", PublishMode::CreateNew)
            .unwrap();
        validate_segment(dir.path(), &trm.alias_binding, first).unwrap();
        store_segment(dir.path(), &trm.alias_binding, first).unwrap();
        assert_eq!(
            stage.entries(1).unwrap(),
            [std::ffi::OsString::from("writer")]
        );
        for segment in &segments[1..3] {
            store_segment(dir.path(), &trm.alias_binding, segment).unwrap();
        }
        validate_window(dir.path(), &trm, &segments[3]).unwrap();
    }

    #[test]
    fn checkpoint_rechecks_occupancy_after_a_competing_rendition_is_pinned() {
        let dir = tempfile::tempdir().unwrap();
        let (trm, segments) = fixture();
        let mut video_only = trm.clone();
        video_only.renditions.truncate(1);
        let current = &segments[3];
        store_segment(dir.path(), &trm.alias_binding, &segments[0]).unwrap();

        // A pending proposal alone does not occupy a slot. Another producer
        // can still win a position after the closing producer's preflight.
        validate_segment(dir.path(), &trm.alias_binding, &segments[1]).unwrap();
        validate_window(dir.path(), &video_only, current).unwrap();
        for segment in &segments[1..3] {
            store_segment(dir.path(), &trm.alias_binding, segment).unwrap();
        }
        let mut shortened = trm.clone();
        shortened.renditions[1].ssm_range.start_sequence = 1;
        for omitted in [&video_only, &shortened] {
            omitted.validate().unwrap();
            let err = validate_window(dir.path(), omitted, current).unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
            assert!(
                err.to_string()
                    .contains("omits an occupied rendition at sequence 0")
            );
        }
        validate_window(dir.path(), &trm, current).unwrap();
        store_segment(dir.path(), &trm.alias_binding, current).unwrap();
        let spool = spool_path(dir.path()).unwrap();
        let anchor = |manifest| {
            seal_for_anchor(
                &spool,
                &norito::to_bytes(manifest).unwrap(),
                &norito::to_bytes(current).unwrap(),
            )
        };
        assert_eq!(
            anchor(&video_only).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        let seal = anchor(&trm).unwrap();
        assert!(retire_window(&spool, &shortened, &seal).is_err());
        assert_eq!(anchor(&trm).unwrap(), seal);
        retire_window(&spool, &trm, &seal).unwrap();
        assert!(
            open_slots(&spool)
                .unwrap()
                .unwrap()
                .entries(1)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn checkpoint_accepts_partial_ranges_without_unclaimed_occupied_slots() {
        let dir = tempfile::tempdir().unwrap();
        let (mut trm, segments) = fixture();
        trm.renditions[1].ssm_range.start_sequence = 1;
        for index in [0, 2] {
            store_segment(dir.path(), &trm.alias_binding, &segments[index]).unwrap();
        }
        // The missing audio/0 is occupied under a different stream alias.
        let mut other = trm.alias_binding.clone();
        other.name.push('2');
        store_segment(dir.path(), &other, &segments[1]).unwrap();
        validate_window(dir.path(), &trm, &segments[3]).unwrap();
        store_segment(dir.path(), &trm.alias_binding, &segments[3]).unwrap();
        let spool = spool_path(dir.path()).unwrap();
        let seal = seal_for_anchor(
            &spool,
            &norito::to_bytes(&trm).unwrap(),
            &norito::to_bytes(&segments[3]).unwrap(),
        )
        .unwrap();
        assert_eq!(seal["records"].as_array().unwrap().len(), 3);
        retire_window(&spool, &trm, &seal).unwrap();
        let mut changed = segments[1].clone();
        changed.wallclock_unix_ms += 1;
        assert_eq!(
            validate_segment(dir.path(), &other, &changed)
                .unwrap_err()
                .kind(),
            io::ErrorKind::AlreadyExists
        );
    }

    #[test]
    fn one_media_position_cannot_outgrow_a_checkpoint() {
        let dir = tempfile::tempdir().unwrap();
        let (trm, _) = fixture();
        for id in 0..MAX_RENDITIONS {
            let segment = envelope(&format!("r{id}"), 0, id as u8);
            store_segment(dir.path(), &trm.alias_binding, &segment).unwrap();
        }
        let extra = envelope("extra", 0, 99);
        assert!(validate_segment(dir.path(), &trm.alias_binding, &extra).is_err());
        assert!(store_segment(dir.path(), &trm.alias_binding, &extra).is_err());
        let original = envelope("r0", 0, 0);
        validate_segment(dir.path(), &trm.alias_binding, &original).unwrap();
        store_segment(dir.path(), &trm.alias_binding, &original).unwrap();
    }

    #[test]
    fn taikai_slot_refuses_replacement_and_is_bound_to_the_alias_and_envelope() {
        let dir = tempfile::tempdir().unwrap();
        let (trm, segments) = fixture();
        let original = &segments[3];
        let mut changed = original.clone();
        changed.wallclock_unix_ms += 1;
        let store = |segment: &TaikaiSegmentEnvelopeV1| {
            store_segment(dir.path(), &trm.alias_binding, segment)
        };
        let preflight = |segment: &TaikaiSegmentEnvelopeV1| {
            validate_segment(dir.path(), &trm.alias_binding, segment)
        };
        preflight(original).unwrap();
        assert!(!spool_path(dir.path()).unwrap().exists());
        store(original).unwrap();
        preflight(original).unwrap();
        store(original).unwrap();
        assert_eq!(
            preflight(&changed).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(
            store(&changed).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        store(original).unwrap();
        for segment in &segments[..3] {
            store(segment).unwrap();
        }
        assert_eq!(
            validate_window(dir.path(), &trm, &changed)
                .unwrap_err()
                .kind(),
            io::ErrorKind::AlreadyExists
        );
        let mut other = trm.clone();
        other.alias_binding.name.push('2');
        store_segment(dir.path(), &other.alias_binding, &changed).unwrap();
        assert_eq!(
            validate_window(dir.path(), &other, &changed)
                .unwrap_err()
                .kind(),
            io::ErrorKind::NotFound
        );
        changed.ingest.car.cid_multibase = "b".repeat(MAX_SLOT_BYTES);
        assert_eq!(
            preflight(&changed).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        assert_eq!(
            store(&changed).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        assert!(store_segment(Path::new(""), &trm.alias_binding, original).is_err());
    }

    #[test]
    fn taikai_retired_envelope_replay_requires_exact_published_evidence() {
        use iroha_crypto::{Algorithm, Hash, HashOf, KeyPair};
        use iroha_data_model::{
            account::AccountId,
            taikai::{TaikaiSegmentSigningBodyV1, TaikaiStreamBindingV1},
        };

        let dir = tempfile::tempdir().unwrap();
        let segment = envelope("video", 7, 1);
        let stream =
            TaikaiStreamBindingV1::new(HashOf::from_untyped_unchecked(Hash::new(b"stream")));
        let signer = KeyPair::try_from_seed(vec![7; 32], Algorithm::Ed25519).unwrap();
        let mut body = TaikaiSegmentSigningBodyV1::new(
            BlobDigest::from_hash(blake3::hash(&norito::to_bytes(&segment).unwrap())),
            segment.ingest.manifest_hash,
            segment.ingest.car.car_digest,
            segment.segment_sequence,
            AccountId::new(signer.public_key().clone()),
            signer.public_key().clone(),
            1,
            stream,
        );
        let scope = DaPinScopeV1 {
            network_id: iroha_data_model::NetworkId::from_genesis_hash(
                HashOf::from_untyped_unchecked(Hash::new(b"genesis")),
            ),
            owner: body.publisher_account.clone(),
            request_authorization_digest: BlobDigest::new([5; 32]),
            lane_id: iroha_model_base::topology::LaneId::SINGLE,
            epoch: stream.epoch(),
            sequence: 42,
            storage_ticket: segment.ingest.storage_ticket,
            manifest_hash: iroha_data_model::sorafs::pin_registry::ManifestDigest::new([1; 32]),
            alias: None,
        };
        let marker = |body: &TaikaiSegmentSigningBodyV1, scope: &DaPinScopeV1| {
            Publication::new(dir.path(), scope, &norito::to_bytes(body).unwrap(), None).unwrap()
        };
        let publication = marker(&body, &scope);
        assert!(!publication.confirmed().unwrap());
        publication.commit().unwrap();
        publication.commit().unwrap();
        assert!(marker(&body, &scope).confirmed().unwrap());
        let mut different = scope.clone();
        different.sequence += 1;
        assert!(marker(&body, &different).confirmed().is_err());
        assert!(
            Publication::new(
                dir.path(),
                &scope,
                &norito::to_bytes(&body).unwrap(),
                Some(b"other window")
            )
            .unwrap()
            .confirmed()
            .is_err()
        );
        let original = body.clone();
        body.segment_envelope_hash = BlobDigest::default();
        assert!(marker(&body, &scope).confirmed().is_err());
        body = original;
        body.segment_sequence += 1;
        assert!(marker(&body, &scope).commit().is_err());
        let root = OwnerDirectory::open(dir.path()).unwrap();
        release_confirmation(&root, scope.storage_ticket.as_bytes()).unwrap();
        release_confirmation(&root, scope.storage_ticket.as_bytes()).unwrap();
        assert!(!publication.confirmed().unwrap());
    }

    #[test]
    fn checkpoint_retirement_is_exact_idempotent_and_does_not_touch_a_later_window() {
        let dir = tempfile::tempdir().unwrap();
        let (trm, segments) = fixture();
        for segment in &segments {
            store_segment(dir.path(), &trm.alias_binding, segment).unwrap();
        }
        let spool = spool_path(dir.path()).unwrap();
        let mut later = segments[3].clone();
        later.segment_sequence += 1;
        store_segment(dir.path(), &trm.alias_binding, &later).unwrap();
        let seal = seal_for_anchor(
            &spool,
            &norito::to_bytes(&trm).unwrap(),
            &norito::to_bytes(&segments[3]).unwrap(),
        )
        .unwrap();
        let mut damaged = seal.clone();
        damaged
            .as_object_mut()
            .unwrap()
            .insert("records".into(), Value::Array(vec![Value::Null]));
        assert!(retire_window(&spool, &trm, &damaged).is_err());
        let slots = open_slots(&spool).unwrap().unwrap();
        assert_eq!(slots.entries(10).unwrap().len(), 3);
        for sequence in 0..=1 {
            let position = window_position(Some(&slots), &trm, sequence)
                .unwrap()
                .unwrap();
            assert_eq!(position.entries(MAX_RENDITIONS).unwrap().len(), 2);
        }
        retire_window(&spool, &trm, &seal).unwrap();
        retire_window(&spool, &trm, &seal).unwrap();
        assert_eq!(slots.entries(10).unwrap().len(), 1);
        later.wallclock_unix_ms += 1;
        assert!(validate_segment(dir.path(), &trm.alias_binding, &later).is_err());
    }

    #[test]
    fn an_unsealable_checkpoint_gives_up_only_its_own_slots() {
        let dir = tempfile::tempdir().unwrap();
        let (trm, segments) = fixture();
        let later = envelope("video", 2, 5);
        for segment in segments[1..].iter().chain([&later]) {
            store_segment(dir.path(), &trm.alias_binding, segment).unwrap();
        }
        let spool = spool_path(dir.path()).unwrap();
        for _ in 0..2 {
            abandon_window(&spool, &trm).unwrap();
            for segment in &segments {
                assert!(!holds_slot(dir.path(), &trm.alias_binding, segment).unwrap());
            }
            assert!(holds_slot(dir.path(), &trm.alias_binding, &later).unwrap());
        }
    }

    #[test]
    fn taikai_checkpoint_rejects_corrupt_substituted_and_oversize_slot_files() {
        let dir = tempfile::tempdir().unwrap();
        let (trm, segments) = fixture();
        for segment in &segments {
            store_segment(dir.path(), &trm.alias_binding, segment).unwrap();
        }
        let path = |idx: usize| {
            let slot = SegmentRecord::from_envelope(&trm.alias_binding, &segments[idx])
                .unwrap()
                .slot;
            spool_path(dir.path())
                .unwrap()
                .join(SLOT_DIRECTORY)
                .join(sequence_name(
                    &trm.alias_binding,
                    &trm.event_id,
                    &trm.stream_id,
                    segments[idx].segment_sequence,
                ))
                .join(slot_name(&slot))
        };
        let validate = || validate_window(dir.path(), &trm, &segments[3]);
        let target = path(0);
        let mut bad: StoredSegment = json::from_slice(&std::fs::read(&target).unwrap()).unwrap();
        bad.record.car.car_size_bytes += 1;
        for data in [
            json::to_vec(&bad).unwrap(),
            std::fs::read(path(1)).unwrap(),
            vec![0; MAX_SLOT_BYTES + 1],
        ] {
            std::fs::write(&target, data).unwrap();
            assert!(validate().is_err());
        }
        #[cfg(unix)]
        {
            std::fs::remove_file(&target).unwrap();
            std::os::unix::fs::symlink(path(1), &target).unwrap();
            assert!(validate().is_err());
            assert!(store_segment(dir.path(), &trm.alias_binding, &segments[0]).is_err());
        }
    }
}
