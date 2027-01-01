//! Bounded, authenticated outcome of one exact committed Network transaction.
//!
//! A status read needs one transaction's committed result, not its whole block. This reader
//! authenticates exactly that result without decoding any transaction body, so its memory and
//! decoding depend on the walked headers and certificates, the block's Network input and output
//! counts and the one matched output, never on the size of a transaction.
//!
//! What authenticates what:
//! - the target's Iroha header must hash to the State hash journal entry; its `merkle_root`
//!   commits the ordered Network input hashes. The block's execution context repeats those
//!   hashes in the same order (a block is valid only when they agree, see
//!   `block.rs::validate_execution_context_alignment`), so recomputing the root from the
//!   context authenticates the list and the target's index without reading the inputs;
//! - the target's certified result `R` is reached by the same descending walk as
//!   [`CanonicalHistorySource::visit_executed_backwards_from_checkpoints`]: it starts at the
//!   captured State native tip or at a checkpoint that the hash journal confirms, and every
//!   walked height checks its Iroha hash against the journal and its core hash and `R` against
//!   the parent links of its successor. Only the walked headers and certificates are read;
//! - the preimage of `R` commits the root and count of every typed output hash. Each output's
//!   canonical bytes are streamed into its hash and the root is recomputed; only matched
//!   outputs are decoded, and a decoded output must hash to its leaf;
//! - a sealed reveal is also indexed by its inner signed transaction. That alias hash is
//!   streamed from the reveal's inner payload bytes, never decoded, in the same pass that
//!   hashes the whole reveal against its committed Network input hash, so an alias is derived
//!   only from authenticated bytes.
//!
//! The certificate's binding of the core header to the proposal wire (`payload_hash`) is not
//! recomputed: it would need every body byte, and no value this reader returns depends on those
//! bytes. Every returned outcome is bound by a hash to the journal or to `R`. This is a
//! positive-membership reader: it refuses an unresolved identity instead of asserting absence,
//! because the skipped non-reveal bodies and their variant tags do not authenticate absence.
//! [`crate::state::State::read_committed_external_execution`] reads one external transaction
//! with its complete output. It decodes that transaction, never another one, and compares only
//! the authenticated input hashes, so there it can also answer that there is no such input.
//!
//! Every byte comes from one exact window of the durable slot. The SCCP header selector
//! groups its windows inside one journal fence for each original successor.
//! A window is charged only to the caller's physical frame pool and released before the next,
//! and all windows together are charged to the caller's history byte allowance. Decoded pieces
//! charge the caller's cumulative decoder context. A piece larger than the caller's frame pool
//! is refused by that pool as a demand that can never fit.

use std::{collections::BTreeSet, num::NonZeroUsize};

use iroha_crypto::{Hash, HashOf, MerkleTree, MerkleTreeCommitment};
use iroha_data_model::{
    block::execution_output::{ExecutionSourceC10V1, ProfiledTransactionRejection},
    block::{
        BlockHeader, CommitCertificate, SignedBlock,
        execution_context::{BlockExecutionContextBundle, ExternalExecutionContext},
        execution_output::ExecutionOutputV1,
    },
    query::error::{CanonicalHistoryError, QueryExecutionFail},
    sumeragi_finality::{CertifiedResultError, CertifiedResultV1, EpochValidationScope},
    transaction::{SignedTransaction, TransactionEntrypoint},
};
use iroha_sumeragi::types::Hash32;

use super::{CanonicalHistoryReadBudget, CanonicalHistorySource, WalkStart};
use crate::{
    execution_attempt::{ExecutionAttemptError, canonical_decode_attempt_error},
    kura::history_checkpoints::HistoryCheckpoint,
    smartcontracts::isi::tx::{CommittedExternalExecution, CommittedNetworkOutcome},
    sumeragi::certified_chain::ChainReadError,
};

type ReadError = super::CommittedOutcomeReadError;

fn invalid(message: impl Into<String>) -> ReadError {
    QueryExecutionFail::Conversion(message.into()).into()
}

fn chain_error(error: &ChainReadError) -> ReadError {
    invalid(error.to_string())
}

fn decode_error(error: norito::core::DecodeAttemptError) -> ReadError {
    canonical_decode_attempt_error(error, |error| {
        QueryExecutionFail::Conversion(error.to_string())
    })
    .into()
}

// Same classification as `certified_chain::frame_result_error`: an original decoder budget
// refusal stays local; every completed result defect is a malformed certificate.
fn certified_result_error(height: u64, error: CertifiedResultError) -> ReadError {
    match error {
        CertifiedResultError::Body(crate::sumeragi::commitment::CommitmentError::Resource(
            error,
        )) => canonical_decode_attempt_error(error, |error| {
            QueryExecutionFail::Conversion(
                ChainReadError::Malformed {
                    height,
                    reason: error.to_string(),
                }
                .to_string(),
            )
        })
        .into(),
        completed => chain_error(&ChainReadError::Malformed {
            height,
            reason: completed.to_string(),
        }),
    }
}

/// Positions of the derived `SignedBlock` record fields this reader uses (declaration order).
#[derive(Clone, Copy)]
enum BlockField {
    Payload = 1,
    Result = 2,
    Certificate = 3,
}

/// Positions of the derived `BlockPayload` record fields this reader uses (declaration order).
/// `ExecutionContext` is the last of its eight fields.
#[derive(Clone, Copy)]
enum PayloadField {
    Header = 0,
    ExternalEntrypoints = 1,
    ExecutionContext = 7,
}

/// Leading fields of the derived records this reader enters (declaration order).
#[derive(Clone, Copy)]
enum RecordField {
    /// `BlockResult::outputs`.
    First = 0,
    /// `BlockExecutionContextBundle::external`, `SealedTransactionReveal::signed_transaction`
    /// and `SignedTransaction::payload`; the field before each is read only as a prefix.
    Second = 1,
}

/// Variant tags of the derived `TransactionEntrypoint` enum (canonical little-endian `u32`).
#[derive(Clone, Copy)]
enum EntrypointTag {
    External = 0,
    SealedCommitment = 1,
    SealedReveal = 2,
    /// Signerless carrier; tag 3 is retired and remains invalid.
    AnonymousBallot = 4,
}

impl EntrypointTag {
    fn wire(self) -> [u8; size_of::<u32>()] {
        (self as u32).to_le_bytes()
    }
}

/// Bytes of the longest canonical compact length of a `u64`: seven payload bits per byte.
fn longest_compact_len_prefix() -> usize {
    usize::try_from(u64::BITS.div_ceil(7)).unwrap_or(usize::MAX)
}

/// Decode one canonical compact length (`COMPACT_LEN` varint) from the front of `bytes`.
///
/// Returns the value and the prefix length. Overlong, overflowing and truncated encodings are
/// refused, exactly as the Norito decoder refuses them; no decoder budget is charged, because
/// the length only positions the next read and every value read there is authenticated.
fn decode_compact_len(bytes: &[u8]) -> Option<(u64, usize)> {
    let mut value = 0_u64;
    for (index, byte) in bytes.iter().copied().enumerate() {
        let shift = u32::try_from(index).ok()?.checked_mul(7)?;
        let part = u64::from(byte & 0x7f);
        let shifted = part.checked_shl(shift)?;
        if shifted.checked_shr(shift) != Some(part) {
            return None;
        }
        value |= shifted;
        if byte & 0x80 == 0 {
            if index != 0 && byte == 0 {
                return None;
            }
            return Some((value, index.checked_add(1)?));
        }
    }
    None
}

