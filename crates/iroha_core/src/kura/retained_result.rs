//! The only complete writer for a retained result lives behind Core's
//! original certified allocation and successful append validation. The body of
//! the same frame can reach its final place earlier (`early_body`), but only
//! this writer can finish it with a certificate.

use super::{ComparedProposal, MAX_EXECUTED_BLOCK_WIRE_BYTES, PreparedIndexWitness, SignedBlock};
use iroha_allocation::ChargedShared;
use iroha_crypto::Hash;
use iroha_data_model::{
    account::address::chain_discriminant,
    block::{
        SharedSignedBlock, SignedBlockWire,
        output_budget::{SealedProposal, SealedResult, StagedResult, WriterImage},
    },
};
use norito::core::{self as codec, SerializePayload};
use parking_lot::{Mutex, MutexGuard};

/// Bytes before the first field of a stored frame: the wire version and the Norito header.
const HEAD_BYTES: usize = 1 + codec::Header::SIZE;
/// The payload length follows the version, magic, two format versions, schema and compression.
/// The checksum follows the length.
const LENGTH_AT: usize = 1 + 4 + 1 + 1 + 16 + 1;
const WORD_BYTES: usize = 8;

/// Both allocations are funded by the installation's result budget. Only
/// the small, empty outer control can survive a withdrawal in a staging slot.
pub(crate) type ResultHandle = ChargedShared<ResultControl>;

/// Inline nonblocking withdrawal. No lazy platform mutex or wait queue is
/// initialized on first use. A contender can always use the ordinary writer.
pub(crate) struct ResultControl(Mutex<Option<StagedResult>>);

impl std::fmt::Debug for ResultControl {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ResultControl").finish_non_exhaustive()
    }
}

impl From<StagedResult> for ResultControl {
    fn from(image: StagedResult) -> Self {
        Self(Mutex::new(Some(image)))
    }
}

impl ResultControl {
    /// A suspended inspector must leave the slot both empty and unlocked.
    #[cfg(test)]
    pub(crate) fn withdrawn_for_test(&self) -> bool {
        self.0.try_lock().is_some_and(|slot| slot.is_none())
    }

    /// Release the lock before any inspection, serialization or refund.
    pub(crate) fn take(&self) -> Option<StagedResult> {
        self.0.try_lock()?.take()
    }

    /// Read the image in its slot. A withdrawal in the meantime finds the slot
    /// busy, so the append settles the only borrower first.
    fn lend(&self) -> Option<MutexGuard<'_, Option<StagedResult>>> {
        self.0.try_lock()
    }
}

/// Only a validated witness can associate a sealed payload with a graph.
#[derive(Clone, Copy)]
pub(super) struct Comparison<'a>(Source<'a>);

/// Both forms borrow their original graph across the synchronous append.
#[derive(Clone, Copy)]
enum Source<'a> {
    /// The ordinary full comparison at append.
    Fresh(&'a ComparedProposal<'a>),
    /// The complete comparison from the original installation.
    Sealed(&'a SignedBlock, &'a SealedProposal<'a>),
}

impl<'a> Comparison<'a> {
    /// Build the writer proof before moving the witness into the index.
    pub(super) fn from_witness(
        witness: &PreparedIndexWitness<'a>,
        block: &'a SignedBlock,
    ) -> Option<Self> {
        if let Some(sealed) = witness.sealed_proposal(block) {
            return Some(Self(Source::Sealed(block, sealed)));
        }
        witness.proposal.map(Self::fresh)
    }

    /// The ordinary comparison is itself bound to the compared block.
    pub(super) fn fresh(compared: &'a ComparedProposal<'a>) -> Self {
        Self(Source::Fresh(compared))
    }

    /// Only the ordinary comparison is accepted by the generic typed writer.
    pub(super) fn ordinary(self) -> Option<&'a ComparedProposal<'a>> {
        match self.0 {
            Source::Fresh(compared) => Some(compared),
            Source::Sealed(..) => None,
        }
    }

    /// Check before framing and after any storage quota handoff.
    pub(super) fn covers(self, block: &SignedBlock) -> bool {
        match self.0 {
            Source::Fresh(compared) => compared.covers_stored_wire(block),
            Source::Sealed(original, sealed) => std::ptr::eq(original, block) && sealed.current(),
        }
    }
}

