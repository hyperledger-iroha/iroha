//! The contract-visible encodings of `specs/sccp.md` §3 that a Solana destination reads.

use crate::{
    constants::SOLANA_MAINNET_GENESIS,
    sys::{keccak256, sha256},
    Error,
};

/// Bytes of a finality header `X` (§3.6).
pub const HEADER_LEN: usize = 221;
/// Bytes of `QC_FIXED` (§3.7).
pub const QC_LEN: usize = 116;
/// Longest validity a rotation may grant.
pub const MAX_VALIDITY_MS: u64 = 2_592_000_000;
/// Longest fast pause a control may set.
pub const MAX_FAST_PAUSE_MS: u64 = 2_592_000_000;
/// Slack on the first trust deadline of a deployment.
pub const MAX_INIT_SLACK_MS: u64 = 3_600_000;
/// Most messages of one Taira block.
pub const MAX_BLOCK_LEAVES: u32 = 512;
/// Longest Taira account in a payload.
pub const MAX_TAIRA_ACCOUNT_LEN: usize = 1024;

/// Profile tag of Taira.
const TAIRA_TAG: u8 = 0x40;
/// Profile tag of `solana-mainnet`.
const SOLANA_TAG: u8 = 0x47;
/// SCCP domain of `solana-mainnet`.
const SOLANA_DOMAIN: u32 = 8;
const ROUTE_ID: &[u8] = b"taira_sol_xor";
const ASSET_ID: &[u8] = b"xor";
const CODEC_TEXT: u8 = 1;
const CODEC_TAIRA: u8 = 3;
const CODEC_SOLANA: u8 = 8;

/// Reads big-endian fields and fails with one error for anything malformed.
#[derive(Clone, Copy)]
pub struct Reader<'a> {
    rest: &'a [u8],
    error: Error,
}

impl<'a> Reader<'a> {
    /// A reader over `bytes` whose failures are `error`.
    #[must_use]
    pub const fn new(bytes: &'a [u8], error: Error) -> Self {
        Self { rest: bytes, error }
    }

    /// The next `len` bytes.
    ///
    /// # Errors
    ///
    /// The reader's error if fewer remain.
    pub fn take(&mut self, len: usize) -> Result<&'a [u8], Error> {
        if len > self.rest.len() {
            return Err(self.error);
        }
        let (taken, rest) = self.rest.split_at(len);
        self.rest = rest;
        Ok(taken)
    }

    /// The next `N` bytes as an array.
    ///
    /// # Errors
    ///
    /// As [`Self::take`].
    pub fn array<const N: usize>(&mut self) -> Result<&'a [u8; N], Error> {
        let error = self.error;
        self.take(N)?.try_into().map_err(|_| error)
    }

    /// One byte.
    ///
    /// # Errors
    ///
    /// As [`Self::take`].
    pub fn u8(&mut self) -> Result<u8, Error> {
        Ok(self.array::<1>()?[0])
    }

    /// A `u16`.
    ///
    /// # Errors
    ///
    /// As [`Self::take`].
    pub fn u16(&mut self) -> Result<u16, Error> {
        Ok(u16::from_be_bytes(*self.array()?))
    }

    /// A `u32`.
    ///
    /// # Errors
    ///
    /// As [`Self::take`].
    pub fn u32(&mut self) -> Result<u32, Error> {
        Ok(u32::from_be_bytes(*self.array()?))
    }

    /// A `u64`.
    ///
    /// # Errors
    ///
    /// As [`Self::take`].
    pub fn u64(&mut self) -> Result<u64, Error> {
        Ok(u64::from_be_bytes(*self.array()?))
    }

    /// Every byte that is left.
    #[must_use]
    pub const fn rest(self) -> &'a [u8] {
        self.rest
    }

    /// Fails if any byte is left.
    ///
    /// # Errors
    ///
    /// The reader's error for trailing bytes.
    pub fn end(self) -> Result<(), Error> {
        if self.rest.is_empty() {
            Ok(())
        } else {
            Err(self.error)
        }
    }
}

/// An active finality header that satisfies X1–X7 (§3.6).
#[derive(Clone, Copy)]
pub struct Header<'a> {
    bytes: &'a [u8; HEADER_LEN],
}

