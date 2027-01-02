//! Solana block format under Alpenglow: shreds, block ids, entry batches and transactions
//! (`specs/sccp_solana.md` §5).
//!
//! A block is a sequence of data shreds in forward-error-correction (FEC) sets of 32. The root
//! of a set covers its 32 data shreds and 32 coding shreds. The **block id**, which validators
//! sign, is the root over all set roots and one last leaf that names the parent block. Every
//! function here reads bytes that such a root authenticates.
//!
//! All parsers refuse any encoding they do not know. Guessing the length of an unknown one would
//! let a sender place forged transaction bytes inside instruction data.

use curve25519_dalek::edwards::CompressedEdwardsY;
use sha2::{Digest as _, Sha256};

/// Data shreds, and as many coding shreds, of one FEC set.
pub(crate) const SHREDS_PER_SET: u32 = 32;
/// Bytes of a Merkle sibling: nodes are joined by their first 20 bytes.
pub(crate) const SIBLING_BYTES: usize = 20;
/// Depth of a FEC set's tree over 64 shreds.
const SET_DEPTH: usize = 6;
/// Bytes of a shred before its header fields: the leader's signature.
const SIGNATURE_BYTES: usize = 64;
/// Bytes of a data shred that its Merkle leaf covers: everything after the signature except the
/// Merkle proof.
pub(crate) const SIGNED_BYTES: usize = 1_203 - SIGNATURE_BYTES - SET_DEPTH * SIBLING_BYTES;
/// The same for a shred of the last set, which ends with a second signature.
pub(crate) const RESIGNED_BYTES: usize = SIGNED_BYTES - 64;
/// Offset of the data in the covered bytes.
const DATA_START: usize = 88 - SIGNATURE_BYTES;
/// The previous set's root, after the data.
const CHAINED_ROOT_BYTES: usize = 32;
/// Shred variants (chained data shred, proof of 6 siblings), without and with a second signature.
const VARIANT: u8 = 0x96;
const VARIANT_RESIGNED: u8 = 0xb6;
const DATA_COMPLETE: u8 = 0x40;

/// `AdvanceNonceAccount` instruction data.
const ADVANCE_NONCE: [u8; 4] = [4, 0, 0, 0];
/// Address of the system program.
const SYSTEM_PROGRAM: [u8; 32] = [0; 32];
/// Most signatures that a transaction can hold.
const MAX_SIGNATURES: u8 = 12;
/// First byte of a version-1 transaction. Older formats start with their number of signatures.
const VERSION_1: u8 = 0x81;
/// Settings that a version-1 transaction can carry, by the bits of its mask, and their bytes. The
/// first takes two bits, which are both set or both clear.
const VERSION_1_SETTINGS: [(u32, usize); 4] = [(0b11, 8), (0b100, 4), (0b1000, 4), (0b1_0000, 4)];

pub(crate) fn sha256(parts: &[&[u8]]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    for part in parts {
        hasher.update(part);
    }
    hasher.finalize().into()
}

pub(crate) fn join(left: &[u8; 32], right: &[u8; 32]) -> [u8; 32] {
    join_siblings(&left[..SIBLING_BYTES], &right[..SIBLING_BYTES])
}

fn join_siblings(left: &[u8], right: &[u8]) -> [u8; 32] {
    sha256(&[b"\x01SOLANA_MERKLE_SHREDS_NODE", left, right])
}

/// Root of a tree of exactly `depth` levels over `leaf` at `index`.
///
/// The depth is the caller's: set roots and block-id nodes share one hash format, so a shorter or
/// longer path could present a node of one tree as a leaf of the other.
fn root_at(leaf: [u8; 32], index: u32, depth: usize, siblings: &[u8]) -> Option<[u8; 32]> {
    if siblings.len() != depth.checked_mul(SIBLING_BYTES)? {
        return None;
    }
    let mut index = index;
    let mut node = leaf;
    for sibling in siblings.chunks_exact(SIBLING_BYTES) {
        node = if index & 1 == 0 {
            join_siblings(&node[..SIBLING_BYTES], sibling)
        } else {
            join_siblings(sibling, &node[..SIBLING_BYTES])
        };
        index >>= 1;
    }
    (index == 0).then_some(node)
}