/// A complete, immutable pair. The only constructor accepts a checked
/// append witness, never a measurement or an independently supplied image.
pub(crate) struct AppendResult {
    /// Pin the allocation through the complete projection.
    block: SharedSignedBlock,
    /// Exact result of the installation moved into this certified graph.
    image: WriterImage,
}

impl AppendResult {
    /// Consume the append's own withdrawal after rechecking its provenance.
    pub(crate) fn from_witness(
        checked: &mut PreparedIndexWitness<'_>,
        block: &SharedSignedBlock,
    ) -> Option<Self> {
        Some(Self {
            image: checked.take_result(block)?,
            block: block.clone(),
        })
    }

    /// Keep the same immutable pair across independent test journals.
    #[cfg(test)]
    pub(super) fn for_journal(&self) -> Self {
        Self {
            block: self.block.clone(),
            image: self.image.clone(),
        }
    }

    /// Reuse the original borrowed proof after separating the payload owner.
    #[cfg(test)]
    pub(super) fn journal_comparison<'a>(
        &'a self,
        source: &'a SealedProposal<'a>,
    ) -> Comparison<'a> {
        Comparison(Source::Sealed(self.block.as_ref(), source))
    }

    /// Encode only the header and the certificate of a frame whose other bytes
    /// the journal already holds. The opening must come from the same seal as
    /// this image. Any miss leaves the whole frame to [`Self::try_wire`].
    pub(super) fn try_finish(
        &self,
        block: &SignedBlock,
        compared: Comparison<'_>,
        opening: &Opening,
    ) -> Option<StoredWire> {
        // §13.4 HC1125 finishes the early body of another execution.
        let same_seal = self.image.identity() == opening.identity
            || cfg!(all(test, sumeragi_core_mutation = "HC1125"));
        if !std::ptr::eq(self.block.as_ref(), block)
            || !same_seal
            || !self.image.current()
            || !compared.covers(block)
        {
            return None;
        }
        let certificate = block.commit_certificate()?;
        let rest = opening.finish(certificate_field(Some(certificate))?)?;
        fits(usize::try_from(rest.frame_len()).ok()?).then_some(StoredWire {
            bytes: WireBytes::Rest(rest),
            chain: chain_discriminant(),
        })
    }

    /// Frame the two compared fields, original result and current certificate
    /// using the SignedBlock schema. Any miss returns to the ordinary encoder.
    pub(super) fn try_wire(
        &self,
        block: &SignedBlock,
        compared: Comparison<'_>,
    ) -> Option<StoredWire> {
        if !std::ptr::eq(self.block.as_ref(), block)
            || !self.image.current()
            || !compared.covers(block)
        {
            return None;
        }
        match compared.0 {
            Source::Fresh(proof) => {
                let (signatures, payload) = block.compared_storage_fields(proof)?;
                self.frame(block, compared, &signatures, &payload)
            }
            Source::Sealed(_, payload) => {
                self.frame(block, compared, &block.storage_signatures(), payload)
            }
        }
    }

    /// Frame the live signatures and certificate around verified bare fields.
    fn frame(
        &self,
        block: &SignedBlock,
        compared: Comparison<'_>,
        signatures: &dyn SerializePayload,
        payload: &dyn SerializePayload,
    ) -> Option<StoredWire> {
        let certificate = block.commit_certificate()?;
        let stored = Stored {
            signatures: Field(signatures),
            payload: Field(payload),
            result: Some(Field(&*self.image)),
            commit_certificate: Some(Field(certificate)),
        };
        // The hint supplies no wire or admission length. Only Norito writes
        // the option tags, field lengths, versioned frame and checksum.
        let hint = usize::try_from(self.image.identity().0)
            .ok()?
            .checked_add(certificate.payload_len())?
            .checked_add(128)?;
        let frame = encode_frame(&stored, hint)?;
        (self.image.current() && compared.covers(block)).then_some(StoredWire {
            bytes: WireBytes::Whole(frame),
            chain: chain_discriminant(),
        })
    }
}