impl<'a> Header<'a> {
    /// Checks the invariants of an active header.
    ///
    /// # Errors
    ///
    /// [`Error::BadHeader`] for the first one violated.
    pub fn parse(bytes: &'a [u8; HEADER_LEN]) -> Result<Self, Error> {
        let header = Self { bytes };
        let flags = bytes[64];
        let zero = |hash: &[u8; 32]| *hash == [0; 32];
        let rotation = if header.is_rotation() {
            !zero(header.next_committee_root())
                && (1..=MAX_VALIDITY_MS).contains(&header.validity_ms())
                && header.height() < u64::MAX
                && header.generation() < u64::MAX
        } else {
            zero(header.next_committee_root()) && header.validity_ms() == 0
        };
        let valid = bytes[..16] == *b"SCCP/FINALITY/V1"
            && flags & 0xfc == 0
            && flags & 1 == 1
            && header.generation() >= 1
            && !zero(header.committee_root())
            && (header.message_count() == 0) == zero(header.sccp_root())
            && header.message_count() <= MAX_BLOCK_LEAVES
            && (header.history_size() == 0) == zero(header.history_root())
            && header.history_size() <= 1 << 32
            && rotation
            && header.height() >= 1;
        if valid {
            Ok(header)
        } else {
            Err(Error::BadHeader)
        }
    }

    fn u64_at(&self, at: usize) -> u64 {
        let mut out = [0_u8; 8];
        out.copy_from_slice(&self.bytes[at..at + 8]);
        u64::from_be_bytes(out)
    }

    fn hash_at(&self, at: usize) -> &'a [u8; 32] {
        self.bytes[at..at + 32].try_into().expect("a 32-byte range")
    }

    /// The 221 bytes.
    #[must_use]
    pub const fn bytes(&self) -> &'a [u8; HEADER_LEN] {
        self.bytes
    }

    /// `checkpoint_id(X) = keccak256(X)`.
    #[must_use]
    pub fn id(&self) -> [u8; 32] {
        keccak256(&[self.bytes])
    }

    /// Taira's network id.
    #[must_use]
    pub fn network_id(&self) -> &'a [u8; 32] {
        self.hash_at(16)
    }

    /// Height of the certified block.
    #[must_use]
    pub fn height(&self) -> u64 {
        self.u64_at(48)
    }

    /// Certified time of the block.
    #[must_use]
    pub fn timestamp_ms(&self) -> u64 {
        self.u64_at(56)
    }

    /// Whether the block hands over to the next generation.
    #[must_use]
    pub const fn is_rotation(&self) -> bool {
        self.bytes[64] & 2 == 2
    }

    /// Messages of the block.
    #[must_use]
    pub fn message_count(&self) -> u32 {
        u32::from_be_bytes([
            self.bytes[65],
            self.bytes[66],
            self.bytes[67],
            self.bytes[68],
        ])
    }

    /// Root of the block's messages.
    #[must_use]
    pub fn sccp_root(&self) -> &'a [u8; 32] {
        self.hash_at(69)
    }

    /// Message-bearing blocks up to this one.
    #[must_use]
    pub fn history_size(&self) -> u64 {
        self.u64_at(101)
    }

    /// Root of the message-bearing blocks.
    #[must_use]
    pub fn history_root(&self) -> &'a [u8; 32] {
        self.hash_at(109)
    }

    /// Generation that certifies the block.
    #[must_use]
    pub fn generation(&self) -> u64 {
        self.u64_at(141)
    }

    /// Root of the certifying committee.
    #[must_use]
    pub fn committee_root(&self) -> &'a [u8; 32] {
        self.hash_at(149)
    }

    /// Validity a rotation grants its successor.
    #[must_use]
    pub fn validity_ms(&self) -> u64 {
        self.u64_at(181)
    }

    /// Root of the successor committee.
    #[must_use]
    pub fn next_committee_root(&self) -> &'a [u8; 32] {
        self.hash_at(189)
    }
}