/// Levels above the leaves of a tree with `leaves` leaves; an odd node is joined with itself.
pub(crate) const fn tree_depth(leaves: u32) -> usize {
    (u32::BITS - leaves.saturating_sub(1).leading_zeros()) as usize
}

/// The last leaf of a block id: the parent block and the number of FEC sets.
pub(crate) fn parent_leaf(parent_slot: u64, parent_id: &[u8; 32], set_count: u32) -> [u8; 32] {
    sha256(&[
        &parent_slot.to_le_bytes(),
        parent_id,
        &set_count.to_le_bytes(),
    ])
}

/// Whether `siblings` open the last leaf of `block_id` as this parent and number of sets.
pub(crate) fn opens_parent(
    block_id: &[u8; 32],
    parent_slot: u64,
    parent_id: &[u8; 32],
    set_count: u32,
    siblings: &[u8],
) -> bool {
    let Some(leaves) = set_count.checked_add(1) else {
        return false;
    };
    set_count != 0
        && root_at(
            parent_leaf(parent_slot, parent_id, set_count),
            set_count,
            tree_depth(leaves),
            siblings,
        ) == Some(*block_id)
}

/// Whether `siblings` open FEC set number `set` of `block_id` as `root`.
pub(crate) fn opens_set(
    block_id: &[u8; 32],
    set_count: u32,
    set: u32,
    root: [u8; 32],
    siblings: &[u8],
) -> bool {
    let Some(leaves) = set_count.checked_add(1) else {
        return false;
    };
    set < set_count && root_at(root, set, tree_depth(leaves), siblings) == Some(*block_id)
}

/// The fields of a data shred, read from the bytes that its Merkle leaf covers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DataShred<'a> {
    pub(crate) slot: u64,
    /// Position in the block.
    pub(crate) index: u32,
    pub(crate) shred_version: u16,
    /// Whether the shred ends a component.
    pub(crate) completes: bool,
    pub(crate) data: &'a [u8],
}

impl<'a> DataShred<'a> {
    /// Read a chained data shred of a 32:32 set; any other kind is refused.
    pub(crate) fn parse(signed: &'a [u8]) -> Option<Self> {
        let variant = *signed.first()?;
        let expected = match variant {
            VARIANT => SIGNED_BYTES,
            VARIANT_RESIGNED => RESIGNED_BYTES,
            _ => return None,
        };
        if signed.len() != expected {
            return None;
        }
        let index = u32::from_le_bytes(signed.get(9..13)?.try_into().ok()?);
        let first = u32::from_le_bytes(signed.get(15..19)?.try_into().ok()?);
        if first % SHREDS_PER_SET != 0
            || index
                .checked_sub(first)
                .is_none_or(|at| at >= SHREDS_PER_SET)
        {
            return None;
        }
        let flags = *signed.get(21)?;
        let end = usize::from(u16::from_le_bytes(signed.get(22..24)?.try_into().ok()?))
            .checked_sub(SIGNATURE_BYTES)?;
        if end > expected - CHAINED_ROOT_BYTES {
            return None;
        }
        Some(Self {
            slot: u64::from_le_bytes(signed.get(1..9)?.try_into().ok()?),
            index,
            shred_version: u16::from_le_bytes(signed.get(13..15)?.try_into().ok()?),
            completes: flags & DATA_COMPLETE != 0,
            data: signed.get(DATA_START..end)?,
        })
    }

    /// Number of the shred's FEC set in the block.
    pub(crate) const fn set(&self) -> u32 {
        self.index / SHREDS_PER_SET
    }
}

