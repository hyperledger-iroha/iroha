//! The canonical encodings of `specs/sccp.md` §3 that a destination reads and writes.
use crate::error::SccpError;
use solana_keccak_hasher::hashv as keccakv;
use solana_sha256_hasher::hashv as sha256v;

pub type Hash = [u8; 32];
pub const ZERO: Hash = [0; 32];

pub const X_LEN: usize = 221;
pub const QC_LEN: usize = 116;
pub const MAX_VALIDITY_MS: u64 = 2_592_000_000;
pub const MAX_FAST_PAUSE_MS: u64 = 2_592_000_000;
pub const MAX_INIT_SLACK_MS: u64 = 3_600_000;
pub const MAX_BLOCK_LEAVES: u32 = 512;
pub const MAX_HISTORY_SIZE: u64 = 1 << 32;
pub const MAX_HISTORY_PATH: usize = 32;
pub const MAX_PAYLOAD: usize = 4_096;
pub const MAX_TAIRA_ACCOUNT: usize = 1_024;
pub const MAX_COMMITTEE: usize = 31;

const TAG_TAIRA: u8 = 0x40;
const CODEC_TEXT: u8 = 1;
const CODEC_TAIRA_ACCOUNT: u8 = 3;
const ASSET_ID: &[u8] = b"xor";
/// Payload bytes before the sender: §3.2 up to and including `sender_len`.
const HEAD: usize = 59;

/// One external network of a route (§2.1–§2.3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Profile {
    pub tag: u8,
    pub identity: Hash,
    pub domain: u32,
    pub account_codec: u8,
    pub account_len: usize,
    /// The largest amount of a payload.
    pub max_amount: u128,
    pub route_id: &'static [u8],
    pub token_name: &'static str,
    pub token_symbol: &'static str,
}

/// Solana testnet: the identity word is the genesis hash
/// `4uhcVJyU9pJkvQyS88uRDiswHXSCkY3zQawwpjk2NsNY`.
pub const SOLANA_TESTNET: Profile = Profile {
    tag: 0x47,
    identity: solana_program::pubkey!("4uhcVJyU9pJkvQyS88uRDiswHXSCkY3zQawwpjk2NsNY").to_bytes(),
    domain: 8,
    account_codec: 8,
    account_len: 32,
    max_amount: u64::MAX as u128,
    route_id: b"taira_solana_testnet_xor",
    // What wallets show. `Describe` writes it once and for good.
    token_name: "Taira XOR",
    token_symbol: "XOR",
};

pub fn profile(tag: u8) -> Option<&'static Profile> {
    (tag == SOLANA_TESTNET.tag).then_some(&SOLANA_TESTNET)
}

pub fn keccak(parts: &[&[u8]]) -> Hash {
    keccakv(parts).to_bytes()
}

/// A forward-only reader that refuses short input. `finish` refuses trailing bytes.
pub struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    pub fn new(bytes: &'a [u8]) -> Self {
        Reader(bytes)
    }
    pub fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (head, tail) = self.0.split_at_checked(n)?;
        self.0 = tail;
        Some(head)
    }
    pub fn array<const N: usize>(&mut self) -> Option<&'a [u8; N]> {
        self.take(N)?.try_into().ok()
    }
    pub fn u8(&mut self) -> Option<u8> {
        Some(self.array::<1>()?[0])
    }
    pub fn u16(&mut self) -> Option<u16> {
        Some(u16::from_be_bytes(*self.array()?))
    }
    pub fn u32(&mut self) -> Option<u32> {
        Some(u32::from_be_bytes(*self.array()?))
    }
    pub fn u64(&mut self) -> Option<u64> {
        Some(u64::from_be_bytes(*self.array()?))
    }
    pub fn u128(&mut self) -> Option<u128> {
        Some(u128::from_be_bytes(*self.array()?))
    }
    pub fn finish(self) -> Option<()> {
        self.0.is_empty().then_some(())
    }
}

/// The certified finality header `X` (§3.6) with `ACTIVE` set.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Header {
    pub network_id: Hash,
    pub height: u64,
    pub timestamp_ms: u64,
    pub rotation: bool,
    pub message_count: u32,
    pub sccp_root: Hash,
    pub history_size: u64,
    pub history_root: Hash,
    pub generation: u64,
    pub committee_root: Hash,
    pub validity_ms: u64,
    pub next_committee_root: Hash,
}

