//! Shared validation, streaming ingestion and durable qualification for operator-preseed stores.
//! Live calls use the backend held by the Inrou runtime for the lifetime of the host.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::{self, Read, Seek, SeekFrom, Write},
    path::Path,
    process,
};

use norito::json;
use sorafs_car::{
    CarBuildPlan, CarStreamingWriter, ChunkStore, ChunkStoreError, FilePlan, PayloadSource,
    chunker_registry, compute_chunk_plan_digest_sha3,
};
use sorafs_chunker::ChunkProfile;
use sorafs_manifest::{
    BLAKE3_256_MULTIHASH_CODE, ManifestV1, PinPolicyConstraints, decode_manifest_v1_canonical,
    operator_preseed::{
        OPERATOR_PRESEED_STORE_RECEIPT_DIR_V1, OperatorPreseedArtifactReceiptV1,
        OperatorPreseedSessionReceiptV1,
    },
    validate_manifest,
};

use super::{
    operator_preseed_store_receipt_path, preflight_operator_preseed_store_receipt,
    qualified_manifests_after_ingest, read_operator_preseed_store_receipt,
    validate_operator_preseed_store_receipts,
};
use crate::store::StorageBackend;

/// Decode the canonical manifest, verify all governance signatures and enforce the store quota.
///
/// # Errors
/// Returns an error on malformed or unsigned manifests and oversized payloads.
pub fn decode_preseed_manifest(
    bytes: &[u8],
    max_capacity_bytes: u64,
) -> Result<ManifestV1, String> {
    let manifest = decode_manifest_v1_canonical(bytes)
        .map_err(|error| format!("failed to parse manifest: {error}"))?;
    validate_manifest(
        &manifest,
        &PinPolicyConstraints {
            require_council_signatures: true,
            ..PinPolicyConstraints::default()
        },
    )
    .map_err(|error| format!("failed to validate manifest: {error}"))?;
    enforce_ingest_capacity(manifest.content_length, max_capacity_bytes)?;
    Ok(manifest)
}

/// Check whether the entire payload could fit in the configured store.
///
/// # Errors
/// Returns an error when the manifest declares a payload larger than the store.
pub fn enforce_ingest_capacity(content_length: u64, max_capacity_bytes: u64) -> Result<(), String> {
    if content_length > max_capacity_bytes {
        return Err(format!(
            "manifest payload length {content_length} exceeds --max-capacity-bytes={max_capacity_bytes}"
        ));
    }
    Ok(())
}

/// Resolve the chunking profile used by a stored or freshly decoded manifest.
///
/// # Errors
/// Returns an error on inconsistent or incomplete chunker descriptors.
pub fn chunk_profile_from_manifest(manifest: &ManifestV1) -> Result<ChunkProfile, String> {
    if let Some(descriptor) =
        chunker_registry::lookup(sorafs_car::ProfileId(manifest.chunking.profile_id.0))
    {
        if descriptor.multihash_code != manifest.chunking.multihash_code {
            return Err(format!(
                "manifest multihash code {} does not match registered profile {}",
                manifest.chunking.multihash_code, descriptor.multihash_code
            ));
        }
        Ok(descriptor.profile)
    } else {
        if manifest.chunking.multihash_code != BLAKE3_256_MULTIHASH_CODE {
            return Err(format!(
                "unknown chunker profile id {} with unsupported multihash code {}",
                manifest.chunking.profile_id.0, manifest.chunking.multihash_code
            ));
        }
        if manifest.chunking.min_size == 0
            || manifest.chunking.target_size == 0
            || manifest.chunking.max_size == 0
            || manifest.chunking.break_mask == 0
        {
            return Err("manifest chunking profile fields must be non-zero".to_string());
        }
        Ok(ChunkProfile {
            min_size: manifest.chunking.min_size as usize,
            target_size: manifest.chunking.target_size as usize,
            max_size: manifest.chunking.max_size as usize,
            break_mask: manifest.chunking.break_mask as u64,
        })
    }
}