/// Merkle leaf of a shred.
pub(crate) fn shred_leaf(signed: &[u8]) -> [u8; 32] {
    sha256(&[b"\x00SOLANA_MERKLE_SHREDS_LEAF", signed])
}

/// Root of the FEC set that holds the data shred `leaf` at `index` of the block.
pub(crate) fn set_root(leaf: [u8; 32], index: u32, siblings: &[u8]) -> Option<[u8; 32]> {
    root_at(leaf, index % SHREDS_PER_SET, SET_DEPTH, siblings)
}

/// Root of a FEC set from the leaves of all its data shreds and the node over its coding shreds.
pub(crate) fn set_root_of(
    leaves: [[u8; 32]; SHREDS_PER_SET as usize],
    coding: &[u8],
) -> Option<[u8; 32]> {
    if coding.len() != SIBLING_BYTES {
        return None;
    }
    let mut nodes = leaves;
    let mut width = nodes.len();
    while width > 1 {
        for at in 0..width / 2 {
            nodes[at] = join(&nodes[2 * at], &nodes[2 * at + 1]);
        }
        width /= 2;
    }
    Some(join_siblings(&nodes[0][..SIBLING_BYTES], coding))
}

/// A cursor over the little-endian fields of authenticated bytes.
#[derive(Clone, Copy)]
pub(crate) struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    pub(crate) const fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, at: 0 }
    }

    pub(crate) fn take(&mut self, count: usize) -> Option<&'a [u8]> {
        let end = self.at.checked_add(count)?;
        let taken = self.bytes.get(self.at..end)?;
        self.at = end;
        Some(taken)
    }

    pub(crate) fn array<const N: usize>(&mut self) -> Option<[u8; N]> {
        self.take(N)?.try_into().ok()
    }

    pub(crate) fn u8(&mut self) -> Option<u8> {
        Some(self.array::<1>()?[0])
    }

    pub(crate) fn u16(&mut self) -> Option<u16> {
        self.array().map(u16::from_le_bytes)
    }

    pub(crate) fn u64(&mut self) -> Option<u64> {
        self.array().map(u64::from_le_bytes)
    }

    /// Solana's `compact-u16` in its shortest form of one or two bytes. Three bytes would mean
    /// more items than a transaction can hold.
    fn compact(&mut self) -> Option<usize> {
        let low = usize::from(self.u8()?);
        if low < 0x80 {
            return Some(low);
        }
        let high = usize::from(self.u8()?);
        (1..0x80)
            .contains(&high)
            .then_some((low & 0x7f) | (high << 7))
    }
}

/// The fields of a block marker: a component that holds no entries. `component` starts with it.
///
/// `read` gets the body of a marker of this kind and version 1; any other component is refused.
fn marker<'a, T>(
    component: &'a [u8],
    kind: u8,
    read: impl FnOnce(&mut Reader<'a>) -> Option<T>,
) -> Option<T> {
    let mut reader = Reader::new(component);
    // An entry count of zero, then the marker version.
    if reader.u64()? != 0 || reader.u16()? != 1 || reader.u8()? != kind {
        return None;
    }
    let length = usize::from(reader.u16()?);
    let body = reader.at;
    if reader.u8()? != 1 {
        return None;
    }
    let value = read(&mut reader)?;
    (reader.at - body <= length).then_some(value)
}

fn read_parent(reader: &mut Reader<'_>) -> Option<(u64, [u8; 32])> {
    Some((reader.u64()?, reader.array()?))
}

/// Slot and block id of the parent on which a block is built, from its first component.
pub(crate) fn header_parent(component: &[u8]) -> Option<(u64, [u8; 32])> {
    marker(component, 1, read_parent)
}

/// The parent with which a leader replaced the header's. Transactions before this component were
/// never executed.
pub(crate) fn replacement_parent(component: &[u8]) -> Option<(u64, [u8; 32])> {
    marker(component, 2, read_parent)
}