impl Header {
    /// Parse and enforce X1–X7. An inactive header is refused, as every destination does.
    #[inline(never)]
    pub fn parse(x: &[u8]) -> Result<Header, SccpError> {
        Self::read(x).ok_or(SccpError::BadHeader)
    }

    fn read(x: &[u8]) -> Option<Header> {
        let mut r = Reader::new(x);
        if r.take(16)? != b"SCCP/FINALITY/V1" {
            return None;
        }
        let network_id = *r.array()?;
        let (height, timestamp_ms) = (r.u64()?, r.u64()?);
        let flags = r.u8()?;
        let h = Header {
            network_id,
            height,
            timestamp_ms,
            rotation: flags & 2 != 0,
            message_count: r.u32()?,
            sccp_root: *r.array()?,
            history_size: r.u64()?,
            history_root: *r.array()?,
            generation: r.u64()?,
            committee_root: *r.array()?,
            validity_ms: r.u64()?,
            next_committee_root: *r.array()?,
        };
        r.finish()?;
        let x1_active = flags & 0xfc == 0 && flags & 1 == 1;
        let x3 = h.generation != 0 && h.committee_root != ZERO;
        let x4 =
            (h.message_count == 0) == (h.sccp_root == ZERO) && h.message_count <= MAX_BLOCK_LEAVES;
        let x5 =
            (h.history_size == 0) == (h.history_root == ZERO) && h.history_size <= MAX_HISTORY_SIZE;
        let x6 = if h.rotation {
            h.next_committee_root != ZERO
                && (1..=MAX_VALIDITY_MS).contains(&h.validity_ms)
                && h.height != u64::MAX
                && h.generation != u64::MAX
        } else {
            h.next_committee_root == ZERO && h.validity_ms == 0
        };
        let x7 = h.height != 0;
        (x1_active && x3 && x4 && x5 && x6 && x7).then_some(h)
    }
}

/// `keccak256(X)`.
pub fn checkpoint_id(x: &[u8]) -> Hash {
    keccak(&[x])
}

/// Whether `n` is a committee size `3f + 1` that SCCP admits.
pub fn committee_size_valid(n: usize) -> bool {
    (4..=MAX_COMMITTEE).contains(&n) && n % 3 == 1
}

/// `q = n - f`.
pub fn quorum(n: usize) -> u32 {
    (n - (n - 1) / 3) as u32
}

/// `committee_root` over the compressed keys (§3.7).
pub fn committee_root(compressed: &[u8]) -> Hash {
    keccak(&[
        b"SCCP/COMMITTEE/V1",
        &[(compressed.len() / 48) as u8],
        compressed,
    ])
}

/// The signer bitmap of `QC_FIXED`.
pub fn qc_signers(qc: &[u8; QC_LEN]) -> u32 {
    u32::from_be_bytes([qc[112], qc[113], qc[114], qc[115]])
}

/// The signed message `m = SHA-256(P)` of a `CommitQC` (§3.6–§3.7).
#[inline(never)]
pub fn commit_message(instance: &Hash, qc: &[u8; QC_LEN], x: &[u8; X_LEN]) -> Hash {
    let result = sha256v(&[b"iroha/sumeragi/result/v1", x, &qc[80..112]]).to_bytes();
    sha256v(&[
        b"sumeragi/sig\x03",
        instance,
        &qc[..8],
        &qc[8..40],
        &x[48..56],
        &qc[40..48],
        &qc[48..80],
        &result,
    ])
    .to_bytes()
}

/// `lane_bytes(sora-taira, external)`, or the reverse direction.
pub fn lane(taira: &Hash, external: &Profile, to_taira: bool) -> [u8; 66] {
    let mut out = [0u8; 66];
    let (home, away) = if to_taira { (33, 0) } else { (0, 33) };
    out[home] = TAG_TAIRA;
    out[home + 1..home + 33].copy_from_slice(taira);
    out[away] = external.tag;
    out[away + 1..away + 33].copy_from_slice(&external.identity);
    out
}

/// `message_id` (§3.3).
pub fn message_id(lane: &[u8; 66], payload: &[u8]) -> Hash {
    let hash = keccak(&[b"SCCP/PAYLOAD/V1", payload]);
    keccak(&[b"SCCP/MESSAGE/V1", lane, &hash])
}

pub fn transfer_leaf(message_id: &Hash, destination: &Hash) -> Hash {
    keccak(&[b"SCCP/LEAF/V1", message_id, destination])
}

pub fn history_leaf(height: u64, sccp_root: &Hash, message_count: u32) -> Hash {
    keccak(&[
        b"SCCP/HISTORY/V1",
        &height.to_be_bytes(),
        sccp_root,
        &message_count.to_be_bytes(),
    ])
}

