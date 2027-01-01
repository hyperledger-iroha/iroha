//! Canonical original-funded availability evidence and signature checks.
//!
//! The outer codec is the existing semantic Norito `ByteSequence`. Its inner signed-content
//! table is count || ordered row hashes || manifest signature || ordered row signatures.
//! Indices and exact lengths derive from the signed layout and are bound by each signature.
mod author;
pub use author::{AuthoredBody, AuthoringError, PayloadAuthoring};
mod acquisition;
pub use acquisition::{AcquisitionError, PayloadAcquisition};
mod custody;
use super::{MAX_DA_CHUNK_COUNT, MAX_DA_PAYLOAD_SIZE};
use crate::{
    bytes::{ByteDomain, ByteSequence, SharedBytes, SharedDomain},
    crypto::Crypto,
    message::BlockHeader,
    types::{Hash32, HeightConfig, ML_DSA_SIGNATURE_LEN, SIGNATURE_LEN, Signature},
};
use custody::ManifestConfig;
pub use custody::{
    AvailabilitySource, AvailableBody, BodyRestoration, RestorationError, SourceConfig,
    VerifiedMaterial,
};
use iroha_allocation::AllocationBudget;
use iroha_primitives::erasure::rs16::compact::CompactShape;

/// Maximum exact inner frame; the canonical Norito envelope is additional.
pub const MAX_AVAILABILITY_FRAME_BYTES: usize =
    4 + ML_DSA_SIGNATURE_LEN + MAX_DA_CHUNK_COUNT as usize * (32 + ML_DSA_SIGNATURE_LEN);
/// Canonical immutable signed availability table domain.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AvailabilityDomain {}
impl ByteDomain for AvailabilityDomain {
    const NAME: &'static str = "AvailabilityFrame";
    const FRAME: &'static str = "iroha_sumeragi::availability::AvailabilityFrame";
}
impl SharedDomain for AvailabilityDomain {
    // Only the separately authenticated result-only genesis certificate accepts empty bytes.
    const MIN: usize = 0;
    const MAX: usize = MAX_AVAILABILITY_FRAME_BYTES;
}
/// One immutable original-funded table retaining ALL original signatures, never shard bodies.
pub type AvailabilityFrame = ByteSequence<SharedBytes<AvailabilityDomain>>;
/// Canonical reconstructed application payload domain.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PayloadDomain {}
impl ByteDomain for PayloadDomain {
    const NAME: &'static str = "PayloadBytes";
    const FRAME: &'static str = "iroha_sumeragi::availability::PayloadBytes";
}
impl SharedDomain for PayloadDomain {
    const MAX: usize = MAX_DA_PAYLOAD_SIZE;
}
/// One immutable original-funded application payload, separate from availability evidence.
pub type PayloadBytes = ByteSequence<SharedBytes<PayloadDomain>>;

/// Canonical signed row body, whose position/length/hash is authorized by the mandatory frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowDomain {}
impl ByteDomain for RowDomain {
    const NAME: &'static str = "RowBytes";
    const FRAME: &'static str = "iroha_sumeragi::availability::RowBytes";
}
impl SharedDomain for RowDomain {
    const MIN: usize = 2;
    const MAX: usize = super::MAX_DA_CHUNK_SIZE_BYTES as usize;
}
/// Actual original-funded received RS16 row bytes, not a signature-table custody claim.
pub type RowBytes = ByteSequence<SharedBytes<RowDomain>>;
impl AvailabilityFrame {
    /// Check complete mandatory non-genesis table framing before cryptographic admission.
    pub fn has_valid_structure(&self) -> bool {
        let bytes = self.as_slice();
        let Some(count) = bytes.get(..4) else {
            return false;
        };
        let count = u32::from_be_bytes(count.try_into().expect("four bytes")) as usize;
        (2..=MAX_DA_CHUNK_COUNT as usize).contains(&count)
            && [SIGNATURE_LEN, ML_DSA_SIGNATURE_LEN]
                .into_iter()
                .any(|width| bytes.len() == 4 + width + count * (32 + width))
    }
}

/// Availability rejection; a resource/source refusal is never evidence of a signed defect.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AvailabilityError {
    /// Instance, complete epoch, height or author differs from authenticated source.
    Source,
    /// A signed dimension or payload bound is invalid.
    Shape,
    /// Canonical table count or exact byte length is malformed.
    Frame,
    /// Signed content or body digest differs.
    Digest,
    /// An original author signature is invalid.
    Signature,
    /// Original backing is not admitted to the supplied production pool.
    ForeignBudget,
}

/// Borrowed authenticated table. This proves author signatures, NOT received/durable bodies.
/// Only reconstruction from actual shards can establish available payload custody.
pub struct VerifiedManifest<'a> {
    table: VerifiedAvailability<'a>,
    frame: &'a AvailabilityFrame,
    config: ManifestConfig<'a>,
}
/// Borrowed cryptographic evidence for a portable proof reader. This carries no native pool,
/// received-row count, durable-body claim or method that can construct `AvailableBody`.
/// The caller must first decode the declared canonical Norito `AvailabilityFrame` envelope.
pub struct VerifiedAvailability<'a> {
    header: &'a BlockHeader,
    bytes: &'a [u8],
    shape: CompactShape,
    block_hash: Hash32,
}

/// Exact borrowed payload bytes, with their digest once the calling thread has computed
/// it beside the row checks of [`verify_availability_with_payload`]. This is no verdict:
/// [`VerifiedAvailability::verify_hashed_payload`] still compares it with the signed header.
pub struct HashedPayload<'a> {
    bytes: &'a [u8],
    digest: Option<Hash32>,
}

impl HashedPayload<'_> {
    /// The digest computed earlier for these same bytes, or else now.
    fn digest(&self, crypto: &dyn Crypto) -> Hash32 {
        self.digest
            .unwrap_or_else(|| crate::preimage::payload_hash(crypto, self.bytes))
    }
}

fn content_end(chunks: usize) -> usize {
    4 + chunks * 32
}

/// Exact unsigned table bytes, borrowed without decoded-list or payload concatenation.
fn unsigned_content(
    bytes: &[u8],
    shape: CompactShape,
    signature_len: usize,
) -> Result<&[u8], AvailabilityError> {
    let chunks = shape.chunk_count();
    let count = bytes.get(..4).ok_or(AvailabilityError::Frame)?;
    if chunks == 0
        || chunks > MAX_DA_CHUNK_COUNT as usize
        || u32::from_be_bytes(count.try_into().expect("four bytes")) as usize != chunks
        || bytes.len() != 4 + signature_len + chunks * (32 + signature_len)
    {
        return Err(AvailabilityError::Frame);
    }
    Ok(&bytes[..content_end(chunks)])
}

/// Domain hash of exact canonical ordered content, excluding final block hash and signatures.
pub fn content_digest(crypto: &dyn Crypto, content: &[u8]) -> Hash32 {
    crypto.hash_chunks(&[b"sumeragi/availability/content", content])
}
/// Domain hash of exact actual row bytes; no full-row concatenation allocation.
pub fn row_digest(crypto: &dyn Crypto, row: &[u8]) -> Hash32 {
    crypto.hash_chunks(&[b"sumeragi/availability/row", row])
}

/// A hint to stop issuing speculative work. Only the ordered consumer can
/// accept a result or return an error, even if every visitor stops early.
trait RowOutcome {
    /// Whether later rows are unnecessary once the caller reaches this one.
    fn failed(&self) -> bool;
}

impl RowOutcome for Hash32 {
    fn failed(&self) -> bool {
        false
    }
}

impl RowOutcome for Result<(), AvailabilityError> {
    fn failed(&self) -> bool {
        self.is_err()
    }
}