/// The leader's clock in nanoseconds from the footer, the last marker of a block.
pub(crate) fn footer_time(component: &[u8]) -> Option<u64> {
    marker(component, 0, |reader| {
        let _bank_hash = reader.take(32)?;
        reader.u64()
    })
}

/// The parts of a transaction that show how a block could include it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Transaction<'a> {
    signers: usize,
    readonly_signers: usize,
    readonly_others: usize,
    keys: &'a [u8],
    blockhash: [u8; 32],
    /// Program index, account indexes and data of the first instruction.
    first: Option<(u8, &'a [u8], &'a [u8])>,
}

/// Step over a version-1 transaction, whose first byte is read. It may spend a nonce too, but no
/// proof uses one.
fn skip_version_1(reader: &mut Reader<'_>) -> Option<()> {
    let signatures = usize::from(reader.u8()?);
    if signatures > usize::from(MAX_SIGNATURES) {
        return None;
    }
    let _readonly = reader.take(2)?;
    let mut mask = u32::from_le_bytes(reader.array()?);
    let _blockhash = reader.take(32)?;
    let instructions = usize::from(reader.u8()?);
    let addresses = usize::from(reader.u8()?);
    reader.take(32 * addresses)?;
    for (bits, size) in VERSION_1_SETTINGS {
        if mask & bits == bits {
            reader.take(size)?;
            mask &= !bits;
        }
    }
    if mask != 0 {
        return None;
    }
    // Program index, number of accounts and length of the data of each instruction, then the
    // accounts and data.
    let mut length = 0;
    for _ in 0..instructions {
        reader.take(1)?;
        length += usize::from(reader.u8()?) + usize::from(reader.u16()?);
    }
    reader.take(length)?;
    reader.take(64 * signatures)?;
    Some(())
}

impl<'a> Transaction<'a> {
    /// Read a legacy or version-0 transaction, or `None` inside for one of version 1.
    fn read_any(reader: &mut Reader<'a>) -> Option<Option<Self>> {
        let mut ahead = *reader;
        if ahead.u8()? != VERSION_1 {
            return Self::read(reader).map(Some);
        }
        skip_version_1(&mut ahead)?;
        *reader = ahead;
        Some(None)
    }

    /// Read a legacy or version-0 transaction.
    fn read(reader: &mut Reader<'a>) -> Option<Self> {
        let signatures = reader.u8()?;
        if signatures == 0 || signatures > MAX_SIGNATURES {
            return None;
        }
        reader.take(64 * usize::from(signatures))?;
        let prefix = reader.u8()?;
        let (versioned, signers) = match prefix {
            0x80 => (true, reader.u8()?),
            0x81.. => return None,
            signers => (false, signers),
        };
        let readonly_signers = usize::from(reader.u8()?);
        let readonly_others = usize::from(reader.u8()?);
        let key_count = reader.compact()?;
        let keys = reader.take(32 * key_count)?;
        let signers = usize::from(signers);
        if signers != usize::from(signatures)
            || readonly_signers >= signers
            || signers + readonly_others > key_count
        {
            return None;
        }
        let blockhash = reader.array()?;
        let mut first = None;
        for index in 0..reader.compact()? {
            let program = reader.u8()?;
            let count = reader.compact()?;
            let accounts = reader.take(count)?;
            let count = reader.compact()?;
            let data = reader.take(count)?;
            if index == 0 {
                first = Some((program, accounts, data));
            }
        }
        if versioned {
            for _ in 0..reader.compact()? {
                reader.take(32)?;
                for _ in 0..2 {
                    let count = reader.compact()?;
                    reader.take(count)?;
                }
            }
        }
        Some(Self {
            signers,
            readonly_signers,
            readonly_others,
            keys,
            blockhash,
            first,
        })
    }