/// Exact `[offset, offset + len)` range of the original frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Span {
    offset: u64,
    len: u64,
}

impl Span {
    fn end(self) -> Result<u64, ReadError> {
        self.offset
            .checked_add(self.len)
            .ok_or_else(|| invalid("frame span exceeds the addressable range"))
    }

    // A sub-range that must lie inside `self`.
    fn within(self, offset: u64, len: u64) -> Result<Self, ReadError> {
        let inner = Self { offset, len };
        if offset < self.offset || inner.end()? > self.end()? {
            return Err(invalid("frame field exceeds its enclosing record"));
        }
        Ok(inner)
    }
}

/// Finite source allowance of one read: walked frames and window bytes.
struct SourceWork {
    blocks: u64,
    bytes: u64,
    max_blocks: u64,
    max_bytes: u64,
}

impl SourceWork {
    fn block(&mut self) -> Result<(), ReadError> {
        self.blocks = self
            .blocks
            .checked_add(1)
            .filter(|blocks| *blocks <= self.max_blocks)
            .ok_or(QueryExecutionFail::GasBudgetExceeded)?;
        Ok(())
    }

    fn bytes(&mut self, len: u64) -> Result<(), ReadError> {
        self.bytes = self
            .bytes
            .checked_add(len)
            .filter(|bytes| *bytes <= self.max_bytes)
            .ok_or(QueryExecutionFail::GasBudgetExceeded)?;
        Ok(())
    }

    // Only authenticated target commitments establish work that checkpoints cannot remove.
    fn certified_target_rows(&self, inputs: u64, outputs: u64) -> Result<(), ReadError> {
        let required = inputs
            .max(outputs)
            .max(1)
            .checked_add(1)
            .ok_or_else(|| invalid("certified target work exceeds the addressable range"))?;
        if required > self.max_blocks {
            return Err(ReadError::TargetWorkBudgetExceeded {
                required,
                limit: self.max_blocks,
            });
        }
        Ok(())
    }

    // The target's observed validation work: Network inputs and every typed output
    // (at least one), after all walked source frames. Raw sequence prefixes alone do
    // not establish a permanent target demand.
    fn rows(&self, inputs: u64, outputs: u64) -> Result<(), ReadError> {
        inputs
            .max(outputs)
            .max(1)
            .checked_add(self.blocks)
            .filter(|work| *work <= self.max_blocks)
            .ok_or(QueryExecutionFail::GasBudgetExceeded)?;
        Ok(())
    }
}

/// Top-level record spans of one frame.
struct BlockLayout {
    payload: Span,
    result: Span,
    certificate: Span,
}

enum WindowSource<'a> {
    Independent(crate::kura::NativeFrameRead<'a>),
    Fenced(crate::kura::NativeFrameWindows<'a>),
}

/// Bounded windows of one admitted original frame slot.
struct FrameWindows<'a> {
    source: WindowSource<'a>,
    height: u64,
    expected: HashOf<BlockHeader>,
    pool: &'a iroha_allocation::AllocationBudget,
    work: &'a mut SourceWork,
}

impl<'a> FrameWindows<'a> {
    // Capture the original slot exactly as `block_with_original_admission` does: a missing or
    // unavailable journal is body unavailability; every other storage error keeps its class.
    fn open(
        history: &'a CanonicalHistorySource<'_>,
        index: NonZeroUsize,
        height: u64,
        expected: HashOf<BlockHeader>,
        work: &'a mut SourceWork,
    ) -> Result<Self, ReadError> {
        let source = Self::open_source(history, index, height, expected)?;
        Ok(Self {
            source: WindowSource::Independent(source),
            height,
            expected,
            pool: &history.budget,
            work,
        })
    }