/// Share independent checks or digests across a bounded set of visitors. Only the
/// caller consumes results, in signed order, and owns the table and signing state.
/// Missing work is computed locally with the same verifier before consumption.
/// `beside` is optional work for the calling thread while the first window runs. It is
/// not called when the rows are not shared, so its owner must also be able to do without.
fn ordered_rows<T: RowOutcome + Send + Sync, E>(
    crypto: &dyn Crypto,
    count: usize,
    parallel: bool,
    compute: impl Fn(usize, &dyn Crypto) -> T + Sync,
    mut consume: impl FnMut(T) -> Result<(), E>,
    mut beside: Option<&mut dyn FnMut()>,
) -> Result<(), E> {
    use std::sync::{
        OnceLock,
        atomic::{AtomicUsize, Ordering},
    };

    // A full 16 MiB payload at the recommended 4+2 layout has 16 stripes.
    // Let the same 32 visitors drain all 96 rows without two intermediate
    // pool joins. Larger tables reuse the fixed stack slots after each join.
    const VISITORS: usize = 32;
    const WINDOW: usize = 96;
    if parallel
        && count >= 6
        && let Some(workers) = crypto.availability_workers()
        && std::ptr::addr_eq(crypto, workers)
    {
        let mut slots = [const { OnceLock::<T>::new() }; WINDOW];
        for base in (0..count).step_by(WINDOW) {
            let len = WINDOW.min(count - base);
            let rows = &mut slots[..len];
            // The cursor assigns consecutive indices, never a verdict. Once a
            // failure is observed all earlier rows have already been claimed.
            // Stop issuing work, join in-flight checks and return the earliest
            // error below. OnceLock and the join publish the actual results.
            let next = AtomicUsize::new(0);
            let visit = |_: usize| {
                loop {
                    let offset = next.fetch_add(1, Ordering::Relaxed);
                    let Some(slot) = rows.get(offset) else {
                        break;
                    };
                    let outcome = slot.get_or_init(|| compute(base + offset, workers));
                    if outcome.failed() {
                        next.fetch_max(len, Ordering::Relaxed);
                        break;
                    }
                }
            };
            match beside.take() {
                Some(work) => workers.for_each_row_beside(len.min(VISITORS), &visit, work),
                None => workers.for_each_row(len.min(VISITORS), &visit),
            }
            for (offset, slot) in rows.iter_mut().enumerate() {
                consume(
                    slot.take()
                        .unwrap_or_else(|| compute(base + offset, crypto)),
                )?;
            }
        }
    } else {
        for index in 0..count {
            consume(compute(index, crypto))?;
        }
    }
    Ok(())
}

// All fields have fixed widths; no heap allocation or codec-dependent signature preimage.
fn statement(
    header: &BlockHeader,
    bh: Hash32,
    row: Option<(u32, u32, Hash32)>,
) -> ([u8; 224], usize) {
    let mut bytes = [0; 224];
    let mut at = 0;
    let mut put = |part: &[u8]| {
        bytes[at..at + part.len()].copy_from_slice(part);
        at += part.len();
    };
    put(b"sumeragi/availability/sign");
    put(&[u8::from(row.is_some())]);
    put(header.instance.as_bytes());
    put(&header.epoch.epoch.to_be_bytes());
    put(header.epoch.context.as_bytes());
    put(&header.height.to_be_bytes());
    put(&header.origin_view.to_be_bytes());
    put(bh.as_bytes());
    put(header.availability_digest.as_bytes());
    if let Some((index, length, hash)) = row {
        put(&index.to_be_bytes());
        put(&length.to_be_bytes());
        put(hash.as_bytes());
    }
    (bytes, at)
}

/// Verify the complete original signature table under the exact historical authority.
/// This makes no payload/table concatenation copy and never equates table possession with custody.
/// Header hashing still uses the bounded existing header preimage allocation.
/// The caller also applies the existing proposal/header and historical-finality predicates.
///
/// # Errors
/// Rejects foreign funding, mismatched historical authority, invalid geometry or framing,
/// and any content digest or original author signature mismatch.
pub fn verify_manifest<'a>(
    instance: Hash32,
    config: &'a HeightConfig,
    header: &'a BlockHeader,
    frame: &'a AvailabilityFrame,
    budget: &AllocationBudget,
    crypto: &dyn Crypto,
) -> Result<VerifiedManifest<'a>, AvailabilityError> {
    if !frame.admitted_to(budget) {
        return Err(AvailabilityError::ForeignBudget);
    }
    Ok(VerifiedManifest {
        table: verify_availability(instance, config, header, frame.as_slice(), crypto)?,
        frame,
        config: ManifestConfig::Borrowed(config),
    })
}

/// [`verify_manifest`] with the overlap of [`verify_availability_with_payload`].
fn verify_manifest_with_payload<'a>(
    instance: Hash32,
    config: &'a HeightConfig,
    header: &'a BlockHeader,
    frame: &'a AvailabilityFrame,
    payload: &'a [u8],
    budget: &AllocationBudget,
    crypto: &dyn Crypto,
) -> Result<(VerifiedManifest<'a>, HashedPayload<'a>), AvailabilityError> {
    if !frame.admitted_to(budget) {
        return Err(AvailabilityError::ForeignBudget);
    }
    let (table, payload) = verify_availability_with_payload(
        instance,
        config,
        header,
        frame.as_slice(),
        payload,
        crypto,
    )?;
    let manifest = VerifiedManifest {
        table,
        frame,
        config: ManifestConfig::Borrowed(config),
    };
    Ok((manifest, payload))
}

/// Authenticate a borrowed complete signature table against the independently trusted schedule.
/// This grants only evidence authenticity, never native ownership or received/durable custody.
/// All instance, epoch, author, geometry, digest and original-signature checks are shared with
/// native admission. Header hashing retains its existing bounded metadata allocation.
///
/// # Errors
/// Rejects mismatched historical authority, invalid geometry or framing, and any content
/// digest or original author signature mismatch.
pub fn verify_availability<'a>(
    instance: Hash32,
    config: &HeightConfig,
    header: &'a BlockHeader,
    bytes: &'a [u8],
    crypto: &dyn Crypto,
) -> Result<VerifiedAvailability<'a>, AvailabilityError> {
    verify_table(instance, config, header, bytes, None, crypto).map(|(table, _)| table)
}

/// Run [`verify_availability`] for a caller that already holds the payload and checks it next.
/// While workers check the row signatures, the calling thread computes the payload digest
/// instead of only waiting. The digest is returned uncompared, so a table error still comes
/// first and [`VerifiedAvailability::verify_hashed_payload`] keeps its own errors and order.
/// A payload of another length, or a verifier without workers, leaves the digest to that call.
///
/// # Errors
/// Exactly the errors of [`verify_availability`]. No property of `payload` is an error here.
pub fn verify_availability_with_payload<'a>(
    instance: Hash32,
    config: &HeightConfig,
    header: &'a BlockHeader,
    bytes: &'a [u8],
    payload: &'a [u8],
    crypto: &dyn Crypto,
) -> Result<(VerifiedAvailability<'a>, HashedPayload<'a>), AvailabilityError> {
    let (table, digest) = verify_table(instance, config, header, bytes, Some(payload), crypto)?;
    Ok((
        table,
        HashedPayload {
            bytes: payload,
            digest,
        },
    ))
}

/// The one signed-table relation behind both entry points above.
fn verify_table<'a>(
    instance: Hash32,
    config: &HeightConfig,
    header: &'a BlockHeader,
    bytes: &'a [u8],
    payload: Option<&[u8]>,
    crypto: &dyn Crypto,
) -> Result<(VerifiedAvailability<'a>, Option<Hash32>), AvailabilityError> {
    if header.instance != instance
        || header.epoch != config.epoch.id
        || !config.epoch.contains(header.height)
        || header.payload_len > config.params.max_block_bytes
    {
        return Err(AvailabilityError::Source);
    }
    let author = config
        .committee
        .get(header.proposer)
        .ok_or(AvailabilityError::Source)?;
    let shape = config
        .epoch
        .da_layout
        .shape(u64::from(header.payload_len))
        .map_err(|_| AvailabilityError::Shape)?;
    let signature_len = author.signature_len();
    let content = unsigned_content(bytes, shape, signature_len)?;
    if content_digest(crypto, content) != header.availability_digest {
        return Err(AvailabilityError::Digest);
    }
    let block_hash = header.hash(crypto);
    let value = VerifiedAvailability {
        header,
        bytes,
        shape,
        block_hash,
    };
    let signature = Signature::from_bytes(&bytes[content.len()..content.len() + signature_len])
        .ok_or(AvailabilityError::Frame)?;
    let (bytes, used) = statement(header, block_hash, None);
    if !crypto.verify(author, &bytes[..used], &signature) {
        return Err(AvailabilityError::Signature);
    }
    // Only a payload of the signed length can match the signed digest.
    let payload = payload.filter(|payload| payload.len() == shape.payload_bytes());
    let mut digest = None;
    let mut hash_payload = || {
        digest = payload.map(|payload| crate::preimage::payload_hash(crypto, payload));
    };
    let beside: Option<&mut dyn FnMut()> = if payload.is_some() {
        Some(&mut hash_payload)
    } else {
        None
    };
    // The manifest signature gates all row work. Verify every fixed-width statement
    // individually. ML-DSA decoding owns a temporary allocation and remains serial.
    ordered_rows(
        crypto,
        shape.chunk_count(),
        signature_len == SIGNATURE_LEN,
        |index, crypto| {
            let hash = value.row_commitment(index).expect("bounded index");
            let at = content.len() + signature_len * (index + 1);
            let signature = Signature::from_bytes(&value.bytes[at..at + signature_len])
                .ok_or(AvailabilityError::Frame)?;
            let length = shape.chunk_range(index).expect("bounded index").len();
            let (bytes, used) = statement(
                header,
                block_hash,
                Some((
                    u32::try_from(index).expect("protocol-bounded row index"),
                    u32::try_from(length).expect("protocol-bounded row length"),
                    hash,
                )),
            );
            if !crypto.verify(author, &bytes[..used], &signature) {
                return Err(AvailabilityError::Signature);
            }
            Ok(())
        },
        std::convert::identity,
        beside,
    )?;
    Ok((value, digest))
}