/// Larger frames keep the ordinary encoder with its own limits and errors.
fn fits(len: usize) -> bool {
    len as u64 <= codec::max_archive_len() && len as u64 <= MAX_EXECUTED_BLOCK_WIRE_BYTES / 2
}

/// Write the versioned canonical frame in one reserved buffer.
fn encode_frame(stored: &Stored<'_>, hint: usize) -> Option<Vec<u8>> {
    if !fits(hint) {
        return None;
    }
    let mut frame = Vec::new();
    frame.try_reserve_exact(hint).ok()?;
    {
        let _canonical = codec::DecodeFlagsGuard::enter(codec::default_encode_flags());
        codec::to_bytes_in_with_prefix(stored, &mut frame, &[SignedBlock::WIRE_VERSION]).ok()?;
    }
    let payload_len = frame.len().checked_sub(HEAD_BYTES)?;
    (payload_len as u64 <= codec::max_archive_len()).then_some(frame)
}

/// Encode one bare value in the layout of every stored frame.
pub(super) fn bare<T: SerializePayload>(value: &T) -> Option<Vec<u8>> {
    norito::codec::encode_bare_with_layout(value, codec::WireLayout::Compact).ok()
}

/// The last field of a stored frame with its length prefix, exactly as [`Stored`] writes it.
fn certificate_field(certificate: Option<&dyn SerializePayload>) -> Option<Vec<u8>> {
    bare(&LastField {
        commit_certificate: certificate.map(Field),
    })
}

/// Encode a sealed execution without a certificate, from the image in its slot, and separate
/// the bytes that its certificate cannot change. `source` must be the exact proposal buffer
/// that the image has pinned. Nothing is withdrawn, and any miss leaves no early body.
pub(super) fn uncertified(
    image: &ResultHandle,
    signatures: &[u8],
    source: &[u8],
    identity: (u64, Hash),
) -> Option<(Vec<u8>, Opening)> {
    let slot = image.lend()?;
    let sealed: &SealedResult = slot.as_ref()?;
    if sealed.identity() != identity {
        return None;
    }
    let payload = sealed.matched_proposal(source)?;
    let frame = encode_frame(
        &Stored {
            signatures: Field(&Bare(signatures)),
            payload: Field(&payload),
            result: Some(Field(sealed)),
            commit_certificate: None,
        },
        usize::try_from(identity.0).ok()?,
    )?;
    if !sealed.current() || !payload.current() {
        return None;
    }
    let opening = Opening::of(&frame, identity)?;
    Some((frame, opening))
}

/// The bytes of a stored frame before its certificate field, reduced to what finishes it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Opening {
    /// Certificate-free length and hash measured at the seal.
    identity: (u64, Hash),
    /// Version and header of the certificate-free frame.
    head: [u8; HEAD_BYTES],
    /// Length of the head and of every field before the certificate.
    end: u64,
    /// Checksum of every field before the certificate.
    checksum: u64,
}

impl Opening {
    /// Check the certificate-free frame against its measured length, its own header and the
    /// exact encoding of an absent certificate.
    fn of(frame: &[u8], identity: (u64, Hash)) -> Option<Self> {
        let absent = certificate_field(None)?;
        let fields = frame.strip_suffix(absent.as_slice())?;
        let (head, body) = fields.split_first_chunk::<HEAD_BYTES>()?;
        let header = codec::Header::read(&head[1..]).ok()?;
        let checksum = codec::simd_crc64::crc64_update(0, body);
        (frame.len() as u64 == identity.0
            && header.length == (body.len() + absent.len()) as u64
            && header.checksum == codec::simd_crc64::crc64_update(checksum, &absent))
        .then_some(Self {
            identity,
            head: *head,
            end: fields.len() as u64,
            checksum,
        })
    }

    pub(super) fn identity(&self) -> (u64, Hash) {
        self.identity
    }

    /// Bytes of the frame that lie before its certificate field.
    pub(super) fn end(&self) -> u64 {
        self.end
    }