    fn open_source(
        history: &'a CanonicalHistorySource<'_>,
        index: NonZeroUsize,
        height: u64,
        expected: HashOf<BlockHeader>,
    ) -> Result<crate::kura::NativeFrameRead<'a>, ReadError> {
        if history.kura.is_canonical_body_missing(index) {
            return Err(missing(height, expected));
        }
        history
            .kura
            .native_frame_read(height, expected)
            .map_err(|error| storage_error(height, expected, error))?
            .ok_or_else(|| missing(height, expected))
    }

    fn wire_len(&self) -> u64 {
        match &self.source {
            WindowSource::Independent(source) => source.wire_len(),
            WindowSource::Fenced(source) => source.wire_len(),
        }
    }

    /// Read exactly `span` into one window charged to the caller's frame pool.
    fn read(&mut self, span: Span) -> Result<crate::kura::NativeFrameBytes, ReadError> {
        self.work.bytes(span.len)?;
        let len = usize::try_from(span.len).map_err(|_| QueryExecutionFail::GasBudgetExceeded)?;
        match &mut self.source {
            WindowSource::Independent(source) => {
                source.read_window(source.wire_len(), span.offset, len, self.pool)
            }
            WindowSource::Fenced(source) => source.read_window(span.offset, len),
        }
        .map_err(|error| storage_error(self.height, self.expected, error))?
        .ok_or_else(|| missing(self.height, self.expected))
    }

    /// Read at most `lead` fixed bytes plus one compact length at `offset`, within `bound`.
    fn probe(
        &mut self,
        offset: u64,
        bound: Span,
        lead: usize,
    ) -> Result<crate::kura::NativeFrameBytes, ReadError> {
        let remaining = bound.end()?.saturating_sub(offset);
        let wanted = u64::try_from(lead.saturating_add(longest_compact_len_prefix()))
            .map_err(|_| invalid("frame probe exceeds the addressable range"))?;
        let len = remaining.min(wanted);
        if len == 0 {
            return Err(invalid("frame field prefix is truncated"));
        }
        self.read(bound.within(offset, len)?)
    }

    /// The `[len]` prefixed payload starting at `offset` inside `bound`.
    fn prefixed(&mut self, offset: u64, bound: Span) -> Result<Span, ReadError> {
        let probe = self.probe(offset, bound, 0)?;
        let (len, used) = decode_compact_len(probe.as_slice())
            .ok_or_else(|| invalid("frame field has a non-canonical length prefix"))?;
        let start = offset
            .checked_add(u64::try_from(used).map_err(|_| invalid("frame prefix overflows"))?)
            .ok_or_else(|| invalid("frame prefix overflows"))?;
        bound.within(start, len)
    }

    /// Spans of the first `N` fields of the derived record `record`.
    fn fields<const N: usize>(&mut self, record: Span) -> Result<[Span; N], ReadError> {
        let mut spans = [Span { offset: 0, len: 0 }; N];
        let mut at = record.offset;
        for span in &mut spans {
            *span = self.prefixed(at, record)?;
            at = span.end()?;
        }
        Ok(spans)
    }

    /// Like [`Self::fields`], also requiring that the `N` fields fill `record` exactly.
    fn exact_fields<const N: usize>(&mut self, record: Span) -> Result<[Span; N], ReadError> {
        let spans = self.fields::<N>(record)?;
        let end = match spans.last() {
            Some(last) => last.end()?,
            None => record.offset,
        };
        if end != record.end()? {
            return Err(invalid("frame record holds bytes after its last field"));
        }
        Ok(spans)
    }

    /// The payload of an `Option` field: `None` is `[0]`, `Some` is `[1][len][payload]`.
    fn option(&mut self, field: Span) -> Result<Option<Span>, ReadError> {
        let probe = self.probe(field.offset, field, size_of::<u8>())?;
        let bytes = probe.as_slice();
        match bytes.first().copied() {
            Some(0) if field.len == 1 => Ok(None),
            Some(1) => {
                let (len, used) = decode_compact_len(&bytes[1..])
                    .ok_or_else(|| invalid("frame option has a non-canonical length prefix"))?;
                let start = field
                    .offset
                    .checked_add(1)
                    .and_then(|offset| offset.checked_add(u64::try_from(used).ok()?))
                    .ok_or_else(|| invalid("frame option prefix overflows"))?;
                let inner = field.within(start, len)?;
                if inner.end()? != field.end()? {
                    return Err(invalid("frame option holds bytes after its value"));
                }
                Ok(Some(inner))
            }
            _ => Err(invalid("frame option has an invalid tag")),
        }
    }

    /// The element count and first element offset of a derived `Vec<T>` field.
    fn sequence(&mut self, field: Span) -> Result<(u64, u64), ReadError> {
        let count_len = u64::try_from(size_of::<u64>()).unwrap_or(u64::MAX);
        let bytes = self.read(field.within(field.offset, count_len)?)?;
        let count = <[u8; size_of::<u64>()]>::try_from(bytes.as_slice())
            .map(u64::from_le_bytes)
            .map_err(|_| invalid("frame sequence count is truncated"))?;
        let first = field
            .offset
            .checked_add(count_len)
            .ok_or_else(|| invalid("frame sequence overflows"))?;
        Ok((count, first))
    }

    /// Decode `span` as the bare canonical payload of `T` under the active decoder context.
    fn decode<T>(&mut self, span: Span) -> Result<T, ReadError>
    where
        T: for<'de> norito::core::DeserializePayload<'de> + norito::core::SerializePayload,
    {
        let bytes = self.read(span)?;
        norito::core::classify_decode_attempt(|| {
            norito::codec::decode_adaptive::<T>(bytes.as_slice())
        })
        .map_err(decode_error)
    }

    /// Decode only this selected piece under its prepaid finite limits; source metadata
    /// retains the outer caller's limits instead of inheriting a smaller piece's limits.
    fn decode_bounded<T>(
        bytes: crate::kura::NativeFrameBytes,
        limits: norito::DecodeLimits,
    ) -> Result<T, ReadError>
    where
        T: for<'de> norito::core::DeserializePayload<'de> + norito::core::SerializePayload,
    {
        norito::core::classify_decode_attempt(|| {
            norito::with_decode_limits(limits, || {
                norito::codec::decode_adaptive::<T>(bytes.as_slice())
            })
        })
        .map_err(decode_error)
    }

    /// Pass the bytes of `span` to `sink` with their frame offsets, in windows no larger than
    /// the frame pool currently admits; the bytes are never retained together.
    fn stream(
        &mut self,
        span: Span,
        sink: &mut dyn FnMut(u64, &[u8]) -> std::io::Result<()>,
    ) -> Result<(), ReadError> {
        let end = span.end()?;
        let mut at = span.offset;
        while at != end {
            let available = self
                .pool
                .limit_bytes()
                .saturating_sub(self.pool.reserved_bytes());
            let chunk = u64::try_from(available.max(1))
                .unwrap_or(u64::MAX)
                .min(end - at);
            let window = self.read(Span {
                offset: at,
                len: chunk,
            })?;
            sink(at, window.as_slice())
                .map_err(|error| invalid(format!("frame hash failed: {error}")))?;
            at += chunk;
        }
        Ok(())
    }

    /// Hash `lead` followed by the bytes of `span`, streamed (see [`Self::stream`]).
    fn hash(&mut self, lead: &[u8], span: Span) -> Result<Hash, ReadError> {
        let mut failure = None;
        let hash = Hash::new_from_writer(|writer| {
            writer.write_all(lead)?;
            if let Err(error) = self.stream(span, &mut |_, bytes| writer.write_all(bytes)) {
                failure = Some(error);
                return Err(std::io::Error::other("frame window refused"));
            }
            Ok(())
        });
        if let Some(error) = failure {
            return Err(error);
        }
        hash.map_err(|error| invalid(format!("frame hash failed: {error}")))
    }

    /// Hash `span`, and in the same single pass `part_lead` followed by the bytes of `part`
    /// (which lies inside `span`): a part is then derived only from bytes whose whole is
    /// authenticated, and those bytes are read once.
    fn hash_with_part(
        &mut self,
        span: Span,
        part_lead: &[u8],
        part: Span,
    ) -> Result<(Hash, Hash), ReadError> {
        let part = span.within(part.offset, part.len)?;
        let part_end = part.end()?;
        let mut failure = None;
        let mut part_hash = None;
        let whole = Hash::new_from_writer(|whole| {
            let inner = Hash::new_from_writer(|inner| {
                inner.write_all(part_lead)?;
                let streamed = self.stream(span, &mut |at, bytes| {
                    whole.write_all(bytes)?;
                    let len = u64::try_from(bytes.len()).map_err(std::io::Error::other)?;
                    let window_end = at.checked_add(len).ok_or_else(|| {
                        std::io::Error::other("frame window exceeds the addressable range")
                    })?;
                    let from = part.offset.max(at);
                    let to = part_end.min(window_end);
                    if from < to {
                        let start = usize::try_from(from - at).map_err(std::io::Error::other)?;
                        let stop = usize::try_from(to - at).map_err(std::io::Error::other)?;
                        inner.write_all(&bytes[start..stop])?;
                    }
                    Ok(())
                });
                if let Err(error) = streamed {
                    failure = Some(error);
                    return Err(std::io::Error::other("frame window refused"));
                }
                Ok(())
            })?;
            part_hash = Some(inner);
            Ok(())
        });
        if let Some(error) = failure {
            return Err(error);
        }
        let whole = whole.map_err(|error| invalid(format!("frame hash failed: {error}")))?;
        let part = part_hash.ok_or_else(|| invalid("frame part hash is missing"))?;
        Ok((whole, part))
    }

    fn head_span(wire_len: u64) -> Result<Span, ReadError> {
        let head_len = norito::core::Header::SIZE
            .checked_add(size_of::<u8>())
            .ok_or_else(|| invalid("frame head overflows"))?;
        let head_len = u64::try_from(head_len).map_err(|_| invalid("frame head overflows"))?;
        Span {
            offset: 0,
            len: wire_len,
        }
        .within(0, head_len)
    }

    /// Spans of the `SignedBlock` record after checking the version byte and Norito header.
    fn layout(&mut self) -> Result<BlockLayout, ReadError> {
        let head = self.read(Self::head_span(self.wire_len())?)?;
        self.layout_with_head(head)
    }

    fn layout_with_head(
        &mut self,
        head: crate::kura::NativeFrameBytes,
    ) -> Result<BlockLayout, ReadError> {
        let frame = Span {
            offset: 0,
            len: self.wire_len(),
        };
        let head_len =
            u64::try_from(head.as_slice().len()).map_err(|_| invalid("frame head overflows"))?;
        let (&version, header) = head
            .as_slice()
            .split_first()
            .ok_or_else(|| invalid("frame is empty"))?;
        if version != SignedBlock::WIRE_VERSION {
            return Err(invalid("frame has an unsupported block wire version"));
        }
        let header = norito::core::Header::read(header)
            .map_err(|error| invalid(format!("frame header is invalid: {error}")))?;
        if !matches!(header.compression, norito::core::Compression::None)
            || header.schema != norito::schema::identity::frame_hash::<SignedBlock>()
            || header.flags != norito::core::default_encode_flags()
        {
            return Err(invalid("frame header is not the canonical block layout"));
        }
        let payload = frame.within(head_len, header.length)?;
        if payload.end()? != frame.end()? {
            return Err(invalid(
                "frame payload length differs from its durable slot",
            ));
        }
        let fields = self.exact_fields::<{ BlockField::Certificate as usize + 1 }>(payload)?;
        Ok(BlockLayout {
            payload: fields[BlockField::Payload as usize],
            result: fields[BlockField::Result as usize],
            certificate: fields[BlockField::Certificate as usize],
        })
    }

    /// The Iroha header, authenticated against the journal like `authenticate_canonical_block`.
    fn header(&mut self, layout: &BlockLayout) -> Result<BlockHeader, ReadError> {
        let [header] = self.fields::<{ PayloadField::Header as usize + 1 }>(layout.payload)?;
        let header: BlockHeader = self.decode(header)?;
        self.authenticate_header(header)
    }

    fn authenticate_header(&self, header: BlockHeader) -> Result<BlockHeader, ReadError> {
        let actual = header.hash();
        if actual != self.expected {
            return Err(QueryExecutionFail::CanonicalHistory(
                CanonicalHistoryError::BlockHashMismatch {
                    height: self.height,
                    expected_hash: self.expected,
                    actual_hash: actual,
                },
            )
            .into());
        }
        if header.height().get() != self.height {
            return Err(QueryExecutionFail::CanonicalHistory(
                CanonicalHistoryError::BlockHeightMismatch {
                    height: self.height,
                    actual_height: header.height().get(),
                },
            )
            .into());
        }
        Ok(header)
    }

    /// The node-local commit certificate of a committed non-genesis block.
    fn certificate(&mut self, layout: &BlockLayout) -> Result<CommitCertificate, ReadError> {
        let certificate = self.option(layout.certificate)?.ok_or_else(|| {
            chain_error(&ChainReadError::MissingCertificate {
                height: self.height,
            })
        })?;
        self.decode(certificate)
    }

    /// Network input hashes from the execution context, checked against the Iroha header's
    /// `merkle_root` and the certified input commitment.
    fn input_hashes(
        &mut self,
        payload: &[Span],
        header: &BlockHeader,
        commitment: Option<MerkleTreeCommitment<TransactionEntrypoint>>,
    ) -> Result<Vec<HashOf<TransactionEntrypoint>>, ReadError> {
        let context = self.option(payload[PayloadField::ExecutionContext as usize])?;
        let hashes = match context {
            None => Vec::new(),
            Some(bundle) => {
                let [version, external] =
                    self.fields::<{ RecordField::Second as usize + 1 }>(bundle)?;
                let version: u8 = self.decode(version)?;
                if version != BlockExecutionContextBundle::VERSION {
                    return Err(invalid("execution context has an unsupported version"));
                }
                // Admit the input-row work before decoding or inspecting those rows.
                let (count, _) = self.sequence(external)?;
                self.work.rows(count, 0)?;
                let contexts: Vec<ExternalExecutionContext> = self.decode(external)?;
                contexts
                    .into_iter()
                    .map(|context| context.entrypoint_hash)
                    .collect()
            }
        };
        let root =
            MerkleTree::<TransactionEntrypoint>::root_from_typed_leaves(hashes.iter().copied());
        if root != header.merkle_root() {
            return Err(invalid(
                "execution context differs from the Network inputs committed by the header",
            ));
        }
        let count = u64::try_from(hashes.len()).map_err(|_| invalid("Network count overflows"))?;
        let certified =
            commitment.map(|commitment| (*commitment.root(), commitment.leaf_count().get()));
        if certified != root.map(|root| (root, count)) {
            return Err(invalid(
                "certified input commitment differs from the committed Network inputs",
            ));
        }
        Ok(hashes)
    }

    /// Indices of sealed reveals whose inner signed transaction has the alias `identity`.
    ///
    /// Every sealed reveal is hashed whole against its committed Network input hash in the
    /// same pass that hashes its alias, so an alias comes only from authenticated bytes.
    fn reveal_aliases(
        &mut self,
        entrypoints: Span,
        inputs: &[HashOf<TransactionEntrypoint>],
        identity: &HashOf<TransactionEntrypoint>,
        matches: &mut BTreeSet<u32>,
    ) -> Result<(), ReadError> {
        let (count, mut at) = self.sequence(entrypoints)?;
        if usize::try_from(count).ok() != Some(inputs.len()) {
            return Err(invalid(
                "Network input count differs from its execution context",
            ));
        }
        let tag_len = u64::try_from(size_of::<u32>()).unwrap_or(u64::MAX);
        for index in 0..count {
            let element = self.prefixed(at, entrypoints)?;
            at = element.end()?;
            let tag = self.read(element.within(element.offset, tag_len)?)?;
            let tag = tag.as_slice();
            if tag != EntrypointTag::SealedReveal.wire() {
                if tag != EntrypointTag::External.wire()
                    && tag != EntrypointTag::SealedCommitment.wire()
                    && tag != EntrypointTag::AnonymousBallot.wire()
                {
                    return Err(invalid("Network input has an unknown variant"));
                }
                continue;
            }
            let variant_start = element
                .offset
                .checked_add(tag_len)
                .ok_or_else(|| invalid("Network input overflows"))?;
            let reveal = self.prefixed(variant_start, element)?;
            if reveal.end()? != element.end()? {
                return Err(invalid("sealed reveal holds bytes after its value"));
            }
            let [_, signed] = self.fields::<{ RecordField::Second as usize + 1 }>(reveal)?;
            let [signature, payload] =
                self.fields::<{ RecordField::Second as usize + 1 }>(signed)?;
            // `[len][TransactionPayload]` exactly as `ExternalEntrypointRef` writes it.
            let framed_payload = signed.within(
                signature.end()?,
                payload.end()?.saturating_sub(signature.end()?),
            )?;
            let (whole, alias) =
                self.hash_with_part(element, &EntrypointTag::External.wire(), framed_payload)?;
            let committed = usize::try_from(index)
                .ok()
                .and_then(|index| inputs.get(index));
            if committed != Some(&HashOf::from_untyped_unchecked(whole)) {
                return Err(invalid(
                    "sealed reveal differs from its committed Network input hash",
                ));
            }
            let alias = HashOf::<TransactionEntrypoint>::from_untyped_unchecked(alias);
            if &alias == identity {
                matches
                    .insert(u32::try_from(index).map_err(|_| invalid("Network index overflows"))?);
            }
        }
        if at != entrypoints.end()? {
            return Err(invalid(
                "Network input sequence holds bytes after its elements",
            ));
        }
        Ok(())
    }

    /// The external transaction at input `index`, decoded and checked against its committed
    /// hash. That hash covers the signed payload; the signature beside it is not part of it.
    /// `None` if the input is of another kind.
    fn external_transaction(
        &mut self,
        entrypoints: Span,
        inputs: &[HashOf<TransactionEntrypoint>],
        index: usize,
    ) -> Result<Option<SignedTransaction>, ReadError> {
        let (count, mut at) = self.sequence(entrypoints)?;
        if usize::try_from(count).ok() != Some(inputs.len()) {
            return Err(invalid(
                "Network input count differs from its execution context",
            ));
        }
        for _ in 0..index {
            at = self.prefixed(at, entrypoints)?.end()?;
        }
        let element = self.prefixed(at, entrypoints)?;
        let entrypoint: TransactionEntrypoint = self.decode(element)?;
        if inputs.get(index) != Some(&entrypoint.hash()) {
            return Err(invalid(
                "Network input differs from its committed input hash",
            ));
        }
        Ok(match entrypoint {
            TransactionEntrypoint::External(transaction) => Some(transaction),
            _ => None,
        })
    }

    /// `project` of the outputs of the matched Network inputs, after streaming every output
    /// hash into the certified output commitment.
    fn matched_outputs<R>(
        &mut self,
        layout: &BlockLayout,
        inputs: usize,
        matches: &BTreeSet<u32>,
        commitment: Option<MerkleTreeCommitment<ExecutionOutputV1>>,
        project: fn(ExecutionOutputV1, u64) -> Result<R, ReadError>,
    ) -> Result<Vec<R>, ReadError> {
        let result = self
            .option(layout.result)?
            .ok_or_else(|| invalid("finalized carrier holds no execution outputs"))?;
        let [outputs] = self.fields::<{ RecordField::First as usize + 1 }>(result)?;
        let (count, first) = self.sequence(outputs)?;
        let inputs = u64::try_from(inputs).map_err(|_| invalid("Network count overflows"))?;
        self.work.rows(inputs, count)?;
        let mut results = Vec::new();
        let mut failure = None;
        let mut at = first;
        let mut governance_prefix = 0_u64;
        let mut index = 0_u64;
        let root = {
            let leaves = std::iter::from_fn(|| {
                if failure.is_some() || index == count {
                    return None;
                }
                match self.output_leaf(
                    &mut at,
                    outputs,
                    index,
                    &mut governance_prefix,
                    matches,
                    project,
                    &mut results,
                ) {
                    Ok(leaf) => {
                        index += 1;
                        Some(leaf)
                    }
                    Err(error) => {
                        failure = Some(error);
                        None
                    }
                }
            });
            MerkleTree::<ExecutionOutputV1>::root_from_typed_leaves(leaves)
        };
        if let Some(error) = failure {
            return Err(error);
        }
        if at != outputs.end()? {
            return Err(invalid(
                "execution output sequence holds bytes after its elements",
            ));
        }
        let certified = commitment.map(|commitment| (*commitment.root(), commitment.leaf_count()));
        if certified.map(|(root, count)| (root, count.get())) != root.map(|root| (root, count)) {
            return Err(invalid(
                "execution outputs differ from the certified output commitment",
            ));
        }
        if u64::try_from(results.len()).ok() != u64::try_from(matches.len()).ok() {
            return Err(invalid("a matched Network input has no execution output"));
        }
        Ok(results)
    }

    // Hash one output element; decode it only when its index is matched.
    #[allow(clippy::too_many_arguments)]
    fn output_leaf<R>(
        &mut self,
        at: &mut u64,
        outputs: Span,
        index: u64,
        governance_prefix: &mut u64,
        matches: &BTreeSet<u32>,
        project: fn(ExecutionOutputV1, u64) -> Result<R, ReadError>,
        results: &mut Vec<R>,
    ) -> Result<HashOf<ExecutionOutputV1>, ReadError> {
        let element = self.prefixed(*at, outputs)?;
        *at = element.end()?;
        // Only leading GovernanceBlockStart rows (canonical tag 6) shift Network positions.
        // Their complete bytes are still hashed under the same certified commitment.
        if *governance_prefix == index {
            let tag = self.read(element.within(element.offset, 4)?)?;
            if tag.as_slice() == 6_u32.to_le_bytes() {
                if index >= u64::from(iroha_data_model::governance::anonymous_ballot::GOVERNANCE_START_OUTPUT_ROWS_V1) {
                    return Err(invalid("governance prefix exceeds its certified limit"));
                }
                *governance_prefix = index + 1;
                return Ok(HashOf::from_untyped_unchecked(self.hash(&[], element)?));
            }
        }
        let network_index = index - *governance_prefix;
        let selected = u32::try_from(network_index).is_ok_and(|index| matches.contains(&index));
        if !selected {
            return Ok(HashOf::from_untyped_unchecked(self.hash(&[], element)?));
        }
        let output: ExecutionOutputV1 = self.decode(element)?;
        let leaf = HashOf::new(&output);
        if HashOf::from_untyped_unchecked(self.hash(&[], element)?) != leaf {
            return Err(invalid("matched execution output is not canonical"));
        }
        results.push(project(output, network_index)?);
        Ok(leaf)
    }
}