struct SequentialPayloadReader<'a, P> {
    source: &'a mut P,
    offset: u64,
    length: u64,
}
impl<'a, P> SequentialPayloadReader<'a, P> {
    const fn new(source: &'a mut P, length: u64) -> Self {
        Self {
            source,
            offset: 0,
            length,
        }
    }
}
impl<P: PayloadSource> Read for SequentialPayloadReader<'_, P> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.offset == self.length || buffer.is_empty() {
            return Ok(0);
        }
        let buffer_len = u64::try_from(buffer.len())
            .map_err(|_| io::Error::other("payload read buffer exceeds u64"))?;
        let count = usize::try_from((self.length - self.offset).min(buffer_len))
            .map_err(|_| io::Error::other("payload length exceeds host width"))?;
        PayloadSource::read_exact(self.source, self.offset, &mut buffer[..count])
            .map_err(|error| io::Error::other(error.to_string()))?;
        self.offset = self
            .offset
            .checked_add(count as u64)
            .ok_or_else(|| io::Error::other("payload reader offset overflow"))?;
        Ok(count)
    }
}
impl<P: PayloadSource> SequentialPayloadReader<'_, P> {
    fn finish(self) -> Result<(), String> {
        if self.offset != self.length {
            return Err(format!(
                "payload reader consumed {} of {} bytes",
                self.offset, self.length
            ));
        }
        self.source
            .ensure_exhausted(self.length)
            .map_err(|error| format!("failed to validate exact payload source: {error}"))
    }
}

/// Recompute and compare every CAR and PoR commitment from the exact payload.
///
/// # Errors
/// Rejects source errors or any discrepancy in file geometry, archive or proof root.
pub fn ensure_streaming_manifest_alignment<P: PayloadSource>(
    manifest: &ManifestV1,
    plan: &CarBuildPlan,
    source: &mut P,
    source_label: &str,
) -> Result<(), String> {
    if manifest.content_length != plan.content_length
        || manifest.chunk_digest_sha3_256 != compute_chunk_plan_digest_sha3(&plan.chunks)
    {
        return Err(format!(
            "manifest geometry differs from the exact {source_label} plan"
        ));
    }
    let mut car_reader = SequentialPayloadReader::new(&mut *source, plan.content_length);
    let stats = CarStreamingWriter::new(plan)
        .write_from_reader(&mut car_reader, io::sink())
        .map_err(|error| format!("failed to rebuild canonical {source_label} CAR: {error}"))?;
    car_reader.finish()?;
    if stats.root_cids != vec![manifest.root_cid.clone()]
        || stats.dag_codec != manifest.dag_codec.0
        || stats.payload_bytes != plan.content_length
        || stats.chunk_count != plan.chunks.len()
        || stats.car_size != manifest.car_size
        || stats.car_archive_digest.as_bytes() != &manifest.car_digest
    {
        return Err(format!(
            "manifest CAR commitments differ from the exact {source_label} payload"
        ));
    }
    let mut store = ChunkStore::with_profile(plan.chunk_profile);
    store
        .ingest_plan_source(plan, source)
        .map_err(|error| format!("failed to rebuild {source_label} PoR tree: {error}"))?;
    PayloadSource::ensure_exhausted(source, plan.content_length)
        .map_err(|error| format!("failed to validate {source_label} PoR source: {error}"))?;
    if store.por_tree().root() != &manifest.por_root {
        return Err(format!(
            "manifest PoR root differs from the exact {source_label} payload"
        ));
    }
    Ok(())
}

/// Stream a previously validated source into a locked store and check exact exhaustion.
///
/// # Errors
/// Returns an error on source, plan, capacity or durability failure.
pub fn ingest_preseed_payload<P: PayloadSource>(
    backend: &StorageBackend,
    manifest: &ManifestV1,
    plan: &CarBuildPlan,
    source: &mut P,
) -> Result<String, String> {
    let mut reader = SequentialPayloadReader::new(source, plan.content_length);
    let id = backend
        .ingest_manifest(manifest, plan, &mut reader)
        .map_err(|error| format!("failed to ingest manifest: {error}"))?;
    reader.finish()?;
    Ok(id)
}

/// Exact manifest and independently reconstructed plan shared by offline and live imports.
pub struct PreseedContent {
    /// Governance-validated manifest.
    pub manifest: ManifestV1,
    /// Original canonical manifest bytes.
    pub manifest_bytes: Vec<u8>,
    /// Plan derived from the source files.
    pub plan: CarBuildPlan,
}