    /// Continue the checksum over the certificate field and put both changed words into the
    /// header. Norito's own reader checks the result.
    fn finish(&self, field: Vec<u8>) -> Option<Rest> {
        let length = self
            .end
            .checked_sub(HEAD_BYTES as u64)?
            .checked_add(field.len() as u64)?;
        let checksum = codec::simd_crc64::crc64_update(self.checksum, &field);
        let mut head = self.head;
        head[LENGTH_AT..][..WORD_BYTES].copy_from_slice(&length.to_le_bytes());
        head[LENGTH_AT + WORD_BYTES..][..WORD_BYTES].copy_from_slice(&checksum.to_le_bytes());
        let header = codec::Header::read(&head[1..]).ok()?;
        (length <= codec::max_archive_len()
            && header.length == length
            && header.checksum == checksum)
            .then_some(Rest {
                identity: self.identity,
                head,
                field_at: self.end,
                field,
            })
    }
}

/// The two parts of a certified frame that its early body does not contain.
#[derive(Debug)]
pub(super) struct Rest {
    /// The seal whose body must already lie between the two parts.
    pub(super) identity: (u64, Hash),
    /// Version and final header, at the start of the frame.
    pub(super) head: [u8; HEAD_BYTES],
    /// Offset of the certificate field in the frame.
    pub(super) field_at: u64,
    /// The certificate field, which ends the frame.
    pub(super) field: Vec<u8>,
}

impl Rest {
    /// Length of the complete frame.
    pub(super) fn frame_len(&self) -> u64 {
        self.field_at.saturating_add(self.field.len() as u64)
    }
}

/// Bytes that already are the canonical payload of their field.
struct Bare<'a>(&'a [u8]);

impl SerializePayload for Bare<'_> {
    fn serialize(&self, writer: &mut codec::Encoder<'_>) -> Result<(), norito::Error> {
        writer.write_all(self.0)?;
        Ok(())
    }

    fn encoded_len_hint(&self) -> Option<usize> {
        Some(self.0.len())
    }

    fn encoded_len_exact(&self) -> Option<usize> {
        Some(self.0.len())
    }
}

/// Borrow a bare canonical field without introducing another codec layer.
struct Field<'a>(&'a dyn SerializePayload);

impl SerializePayload for Field<'_> {
    fn serialize(&self, writer: &mut codec::Encoder<'_>) -> Result<(), norito::Error> {
        self.0.serialize(writer)
    }

    fn encoded_len_hint(&self) -> Option<usize> {
        self.0.encoded_len_hint()
    }

    fn encoded_len_exact(&self) -> Option<usize> {
        self.0.encoded_len_exact()
    }
}

/// Encode-only mirror of SignedBlockOutputProjection. The canonical schema,
/// alignment and four fields must match SignedBlock for every stored frame.
#[derive(norito::Encode)]
struct Stored<'a> {
    /// Original block signatures.
    signatures: Field<'a>,
    /// Checked bare proposal payload.
    payload: Field<'a>,
    /// Sealed result including the original tree and ordered transcripts.
    result: Option<Field<'a>>,
    /// Present at the append and absent in an early body.
    commit_certificate: Option<Field<'a>>,
}

/// The last field of [`Stored`] alone. Fields follow each other without an offset table, so
/// its bare payload is the end of every stored frame.
#[derive(norito::Encode)]
struct LastField<'a> {
    commit_certificate: Option<Field<'a>>,
}

impl norito::NoritoSchema for Stored<'_> {
    fn nominal_name() -> String {
        <SignedBlock as norito::NoritoSchema>::nominal_name()
    }

    fn frame_name() -> String {
        <SignedBlock as norito::NoritoSchema>::frame_name()
    }

    fn static_frame_name() -> Option<&'static str> {
        <SignedBlock as norito::NoritoSchema>::static_frame_name()
    }
}