// The complete output of one Network input. Decode/hashing above authenticates the whole row.
fn matched_network_output(
    output: ExecutionOutputV1,
    index: u64,
) -> Result<ExecutionOutputV1, ReadError> {
    match output.network_index() {
        None => Err(invalid("matched Network input has no Network output")),
        Some(source) if u64::from(source) != index => {
            Err(invalid("matched Network output names another input"))
        }
        Some(_) => Ok(output),
    }
}

// Decode/hashing above authenticates the complete row, including its trace.
// Consume the joined result without cloning its separately admitted graph.
fn matched_network_result(
    output: ExecutionOutputV1,
    index: u64,
) -> Result<Result<(), ProfiledTransactionRejection>, ReadError> {
    let Some(source) = output.network_index() else {
        return Err(invalid("matched Network input has no Network output"));
    };
    if u64::from(source) != index {
        return Err(invalid("matched Network output names another input"));
    }
    match output {
        ExecutionOutputV1::Network(row) => Ok(row
            .result
            .0
            .map(drop)
            .map_err(ProfiledTransactionRejection::Baseline)),
        ExecutionOutputV1::NetworkWithLifecycle(row) => Ok(row
            .execution
            .result
            .0
            .map(drop)
            .map_err(ProfiledTransactionRejection::Baseline)),
        ExecutionOutputV1::C10(row) if matches!(row.source, ExecutionSourceC10V1::Network(_)) => {
            Ok(row
                .result
                .0
                .map(drop)
                .map_err(ProfiledTransactionRejection::C10))
        }
        _ => Err(invalid("matched Network input has no Network output")),
    }
}