/// The promote-odd Merkle root of §3.4, or `None` for a path of the wrong shape.
#[inline(never)]
pub fn merkle_root(leaf: Hash, mut index: u64, mut count: u64, path: &[u8]) -> Option<Hash> {
    if index >= count {
        return None;
    }
    let mut hash = leaf;
    let mut siblings = Reader::new(path);
    while count > 1 {
        if index & 1 == 1 {
            hash = keccak(&[b"SCCP/NODE/V1", siblings.take(32)?, &hash]);
        } else if index + 1 < count {
            hash = keccak(&[b"SCCP/NODE/V1", &hash, siblings.take(32)?]);
        }
        index >>= 1;
        count = count.div_ceil(2);
    }
    siblings.finish()?;
    Some(hash)
}

/// `BlockRefV1` (§5.1.5). `history_path` is a whole number of 32-byte siblings.
#[derive(Clone, Copy, Debug)]
pub struct BlockRef<'a> {
    pub height: u64,
    pub sccp_root: Hash,
    pub message_count: u32,
    pub history_index: u64,
    pub history_path: &'a [u8],
}

impl<'a> BlockRef<'a> {
    fn read(r: &mut Reader<'a>) -> Option<Self> {
        Some(BlockRef {
            height: r.u64()?,
            sccp_root: *r.array()?,
            message_count: r.u32()?,
            history_index: r.u64()?,
            history_path: read_path(r)?,
        })
    }

    /// Check the reference against a verified `X`.
    #[inline(never)]
    pub fn check(&self, x: &Header) -> Result<(), SccpError> {
        let ok = if self.height == x.height {
            self.sccp_root != ZERO
                && self.sccp_root == x.sccp_root
                && self.message_count == x.message_count
                && self.history_index == 0
                && self.history_path.is_empty()
        } else {
            self.height < x.height
                && (1..=MAX_BLOCK_LEAVES).contains(&self.message_count)
                && self.sccp_root != ZERO
                && self.history_path.len() <= 32 * MAX_HISTORY_PATH
                && merkle_root(
                    history_leaf(self.height, &self.sccp_root, self.message_count),
                    self.history_index,
                    x.history_size,
                    self.history_path,
                ) == Some(x.history_root)
        };
        ok.then_some(()).ok_or(SccpError::BadProof)
    }

    /// Check a transfer or control leaf of the referenced block.
    pub fn check_leaf(&self, leaf: Hash, index: u32, path: &[u8]) -> Result<(), SccpError> {
        (merkle_root(leaf, index.into(), self.message_count.into(), path) == Some(self.sccp_root))
            .then_some(())
            .ok_or(SccpError::BadProof)
    }
}

/// `u8` count, then the siblings.
fn read_path<'a>(r: &mut Reader<'a>) -> Option<&'a [u8]> {
    let count = r.u8()?;
    r.take(32 * usize::from(count))
}

/// `MessageProofV1` as instruction data.
#[derive(Clone, Copy, Debug)]
pub struct MessageProof<'a> {
    pub payload: &'a [u8],
    pub leaf_index: u32,
    pub path: &'a [u8],
    pub block: BlockRef<'a>,
}

impl<'a> MessageProof<'a> {
    /// `u16 len ‖ payload ‖ u32 leaf_index ‖ path ‖ block`, with no trailing byte.
    pub fn decode(bytes: &'a [u8]) -> Option<Self> {
        let mut r = Reader::new(bytes);
        let length = r.u16()?;
        let proof = MessageProof {
            payload: r.take(length.into())?,
            leaf_index: r.u32()?,
            path: read_path(&mut r)?,
            block: BlockRef::read(&mut r)?,
        };
        r.finish()?;
        Some(proof)
    }
}

/// `ControlProofV1` as instruction data.
#[derive(Clone, Copy, Debug)]
pub struct ControlProof<'a> {
    pub control_nonce: u64,
    pub track: u8,
    pub parliament_paused: u8,
    pub fast_pause_until_ms: u64,
    pub certificate_id: Hash,
    pub effect_hash: Hash,
    pub leaf_index: u32,
    pub path: &'a [u8],
    pub block: BlockRef<'a>,
}