/// `m = SHA-256(P)`, the message a CommitQC over `header` signs (§3.6, §3.7).
#[must_use]
pub fn commit_message(
    instance: &[u8; 32],
    qc: &[u8; QC_LEN],
    header: &[u8; HEADER_LEN],
) -> [u8; 32] {
    let result = sha256(&[b"iroha/sumeragi/result/v1", header, &qc[80..112]]);
    sha256(&[
        b"sumeragi/sig",
        &[3],
        instance,
        &qc[..40],
        &header[48..56],
        &qc[40..80],
        &result,
    ])
}

/// Whether `count` is a committee size Taira can have: `3f + 1` with `1 ≤ f ≤ 10`.
#[must_use]
pub const fn committee_size_valid(count: usize) -> bool {
    count >= 4 && count <= 31 && count % 3 == 1
}

/// Root of a committee (§3.7).
#[must_use]
pub fn committee_root(keys: &[u8]) -> [u8; 32] {
    keccak256(&[b"SCCP/COMMITTEE/V1", &[(keys.len() / 48) as u8], keys])
}

/// Whether `keys` is a canonical committee (strictly ascending keys of a valid count) under `root`.
#[must_use]
pub fn committee_matches(keys: &[u8], root: &[u8; 32]) -> bool {
    let (list, rest) = keys.as_chunks::<48>();
    rest.is_empty()
        && committee_size_valid(list.len())
        && list.is_sorted_by(|low, high| low < high)
        && committee_root(keys) == *root
}

/// The positional promote-odd root of §3.4; `None` if the path does not fit the position.
#[must_use]
pub fn merkle_root(
    leaf: [u8; 32],
    mut index: u64,
    mut count: u64,
    path: &[u8],
) -> Option<[u8; 32]> {
    let (siblings, rest) = path.as_chunks::<32>();
    if index >= count || !rest.is_empty() {
        return None;
    }
    let mut siblings = siblings.iter();
    let mut hash = leaf;
    while count > 1 {
        if index & 1 == 1 {
            hash = keccak256(&[b"SCCP/NODE/V1", siblings.next()?, &hash]);
        } else if index + 1 < count {
            hash = keccak256(&[b"SCCP/NODE/V1", &hash, siblings.next()?]);
        }
        index >>= 1;
        count = (count + 1) >> 1;
    }
    siblings.next().is_none().then_some(hash)
}

/// A leaf position and the block that commits to it (§5.1.5).
#[derive(Clone, Copy)]
pub struct LeafProof<'a> {
    leaf_index: u32,
    path: &'a [u8],
    height: u64,
    sccp_root: &'a [u8; 32],
    message_count: u32,
    history_index: u64,
    history_path: &'a [u8],
}

impl<'a> LeafProof<'a> {
    /// Reads the proof fields. A path is its sibling count in one byte, then the siblings.
    ///
    /// # Errors
    ///
    /// The reader's error for malformed bytes.
    pub fn read(reader: &mut Reader<'a>) -> Result<Self, Error> {
        let leaf_index = reader.u32()?;
        let siblings = usize::from(reader.u8()?);
        let path = reader.take(32 * siblings)?;
        let (height, sccp_root, message_count, history_index) =
            (reader.u64()?, reader.array()?, reader.u32()?, reader.u64()?);
        let siblings = usize::from(reader.u8()?);
        let history_path = reader.take(32 * siblings)?;
        Ok(Self {
            leaf_index,
            path,
            height,
            sccp_root,
            message_count,
            history_index,
            history_path,
        })
    }

    /// Checks the block reference against a verified header.
    ///
    /// # Errors
    ///
    /// [`Error::BadProof`] if the block is neither the certified one nor in its history.
    pub fn check_block(&self, header: &Header<'_>) -> Result<(), Error> {
        let valid = if self.height == header.height() {
            *self.sccp_root != [0; 32]
                && self.sccp_root == header.sccp_root()
                && self.message_count == header.message_count()
                && self.history_index == 0
                && self.history_path.is_empty()
        } else {
            self.height < header.height()
                && (1..=MAX_BLOCK_LEAVES).contains(&self.message_count)
                && *self.sccp_root != [0; 32]
                && self.history_path.len() <= 32 * 32
                && merkle_root(
                    keccak256(&[
                        b"SCCP/HISTORY/V1",
                        &self.height.to_be_bytes(),
                        self.sccp_root,
                        &self.message_count.to_be_bytes(),
                    ]),
                    self.history_index,
                    header.history_size(),
                    self.history_path,
                )
                .is_some_and(|root| root == *header.history_root())
        };
        if valid {
            Ok(())
        } else {
            Err(Error::BadProof)
        }
    }