fn missing(height: u64, expected: HashOf<BlockHeader>) -> ReadError {
    QueryExecutionFail::CanonicalHistory(CanonicalHistoryError::BodyUnavailable {
        height,
        expected_hash: expected,
    })
    .into()
}

// The storage classification of `block_with_original_admission`.
fn storage_error(
    height: u64,
    expected: HashOf<BlockHeader>,
    error: crate::kura::Error,
) -> ReadError {
    if matches!(&error, crate::kura::Error::NativeJournalUnavailable(_, _)) {
        return missing(height, expected);
    }
    crate::execution_attempt::kura_read_attempt_error(error, |error| {
        let reason = match error {
            crate::kura::Error::NoritoFrame(error) => error.to_string(),
            crate::kura::Error::CodecAttempt(error) => error.to_string(),
            error => error.to_string(),
        };
        QueryExecutionFail::Conversion(reason)
    })
    .into()
}

// The canonical core header of a non-genesis certificate, as `checked_frame_header` decodes it.
fn core_header(
    certificate: &CommitCertificate,
    height: u64,
) -> Result<(iroha_sumeragi::message::BlockHeader, Hash32), ReadError> {
    let header: iroha_sumeragi::message::BlockHeader =
        norito::core::classify_decode_attempt(|| {
            norito::decode_canonical(certificate.consensus_header())
        })
        .map_err(|error| {
            canonical_decode_attempt_error(error, |error| {
                QueryExecutionFail::Conversion(
                    ChainReadError::Malformed {
                        height,
                        reason: error.to_string(),
                    }
                    .to_string(),
                )
            })
        })?;
    if certificate.availability().is_empty() || header.height != height {
        return Err(chain_error(&ChainReadError::HeaderMismatch { height }));
    }
    let core_hash = header.hash(&crate::sumeragi::crypto::BlsCrypto::new());
    Ok((header, core_hash))
}