    fn key(&self, index: u8) -> Option<&'a [u8]> {
        self.keys.chunks_exact(32).nth(usize::from(index))
    }

    fn is_writable(&self, index: u8) -> bool {
        let index = usize::from(index);
        if index < self.signers {
            index < self.signers - self.readonly_signers
        } else {
            index < self.keys.len() / 32 - self.readonly_others
        }
    }

    /// The nonce account that the transaction advances first, and the value it spends.
    ///
    /// A block can include such a transaction, successful or not, only if the account is an
    /// initialized nonce account with this value, or if the value is a recent blockhash.
    pub(crate) fn spent_nonce(&self) -> Option<(&'a [u8], [u8; 32])> {
        let (program, accounts, data) = self.first?;
        let account = *accounts.first()?;
        (self.key(program)? == SYSTEM_PROGRAM && data == ADVANCE_NONCE && self.is_writable(account))
            .then_some((self.key(account)?, self.blockhash))
    }
}

/// The nonce that Solana derives from a blockhash. No blockhash can equal it.
pub(crate) fn nonce_of(blockhash: &[u8; 32]) -> [u8; 32] {
    sha256(&[b"DURABLE_NONCE", blockhash])
}

/// A transaction and its position in an entry batch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Positioned<'a> {
    pub(crate) entry: u32,
    /// Position in the entry.
    pub(crate) index: u32,
    /// Bytes of the batch up to the end of the transaction.
    pub(crate) end: usize,
    /// `None` for a transaction of version 1.
    pub(crate) transaction: Option<Transaction<'a>>,
}

/// The transactions of an entry batch, from its first one up to its end or to the first bytes of
/// an unknown format.
///
/// Every transaction is found by parsing all bytes before it. A batch's bytes may end after the
/// last entry with others, which validators ignore, too.
pub(crate) fn transactions(batch: &[u8]) -> impl Iterator<Item = Positioned<'_>> {
    let mut reader = Reader::new(batch);
    let entries = reader.u64().unwrap_or(0);
    let mut entry = 0_u32;
    // Transactions of the current entry: the next one and their number.
    let mut current: Option<(u32, u64)> = None;
    let mut next = move || loop {
        if let Some((index, count)) = current
            && u64::from(index) < count
        {
            let transaction = Transaction::read_any(&mut reader)?;
            current = Some((index.checked_add(1)?, count));
            return Some(Positioned {
                entry,
                index,
                end: reader.at,
                transaction,
            });
        }
        if current.is_some() {
            entry = entry.checked_add(1)?;
        }
        if u64::from(entry) >= entries {
            return None;
        }
        let _hashes = reader.u64()?;
        let _hash = reader.take(32)?;
        current = Some((0, reader.u64()?));
    };
    let mut ended = false;
    core::iter::from_fn(move || {
        if ended {
            return None;
        }
        let found = next();
        ended = found.is_none();
        found
    })
}

/// Transaction `index` of entry `entry` of an entry batch.
pub(crate) fn transaction_at(batch: &[u8], entry: u32, index: u32) -> Option<Transaction<'_>> {
    transactions(batch)
        .take_while(|found| (found.entry, found.index) <= (entry, index))
        .find(|found| (found.entry, found.index) == (entry, index))?
        .transaction
}

/// The address that `program` derives from `seeds` and `bump`.
pub(crate) fn program_address(seeds: &[&[u8]], bump: u8, program: &[u8; 32]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    for seed in seeds {
        hasher.update(seed);
    }
    hasher.update([bump]);
    hasher.update(program);
    hasher.update(b"ProgramDerivedAddress");
    hasher.finalize().into()
}

/// The address and bump that `Pubkey::find_program_address` returns: the first address, from
/// bump 255 down, that is no point of the Ed25519 curve.
pub(crate) fn find_program_address(seeds: &[&[u8]], program: &[u8; 32]) -> Option<([u8; 32], u8)> {
    (0..=u8::MAX)
        .rev()
        .map(|bump| (program_address(seeds, bump, program), bump))
        .find(|(address, _)| CompressedEdwardsY(*address).decompress().is_none())
}

#[cfg(test)]
mod tests;