impl VerifiedAvailability<'_> {
    /// Check an actual received row against its original authorization, before counting custody.
    pub fn accepts_row(&self, index: usize, row: &[u8], crypto: &dyn Crypto) -> bool {
        self.shape
            .chunk_range(index)
            .is_some_and(|range| range.len() == row.len())
            && self.row_commitment(index).is_some_and(|hash| {
                cfg!(sumeragi_mutation = "MS20") || row_digest(crypto, row) == hash
            })
    }
    /// Exact signed row commitment for a bounded portable reader retaining verified metadata.
    /// A commitment alone proves no received bytes, padding or native available-body custody.
    pub fn row_commitment(&self, index: usize) -> Option<Hash32> {
        if index >= self.shape.chunk_count() {
            return None;
        }
        let at = 4 + index * 32;
        Some(Hash32(
            self.bytes[at..at + 32].try_into().expect("exact frame"),
        ))
    }
    /// Exact public geometry, after signed layout and protocol-cap validation. The caller owns
    /// `shape.encoded_bytes()` bytes and `shape.workspace_words()` u16 scratch elements.
    pub fn shape(&self) -> CompactShape {
        self.shape
    }
    /// Verify an actual complete portable payload using caller-owned scratch. Re-encoding
    /// creates the single canonical codeword with terminal zero padding and checks EVERY row
    /// commitment. No payload/table copy, allocation pool or custody capability is created.
    /// Scratch contents on failure are not authenticated output.
    ///
    /// # Errors
    /// Rejects an incorrect payload length or digest, incorrectly sized scratch, codec
    /// failure, or a reconstructed row that differs from its signed commitment.
    pub fn verify_payload(
        &self,
        payload: &[u8],
        codeword: &mut [u8],
        workspace: &mut [u16],
        crypto: &dyn Crypto,
    ) -> Result<(), AvailabilityError> {
        let payload = HashedPayload {
            bytes: payload,
            digest: None,
        };
        self.verify_hashed_payload(&payload, codeword, workspace, crypto)
    }
    /// [`Self::verify_payload`] for the payload of [`verify_availability_with_payload`].
    /// `crypto` must be the verifier that call used.
    ///
    /// # Errors
    /// Exactly the errors of [`Self::verify_payload`], in the same order.
    pub fn verify_hashed_payload(
        &self,
        payload: &HashedPayload<'_>,
        codeword: &mut [u8],
        workspace: &mut [u16],
        crypto: &dyn Crypto,
    ) -> Result<(), AvailabilityError> {
        self.check_payload(payload, crypto)?;
        self.shape
            .encode_into(payload.bytes, codeword, workspace)
            .map_err(|_| AvailabilityError::Shape)?;
        self.check_codeword(codeword, None, crypto)
    }
    fn check_payload(
        &self,
        payload: &HashedPayload<'_>,
        crypto: &dyn Crypto,
    ) -> Result<(), AvailabilityError> {
        if payload.bytes.len() != self.shape.payload_bytes()
            || (!cfg!(sumeragi_mutation = "MS20c")
                && payload.digest(crypto) != self.header.payload_hash)
        {
            return Err(AvailabilityError::Digest);
        }
        Ok(())
    }
    // `beside` is optional work for the calling thread, see `ordered_rows`.
    fn check_codeword(
        &self,
        codeword: &[u8],
        beside: Option<&mut dyn FnMut()>,
        crypto: &dyn Crypto,
    ) -> Result<(), AvailabilityError> {
        if codeword.len() != self.shape.encoded_bytes() {
            return Err(AvailabilityError::Shape);
        }
        ordered_rows(
            crypto,
            self.shape.chunk_count(),
            codeword.len() >= super::MAX_DA_CHUNK_SIZE_BYTES as usize,
            |index, crypto| {
                let range = self.shape.chunk_range(index).expect("bounded index");
                if !cfg!(sumeragi_mutation = "MS20e")
                    && !self.accepts_row(index, &codeword[range], crypto)
                {
                    return Err(AvailabilityError::Digest);
                }
                Ok(())
            },
            std::convert::identity,
            beside,
        )
    }
    /// Exact block identity bound by every original signature.
    pub fn block_hash(&self) -> Hash32 {
        self.block_hash
    }
}

/// Reuse the exact authenticated manifest statement for paired evidence.
/// Row statements are never exposed by this accessor.
pub(crate) fn verified_manifest_statement(manifest: &VerifiedManifest<'_>) -> ([u8; 224], usize) {
    statement(manifest.table.header, manifest.block_hash(), None)
}

impl VerifiedManifest<'_> {
    /// Check one actual received row before native custody accounting.
    pub fn accepts_row(&self, index: usize, row: &[u8], crypto: &dyn Crypto) -> bool {
        self.table.accepts_row(index, row, crypto)
    }
    /// Compare every outgoing row with its signed commitment in index order.
    /// This checks bytes only. It grants no custody, reconstruction or signing authority.
    ///
    /// # Errors
    /// Returns a shape error for a different total size or a digest error for
    /// a mismatching row, including parity or padding.
    pub fn check_dissemination_rows(
        &self,
        codeword: &[u8],
        crypto: &dyn Crypto,
    ) -> Result<(), AvailabilityError> {
        self.table.check_codeword(codeword, None, crypto)
    }

    /// Exact original authenticated header identity.
    pub fn block_hash(&self) -> Hash32 {
        self.table.block_hash()
    }
}

/// Differential checks for bounded parallel row work and ordered publication.
#[cfg(test)]
mod row_tests;

#[cfg(test)]
mod tests {
    // Signed-table authentication and real RS16 custody controls.
    use super::*;
    use crate::{
        crypto::{AggregationError, AvailabilityWorkers, Signer},
        testing::{FakeCrypto, FakeValidators, TEST_EPOCH},
        types::{AggregateSignature, ChainParams, ControlWitness, PublicKey},
    };
    use iroha_primitives::erasure::rs16::compact::{Encoded, encode_funded};
    use std::sync::atomic::{AtomicUsize, Ordering};

    const INSTANCE: Hash32 = Hash32([0x1a; 32]);