/// The authenticated target frame of one walk, before any of its rows is read.
struct Target<'a, 'b> {
    frame: &'a mut FrameWindows<'b>,
    layout: &'a BlockLayout,
    header: &'a BlockHeader,
    certificate: &'a CommitCertificate,
    scope: iroha_data_model::block::consensus::SumeragiRootScope,
}

/// Authenticate the block at `height` (see the module docs) and read it with `kernel`.
/// Returns its Iroha header and what the kernel found.
fn read_target<R>(
    history: &CanonicalHistorySource<'_>,
    height: NonZeroUsize,
    work: &mut SourceWork,
    kernel: impl FnOnce(Target<'_, '_>) -> Result<R, ReadError>,
) -> Result<(BlockHeader, R), ReadError> {
    let tip = history.walk_tip(height, height)?;
    let target = u64::try_from(height.get()).map_err(|_| QueryExecutionFail::GasBudgetExceeded)?;
    let start = history
        .checkpoint_start(target, tip.height())
        .unwrap_or_else(|| WalkStart::tip(tip));
    if start.height < target {
        return Err(invalid(
            "requested execution lies beyond the walk's starting height",
        ));
    }
    let scope = tip.root_scope();
    let checkpoints = history.kura.history_checkpoints();
    let mut expected_iroha = start.iroha;
    let mut expected_core = start.core;
    let mut expected_result = start.result;
    for source_height in (target..=start.height).rev() {
        let index = usize::try_from(source_height)
            .ok()
            .and_then(NonZeroUsize::new)
            .ok_or(QueryExecutionFail::GasBudgetExceeded)?;
        let journal_hash = history
            .expected_hash(index)
            .map_err(QueryExecutionFail::CanonicalHistory)?;
        if journal_hash != expected_iroha {
            return Err(invalid(format!(
                "native execution parent contradicts State hash at {source_height}"
            )));
        }
        work.block()?;
        // A checkpoint can omit newer ancestry, but it never replaces the target's
        // own frame or certificate. Preserve that distinction on the original refusal.
        let source_refusal = |error| match error {
            ReadError::Execution(ExecutionAttemptError::Deferred(original)) => {
                ReadError::Execution(ExecutionAttemptError::Deferred(
                    if source_height == target {
                        original.at_history_target()
                    } else {
                        original.at_history_ancestry()
                    },
                ))
            }
            rejected => rejected,
        };
        let mut frame = FrameWindows::open(history, index, source_height, journal_hash, work)
            .map_err(source_refusal)?;
        let layout = frame.layout().map_err(source_refusal)?;
        let header = frame.header(&layout).map_err(source_refusal)?;
        let certificate = frame.certificate(&layout).map_err(source_refusal)?;
        let (core, core_hash) = core_header(&certificate, source_height).map_err(source_refusal)?;
        let result = crate::sumeragi::commitment::result_of_preimage(certificate.result_preimage())
            .ok_or_else(|| {
                chain_error(&ChainReadError::ResultMismatch {
                    height: source_height,
                })
            })?;
        if core_hash != expected_core || result != expected_result {
            return Err(invalid(format!(
                "native header or R differs from authenticated execution ancestry at {source_height}"
            )));
        }
        checkpoints.record(
            source_height,
            HistoryCheckpoint {
                iroha_hash: journal_hash,
                core_hash: expected_core,
                result: expected_result,
            },
        );
        if source_height == target {
            let found = kernel(Target {
                frame: &mut frame,
                layout: &layout,
                header: &header,
                certificate: &certificate,
                scope,
            })
            .map_err(source_refusal)?;
            return Ok((header, found));
        }
        expected_core = core.parent_hash;
        expected_result = core.parent_result;
        expected_iroha = header
            .prev_block_hash()
            .ok_or_else(|| invalid("native successor omits Iroha parent hash"))?;
    }
    Err(invalid(
        "requested execution lies beyond the original native tip",
    ))
}

/// The authenticated Network inputs of one target and what commits its outputs.
struct TargetInputs {
    hashes: Vec<HashOf<TransactionEntrypoint>>,
    entrypoints: Span,
    outputs: Option<MerkleTreeCommitment<ExecutionOutputV1>>,
}

impl Target<'_, '_> {
    /// The certified result of the target and the input hashes it commits.
    fn inputs(&mut self) -> Result<TargetInputs, ReadError> {
        let height = self.frame.height;
        let certified = CertifiedResultV1::decode_with_validation(
            self.certificate.result_preimage(),
            self.scope.into(),
            &mut EpochValidationScope::new(),
        )
        .map_err(|error| certified_result_error(height, error))?;
        let timestamp_ms = u64::try_from(self.header.creation_time().as_millis())
            .map_err(|_| invalid("block time exceeds u64 milliseconds"))?;
        certified
            .check_block(height, timestamp_ms)
            .map_err(|error| certified_result_error(height, error))?;
        let execution = &certified.commitment().execution;
        if certified.commitment().height != height {
            return Err(chain_error(&ChainReadError::ExecutionMismatch { height }));
        }
        execution.validate().map_err(|error| {
            chain_error(&ChainReadError::Malformed {
                height,
                reason: error.to_string(),
            })
        })?;
        // `read_target` bound this exact preimage to authenticated R and the State journal.
        // Counts in that validated commitment, unlike raw sequence prefixes, establish the
        // minimum target work even before its necessarily over-budget rows can be inspected.
        self.frame.work.certified_target_rows(
            execution
                .transaction_input_commitment
                .map_or(0, |value| value.leaf_count().get()),
            execution
                .transaction_output_commitment
                .map_or(0, |value| value.leaf_count().get()),
        )?;
        let payload = self
            .frame
            .exact_fields::<{ PayloadField::ExecutionContext as usize + 1 }>(self.layout.payload)?;
        Ok(TargetInputs {
            hashes: self.frame.input_hashes(
                &payload,
                self.header,
                execution.transaction_input_commitment,
            )?,
            entrypoints: payload[PayloadField::ExternalEntrypoints as usize],
            outputs: execution.transaction_output_commitment,
        })
    }