impl<'a> ControlProof<'a> {
    pub fn decode(bytes: &'a [u8]) -> Option<Self> {
        let mut r = Reader::new(bytes);
        let proof = ControlProof {
            control_nonce: r.u64()?,
            track: r.u8()?,
            parliament_paused: r.u8()?,
            fast_pause_until_ms: r.u64()?,
            certificate_id: *r.array()?,
            effect_hash: *r.array()?,
            leaf_index: r.u32()?,
            path: read_path(&mut r)?,
            block: BlockRef::read(&mut r)?,
        };
        r.finish()?;
        Some(proof)
    }

    /// The control leaf (§3.4).
    pub fn leaf(&self, lane: &[u8; 66], destination: &Hash, revision: u32) -> Hash {
        keccak(&[
            b"SCCP/CONTROL/V1",
            lane,
            destination,
            &revision.to_be_bytes(),
            &self.control_nonce.to_be_bytes(),
            &[self.track, self.parliament_paused],
            &self.fast_pause_until_ms.to_be_bytes(),
            &self.certificate_id,
            &self.effect_hash,
        ])
    }
}

/// The fields of an outbound payload that a destination acts on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Transfer<'a> {
    pub nonce: u64,
    pub deadline_ms: u64,
    pub amount: u128,
    pub recipient: &'a [u8],
}

/// Parse a Taira → external payload (§3.2) for this route and revision.
#[inline(never)]
pub fn parse_outbound<'a>(
    payload: &'a [u8],
    own: &Profile,
    revision: u32,
) -> Result<Transfer<'a>, SccpError> {
    read_outbound(payload, own, revision).ok_or(SccpError::BadPayload)
}

fn read_outbound<'a>(payload: &'a [u8], own: &Profile, revision: u32) -> Option<Transfer<'a>> {
    if payload.len() > MAX_PAYLOAD {
        return None;
    }
    let mut r = Reader::new(payload);
    let kind_and_version = r.u16()? == 0x0201;
    let route = r.u32()? == 0 && r.u32()? == own.domain;
    let nonce = r.u64()?;
    let revision_matches = r.u32()? == revision;
    let deadline_ms = r.u64()?;
    let asset = r.u32()? == 0 && read_field(&mut r, CODEC_TEXT)? == ASSET_ID;
    let amount = r.u128()?;
    let sender = read_field(&mut r, CODEC_TAIRA_ACCOUNT)?;
    let recipient = read_field(&mut r, own.account_codec)?;
    let route_id = read_field(&mut r, CODEC_TEXT)? == own.route_id;
    r.finish()?;
    (kind_and_version
        && route
        && revision_matches
        && deadline_ms != 0
        && asset
        && (1..=own.max_amount).contains(&amount)
        && (1..=MAX_TAIRA_ACCOUNT).contains(&sender.len())
        && recipient.len() == own.account_len
        && route_id)
        .then_some(Transfer {
            nonce,
            deadline_ms,
            amount,
            recipient,
        })
}

/// `u8 codec ‖ u16 len ‖ bytes` with the expected codec.
fn read_field<'a>(r: &mut Reader<'a>, codec: u8) -> Option<&'a [u8]> {
    (r.u8()? == codec).then_some(())?;
    let length = r.u16()?;
    r.take(length.into())
}

/// Build the external → Taira payload of a burn (§3.2, §5.1.7).
pub fn inbound_payload(
    own: &Profile,
    revision: u32,
    nonce: u64,
    amount: u128,
    sender: &[u8],
    recipient: &[u8],
) -> Vec<u8> {
    let mut p =
        Vec::with_capacity(HEAD + sender.len() + 3 + recipient.len() + 3 + own.route_id.len());
    p.extend_from_slice(&[2, 1]);
    p.extend_from_slice(&own.domain.to_be_bytes());
    p.extend_from_slice(&0u32.to_be_bytes());
    p.extend_from_slice(&nonce.to_be_bytes());
    p.extend_from_slice(&revision.to_be_bytes());
    p.extend_from_slice(&0u64.to_be_bytes());
    p.extend_from_slice(&0u32.to_be_bytes());
    write_field(&mut p, CODEC_TEXT, ASSET_ID);
    p.extend_from_slice(&amount.to_be_bytes());
    write_field(&mut p, own.account_codec, sender);
    write_field(&mut p, CODEC_TAIRA_ACCOUNT, recipient);
    write_field(&mut p, CODEC_TEXT, own.route_id);
    p
}

fn write_field(out: &mut Vec<u8>, codec: u8, bytes: &[u8]) {
    out.push(codec);
    out.extend_from_slice(&(bytes.len() as u16).to_be_bytes());
    out.extend_from_slice(bytes);
}