    pub(super) struct Fixture {
        pub(super) keys: FakeValidators,
        pub(super) config: HeightConfig,
        pub(super) header: BlockHeader,
        pub(super) frame: AvailabilityFrame,
        pub(super) encoded: Encoded,
        pub(super) budget: AllocationBudget,
        pub(super) payload: Vec<u8>,
    }
    fn signed_frame(
        header: &mut BlockHeader,
        shape: CompactShape,
        hashes: &[Hash32],
        keys: &FakeValidators,
        budget: &AllocationBudget,
        wrong_row: Option<(usize, u32, u32)>,
    ) -> AvailabilityFrame {
        let n = shape.chunk_count();
        assert_eq!(hashes.len(), n);
        let mut bytes = u32::try_from(n).unwrap().to_be_bytes().to_vec();
        for hash in hashes {
            bytes.extend_from_slice(hash.as_bytes());
        }
        header.availability_digest = content_digest(&keys.crypto, &bytes);
        let bh = header.hash(&keys.crypto);
        let (preimage, used) = statement(header, bh, None);
        bytes.extend_from_slice(
            &keys
                .signer(header.proposer)
                .sign(&preimage[..used])
                .expect("fixture signing succeeds")
                .0,
        );
        for (index, hash) in hashes.iter().enumerate() {
            let row = if let Some((selected, declared_index, declared_length)) = wrong_row
                && selected == index
            {
                (declared_index, declared_length, *hash)
            } else {
                (
                    u32::try_from(index).unwrap(),
                    u32::try_from(shape.chunk_range(index).unwrap().len()).unwrap(),
                    *hash,
                )
            };
            let (preimage, used) = statement(header, bh, Some(row));
            bytes.extend_from_slice(
                &keys
                    .signer(header.proposer)
                    .sign(&preimage[..used])
                    .expect("fixture signing succeeds")
                    .0,
            );
        }
        admit(bytes, budget)
    }
    fn admit(bytes: Vec<u8>, budget: &AllocationBudget) -> AvailabilityFrame {
        let mut frame = AvailabilityFrame::from_untrusted(bytes).unwrap();
        frame.admit(budget).unwrap();
        frame
    }
    impl Fixture {
        pub(super) fn new() -> Self {
            let keys = FakeValidators::new(4, 73, None);
            let mut epoch = TEST_EPOCH;
            epoch.da_layout.chunk_size_bytes = 8;
            epoch.da_layout.data_shards = 2;
            epoch.da_layout.parity_shards = 1;
            epoch.da_layout.max_payload_size_bytes = 64;
            let config = HeightConfig {
                epoch: Box::new(epoch),
                committee: keys.committee.clone(),
                params: ChainParams::default(),
            };
            let payload: Vec<_> = (0..19).map(|x| x * 7 + 3).collect();
            let budget = AllocationBudget::new(1 << 20);
            let shape = config.epoch.da_layout.shape(payload.len() as u64).unwrap();
            let encoded = encode_funded(shape, &payload, &budget).unwrap();
            let mut header = BlockHeader {
                instance: INSTANCE,
                epoch: config.epoch.id,
                height: 7,
                origin_view: 1,
                parent_hash: Hash32([2; 32]),
                parent_result: Hash32([3; 32]),
                payload_hash: crate::preimage::payload_hash(&keys.crypto, &payload),
                availability_digest: Hash32::ZERO,
                payload_len: u32::try_from(payload.len()).unwrap(),
                proposer: 2,
                skipped_leaders: vec![keys.key(0)],
                control_witness: ControlWitness::empty(),
            };
            let hashes: Vec<_> = (0..shape.chunk_count())
                .map(|i| {
                    row_digest(
                        &keys.crypto,
                        &encoded.codeword()[shape.chunk_range(i).unwrap()],
                    )
                })
                .collect();
            let frame = signed_frame(&mut header, shape, &hashes, &keys, &budget, None);
            Self {
                keys,
                config,
                header,
                frame,
                encoded,
                budget,
                payload,
            }
        }
        pub(super) fn verify(&self) -> Result<VerifiedManifest<'_>, AvailabilityError> {
            verify_manifest(
                INSTANCE,
                &self.config,
                &self.header,
                &self.frame,
                &self.budget,
                &self.keys.crypto,
            )
        }
        fn hashes(&self) -> Vec<Hash32> {
            let shape = self.encoded.shape();
            (0..shape.chunk_count())
                .map(|i| {
                    row_digest(
                        &self.keys.crypto,
                        &self.encoded.codeword()[shape.chunk_range(i).unwrap()],
                    )
                })
                .collect()
        }
    }

    #[test]
    fn outgoing_manifest_checks_every_signed_row_and_exact_extent() {
        let f = Fixture::new();
        let manifest = f.verify().unwrap();
        let shape = f.encoded.shape();
        let original = f.encoded.codeword();
        let check = |word: &[u8]| manifest.check_dissemination_rows(word, &f.keys.crypto);
        assert_eq!(check(original), Ok(()));
        assert_eq!(check(&original[1..]), Err(AvailabilityError::Shape));
        let mut changed = original.to_vec();
        changed.push(0);
        assert_eq!(check(&changed), Err(AvailabilityError::Shape));
        changed.pop();
        for i in 0..shape.chunk_count() {
            let range = shape.chunk_range(i).unwrap();
            let last = range.end - 1;
            changed[last] ^= 1;
            assert!(!manifest.accepts_row(i, &changed[range], &f.keys.crypto));
            assert_eq!(check(&changed), Err(AvailabilityError::Digest));
            changed[last] ^= 1;
        }
        assert_eq!(check(&changed), Ok(()));
    }

    #[test]
    fn actual_k_rows_per_stripe_reconstruct_and_preserve_original_pool() {
        let f = Fixture::new();
        let manifest = f.verify().unwrap();
        let shape = f.encoded.shape();
        assert_eq!(shape.chunk_count(), 6);
        assert_eq!(shape.terminal_row_bytes(), 2);
        for missing_first in 0..3 {
            for missing_last in 0..3 {
                let received: Vec<_> = (0..6)
                    .map(|i| {
                        if (i < 3 && i == missing_first) || (i >= 3 && i == 3 + missing_last) {
                            None
                        } else {
                            Some(&f.encoded.codeword()[shape.chunk_range(i).unwrap()])
                        }
                    })
                    .collect();
                let body = manifest
                    .reconstruct(&received, &f.budget, &f.keys.crypto)
                    .unwrap_or_else(|_| panic!("actual signed rows"))
                    .finish(&f.budget)
                    .unwrap_or_else(|_| panic!("original shared custody"));
                assert_eq!(body.payload().as_slice(), f.payload);
                assert!(body.admitted_to(&f.budget));
                assert!(matches!(
                    manifest.reconstruct(
                        &received,
                        &AllocationBudget::new(1 << 20),
                        &f.keys.crypto
                    ),
                    Err(AcquisitionError::Bytes(
                        crate::bytes::ByteAdmissionError::ForeignBudget
                    ))
                ));
            }
        }
        assert_eq!(manifest.block_hash(), f.header.hash(&f.keys.crypto));
    }

    #[test]
    fn signed_table_alone_and_insufficient_received_rows_never_establish_custody() {
        let f = Fixture::new();
        let manifest = f.verify().unwrap();
        let shape = f.encoded.shape();
        for count in [0, 1] {
            let rows: Vec<_> = (0..6)
                .map(|i| {
                    if i % 3 < count {
                        Some(&f.encoded.codeword()[shape.chunk_range(i).unwrap()])
                    } else {
                        None
                    }
                })
                .collect();
            assert!(
                manifest
                    .reconstruct(&rows, &f.budget, &f.keys.crypto)
                    .is_err()
            );
        }
        assert!(!manifest.accepts_row(6, &[1, 2], &f.keys.crypto));
        assert!(!manifest.accepts_row(0, &f.encoded.codeword()[..7], &f.keys.crypto));
        assert!(!manifest.accepts_row(0, &[0; 8], &f.keys.crypto));
    }

    #[test]
    fn portable_row_commitments_match_exact_original_coordinates() {
        let f = Fixture::new();
        let verified = verify_availability(
            INSTANCE,
            &f.config,
            &f.header,
            f.frame.as_slice(),
            &f.keys.crypto,
        )
        .unwrap();
        for index in 0..verified.shape().chunk_count() {
            assert_eq!(
                verified.row_commitment(index),
                Some(row_digest(
                    &f.keys.crypto,
                    &f.encoded.codeword()[verified.shape().chunk_range(index).unwrap()],
                ))
            );
        }
        assert_eq!(
            verified.row_commitment(verified.shape().chunk_count()),
            None
        );
        assert_eq!(verified.row_commitment(usize::MAX), None);
    }

    #[test]
    fn acquisition_rejects_corrupt_actual_row_before_counting_custody() {
        use crate::message::{PayloadChunk, PayloadManifest};

        let f = Fixture::new();
        let mut acquisition = PayloadAcquisition::new(
            source(&f),
            PayloadManifest {
                header: f.header.clone(),
                availability: f.frame.clone(),
            },
        );
        acquisition.prepare(&f.budget, &f.keys.crypto).unwrap();
        let shape = f.encoded.shape();
        let original = &f.encoded.codeword()[shape.chunk_range(0).unwrap()];
        for (index, bytes) in [
            (0, {
                let mut bytes = original.to_vec();
                bytes[0] ^= 1;
                bytes
            }),
            (0, original[..original.len() - 1].to_vec()),
            (
                u32::try_from(shape.chunk_count()).unwrap(),
                original.to_vec(),
            ),
        ] {
            let chunk = PayloadChunk {
                instance: INSTANCE,
                height: f.header.height,
                block_hash: f.header.hash(&f.keys.crypto),
                index,
                bytes: RowBytes::from_untrusted(bytes).unwrap(),
            };
            let pointer = chunk.bytes.as_slice().as_ptr();
            let reserved = f.budget.reserved_bytes();
            let (returned, error) = acquisition
                .push(chunk, &f.budget, &f.keys.crypto)
                .expect_err("a corrupt, wrong-length or out-of-range row is not custody");
            assert!(matches!(
                error,
                AcquisitionError::Row(AvailabilityError::Digest)
            ));
            assert!(
                !error.rejects_manifest(),
                "an unsigned bad relay is not a leader fault"
            );
            assert_eq!(acquisition.received_rows(), 0);
            assert_eq!(returned.bytes.as_slice().as_ptr(), pointer);
            assert!(!returned.bytes.admitted_to(&f.budget));
            assert_eq!(f.budget.reserved_bytes(), reserved);
        }
        let chunk = PayloadChunk {
            instance: INSTANCE,
            height: f.header.height,
            block_hash: f.header.hash(&f.keys.crypto),
            index: 0,
            bytes: RowBytes::from_untrusted(original.to_vec()).unwrap(),
        };
        assert!(
            acquisition
                .push(chunk.clone(), &f.budget, &f.keys.crypto)
                .unwrap()
        );
        assert!(!acquisition.push(chunk, &f.budget, &f.keys.crypto).unwrap());
        assert_eq!(acquisition.received_rows(), 1);
    }

    #[test]
    fn acquisition_readiness_matches_stripe_rank_in_either_arrival_order() {
        use crate::message::{PayloadChunk, PayloadManifest};

        let f = Fixture::new();
        let shape = f.encoded.shape();
        assert_eq!((shape.chunk_count(), shape.stripe_count()), (6, 2));
        let source = source(&f);
        let manifest = PayloadManifest {
            header: f.header.clone(),
            availability: f.frame.clone(),
        };
        for mask in 0u8..64 {
            for order in [[0, 1, 2, 3, 4, 5], [5, 4, 3, 2, 1, 0], [2, 5, 1, 4, 0, 3]] {
                let mut job = PayloadAcquisition::new(source.clone(), manifest.clone());
                for index in order.into_iter().filter(|index| mask & (1 << index) != 0) {
                    let range = shape.chunk_range(index).unwrap();
                    let chunk = PayloadChunk {
                        instance: INSTANCE,
                        height: f.header.height,
                        block_hash: source.block_hash(),
                        index: u32::try_from(index).unwrap(),
                        bytes: RowBytes::from_untrusted(f.encoded.codeword()[range].to_vec())
                            .unwrap(),
                    };
                    assert!(job.push(chunk.clone(), &f.budget, &f.keys.crypto).unwrap());
                    assert!(!job.push(chunk, &f.budget, &f.keys.crypto).unwrap());
                }
                let ready = (mask & 7).count_ones() >= 2 && (mask >> 3).count_ones() >= 2;
                // With all six rows present, force the first reconstruction allocation
                // to fail. The same job must finish without another row delivery.
                if mask == 63 {
                    f.budget.set_limit_bytes(f.budget.reserved_bytes());
                    let (retained, error) = job.complete(&f.budget, &f.keys.crypto).unwrap_err();
                    assert!(error.is_local_refusal());
                    assert_eq!(retained.received_rows(), 6);
                    f.budget.set_limit_bytes(1 << 20);
                    job = retained;
                }
                match job.complete(&f.budget, &f.keys.crypto) {
                    Ok(body) => {
                        assert!(ready, "mask {mask:06b}");
                        assert_eq!(body.payload().as_slice(), f.payload);
                    }
                    Err((job, AcquisitionError::Incomplete)) => {
                        assert!(!ready, "mask {mask:06b}");
                        assert_eq!(job.received_rows(), mask.count_ones() as usize);
                    }
                    Err((_, error)) => panic!("unexpected error for {mask:06b}: {error:?}"),
                }
            }
        }
    }

    #[test]
    fn every_signature_and_exact_table_boundary_is_mandatory() {
        let f = Fixture::new();
        let n = f.encoded.shape().chunk_count();
        for signature in 0..=n {
            let mut bytes = f.frame.as_slice().to_vec();
            bytes[content_end(n) + signature * SIGNATURE_LEN] ^= 1;
            let frame = admit(bytes, &f.budget);
            assert!(matches!(
                verify_manifest(
                    INSTANCE,
                    &f.config,
                    &f.header,
                    &frame,
                    &f.budget,
                    &f.keys.crypto
                ),
                Err(AvailabilityError::Signature)
            ));
        }
        for len in 0..f.frame.as_slice().len() {
            let frame = admit(f.frame.as_slice()[..len].to_vec(), &f.budget);
            assert!(matches!(
                verify_manifest(
                    INSTANCE,
                    &f.config,
                    &f.header,
                    &frame,
                    &f.budget,
                    &f.keys.crypto
                ),
                Err(AvailabilityError::Frame)
            ));
        }
        let mut bytes = f.frame.as_slice().to_vec();
        bytes.push(0);
        let frame = admit(bytes, &f.budget);
        assert!(matches!(
            verify_manifest(
                INSTANCE,
                &f.config,
                &f.header,
                &frame,
                &f.budget,
                &f.keys.crypto
            ),
            Err(AvailabilityError::Frame)
        ));
        for count in [0u32, 5, 7, u32::MAX] {
            let mut bytes = f.frame.as_slice().to_vec();
            bytes[..4].copy_from_slice(&count.to_be_bytes());
            let frame = admit(bytes, &f.budget);
            assert!(matches!(
                verify_manifest(
                    INSTANCE,
                    &f.config,
                    &f.header,
                    &frame,
                    &f.budget,
                    &f.keys.crypto
                ),
                Err(AvailabilityError::Frame)
            ));
        }
    }

    #[test]
    fn signatures_bind_original_author_epoch_instance_header_index_and_exact_length() {
        let f = Fixture::new();
        for field in 0..9 {
            let mut h = f.header.clone();
            let mut config = f.config.clone();
            match field {
                0 => h.instance.0[0] ^= 1,
                1 => h.epoch.epoch += 1,
                2 => h.epoch.context.0[0] ^= 1,
                3 => h.height += 1,
                4 => h.origin_view += 1,
                5 => h.parent_hash.0[0] ^= 1,
                6 => h.proposer = 1,
                7 => config.committee = FakeValidators::new(4, 74, None).committee,
                _ => config.epoch.last_height = h.height - 1,
            }
            assert!(
                verify_manifest(INSTANCE, &config, &h, &f.frame, &f.budget, &f.keys.crypto)
                    .is_err(),
                "field {field}"
            );
        }
        for wrong in [(0, 1, 8), (0, 0, 6), (3, 3, 8)] {
            let mut header = f.header.clone();
            let frame = signed_frame(
                &mut header,
                f.encoded.shape(),
                &f.hashes(),
                &f.keys,
                &f.budget,
                Some(wrong),
            );
            assert!(matches!(
                verify_manifest(
                    INSTANCE,
                    &f.config,
                    &header,
                    &frame,
                    &f.budget,
                    &f.keys.crypto
                ),
                Err(AvailabilityError::Signature)
            ));
        }
    }

    #[test]
    fn portable_verification_never_grants_native_custody() {
        let f = Fixture::new();
        let wire = norito::encode_canonical(&f.frame).unwrap();
        let frame: AvailabilityFrame = norito::decode_canonical(&wire).unwrap();
        let proof = verify_availability(
            INSTANCE,
            &f.config,
            &f.header,
            frame.as_slice(),
            &f.keys.crypto,
        )
        .unwrap();
        assert_eq!(proof.block_hash(), f.header.hash(&f.keys.crypto));
        assert_eq!(proof.shape(), f.encoded.shape());
        let mut codeword = vec![0; proof.shape().encoded_bytes()];
        let mut scratch = vec![0; proof.shape().workspace_words()];
        assert_eq!(
            proof.verify_payload(&f.payload, &mut codeword, &mut scratch, &f.keys.crypto),
            Ok(())
        );
        assert_eq!(&codeword, f.encoded.codeword());
        assert!(matches!(
            verify_manifest(
                INSTANCE,
                &f.config,
                &f.header,
                &frame,
                &f.budget,
                &f.keys.crypto
            ),
            Err(AvailabilityError::ForeignBudget)
        ));
        let mut wrong = f.payload.clone();
        wrong[0] ^= 1;
        assert_eq!(
            proof.verify_payload(&wrong, &mut codeword, &mut scratch, &f.keys.crypto),
            Err(AvailabilityError::Digest)
        );
        assert_eq!(
            proof.verify_payload(&f.payload, &mut codeword[..1], &mut scratch, &f.keys.crypto),
            Err(AvailabilityError::Shape)
        );
        assert_eq!(
            proof.verify_payload(&f.payload, &mut codeword, &mut scratch[..1], &f.keys.crypto),
            Err(AvailabilityError::Shape)
        );
    }

    #[test]
    fn signed_inconsistent_codeword_and_payload_commitments_are_rejected() {
        let f = Fixture::new();
        let shape = f.encoded.shape();
        let received: Vec<_> = (0..6)
            .map(|i| {
                if i % 3 < 2 {
                    Some(&f.encoded.codeword()[shape.chunk_range(i).unwrap()])
                } else {
                    None
                }
            })
            .collect();
        let mut hashes = f.hashes();
        hashes[5].0[0] ^= 1;
        let mut header = f.header.clone();
        let frame = signed_frame(&mut header, shape, &hashes, &f.keys, &f.budget, None);
        let signed_bad = verify_manifest(
            INSTANCE,
            &f.config,
            &header,
            &frame,
            &f.budget,
            &f.keys.crypto,
        )
        .unwrap();
        assert!(
            signed_bad
                .reconstruct(&received, &f.budget, &f.keys.crypto)
                .is_err()
        );
        let portable = verify_availability(
            INSTANCE,
            &f.config,
            &header,
            frame.as_slice(),
            &f.keys.crypto,
        )
        .unwrap();
        let mut codeword = vec![0; shape.encoded_bytes()];
        let mut scratch = vec![0; shape.workspace_words()];
        assert_eq!(
            portable.verify_payload(&f.payload, &mut codeword, &mut scratch, &f.keys.crypto),
            Err(AvailabilityError::Digest)
        );
        let mut header = f.header.clone();
        header.payload_hash.0[0] ^= 1;
        let frame = signed_frame(&mut header, shape, &f.hashes(), &f.keys, &f.budget, None);
        let signed_bad = verify_manifest(
            INSTANCE,
            &f.config,
            &header,
            &frame,
            &f.budget,
            &f.keys.crypto,
        )
        .unwrap();
        assert!(matches!(
            signed_bad.reconstruct(&received, &f.budget, &f.keys.crypto),
            Err(AcquisitionError::Manifest(AvailabilityError::Digest))
        ));
    }

    /// The calling thread finishes its own work before any visitor starts, the reverse of
    /// the provided method, so that no verdict can depend on the order.
    #[derive(Default)]
    struct OverlappingWorkers {
        payload_digests: AtomicUsize,
        overlaps: AtomicUsize,
    }
    impl AvailabilityWorkers for OverlappingWorkers {
        fn for_each_row(&self, count: usize, visit: &(dyn Fn(usize) + Sync)) {
            (0..count).for_each(visit);
        }
        fn for_each_row_beside(
            &self,
            count: usize,
            visit: &(dyn Fn(usize) + Sync),
            beside: &mut dyn FnMut(),
        ) {
            self.overlaps.fetch_add(1, Ordering::Relaxed);
            beside();
            self.for_each_row(count, visit);
        }
    }
    impl Crypto for OverlappingWorkers {
        fn availability_workers(&self) -> Option<&dyn AvailabilityWorkers> {
            Some(self)
        }
        fn hash_chunks(&self, chunks: &[&[u8]]) -> Hash32 {
            if chunks.first() == Some(&crate::preimage::TAG_PAY) {
                self.payload_digests.fetch_add(1, Ordering::Relaxed);
            }
            FakeCrypto::new().hash_chunks(chunks)
        }
        fn verify(&self, key: &PublicKey, msg: &[u8], sig: &Signature) -> bool {
            FakeCrypto::new().verify(key, msg, sig)
        }
        fn aggregate(&self, sigs: &[Signature]) -> Result<AggregateSignature, AggregationError> {
            FakeCrypto::new().aggregate(sigs)
        }
        fn verify_aggregate(
            &self,
            keys: &[&PublicKey],
            msg: &[u8],
            sig: &AggregateSignature,
        ) -> bool {
            FakeCrypto::new().verify_aggregate(keys, msg, sig)
        }
        fn verify_aggregate_multi(
            &self,
            groups: &[(Vec<&PublicKey>, Vec<u8>)],
            sig: &AggregateSignature,
        ) -> bool {
            FakeCrypto::new().verify_aggregate_multi(groups, sig)
        }
    }

    /// Computing the payload digest beside the row checks changes no verdict and no order:
    /// a table error comes first, and bytes of another length are never digested.
    #[test]
    fn payload_digest_beside_row_checks_keeps_every_verdict_in_its_order() {
        let f = Fixture::new();
        let shape = f.encoded.shape();
        let table = f.frame.as_slice();
        let mut bad_row = table.to_vec();
        *bad_row.last_mut().unwrap() ^= 1;
        let mut bad_manifest = table.to_vec();
        bad_manifest[content_end(shape.chunk_count())] ^= 1;
        let mut changed = f.payload.clone();
        changed[0] ^= 1;
        let digest = Err(AvailabilityError::Digest);
        let signature = Err(AvailabilityError::Signature);
        for (table, payload, overlaps, expected) in [
            (table, &f.payload[..], 1, Ok(())),
            (table, &changed[..], 1, digest),
            (table, &f.payload[1..], 0, digest),
            (&bad_row[..], &changed[..], 1, signature),
            (&bad_manifest[..], &changed[..], 0, signature),
        ] {
            let mut codeword = vec![0; shape.encoded_bytes()];
            let mut scratch = vec![0; shape.workspace_words()];
            let serial = &f.keys.crypto;
            let reference = verify_availability(INSTANCE, &f.config, &f.header, table, serial)
                .and_then(|verified| {
                    verified.verify_payload(payload, &mut codeword, &mut scratch, serial)
                });
            assert_eq!(reference, expected);
            codeword.fill(0);
            let crypto = OverlappingWorkers::default();
            let result = verify_availability_with_payload(
                INSTANCE, &f.config, &f.header, table, payload, &crypto,
            )
            .and_then(|(verified, payload)| {
                verified.verify_hashed_payload(&payload, &mut codeword, &mut scratch, &crypto)
            });
            assert_eq!(result, expected);
            assert_eq!(crypto.overlaps.load(Ordering::Relaxed), overlaps);
            // The digest of the overlap is the only one, also when it is refused.
            assert_eq!(crypto.payload_digests.load(Ordering::Relaxed), overlaps);
            if expected.is_ok() {
                assert_eq!(codeword, f.encoded.codeword());
            }
        }
        let crypto = OverlappingWorkers::default();
        let restored = BodyRestoration::new(
            source(&f),
            f.header.clone(),
            f.frame.clone(),
            original_payload(&f),
        )
        .complete(&f.budget, &crypto)
        .unwrap_or_else(|(_, error)| panic!("restoration: {error:?}"));
        assert_eq!(restored.payload().as_slice(), f.payload);
        assert_eq!(crypto.payload_digests.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn canonical_norito_frame_remains_untrusted_until_exact_original_pool_admission() {
        let f = Fixture::new();
        let bytes = norito::encode_canonical(&f.frame).unwrap();
        let mut decoded: AvailabilityFrame = norito::decode_canonical(&bytes).unwrap();
        assert_eq!(decoded, f.frame);
        assert!(matches!(
            verify_manifest(
                INSTANCE,
                &f.config,
                &f.header,
                &decoded,
                &f.budget,
                &f.keys.crypto
            ),
            Err(AvailabilityError::ForeignBudget)
        ));
        decoded.admit(&f.budget).unwrap();
        assert!(
            verify_manifest(
                INSTANCE,
                &f.config,
                &f.header,
                &decoded,
                &f.budget,
                &f.keys.crypto
            )
            .is_ok()
        );
        assert!(matches!(
            verify_manifest(
                INSTANCE,
                &f.config,
                &f.header,
                &decoded,
                &AllocationBudget::new(1 << 20),
                &f.keys.crypto
            ),
            Err(AvailabilityError::ForeignBudget)
        ));
        let mut corrupt = bytes.clone();
        *corrupt.last_mut().unwrap() ^= 1;
        assert!(norito::decode_canonical::<AvailabilityFrame>(&corrupt).is_err());
    }
    #[test]
    fn foreign_reconstruction_pool_refuses_without_consuming_received_owners() {
        let f = Fixture::new();
        let shape = f.encoded.shape();
        let pointer = f.encoded.codeword().as_ptr();
        let received: Vec<_> = (0..shape.chunk_count())
            .map(|i| Some(&f.encoded.codeword()[shape.chunk_range(i).unwrap()]))
            .collect();
        let manifest = f.verify().unwrap();
        let foreign = AllocationBudget::new(1 << 20);
        let reserved = f.budget.reserved_bytes();
        assert!(matches!(
            manifest.reconstruct(&received, &foreign, &f.keys.crypto),
            Err(AcquisitionError::Bytes(
                crate::bytes::ByteAdmissionError::ForeignBudget
            ))
        ));
        assert_eq!(foreign.reserved_bytes(), 0);
        assert_eq!(f.budget.reserved_bytes(), reserved);
        assert_eq!(f.encoded.codeword().as_ptr(), pointer);
        let body = manifest
            .reconstruct(&received, &f.budget, &f.keys.crypto)
            .unwrap_or_else(|_| panic!("original rows and original pool"))
            .finish(&f.budget)
            .unwrap_or_else(|_| panic!("original body custody"));
        assert_eq!(body.payload().as_slice(), f.payload);
        assert!(body.admitted_to(&f.budget));
    }
    struct CountingSigner<'a> {
        inner: &'a dyn Signer,
        calls: std::sync::atomic::AtomicUsize,
    }
    impl Signer for CountingSigner<'_> {
        fn public_key(&self) -> &crate::types::PublicKey {
            self.inner.public_key()
        }
        fn sign(&self, bytes: &[u8]) -> Result<Signature, crate::crypto::SigningError> {
            self.calls
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            self.inner.sign(bytes)
        }
    }
    fn original_payload(f: &Fixture) -> PayloadBytes {
        let mut bytes = iroha_allocation::ChargedBuffer::new(f.payload.len(), &f.budget).unwrap();
        bytes.append(&f.payload).unwrap();
        PayloadBytes::from_charged(bytes, &f.budget)
            .unwrap_or_else(|(_, error)| panic!("original payload admission: {error}"))
    }
    #[test]
    fn original_author_worker_matches_verified_frame_and_preserves_payload_backing() {
        let f = Fixture::new();
        let payload = original_payload(&f);
        let pointer = payload.as_slice().as_ptr();
        let request = PayloadAuthoring::new(f.header.clone(), payload);
        let output = request
            .complete(
                INSTANCE,
                &f.config,
                &f.budget,
                &f.keys.crypto,
                f.keys.signer(f.header.proposer),
            )
            .unwrap_or_else(|(_, error)| panic!("actual original author worker: {error:?}"));
        assert_eq!(output.body.availability(), &f.frame);
        assert_eq!(output.body.payload().as_slice().as_ptr(), pointer);
        assert_eq!(output.body.header(), &f.header);
        assert_eq!(output.codeword.codeword(), f.encoded.codeword());
        assert!(output.body.admitted_to(&f.budget));
        assert!(output.codeword.belongs_to(&f.budget));
    }
    #[test]
    fn author_worker_retains_completed_signatures_across_control_refusal() {
        let f = Fixture::new();
        let payload = original_payload(&f);
        let pointer = payload.as_slice().as_ptr();
        let signer = CountingSigner {
            inner: f.keys.signer(f.header.proposer),
            calls: std::sync::atomic::AtomicUsize::new(0),
        };
        let available = f.encoded.shape().encoded_bytes() + f.frame.as_slice().len();
        let reserved = f
            .budget
            .try_reserve_bytes((1 << 20) - f.budget.reserved_bytes() - available)
            .unwrap();
        let request = PayloadAuthoring::new(f.header.clone(), payload);
        let (request, error) =
            match request.complete(INSTANCE, &f.config, &f.budget, &f.keys.crypto, &signer) {
                Ok(_) => panic!("shared control must refuse"),
                Err(parts) => parts,
            };
        assert!(matches!(
            error,
            AuthoringError::Bytes(crate::bytes::ByteAdmissionError::ControlAdmission(_))
        ));
        assert_eq!(
            signer.calls.load(std::sync::atomic::Ordering::Relaxed),
            f.encoded.shape().chunk_count() + 1
        );
        assert_eq!(f.budget.reserved_bytes(), 1 << 20);
        drop(reserved);
        let output = request
            .complete(INSTANCE, &f.config, &f.budget, &f.keys.crypto, &signer)
            .unwrap_or_else(|(_, error)| panic!("retry with retained phase owners: {error:?}"));
        assert_eq!(
            signer.calls.load(std::sync::atomic::Ordering::Relaxed),
            f.encoded.shape().chunk_count() + 1,
            "completed table must not be resigned on resource retry"
        );
        assert_eq!(output.body.payload().as_slice().as_ptr(), pointer);
        assert_eq!(output.body.availability(), &f.frame);
    }
    struct RefuseOnceSigner<'a> {
        inner: &'a dyn Signer,
        refuse_at: usize,
        attempts: std::sync::Mutex<Vec<Vec<u8>>>,
    }
    impl Signer for RefuseOnceSigner<'_> {
        fn public_key(&self) -> &crate::types::PublicKey {
            self.inner.public_key()
        }
        fn sign(&self, bytes: &[u8]) -> Result<Signature, crate::crypto::SigningError> {
            let mut attempts = self.attempts.lock().unwrap();
            let position = attempts.len();
            attempts.push(bytes.to_vec());
            if position == self.refuse_at {
                Err(crate::crypto::SigningError::Refused)
            } else {
                self.inner.sign(bytes)
            }
        }
    }

    fn author_signing_refusal(refuse_at: usize, kind: crate::api::SigningKind) {
        let f = Fixture::new();
        let signer = RefuseOnceSigner {
            inner: f.keys.signer(f.header.proposer),
            refuse_at,
            attempts: std::sync::Mutex::new(Vec::new()),
        };
        let payload = original_payload(&f);
        let pointer = payload.as_slice().as_ptr();
        let request = PayloadAuthoring::new(f.header.clone(), payload);
        let Err((
            request,
            AuthoringError::SigningFailed {
                kind: actual,
                height,
                view,
                error: crate::crypto::SigningError::Refused,
            },
        )) = request.complete(INSTANCE, &f.config, &f.budget, &f.keys.crypto, &signer)
        else {
            panic!("RS16 must retain the original signing refusal")
        };
        assert_eq!(actual, kind);
        assert_eq!(height, f.header.height);
        assert_eq!(view, f.header.origin_view);
        assert_eq!(signer.attempts.lock().unwrap().len(), refuse_at + 1);
        let output = request
            .complete(INSTANCE, &f.config, &f.budget, &f.keys.crypto, &signer)
            .unwrap_or_else(|(_, error)| {
                panic!("retry original retained signing request: {error:?}")
            });
        let attempts = signer.attempts.lock().unwrap();
        assert_eq!(
            attempts[refuse_at],
            attempts[refuse_at + 1],
            "retry the identical preimage"
        );
        assert_eq!(
            attempts.len(),
            f.encoded.shape().chunk_count() + 2,
            "retain every completed signature"
        );
        assert_eq!(output.body.availability(), &f.frame);
        assert_eq!(output.body.payload().as_slice().as_ptr(), pointer);
    }

    #[test]
    fn det_signing_refusal_manifest_retains_original_request() {
        author_signing_refusal(0, crate::api::SigningKind::PayloadManifest);
    }

    #[test]
    fn det_signing_refusal_row_retains_completed_signatures() {
        author_signing_refusal(2, crate::api::SigningKind::PayloadRow);
    }

    #[test]
    fn author_worker_refuses_foreign_pool_wrong_key_and_mismatched_source() {
        let f = Fixture::new();
        let request = PayloadAuthoring::new(f.header.clone(), original_payload(&f));
        let (request, error) = match request.complete(
            INSTANCE,
            &f.config,
            &AllocationBudget::new(1 << 20),
            &f.keys.crypto,
            f.keys.signer(f.header.proposer),
        ) {
            Ok(_) => panic!("foreign pool"),
            Err(parts) => parts,
        };
        assert!(matches!(
            error,
            AuthoringError::Invalid(AvailabilityError::ForeignBudget)
        ));
        let (request, error) = match request.complete(
            INSTANCE,
            &f.config,
            &f.budget,
            &f.keys.crypto,
            f.keys.signer(0),
        ) {
            Ok(_) => panic!("wrong author"),
            Err(parts) => parts,
        };
        assert!(matches!(
            error,
            AuthoringError::Invalid(AvailabilityError::Source)
        ));
        assert!(
            request
                .complete(
                    INSTANCE,
                    &f.config,
                    &f.budget,
                    &f.keys.crypto,
                    f.keys.signer(f.header.proposer)
                )
                .is_ok()
        );
        let mut header = f.header.clone();
        header.payload_hash.0[0] ^= 1;
        let request = PayloadAuthoring::new(header, original_payload(&f));
        assert!(matches!(
            request.complete(
                INSTANCE,
                &f.config,
                &f.budget,
                &f.keys.crypto,
                f.keys.signer(f.header.proposer)
            ),
            Err((_, AuthoringError::Invalid(AvailabilityError::Digest)))
        ));
    }
    #[test]
    fn stored_body_restoration_checks_actual_codeword_without_resigning_or_copying_payload() {
        let f = Fixture::new();
        let payload = original_payload(&f);
        let pointer = payload.as_slice().as_ptr();
        let original_reserved = f.budget.reserved_bytes();
        let body = BodyRestoration::new(source(&f), f.header.clone(), f.frame.clone(), payload)
            .complete(&f.budget, &f.keys.crypto)
            .unwrap_or_else(|_| panic!("exact persisted original body"));
        assert_eq!(body.source(), &source(&f));
        assert_eq!(body.payload().as_slice().as_ptr(), pointer);
        assert_eq!(
            body.availability().as_slice().as_ptr(),
            f.frame.as_slice().as_ptr()
        );
        assert_eq!(
            f.budget.reserved_bytes(),
            original_reserved,
            "transient re-encoding backing must be released"
        );
        let mut hashes = f.hashes();
        hashes[5].0[0] ^= 1;
        let mut header = f.header.clone();
        let frame = signed_frame(
            &mut header,
            f.encoded.shape(),
            &hashes,
            &f.keys,
            &f.budget,
            None,
        );
        let expected = AvailabilitySource::new(
            INSTANCE,
            header.height,
            header.hash(&f.keys.crypto),
            f.config.clone(),
        )
        .unwrap();
        assert!(matches!(
            BodyRestoration::new(expected, header, frame, body.payload().clone())
                .complete(&f.budget, &f.keys.crypto),
            Err((_, RestorationError::Invalid(AvailabilityError::Digest)))
        ));
    }
    #[test]
    fn restoration_resource_refusal_and_foreign_pool_return_same_job_for_retry() {
        let f = Fixture::new();
        let payload = original_payload(&f);
        let pointer = payload.as_slice().as_ptr();
        let reserve = f
            .budget
            .try_reserve_bytes((1 << 20) - f.budget.reserved_bytes())
            .unwrap();
        let (job, error) =
            BodyRestoration::new(source(&f), f.header.clone(), f.frame.clone(), payload)
                .complete(&f.budget, &f.keys.crypto)
                .unwrap_err();
        assert!(matches!(error, RestorationError::Codec(_)));
        assert_eq!(job.source(), &source(&f));
        let (job, error) = job
            .complete(&AllocationBudget::new(1 << 20), &f.keys.crypto)
            .unwrap_err();
        assert!(matches!(
            error,
            RestorationError::Bytes(crate::bytes::ByteAdmissionError::ForeignBudget)
        ));
        assert_eq!(job.source(), &source(&f));
        drop(reserve);
        let body = job
            .complete(&f.budget, &f.keys.crypto)
            .unwrap_or_else(|_| panic!("same source and payload recover"));
        assert_eq!(body.payload().as_slice().as_ptr(), pointer);
    }
    #[test]
    fn restoration_admits_decoded_inputs_and_rejects_changed_payload_bytes() {
        let f = Fixture::new();
        let payload = PayloadBytes::from_untrusted(f.payload.clone()).unwrap();
        let frame = AvailabilityFrame::from_untrusted(f.frame.as_slice().to_vec()).unwrap();
        assert!(!payload.admitted_to(&f.budget));
        assert!(!frame.admitted_to(&f.budget));
        let body = BodyRestoration::new(source(&f), f.header.clone(), frame, payload)
            .complete(&f.budget, &f.keys.crypto)
            .unwrap_or_else(|_| {
                panic!("decoded inputs admitted and verified by one source-bound job")
            });
        assert!(body.admitted_to(&f.budget));
        for bytes in [
            {
                let mut bytes = f.payload.clone();
                bytes[0] ^= 1;
                bytes
            },
            f.payload[..f.payload.len() - 1].to_vec(),
        ] {
            let payload = PayloadBytes::from_untrusted(bytes).unwrap();
            assert!(matches!(
                BodyRestoration::new(source(&f), f.header.clone(), f.frame.clone(), payload)
                    .complete(&f.budget, &f.keys.crypto),
                Err((_, RestorationError::Invalid(AvailabilityError::Digest)))
            ));
        }
    }
    fn source(f: &Fixture) -> AvailabilitySource {
        AvailabilitySource::new(
            INSTANCE,
            f.header.height,
            f.header.hash(&f.keys.crypto),
            f.config.clone(),
        )
        .unwrap()
    }
    /// One configuration charged to a pool that holds exactly its shared owner.
    fn funded_config(f: &Fixture) -> (AllocationBudget, SourceConfig) {
        use iroha_allocation::ChargedShared;
        let bytes = ChargedShared::<HeightConfig>::allocation_layout().size();
        let pool = AllocationBudget::new(bytes);
        let mut reservation = pool.try_reserve_bytes(bytes).unwrap();
        let owner = ChargedShared::from_reservation(f.config.clone(), &mut reservation).unwrap();
        drop(reservation);
        let config = SourceConfig::from(owner.project(|config| config));
        (pool, config)
    }
    #[test]
    fn rebuilt_body_shares_the_funded_configuration_of_its_request() {
        use crate::message::{PayloadChunk, PayloadManifest};
        let f = Fixture::new();
        let (pool, config) = funded_config(&f);
        let block_hash = f.header.hash(&f.keys.crypto);
        let expected =
            AvailabilitySource::new(INSTANCE, f.header.height, block_hash, config).unwrap();
        let mut acquisition = PayloadAcquisition::new(
            expected.clone(),
            PayloadManifest {
                header: f.header.clone(),
                availability: f.frame.clone(),
            },
        );
        let shape = f.encoded.shape();
        for index in 0..shape.chunk_count() {
            let row = &f.encoded.codeword()[shape.chunk_range(index).unwrap()];
            let chunk = PayloadChunk {
                instance: INSTANCE,
                height: f.header.height,
                block_hash,
                index: u32::try_from(index).unwrap(),
                bytes: RowBytes::from_untrusted(row.to_vec()).unwrap(),
            };
            let accepted = acquisition.push(chunk, &f.budget, &f.keys.crypto);
            assert!(accepted.unwrap_or_else(|_| panic!("actual signed row")));
        }
        let body = acquisition
            .complete(&f.budget, &f.keys.crypto)
            .unwrap_or_else(|_| panic!("every actual row is present"));
        assert_eq!(body.payload().as_slice(), f.payload);
        assert_eq!(body.source(), &expected);
        assert!(
            std::ptr::eq(body.source().config(), expected.config()),
            "MS20f a rebuilt body must share its request's funded configuration"
        );
        drop(expected);
        assert_eq!(pool.reserved_bytes(), pool.limit_bytes());
        drop(body);
        assert_eq!(pool.reserved_bytes(), 0);
    }
    #[test]
    fn shared_source_configuration_keeps_its_one_funded_owner_until_the_last_clone() {
        let f = Fixture::new();
        let (pool, config) = funded_config(&f);
        let shared = AvailabilitySource::new(
            INSTANCE,
            f.header.height,
            f.header.hash(&f.keys.crypto),
            config.clone(),
        )
        .unwrap();
        let last = shared.clone();
        // Sharing changes neither the authority nor its identity in comparisons.
        assert_eq!(shared, source(&f));
        assert_eq!(format!("{shared:?}"), format!("{:?}", source(&f)));
        assert!(std::ptr::eq(shared.config(), &*config));
        assert!(std::ptr::eq(last.config(), &*config));
        drop((config, shared));
        assert_eq!(pool.reserved_bytes(), pool.limit_bytes());
        drop(last);
        assert_eq!(pool.reserved_bytes(), 0);
    }
    #[test]
    fn source_bound_storage_job_never_confuses_refusal_with_absence_or_rebinds_source() {
        let f = Fixture::new();
        let payload = original_payload(&f);
        let pointer = payload.as_slice().as_ptr();
        let expected = source(&f);
        let request =
            BodyRestoration::new(expected.clone(), f.header.clone(), f.frame.clone(), payload);
        let reserve = f
            .budget
            .try_reserve_bytes((1 << 20) - f.budget.reserved_bytes())
            .unwrap();
        let (request, error) = request.complete(&f.budget, &f.keys.crypto).unwrap_err();
        assert!(error.is_local_refusal());
        assert_eq!(request.source(), &expected);
        drop(reserve);
        let body = request
            .complete(&f.budget, &f.keys.crypto)
            .unwrap_or_else(|_| panic!("same source retained across refusal"));
        assert_eq!(body.payload().as_slice().as_ptr(), pointer);
        assert_eq!(
            body.availability().as_slice().as_ptr(),
            f.frame.as_slice().as_ptr()
        );
        for field in 0..4 {
            let mut config = f.config.clone();
            let mut instance = INSTANCE;
            let mut height = f.header.height;
            let mut hash = f.header.hash(&f.keys.crypto);
            match field {
                0 => instance.0[0] ^= 1,
                1 => height += 1,
                2 => hash.0[0] ^= 1,
                _ => config.epoch.id.context.0[0] ^= 1,
            }
            let expected = AvailabilitySource::new(instance, height, hash, config).unwrap();
            let request = BodyRestoration::new(
                expected,
                f.header.clone(),
                f.frame.clone(),
                body.payload().clone(),
            );
            let (_, error) = request.complete(&f.budget, &f.keys.crypto).unwrap_err();
            assert!(matches!(
                error,
                RestorationError::Invalid(AvailabilityError::Source)
            ));
            assert!(!error.is_local_refusal());
        }
    }
    #[test]
    fn restoration_job_retains_partial_decoded_admission_and_rejects_missing_evidence() {
        let f = Fixture::new();
        let frame = AvailabilityFrame::from_untrusted(f.frame.as_slice().to_vec()).unwrap();
        let payload = PayloadBytes::from_untrusted(f.payload.clone()).unwrap();
        let expected = source(&f);
        let reserve = f
            .budget
            .try_reserve_bytes((1 << 20) - f.budget.reserved_bytes() - f.frame.as_slice().len())
            .unwrap();
        let request = BodyRestoration::new(expected.clone(), f.header.clone(), frame, payload);
        let (request, error) = request.complete(&f.budget, &f.keys.crypto).unwrap_err();
        assert!(error.is_local_refusal());
        assert_eq!(request.source(), &expected);
        drop(reserve);
        assert!(request.complete(&f.budget, &f.keys.crypto).is_ok());
        let request = BodyRestoration::new(
            expected,
            f.header.clone(),
            AvailabilityFrame::from_untrusted(vec![]).unwrap(),
            original_payload(&f),
        );
        let (_, error) = request.complete(&f.budget, &f.keys.crypto).unwrap_err();
        assert!(matches!(
            error,
            RestorationError::Invalid(AvailabilityError::Frame)
        ));
        assert!(!error.is_local_refusal());
        let mut config = f.config.clone();
        config.epoch.last_height = f.header.height - 1;
        assert!(
            AvailabilitySource::new(
                INSTANCE,
                f.header.height,
                f.header.hash(&f.keys.crypto),
                config
            )
            .is_err()
        );
    }
}