    /// The results of every Network input with the committed `identity`, in input order.
    fn outcome(
        mut self,
        identity: &HashOf<TransactionEntrypoint>,
    ) -> Result<Vec<Result<(), ProfiledTransactionRejection>>, ReadError> {
        let inputs = self.inputs()?;
        let mut matches = direct_inputs(&inputs.hashes, identity)?;
        self.frame
            .reveal_aliases(inputs.entrypoints, &inputs.hashes, identity, &mut matches)?;
        if matches.is_empty() {
            return Err(invalid(
                "committed Network identity has no authenticated outcome",
            ));
        }
        self.frame.matched_outputs(
            self.layout,
            inputs.hashes.len(),
            &matches,
            inputs.outputs,
            matched_network_result,
        )
    }

    /// The external transaction `identity` and its complete output, if this block holds
    /// exactly one. The input list is authenticated, so `None` is as reliable as a match.
    fn external_execution(
        mut self,
        identity: &HashOf<TransactionEntrypoint>,
    ) -> Result<Option<(SignedTransaction, ExecutionOutputV1)>, ReadError> {
        let inputs = self.inputs()?;
        let matches = direct_inputs(&inputs.hashes, identity)?;
        let (Some(index), 1) = (matches.first(), matches.len()) else {
            return Ok(None);
        };
        let index = usize::try_from(*index).map_err(|_| invalid("Network index overflows"))?;
        let Some(transaction) =
            self.frame
                .external_transaction(inputs.entrypoints, &inputs.hashes, index)?
        else {
            return Ok(None);
        };
        let output = self
            .frame
            .matched_outputs(
                self.layout,
                inputs.hashes.len(),
                &matches,
                inputs.outputs,
                matched_network_output,
            )?
            .pop()
            .ok_or_else(|| invalid("a matched Network input has no execution output"))?;
        Ok(Some((transaction, output)))
    }
}

/// Indices of the Network inputs whose own committed hash is `identity`.
fn direct_inputs(
    inputs: &[HashOf<TransactionEntrypoint>],
    identity: &HashOf<TransactionEntrypoint>,
) -> Result<BTreeSet<u32>, ReadError> {
    inputs
        .iter()
        .enumerate()
        .filter(|(_, hash)| *hash == identity)
        .map(|(index, _)| u32::try_from(index).map_err(|_| invalid("Network index overflows")))
        .collect()
}

/// Decoded original header DATA retaining its caller's exact graph reservation.
pub(crate) struct OriginalConsensusHeaderData {
    // Drop every decoded field before refunding the caller's original pool.
    header: iroha_sumeragi::message::BlockHeader,
    _charge: iroha_allocation::AllocationReservation,
}

impl OriginalConsensusHeaderData {
    /// Borrow original DATA without transferring its resource custody or granting authority.
    pub(crate) fn header(&self) -> &iroha_sumeragi::message::BlockHeader {
        &self.header
    }
}

impl CanonicalHistorySource<'_> {
    /// Select original consensus-header DATA from one State-pinned durable successor.
    ///
    /// This shares the canonical outcome reader's exact windows, layout checks and
    /// journal-bound Iroha header. Only the native header is decoded: skipped transaction,
    /// output, QC and availability bytes confer no authority. The caller must authenticate
    /// every returned value through an independently committed relation before using it.
    /// SCCP does so by checking all 4,096 parent links against its retained chunk root.
    /// Physical windows use `pool`; the caller's cumulative decoder scope remains installed
    /// across every successor and is never replaced or replenished here.
    ///
    /// # Errors
    /// Refuses genesis, out-of-view or unavailable original slots, malformed canonical
    /// layouts, a changed journal/header relation, and original resource refusal.
    pub(crate) fn original_consensus_header(
        &self,
        height: NonZeroUsize,
        pool: &iroha_allocation::AllocationBudget,
    ) -> Result<OriginalConsensusHeaderData, ReadError> {
        use iroha_data_model::sumeragi_finality::{
            MAX_COMMIT_CERTIFICATE_BYTES_V1, MAX_FINALITY_BLOCK_BYTES,
        };
        if height == NonZeroUsize::MIN {
            return Err(invalid("a genesis block has no original consensus header"));
        }
        let expected = self
            .expected_hash(height)
            .map_err(QueryExecutionFail::CanonicalHistory)?;
        let source_height =
            u64::try_from(height.get()).map_err(|_| QueryExecutionFail::GasBudgetExceeded)?;
        let mut work = SourceWork {
            blocks: 0,
            bytes: 0,
            max_blocks: 1,
            // Two bounded header components and their finite record prefixes.
            max_bytes: (2 * MAX_COMMIT_CERTIFICATE_BYTES_V1) as u64,
        };
        work.block()?;
        let source = FrameWindows::open_source(self, height, source_height, expected)?;
        if source.wire_len() > MAX_FINALITY_BLOCK_BYTES as u64 {
            return Err(invalid("original successor frame exceeds its finite bound"));
        }
        let reserve = |bytes| {
            pool.try_reserve_bytes(bytes).map_err(|original| {
                ReadError::Execution(ExecutionAttemptError::Deferred(original.into()))
            })
        };
        // All thirteen ranges belong to the same successor. Prepay the first
        // window and keep one journal fence around the exact remaining probes.
        // Decode the native header only after Kura confirms the final slot image.
        let head = FrameWindows::head_span(source.wire_len())?;
        work.bytes(head.len)?;
        let head_len =
            usize::try_from(head.len).map_err(|_| QueryExecutionFail::GasBudgetExceeded)?;
        let (encoded, _encoded_charge, encoded_limits) = source
            .with_windows(
                source.wire_len(),
                head.offset,
                head_len,
                pool,
                |windows, head| {
                    let mut frame = FrameWindows {
                        source: WindowSource::Fenced(windows),
                        height: source_height,
                        expected,
                        pool,
                        work: &mut work,
                    };
                    let layout = frame.layout_with_head(head)?;
                    let [iroha_header] = frame.fields::<1>(layout.payload)?;
                    let iroha_header_len = usize::try_from(iroha_header.len)
                        .map_err(|_| QueryExecutionFail::GasBudgetExceeded)?;
                    let iroha_header_limits = norito::canonical_decode_limits(iroha_header_len);
                    let header_charge = reserve(iroha_header_limits.max_total_allocated_bytes())?;
                    let original_header = FrameWindows::decode_bounded(
                        frame.read(iroha_header)?,
                        iroha_header_limits,
                    )?;
                    frame.authenticate_header(original_header)?;
                    drop(header_charge);
                    let certificate = frame.option(layout.certificate)?.ok_or_else(|| {
                        chain_error(&ChainReadError::MissingCertificate {
                            height: source_height,
                        })
                    })?;
                    let fields = frame.exact_fields::<4>(certificate)?;
                    if fields[0].len > MAX_COMMIT_CERTIFICATE_BYTES_V1 as u64 {
                        return Err(invalid(
                            "original consensus header exceeds its finite bound",
                        ));
                    }
                    let encoded_len = usize::try_from(fields[0].len)
                        .map_err(|_| QueryExecutionFail::GasBudgetExceeded)?;
                    let encoded_limits = norito::canonical_decode_limits(encoded_len);

                    let encoded_charge = reserve(encoded_limits.max_total_allocated_bytes())?;
                    Ok((frame.read(fields[0])?, encoded_charge, encoded_limits))
                },
            )
            .map_err(|error| storage_error(source_height, expected, error))?
            .ok_or_else(|| missing(source_height, expected))??;
        let bytes: Vec<u8> = FrameWindows::decode_bounded(encoded, encoded_limits)?;
        let limits = norito::canonical_decode_limits(bytes.len());
        let charge = reserve(limits.max_total_allocated_bytes())?;
        let header = norito::core::classify_decode_attempt(|| {
            norito::decode_canonical_with_limits(&bytes, limits)
        })
        .map_err(decode_error)?;
        Ok(OriginalConsensusHeaderData {
            header,
            _charge: charge,
        })
    }
}