const _: () = assert!(codec::Header::SIZE.is_multiple_of(align_of::<Stored<'static>>()));

/// A quota handoff retains only the final frame and the chain profile. The
/// comparison independently guards the exact graph, registry and archive cap.
pub(super) struct StoredWire {
    /// The canonical SignedBlockWire bytes, whole or without an early body.
    bytes: WireBytes,
    /// Address profile of this exact encoding.
    chain: u16,
}

/// What the journal still needs for one certified frame.
pub(super) enum WireBytes {
    /// Every byte of the frame.
    Whole(Vec<u8>),
    /// The frame's header and certificate around a body that is already in place.
    Rest(Rest),
}

impl StoredWire {
    /// The fallback supplies its ordinary canonical wire, never a raw buffer.
    pub(super) fn from_typed(wire: SignedBlockWire) -> Self {
        Self {
            bytes: WireBytes::Whole(wire.into_vec()),
            chain: chain_discriminant(),
        }
    }

    /// Count the entire frame, including the version, the Norito header and an early body.
    pub(super) fn frame_len(&self) -> u64 {
        match &self.bytes {
            WireBytes::Whole(frame) => frame.len() as u64,
            WireBytes::Rest(rest) => rest.frame_len(),
        }
    }

    /// The seal whose early body this wire needs in the journal.
    pub(super) fn early_identity(&self) -> Option<(u64, Hash)> {
        match &self.bytes {
            WireBytes::Whole(_) => None,
            WireBytes::Rest(rest) => Some(rest.identity),
        }
    }

    /// Borrow a frame that needs no early body.
    #[cfg(test)]
    pub(super) fn as_framed(&self) -> &[u8] {
        match &self.bytes {
            WireBytes::Whole(frame) => frame,
            WireBytes::Rest(_) => panic!("the journal holds this body"),
        }
    }

    /// Transfer the exact encoded allocation to the journal.
    pub(super) fn into_bytes(self) -> WireBytes {
        self.bytes
    }

    /// A handoff must remain in the original unmetered codec profile.
    pub(super) fn current(&self) -> bool {
        self.chain == chain_discriminant()
            && !codec::prepaid_validation_active()
            && codec::default_encode_flags() == codec::header_flags::COMPACT_LEN
            && self
                .frame_len()
                .checked_sub(HEAD_BYTES as u64)
                .is_some_and(|size| size <= codec::max_archive_len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A frame with small bare fields and an optional certificate.
    fn frame(certificate: Option<&[u8]>) -> Vec<u8> {
        let result = vec![9_u8; 40_000];
        let fields = [Bare(b"signatures"), Bare(&[7_u8; 300]), Bare(&result)];
        let certificate = certificate.map(Bare);
        encode_frame(
            &Stored {
                signatures: Field(&fields[0]),
                payload: Field(&fields[1]),
                result: Some(Field(&fields[2])),
                commit_certificate: certificate.as_ref().map(|field| Field(field)),
            },
            64 * 1024,
        )
        .unwrap()
    }

    fn identity(frame: &[u8]) -> (u64, Hash) {
        (frame.len() as u64, Hash::new(frame))
    }

    #[test]
    fn a_finished_body_equals_the_whole_frame() {
        let early = frame(None);
        let opening = Opening::of(&early, identity(&early)).unwrap();
        for size in [0, 1, 127, 128, 5_000, 70_000] {
            let certificate = vec![3_u8; size];
            let field = certificate_field(Some(&Bare(&certificate))).unwrap();
            let rest = opening.finish(field).unwrap();
            assert_eq!(rest.field_at, opening.end());
            let mut finished = early[..usize::try_from(opening.end()).unwrap()].to_vec();
            finished[..HEAD_BYTES].copy_from_slice(&rest.head);
            finished.extend_from_slice(&rest.field);
            assert_eq!(finished, frame(Some(&certificate)), "{size}");
            assert_eq!(rest.frame_len(), finished.len() as u64);
        }
    }

    #[test]
    fn an_opening_needs_the_exact_certificate_free_frame() {
        let early = frame(None);
        let measured = identity(&early);
        assert!(Opening::of(&early, measured).is_some());
        assert!(Opening::of(&early, (measured.0 + 1, measured.1)).is_none());
        for changed in [
            1,
            LENGTH_AT,
            LENGTH_AT + WORD_BYTES,
            HEAD_BYTES,
            early.len() - 1,
        ] {
            let mut other = early.clone();
            other[changed] ^= 1;
            assert!(Opening::of(&other, measured).is_none(), "{changed}");
        }
        let certified = frame(Some(b"certificate"));
        assert!(Opening::of(&certified, identity(&certified)).is_none());
        assert!(Opening::of(&[], (0, measured.1)).is_none());
    }
}