impl PreseedContent {
    /// Ingest missing content when allowed, then compare every persisted byte and file range.
    ///
    /// # Errors
    /// Rejects a missing manifest in verification mode and any failed ingestion or comparison.
    pub fn ingest_or_verify<P: PayloadSource>(
        &self,
        backend: &StorageBackend,
        source: &mut P,
        allow_ingest: bool,
    ) -> Result<(), String> {
        let manifest_digest = self
            .manifest
            .digest()
            .map_err(|error| format!("failed to digest preseed manifest: {error}"))?;
        if manifest_digest.as_bytes() != blake3::hash(&self.manifest_bytes).as_bytes() {
            return Err("preseed manifest bytes and canonical digest disagree".to_owned());
        }
        if backend
            .manifest_by_digest(manifest_digest.as_bytes())
            .is_none()
        {
            if !allow_ingest {
                return Err(format!(
                    "verify-only preseed store {} is missing the expected manifest",
                    backend.root_dir().display()
                ));
            }
            ingest_preseed_payload(backend, &self.manifest, &self.plan, source)?;
        }
        let stored = backend
            .manifest_by_digest(manifest_digest.as_bytes())
            .ok_or_else(|| {
                format!(
                    "preseed store {} is missing the expected manifest after ingest",
                    backend.root_dir().display()
                )
            })?;
        if stored
            .load_manifest_bytes()
            .map_err(|error| format!("failed to re-read stored preseed manifest: {error}"))?
            != self.manifest_bytes
            || stored.manifest_cid() != self.manifest.root_cid.as_slice()
            || stored.payload_digest() != self.plan.payload_digest.as_bytes()
            || stored.content_length() != self.plan.content_length
            || stored.chunk_count() != self.plan.chunks.len()
            || stored.files().len() != self.plan.files.len()
        {
            return Err(format!(
                "preseed store {} retained different manifest, CID, payload, chunk, or file geometry",
                backend.root_dir().display()
            ));
        }
        let mut file_offset = 0_u64;
        for (stored_file, planned_file) in stored.files().iter().zip(&self.plan.files) {
            if stored_file.path != planned_file.path
                || stored_file.offset != file_offset
                || stored_file.size != planned_file.size
                || stored_file.first_chunk != planned_file.first_chunk
                || stored_file.chunk_count != planned_file.chunk_count
            {
                return Err(format!(
                    "preseed store {} retained different logical-file geometry",
                    backend.root_dir().display()
                ));
            }
            file_offset = file_offset
                .checked_add(planned_file.size)
                .ok_or_else(|| "preseed logical-file offset overflow".to_owned())?;
        }
        if file_offset != self.plan.content_length {
            return Err("preseed logical files do not cover the exact payload".to_owned());
        }
        for (index, planned_chunk) in self.plan.chunks.iter().enumerate() {
            let stored_chunk = stored.chunk(index).ok_or_else(|| {
                format!(
                    "preseed store {} omitted chunk {index}",
                    backend.root_dir().display()
                )
            })?;
            if stored_chunk.offset != planned_chunk.offset
                || stored_chunk.length != planned_chunk.length
                || stored_chunk.digest != planned_chunk.digest
            {
                return Err(format!(
                    "preseed store {} retained different chunk {index} metadata",
                    backend.root_dir().display()
                ));
            }
        }
        let mut expected = SequentialPayloadReader::new(source, self.plan.content_length);
        backend
            .verify_offline_payload(stored.manifest_id(), &mut expected)
            .map_err(|error| format!("failed to verify exact preseed payload: {error}"))?;
        expected.finish()
    }
}