impl crate::state::State {
    /// Authenticate the committed outcome of the exact Network transaction `identity` at
    /// `height` for an off-chain reader, reading only bounded windows of the block's frame.
    ///
    /// `identity` is a committed membership identity: a Network input hash or the signed alias
    /// of a sealed reveal. A successful read establishes at least one authenticated match;
    /// this reader cannot establish absence and refuses an unresolved identity. The capture
    /// and recheck of the State hash journal and native tip are those of
    /// [`Self::read_executed_carrier_from_checkpoints`]; the walk starts at a verified
    /// checkpoint at or above `height`, so its source work depends on node-local checkpoints and
    /// on-chain readers must not use it. `max_work` bounds walked frames plus the larger of
    /// the target's Network input count and all typed outputs (Network, Pipeline and Time),
    /// with at least one row. Authenticated target counts that cannot fit even one target
    /// frame are a permanent work refusal; cumulative ancestry work remains a query-budget
    /// rejection because closer checkpoints may shorten a retry. `max_bytes` bounds all
    /// window bytes. Genesis outcomes require
    /// their actual H2 successor and are read by the full-prefix reader instead.
    ///
    /// # Errors
    /// Rejects an unresolved identity, absent or replaced history, a substituted or malformed
    /// authenticated value, exceeded `max_work` or `max_bytes`, and genesis. A window or decoded
    /// piece the caller's read budget cannot hold is a local refusal that keeps its original
    /// allocation cause.
    pub fn read_committed_network_outcome(
        &self,
        height: NonZeroUsize,
        identity: &HashOf<TransactionEntrypoint>,
        max_work: u64,
        max_bytes: u64,
        read_budget: &CanonicalHistoryReadBudget,
    ) -> Result<CommittedNetworkOutcome, ReadError> {
        let (header, results) =
            self.read_committed_target(height, max_work, max_bytes, read_budget, |target| {
                target.outcome(identity)
            })?;
        Ok(CommittedNetworkOutcome { header, results })
    }

    /// Authenticate the external transaction `hash` in the block at `height` together with its
    /// complete execution output, for an off-chain reader.
    ///
    /// Reads bounded windows like [`Self::read_committed_network_outcome`], under the same
    /// limits and refusals. Only this one transaction and its output are decoded, so no other
    /// transaction can make the read refuse. `None` means that the block holds no external
    /// transaction with this hash, or more than one. A sealed reveal is not an external
    /// transaction. The transaction's signature is not covered by the hash and is returned as
    /// this node stored it.
    ///
    /// # Errors
    /// Those of [`Self::read_committed_network_outcome`], except for an unresolved identity.
    pub fn read_committed_external_execution(
        &self,
        height: NonZeroUsize,
        hash: HashOf<SignedTransaction>,
        max_work: u64,
        max_bytes: u64,
        read_budget: &CanonicalHistoryReadBudget,
    ) -> Result<Option<CommittedExternalExecution>, ReadError> {
        let identity = crate::tx::external_entrypoint_hash_from_signed_hash(hash);
        let (header, found) =
            self.read_committed_target(height, max_work, max_bytes, read_budget, |target| {
                target.external_execution(&identity)
            })?;
        Ok(
            found.map(|(transaction, output)| CommittedExternalExecution {
                header,
                transaction,
                output,
            }),
        )
    }

    /// Capture one State cut, read its block at `height` with `kernel` and recheck the cut.
    fn read_committed_target<R>(
        &self,
        height: NonZeroUsize,
        max_work: u64,
        max_bytes: u64,
        read_budget: &CanonicalHistoryReadBudget,
        kernel: impl FnOnce(Target<'_, '_>) -> Result<R, ReadError>,
    ) -> Result<(BlockHeader, R), ReadError> {
        if max_work == 0 || max_bytes == 0 {
            return Err(QueryExecutionFail::GasBudgetExceeded.into());
        }
        if height == NonZeroUsize::MIN {
            return Err(invalid(
                "a genesis outcome requires its actual height-two successor",
            ));
        }
        let (hashes, tip) = loop {
            let before = self.state_view_generation();
            if !before.is_multiple_of(2) {
                std::thread::yield_now();
                continue;
            }
            let hashes = self.block_hashes.view();
            let tip = *self.native_execution_tip.view().get();
            if crate::state::is_stable_state_view_generation(before, self.state_view_generation()) {
                break (hashes, tip);
            }
            drop(hashes);
            std::thread::yield_now();
        };
        let expected = hashes.get(height.get() - 1).copied();
        let history =
            CanonicalHistorySource::new(&self.kura, &hashes, tip, read_budget.frames().clone());
        let mut work = SourceWork {
            blocks: 0,
            bytes: 0,
            max_blocks: max_work,
            max_bytes,
        };
        let outcome = read_budget.with(|| read_target(&history, height, &mut work, kernel));
        // A permanent refusal describes this exact canonical target, just like a positive
        // outcome. Recheck its identity before exporting that classification; retain every
        // pre-existing execution refusal and its original owner unchanged.
        if matches!(
            &outcome,
            Ok(_) | Err(ReadError::TargetWorkBudgetExceeded { .. })
        ) && self.block_hashes.view().get(height.get() - 1).copied() != expected
        {
            return Err(QueryExecutionFail::Conversion(
                "canonical carrier changed during finalized read".into(),
            )
            .into());
        }
        outcome
    }
}

#[cfg(test)]
#[path = "committed_outcome_tests.rs"]
mod tests;