    /// Checks a leaf against the block's root.
    ///
    /// # Errors
    ///
    /// [`Error::BadProof`] if the leaf is not at that position.
    pub fn check_leaf(&self, leaf: [u8; 32]) -> Result<(), Error> {
        let root = merkle_root(
            leaf,
            self.leaf_index.into(),
            self.message_count.into(),
            self.path,
        );
        if self.path.len() <= 9 * 32 && root == Some(*self.sccp_root) {
            Ok(())
        } else {
            Err(Error::BadProof)
        }
    }
}

/// `network_bytes(sora-taira) ‖ network_bytes(solana-mainnet)`, or the reverse lane.
fn lane(taira: &[u8; 32], outbound: bool) -> [u8; 66] {
    let mut out = [0_u8; 66];
    let (at_taira, at_solana) = if outbound { (0, 33) } else { (33, 0) };
    out[at_taira] = TAIRA_TAG;
    out[at_taira + 1..at_taira + 33].copy_from_slice(taira);
    out[at_solana] = SOLANA_TAG;
    out[at_solana + 1..at_solana + 33].copy_from_slice(&SOLANA_MAINNET_GENESIS);
    out
}

/// Message id of a payload on the lane from Taira (`outbound`) or to it (§3.3).
#[must_use]
pub fn message_id(taira: &[u8; 32], payload: &[u8], outbound: bool) -> [u8; 32] {
    let payload_hash = keccak256(&[b"SCCP/PAYLOAD/V1", payload]);
    keccak256(&[b"SCCP/MESSAGE/V1", &lane(taira, outbound), &payload_hash])
}

/// The transfer leaf of a message (§3.4).
#[must_use]
pub fn transfer_leaf(message_id: &[u8; 32], destination: &[u8; 32]) -> [u8; 32] {
    keccak256(&[b"SCCP/LEAF/V1", message_id, destination])
}

/// The fields of a Taira-to-Solana transfer that the program uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Transfer {
    /// Outbound nonce.
    pub nonce: u64,
    /// Last time at which it may be minted.
    pub deadline_ms: u64,
    /// Amount in token units.
    pub amount: u64,
    /// Wallet that receives the tokens.
    pub recipient: [u8; 32],
}

/// Decodes a payload addressed to this revision (§3.2, §5.1.5 step 4).
///
/// # Errors
///
/// [`Error::BadPayload`] for any malformed or foreign field, [`Error::BadRecipient`] for the zero
/// address or the destination itself.
pub fn read_transfer(
    bytes: &[u8],
    revision: u32,
    destination: &[u8; 32],
) -> Result<Transfer, Error> {
    let mut reader = Reader::new(bytes, Error::BadPayload);
    let head =
        *reader.array::<2>()? == [2, 1] && reader.u32()? == 0 && reader.u32()? == SOLANA_DOMAIN;
    let nonce = reader.u64()?;
    let own = reader.u32()? == revision;
    let deadline_ms = reader.u64()?;
    let text = |reader: &mut Reader<'_>, expected: &[u8]| {
        Ok::<_, Error>(
            reader.u8()? == CODEC_TEXT
                && usize::from(reader.u16()?) == expected.len()
                && reader.take(expected.len())? == expected,
        )
    };
    let asset = reader.u32()? == 0 && text(&mut reader, ASSET_ID)?;
    // Token amounts are `u64` on Solana, so the upper half of the `u128` is zero.
    let high = reader.u64()?;
    let amount = reader.u64()?;
    let sender = reader.u8()? == CODEC_TAIRA;
    let sender_len = usize::from(reader.u16()?);
    reader.take(sender_len)?;
    let codec = reader.u8()? == CODEC_SOLANA && reader.u16()? == 32;
    if !codec {
        return Err(Error::BadPayload);
    }
    let recipient = *reader.array::<32>()?;
    let route = text(&mut reader, ROUTE_ID)?;
    reader.end()?;
    let valid = head
        && own
        && deadline_ms != 0
        && asset
        && high == 0
        && amount != 0
        && sender
        && (1..=MAX_TAIRA_ACCOUNT_LEN).contains(&sender_len)
        && route;
    if !valid {
        return Err(Error::BadPayload);
    }
    if recipient == [0; 32] || recipient == *destination {
        return Err(Error::BadRecipient);
    }
    Ok(Transfer {
        nonce,
        deadline_ms,
        amount,
        recipient,
    })
}