/// Persist and read back one exact canonical receipt in a locked store.
///
/// The caller serializes staging recovery and publication for this root.
///
/// # Errors
/// Returns an error on custody, durability or exact readback failure.
pub fn persist_operator_preseed_store_receipt(
    store_root: &Path,
    receipt_bytes: &[u8],
    store_index: usize,
) -> Result<(), String> {
    // The store is already locked. Only its fixed private child may be created.
    let root = iroha_fs::OwnerDirectory::open(store_root)
        .map_err(|error| format!("failed to retain operator-preseed store root: {error}"))?;
    let directory = root
        .open_private_child_optional(OPERATOR_PRESEED_STORE_RECEIPT_DIR_V1)
        .and_then(|existing| match existing {
            Some(directory) => Ok(directory),
            None => {
                let directory = root.create_private_child(OPERATOR_PRESEED_STORE_RECEIPT_DIR_V1)?;
                root.sync()?;
                Ok(directory)
            }
        })
        .map_err(|error| format!("failed to retain private qualification directory: {error}"))?;
    let result = (|| {
        let destination = operator_preseed_store_receipt_path(store_root, receipt_bytes);
        if !preflight_operator_preseed_store_receipt(store_root, receipt_bytes)? {
            // Recovery recognizes only this staging spelling. Rename the same
            // exclusive writer without reopening or replacing either name.
            let stage = format!(".qualification.{}.{store_index}.tmp", process::id());
            let mut writer = directory.create_custody_writer(&stage).map_err(|error| {
                format!("failed to create staged operator-preseed receipt {stage}: {error}")
            })?;
            if let Err(error) = writer
                .file_mut()
                .write_all(receipt_bytes)
                .and_then(|()| writer.file().sync_all())
            {
                let cleanup = writer
                    .remove_custody_file(&stage)
                    .and_then(|()| directory.sync());
                let message =
                    format!("failed to persist staged operator-preseed receipt {stage}: {error}");
                return Err(match cleanup {
                    Ok(()) => message,
                    Err(cleanup) => format!("{message}, cleanup failed: {cleanup}"),
                });
            }
            let name = destination
                .file_name()
                .ok_or("operator-preseed receipt is missing its final name")?;
            writer
                .rename_custody_file(&stage, name, iroha_fs::PublishMode::CreateNew)
                .and_then(|()| directory.sync())
                .and_then(|()| writer.revalidate())
                .map_err(|error| {
                    format!(
                        "failed to install operator-preseed receipt {} without replacement: {error}",
                        destination.display()
                    )
                })?;
            // The Windows reader excludes writable handles, including this one.
            drop(writer);
        }
        let (installed, installed_bytes) = read_operator_preseed_store_receipt(&destination)?;
        let expected: OperatorPreseedSessionReceiptV1 = json::from_slice(receipt_bytes)
            .map_err(|error| format!("failed to decode expected preseed receipt: {error}"))?;
        if installed != expected || installed_bytes != receipt_bytes {
            return Err(format!(
                "installed operator-preseed receipt {} differs from its exact staged bytes",
                destination.display()
            ));
        }
        Ok(())
    })();
    let custody = directory
        .revalidate()
        .map_err(|error| format!("operator-preseed qualification directory changed: {error}"));
    result.and(custody)
}

/// One anonymous, seekable temporary file owned by the receiver. Every pass also
/// checks the length so a trailing write cannot hide behind a bounded reader.
struct LivePayload(File);

impl PayloadSource for LivePayload {
    fn read_exact(&mut self, offset: u64, buf: &mut [u8]) -> Result<(), ChunkStoreError> {
        self.0
            .seek(SeekFrom::Start(offset))
            .map_err(ChunkStoreError::Io)?;
        self.0.read_exact(buf).map_err(ChunkStoreError::Io)
    }

    fn ensure_exhausted(&mut self, expected: u64) -> Result<(), ChunkStoreError> {
        let actual = self.0.metadata().map_err(ChunkStoreError::Io)?.len();
        if actual != expected {
            return Err(ChunkStoreError::LengthMismatch { expected, actual });
        }
        Ok(())
    }
}

/// A governance-validated manifest and its locally retained payload, bound to a
/// single-host receipt. Prepared artifacts do not authorize any storage mutation.
pub struct LivePreseedArtifact {
    content: PreseedContent,
    payload: LivePayload,
    expected: OperatorPreseedArtifactReceiptV1,
    max_capacity_bytes: u64,
}

