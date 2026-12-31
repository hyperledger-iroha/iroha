//! The only complete writer for a retained result lives behind Core's
//! original certified allocation and successful append validation.

use super::{ComparedProposal, MAX_EXECUTED_BLOCK_WIRE_BYTES, PreparedIndexWitness, SignedBlock};
use iroha_allocation::ChargedShared;
use iroha_data_model::{
    account::address::chain_discriminant,
    block::{
        SharedSignedBlock, SignedBlockWire,
        output_budget::{SealedProposal, StagedResult, WriterImage},
    },
};
use norito::core::{self as codec, SerializePayload};
use parking_lot::Mutex;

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
        let mut frame = Vec::new();
        // The hint supplies no wire or admission length. Only Norito writes
        // the option tags, field lengths, versioned frame and checksum.
        let hint = usize::try_from(self.image.identity().0)
            .ok()?
            .checked_add(certificate.payload_len())?
            .checked_add(128)?;
        if hint as u64 > codec::max_archive_len() || hint as u64 > MAX_EXECUTED_BLOCK_WIRE_BYTES / 2
        {
            return None;
        }
        frame.try_reserve_exact(hint).ok()?;
        {
            let _canonical = codec::DecodeFlagsGuard::enter(codec::default_encode_flags());
            codec::to_bytes_in_with_prefix(&stored, &mut frame, &[SignedBlock::WIRE_VERSION])
                .ok()?;
        }
        let payload_len = frame.len().checked_sub(1 + codec::Header::SIZE)?;
        (payload_len as u64 <= codec::max_archive_len()
            && self.image.current()
            && compared.covers(block))
        .then_some(StoredWire {
            frame,
            chain: chain_discriminant(),
        })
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
    /// The certificate is always encoded at append.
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
    /// Complete canonical SignedBlockWire bytes.
    frame: Vec<u8>,
    /// Address profile of this exact encoding.
    chain: u16,
}

impl StoredWire {
    /// The fallback supplies its ordinary canonical wire, never a raw buffer.
    pub(super) fn from_typed(wire: SignedBlockWire) -> Self {
        Self {
            frame: wire.into_vec(),
            chain: chain_discriminant(),
        }
    }

    /// Count the entire frame, including the version and Norito header.
    pub(super) fn as_framed(&self) -> &[u8] {
        &self.frame
    }

    /// Transfer the exact encoded allocation to the journal.
    pub(super) fn into_vec(self) -> Vec<u8> {
        self.frame
    }

    /// A handoff must remain in the original unmetered codec profile.
    pub(super) fn current(&self) -> bool {
        self.chain == chain_discriminant()
            && !codec::prepaid_validation_active()
            && codec::default_encode_flags() == codec::header_flags::COMPACT_LEN
            && self
                .frame
                .len()
                .checked_sub(1 + codec::Header::SIZE)
                .is_some_and(|size| size as u64 <= codec::max_archive_len())
    }
}