/// Encodes the payload of a burn on Solana (§3.2, §5.1.7).
#[must_use]
pub fn write_burn(
    nonce: u64,
    revision: u32,
    amount: u64,
    sender: &[u8; 32],
    recipient: &[u8],
) -> Vec<u8> {
    let mut out = Vec::with_capacity(128 + recipient.len());
    out.extend_from_slice(&[2, 1]);
    out.extend_from_slice(&SOLANA_DOMAIN.to_be_bytes());
    out.extend_from_slice(&0_u32.to_be_bytes());
    out.extend_from_slice(&nonce.to_be_bytes());
    out.extend_from_slice(&revision.to_be_bytes());
    out.extend_from_slice(&0_u64.to_be_bytes());
    out.extend_from_slice(&0_u32.to_be_bytes());
    let mut field = |codec: u8, bytes: &[u8], amount: Option<u64>| {
        out.push(codec);
        out.extend_from_slice(&(bytes.len() as u16).to_be_bytes());
        out.extend_from_slice(bytes);
        if let Some(amount) = amount {
            out.extend_from_slice(&u128::from(amount).to_be_bytes());
        }
    };
    field(CODEC_TEXT, ASSET_ID, Some(amount));
    field(CODEC_SOLANA, sender, None);
    field(CODEC_TAIRA, recipient, None);
    field(CODEC_TEXT, ROUTE_ID, None);
    out
}

/// A pause control of Taira (§5.1.6).
#[derive(Clone, Copy)]
pub struct Control<'a> {
    /// Strictly increasing number of the control.
    pub nonce: u64,
    /// 1 for the Parliament, 2 for the fast pause panel.
    pub track: u8,
    /// The Parliament's pause flag after the change, 0 or 1.
    pub parliament_paused: u8,
    /// End of the fast pause, or 0.
    pub fast_pause_until_ms: u64,
    /// Certificate that made the change.
    pub certificate_id: &'a [u8; 32],
    /// Hash of its effect.
    pub effect_hash: &'a [u8; 32],
}

impl<'a> Control<'a> {
    /// Reads the control fields.
    ///
    /// # Errors
    ///
    /// The reader's error for malformed bytes.
    pub fn read(reader: &mut Reader<'a>) -> Result<Self, Error> {
        Ok(Self {
            nonce: reader.u64()?,
            track: reader.u8()?,
            parliament_paused: reader.u8()?,
            fast_pause_until_ms: reader.u64()?,
            certificate_id: reader.array()?,
            effect_hash: reader.array()?,
        })
    }

    /// The control leaf for one revision (§3.4).
    #[must_use]
    pub fn leaf(&self, taira: &[u8; 32], destination: &[u8; 32], revision: u32) -> [u8; 32] {
        keccak256(&[
            b"SCCP/CONTROL/V1",
            &lane(taira, true),
            destination,
            &revision.to_be_bytes(),
            &self.nonce.to_be_bytes(),
            &[self.track, self.parliament_paused],
            &self.fast_pause_until_ms.to_be_bytes(),
            self.certificate_id,
            self.effect_hash,
        ])
    }

    /// The §3.4 constraints.
    #[must_use]
    pub fn is_valid(&self) -> bool {
        matches!(self.track, 1 | 2)
            && self.parliament_paused <= 1
            && (self.track != 2 || self.fast_pause_until_ms != 0)
            && *self.certificate_id != [0; 32]
            && *self.effect_hash != [0; 32]
    }
}