impl LivePreseedArtifact {
    /// Reconstruct the canonical CAR, chunk plan and proof root from a private temporary file.
    ///
    /// The receiver authenticates the publisher and the signed inventory. Only ordered logical
    /// paths and lengths are used from that inventory. Chunk ranges are always derived here.
    ///
    /// # Errors
    /// Rejects unsigned or noncanonical manifests, invalid inventory, overlong or truncated
    /// sources and discrepancies between the source, the manifest and the expected receipt.
    pub fn prepare(
        manifest_bytes: Vec<u8>,
        files: Vec<FilePlan>,
        mut payload: File,
        expected: &OperatorPreseedArtifactReceiptV1,
        max_capacity_bytes: u64,
    ) -> Result<Self, String> {
        if expected.store_count != 1
            || expected.content_length == 0
            || expected.content_length > max_capacity_bytes
            || expected.manifest_digest_blake3
                != hex::encode(blake3::hash(&manifest_bytes).as_bytes())
        {
            return Err("live preseed artifact does not match its single-host receipt".to_owned());
        }
        let manifest = decode_preseed_manifest(&manifest_bytes, max_capacity_bytes)?;
        let metadata = payload
            .metadata()
            .map_err(|error| format!("inspect live preseed payload: {error}"))?;
        if !metadata.is_file()
            || metadata.len() != manifest.content_length
            || manifest.content_length != expected.content_length
        {
            return Err(
                "live preseed payload must be a regular file of the exact declared length"
                    .to_owned(),
            );
        }
        payload
            .rewind()
            .map_err(|error| format!("rewind live preseed payload: {error}"))?;
        let plan = CarBuildPlan::from_payload_reader(
            chunk_profile_from_manifest(&manifest)?,
            files,
            &mut payload,
        )
        .map_err(|error| format!("rebuild live preseed file inventory: {error}"))?;
        if plan.content_length != expected.content_length
            || hex::encode(plan.payload_digest.as_bytes()) != expected.payload_digest_blake3
        {
            return Err(
                "live preseed payload differs from the expected digest or length".to_owned(),
            );
        }
        let mut payload = LivePayload(payload);
        ensure_streaming_manifest_alignment(&manifest, &plan, &mut payload, "live preseed")?;
        Ok(Self {
            content: PreseedContent {
                manifest,
                manifest_bytes,
                plan,
            },
            payload,
            expected: expected.clone(),
            max_capacity_bytes,
        })
    }
}

/// Extend an already qualified, disabled-provider Inrou store through its exclusive live handle.
///
/// The host must authenticate the request, validator, peer, publisher, network and configured
/// capacity, and serialize this operation through installation of the returned hydration view.
/// Ingestion is additive. If an import is interrupted, replay the same input to verify already
/// indexed content and complete qualification. Never retire previously stored artifacts on error.
///
/// # Errors
/// Refuses an unqualified host, an incorrect target or artifact set, capacity and allowlist
/// overflows, a failed exact readback or any change to the predicted durable qualifications.
pub fn ingest_live_preseed(
    backend: &StorageBackend,
    receipt: &OperatorPreseedSessionReceiptV1,
    artifacts: &mut [LivePreseedArtifact],
    max_manifests: usize,
) -> Result<BTreeSet<[u8; 32]>, String> {
    receipt.validate()?;
    let [target] = receipt.targets.as_slice() else {
        return Err("live preseed requires exactly one local store".to_owned());
    };
    let root = backend.root_dir();
    if receipt.mode != "ingest"
        || root.to_str() != Some(target.store_root.as_str())
        || receipt.artifacts.len() != artifacts.len()
    {
        return Err("live preseed requires an exact local ingest receipt".to_owned());
    }
    backend
        .ensure_durability_healthy()
        .map_err(|error| error.to_string())?;
    let config = backend.storage_config();
    if config.enabled() {
        return Err("live preseed requires disabled provider storage".to_owned());
    }
    if config.max_capacity_bytes().0 != receipt.max_capacity_bytes {
        return Err("live preseed capacity differs from the opened store".to_owned());
    }
    let available = backend.available_capacity();
    let mut pins = backend.manifest_count();
    let mut proof_bytes = backend.pdp_tree_memory_bytes();
    let mut pending = BTreeMap::new();
    let mut required = 0_u64;
    for (artifact, expected) in artifacts.iter().zip(&receipt.artifacts) {
        if artifact.max_capacity_bytes != receipt.max_capacity_bytes
            || artifact.expected != *expected
        {
            return Err("live preseed artifacts must match the exact receipt in order".to_owned());
        }
        let digest = *blake3::hash(&artifact.content.manifest_bytes).as_bytes();
        let plan = &artifact.content.plan;
        pending.insert(
            digest,
            (*plan.payload_digest.as_bytes(), plan.content_length),
        );
        if backend.manifest_by_digest(&digest).is_none() {
            pins = pins
                .checked_add(1)
                .filter(|total| *total <= config.max_pins())
                .ok_or_else(|| "live preseed batch exceeds available pins".to_owned())?;
            required = required
                .checked_add(plan.content_length)
                .filter(|total| *total <= available)
                .ok_or_else(|| "live preseed batch exceeds available storage".to_owned())?;
            let tree_bytes = sorafs_manifest::pdp::estimated_heap_bytes(plan.content_length)
                .map_err(|error| format!("estimate live preseed PDP memory: {error}"))?;
            proof_bytes = u64::try_from(tree_bytes)
                .ok()
                .and_then(|bytes| proof_bytes.checked_add(bytes))
                .filter(|total| *total <= config.pdp_tree_memory_limit_bytes().0)
                .ok_or_else(|| "live preseed batch exceeds available PDP tree memory".to_owned())?;
        }
    }
    let predicted = qualified_manifests_after_ingest(
        backend,
        receipt.max_capacity_bytes,
        &target.validator_account_id,
        &target.peer_id,
        &pending,
    )?;
    if predicted.len() > max_manifests {
        return Err("live preseed would exceed the hydration manifest limit".to_owned());
    }
    let bytes =
        json::to_vec(receipt).map_err(|error| format!("encode live preseed receipt: {error}"))?;
    preflight_operator_preseed_store_receipt(root, &bytes)?;
    for artifact in artifacts {
        artifact
            .content
            .ingest_or_verify(backend, &mut artifact.payload, true)?;
    }
    backend
        .ensure_durability_healthy()
        .map_err(|error| error.to_string())?;
    persist_operator_preseed_store_receipt(root, &bytes, 0)?;
    let qualified = validate_operator_preseed_store_receipts(
        backend,
        receipt.max_capacity_bytes,
        &target.validator_account_id,
        &target.peer_id,
    )?;
    backend
        .ensure_durability_healthy()
        .map_err(|error| error.to_string())?;
    if qualified != predicted {
        return Err(
            "durable live preseed qualifications differ from the verified artifact set".to_owned(),
        );
    }
    Ok(qualified)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::super::{
        read_operator_preseed_store_receipts,
        tests::{
            CAPACITY, VALIDATOR, fixture_manifest, ingest_fixture, receipt, retain_receipt,
            test_store,
        },
    };
    use super::*;
    use ed25519_dalek::{Signer as _, SigningKey};
    use sorafs_manifest::CouncilSignature;

    const PEER: &str = "peer-live";

    pub(crate) fn seed(store: &StorageBackend) {
        let guest = ingest_fixture(store, b"trusted guest image");
        retain_receipt(
            store.root_dir(),
            &receipt(store.root_dir(), PEER, CAPACITY, vec![guest]),
        );
    }

    pub(crate) fn sign(mut manifest: ManifestV1) -> Vec<u8> {
        let key = SigningKey::from_bytes(&[0x52; 32]);
        let signature = key.sign(manifest.digest().unwrap().as_bytes());
        manifest
            .governance
            .council_signatures
            .push(CouncilSignature {
                signer: key.verifying_key().to_bytes(),
                signature: signature.to_bytes().to_vec(),
            });
        manifest.encode().unwrap()
    }

    fn prepare(
        manifest: &[u8],
        plan: &CarBuildPlan,
        bytes: &[u8],
    ) -> Result<LivePreseedArtifact, String> {
        let mut source = tempfile::tempfile().unwrap();
        source.write_all(bytes).unwrap();
        let expected = OperatorPreseedArtifactReceiptV1 {
            manifest_digest_blake3: hex::encode(blake3::hash(manifest).as_bytes()),
            payload_digest_blake3: hex::encode(plan.payload_digest.as_bytes()),
            content_length: plan.content_length,
            store_count: 1,
        };
        LivePreseedArtifact::prepare(
            manifest.to_vec(),
            plan.files.clone(),
            source,
            &expected,
            CAPACITY,
        )
    }

    fn live(payload: &[u8]) -> LivePreseedArtifact {
        let (plan, manifest) = fixture_manifest(payload);
        prepare(&sign(manifest), &plan, payload).expect("prepare a signed live artifact")
    }

    fn request(
        store: &StorageBackend,
        artifacts: &mut [LivePreseedArtifact],
    ) -> OperatorPreseedSessionReceiptV1 {
        artifacts.sort_by(|a, b| {
            a.expected
                .manifest_digest_blake3
                .cmp(&b.expected.manifest_digest_blake3)
        });
        receipt(
            store.root_dir(),
            PEER,
            CAPACITY,
            artifacts
                .iter()
                .map(|artifact| artifact.expected.clone())
                .collect(),
        )
    }

    #[test]
    fn live_preparation_requires_canonical_signed_bytes_exact_inventory_and_commitments() {
        let bytes = b"service payload";
        let (plan, manifest) = fixture_manifest(bytes);
        assert!(prepare(&manifest.encode().unwrap(), &plan, bytes).is_err());
        let signed = sign(manifest.clone());
        let mut trailing = signed.clone();
        trailing.push(0);
        assert!(prepare(&trailing, &plan, bytes).is_err());
        let mut invalid = decode_preseed_manifest(&signed, CAPACITY).unwrap();
        invalid.governance.council_signatures[0].signature[0] ^= 1;
        assert!(prepare(&invalid.encode().unwrap(), &plan, bytes).is_err());
        let mut wrong_por = manifest.clone();
        wrong_por.por_root[0] ^= 1;
        assert!(prepare(&sign(wrong_por), &plan, bytes).is_err());
        let mut wrong_car = manifest;
        wrong_car.car_digest[0] ^= 1;
        assert!(prepare(&sign(wrong_car), &plan, bytes).is_err());
        assert!(prepare(&signed, &plan, &bytes[1..]).is_err());
        assert!(prepare(&signed, &plan, b"service payload!").is_err());
        assert!(prepare(&signed, &plan, b"service payloaX").is_err());
        let mut bad_inventory = plan.clone();
        bad_inventory.files[0].path = vec!["..".to_owned()];
        assert!(prepare(&signed, &bad_inventory, bytes).is_err());
        bad_inventory.files[0].path.clear();
        bad_inventory.files[0].size -= 1;
        assert!(prepare(&signed, &bad_inventory, bytes).is_err());
        let mut inventory = plan.clone();
        inventory.files[0].chunk_count = 0;
        assert_eq!(
            prepare(&signed, &inventory, bytes).unwrap().content.plan,
            plan
        );
    }

    #[test]
    fn live_ingest_extends_the_existing_view_and_rechecks_retries_without_reopening() {
        let temp = tempfile::tempdir().unwrap();
        let store = test_store(&temp);
        seed(&store);
        let mut artifacts = [live(b"application revision")];
        let session = request(&store, &mut artifacts);
        let qualified = ingest_live_preseed(&store, &session, &mut artifacts, 2).unwrap();
        assert_eq!(qualified.len(), 2);
        let index_files = || -> std::collections::BTreeMap<_, _> {
            std::fs::read_dir(store.root_dir().join("index"))
                .unwrap()
                .map(|file| file.unwrap().path())
                .map(|path| (path.clone(), std::fs::read(path).unwrap()))
                .collect()
        };
        let before = index_files();
        assert!(!before.is_empty());
        assert_eq!(
            ingest_live_preseed(&store, &session, &mut artifacts, 2).unwrap(),
            qualified
        );
        let file = &mut artifacts[0].payload.0;
        file.rewind().unwrap();
        file.write_all(b"X").unwrap();
        assert!(ingest_live_preseed(&store, &session, &mut artifacts, 2).is_err());
        assert_eq!(index_files(), before);
        let retained = read_operator_preseed_store_receipts(store.root_dir()).unwrap();
        assert_eq!(retained.len(), 2);
        assert!(retained.contains(&(session.clone(), json::to_vec(&session).unwrap())));
        drop(store);
        let reopened = test_store(&temp);
        assert_eq!(
            validate_operator_preseed_store_receipts(&reopened, CAPACITY, VALIDATOR, PEER).unwrap(),
            qualified
        );
    }

    #[test]
    fn live_ingest_rejects_unqualified_hosts_and_misbound_batches_before_writing() {
        let temp = tempfile::tempdir().unwrap();
        let store = test_store(&temp);
        let mut artifacts = [live(b"app data"), live(b"app executable")];
        let session = request(&store, &mut artifacts);
        assert!(ingest_live_preseed(&store, &session, &mut artifacts, 3).is_err());
        assert_eq!(store.manifest_count(), 0);
        seed(&store);
        for change in 0..7 {
            let mut other = session.clone();
            match change {
                0 => other.targets[0].validator_account_id.push('x'),
                1 => other.targets[0].peer_id.push('x'),
                2 => other.targets[0].store_root.push('x'),
                3 => other.max_capacity_bytes += 1,
                4 => other.mode = "verify_only".to_owned(),
                5 => other.artifacts[0].content_length += 1,
                _ => other.artifacts.reverse(),
            }
            assert!(ingest_live_preseed(&store, &other, &mut artifacts, 3).is_err());
        }
        artifacts.reverse();
        assert!(ingest_live_preseed(&store, &session, &mut artifacts, 3).is_err());
        assert_eq!(store.manifest_count(), 1);
        assert_eq!(
            read_operator_preseed_store_receipts(store.root_dir())
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn live_ingest_refuses_providers_and_preflights_batch_limits_before_the_first_write() {
        use crate::config::StorageConfig;
        use iroha_config::base::util::Bytes;

        let tree = sorafs_manifest::pdp::estimated_heap_bytes(1).unwrap() as u64;
        for (enabled, pins, memory, refusal) in [
            (true, 3, 3 * tree, "disabled provider"),
            (false, 2, 3 * tree, "available pins"),
            (false, 3, 2 * tree, "PDP tree memory"),
        ] {
            let temp = tempfile::tempdir().unwrap();
            let store = StorageBackend::new(
                StorageConfig::builder()
                    .enabled(enabled)
                    .data_dir(temp.path().canonicalize().unwrap().join("store"))
                    .max_capacity_bytes(Bytes(CAPACITY))
                    .max_pins(pins)
                    .pdp_tree_memory_limit_bytes(Bytes(memory))
                    .build(),
            )
            .unwrap();
            seed(&store);
            let mut artifacts = [live(b"first"), live(b"second")];
            let session = request(&store, &mut artifacts);
            let error = ingest_live_preseed(&store, &session, &mut artifacts, 3).unwrap_err();
            assert!(error.contains(refusal), "{error}");
            assert_eq!(store.manifest_count(), 1);
        }
        let temp = tempfile::tempdir().unwrap();
        let store = test_store(&temp);
        seed(&store);
        let half = (CAPACITY / 2) as usize;
        let mut artifacts = [live(&vec![0; half]), live(&vec![1; half])];
        let session = request(&store, &mut artifacts);
        let error = ingest_live_preseed(&store, &session, &mut artifacts, 3).unwrap_err();
        assert!(error.contains("available storage"), "{error}");
        assert_eq!(store.manifest_count(), 1);
    }

    #[test]
    fn live_ingest_preflights_history_that_the_addition_would_complete() {
        let temp = tempfile::tempdir().unwrap();
        let store = test_store(&temp);
        let dormant = ingest_fixture(&store, b"retained but unqualified payload");
        let mut artifacts = [live(b"returning payload")];
        let session = request(&store, &mut artifacts);
        let mut combined = vec![dormant, session.artifacts[0].clone()];
        combined.sort_by(|a, b| a.manifest_digest_blake3.cmp(&b.manifest_digest_blake3));
        retain_receipt(
            store.root_dir(),
            &receipt(store.root_dir(), PEER, CAPACITY, combined),
        );
        // A historical record missing an artifact cannot by itself bootstrap a live host.
        assert!(ingest_live_preseed(&store, &session, &mut artifacts, 3).is_err());
        seed(&store);
        assert_eq!(
            validate_operator_preseed_store_receipts(&store, CAPACITY, VALIDATOR, PEER)
                .unwrap()
                .len(),
            1
        );
        assert!(ingest_live_preseed(&store, &session, &mut artifacts, 2).is_err());
        assert_eq!(store.manifest_count(), 2);
        assert_eq!(
            ingest_live_preseed(&store, &session, &mut artifacts, 3)
                .unwrap()
                .len(),
            3
        );
    }

    #[test]
    fn interrupted_batch_retains_unqualified_content_and_can_be_replayed_exactly() {
        let temp = tempfile::tempdir().unwrap();
        let store = test_store(&temp);
        seed(&store);
        let mut artifacts = [live(b"one"), live(b"two")];
        let session = request(&store, &mut artifacts);
        artifacts[1].payload.0.set_len(0).unwrap();
        assert!(ingest_live_preseed(&store, &session, &mut artifacts, 3).is_err());
        assert_eq!(store.manifest_count(), 2);
        assert_eq!(
            validate_operator_preseed_store_receipts(&store, CAPACITY, VALIDATOR, PEER)
                .unwrap()
                .len(),
            1
        );
        let mut retry = [live(b"one"), live(b"two")];
        assert_eq!(request(&store, &mut retry), session);
        assert_eq!(
            ingest_live_preseed(&store, &session, &mut retry, 3)
                .unwrap()
                .len(),
            3
        );
    }
}
