//! The destination state machine of `specs/sccp.md` §5.1, without any account handling.
//!
//! The functions take the stored values they need and return the changed state, so the shared
//! scenario table drives them directly and the processor only moves bytes.
use crate::{
    bls::{self, HINT_LEN, curve},
    error::SccpError,
    wire::*,
};

/// What `Initialize` fixes for the life of a bridge (§5.1.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Config {
    pub taira_network_id: Hash,
    pub consensus_instance: Hash,
    pub network_tag: u8,
    pub route_revision: u32,
    pub max_wrapped_supply: u128,
    pub generation: u64,
    pub committee_root: Hash,
    pub start_height: u64,
    pub until_ms: u64,
}

/// `cur` of §5.1.1.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Current {
    pub root: Hash,
    pub generation: u64,
    pub start: u64,
    pub high: u64,
    pub until_ms: u64,
}

/// The mutable state other than checkpoints, consumed nonces and supply.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Status {
    pub cur: Current,
    pub equivocated: bool,
    pub parliament_paused: bool,
    pub fast_pause_until_ms: u64,
    pub control_nonce: u64,
    pub op_count: u64,
}

/// A certificate as submitted: `QC_FIXED`, `X`, the compressed signature and the relayer's hint.
#[derive(Clone, Copy)]
pub struct Certificate<'a> {
    pub qc: &'a [u8; QC_LEN],
    pub header: &'a [u8; X_LEN],
    pub signature: &'a [u8; 96],
    pub hint: &'a [u8; HINT_LEN],
}

/// The registered keys of one committee, 96 uncompressed bytes each, in committee order.
#[derive(Clone, Copy)]
pub struct Committee<'a> {
    pub root: &'a Hash,
    pub keys: &'a [u8],
}

/// A certificate that passed `VerifyCertificate`.
#[derive(Clone, Debug)]
pub struct Verified {
    pub header: Header,
    pub id: Hash,
    /// False on the mandatory cheap path, which publishes nothing.
    pub full: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Applied {
    /// V1–V3 fired. The destination is frozen for ever.
    Latched {
        reason: u8,
        a: Hash,
        b: Hash,
    },
    Accepted {
        new_checkpoint: bool,
        rotated: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Use {
    Mint,
    VoidExpired,
}

impl Config {
    /// The bounds of §5.2.1.
    pub fn check(&self, now_ms: u64) -> Result<(), SccpError> {
        let ok = self.taira_network_id != ZERO
            && self.consensus_instance != ZERO
            && self.route_revision != 0
            && self.max_wrapped_supply != 0
            && self.generation != 0
            && self.committee_root != ZERO
            && self.start_height != 0
            && self.until_ms > now_ms
            && self.until_ms - now_ms <= MAX_VALIDITY_MS + MAX_INIT_SLACK_MS;
        ok.then_some(()).ok_or(SccpError::BadConfig)
    }

    pub fn initial(&self) -> Status {
        Status {
            cur: Current {
                root: self.committee_root,
                generation: self.generation,
                start: self.start_height,
                high: self.start_height - 1,
                until_ms: self.until_ms,
            },
            equivocated: false,
            parliament_paused: false,
            fast_pause_until_ms: 0,
            control_nonce: 0,
            op_count: 0,
        }
    }
}

impl Status {
    pub fn is_live(&self, now_ms: u64) -> bool {
        !self.equivocated && now_ms <= self.cur.until_ms
    }

    pub fn require_live(&self, now_ms: u64) -> Result<(), SccpError> {
        if self.equivocated {
            Err(SccpError::Equivocated)
        } else if now_ms > self.cur.until_ms {
            Err(SccpError::CommitteeNotAccepted)
        } else {
            Ok(())
        }
    }

    pub fn is_paused(&self, now_ms: u64) -> bool {
        self.parliament_paused || now_ms < self.fast_pause_until_ms
    }

    pub fn count_operation(&mut self) {
        self.op_count = self.op_count.saturating_add(1);
    }
}

/// `VerifyCertificate` (§5.1.3 steps 2–11) as CUR. `stored` is the id kept at the header's height.
#[inline(never)]
pub fn verify_certificate(
    config: &Config,
    cur: &Current,
    committee: &Committee,
    certificate: &Certificate,
    stored: Option<&Hash>,
) -> Result<Verified, SccpError> {
    let header = Header::parse(certificate.header)?;
    if header.network_id != config.taira_network_id {
        return Err(SccpError::BadHeader);
    }
    if header.generation != cur.generation || header.committee_root != cur.root {
        return Err(SccpError::CommitteeNotAccepted);
    }
    let n = committee.keys.len() / 96;
    if *committee.root != cur.root || !committee_size_valid(n) || committee.keys.len() != 96 * n {
        return Err(SccpError::BadCommittee);
    }
    let signers = qc_signers(certificate.qc);
    if signers >> n != 0 || signers.count_ones() != quorum(n) {
        return Err(SccpError::BadCertificate);
    }
    if certificate.signature[0] == 0xc0 && certificate.signature[1..].iter().all(|b| *b == 0) {
        return Err(SccpError::BadSignature);
    }
    let id = checkpoint_id(certificate.header);
    if stored == Some(&id) {
        return Ok(Verified {
            header,
            id,
            full: false,
        });
    }
    verify_signature(config, committee.keys, signers, certificate)?;
    Ok(Verified {
        header,
        id,
        full: true,
    })
}

#[inline(never)]
fn verify_signature(
    config: &Config,
    keys: &[u8],
    signers: u32,
    certificate: &Certificate,
) -> Result<(), SccpError> {
    let apk = aggregate(keys, signers).ok_or(SccpError::BadSignature)?;
    let signature = curve::g2_decompress(certificate.signature).ok_or(SccpError::BadSignature)?;
    let message = commit_message(
        &config.consensus_instance,
        certificate.qc,
        certificate.header,
    );
    let point = bls::h2c::hash_to_g2(&message, certificate.hint).ok_or(SccpError::BadHint)?;
    bls::verify_point(&apk, &point, &signature)
        .then_some(())
        .ok_or(SccpError::BadSignature)
}

/// The sum of the signers' keys.
fn aggregate(keys: &[u8], signers: u32) -> Option<curve::G1> {
    let mut sum: Option<curve::G1> = None;
    for (i, key) in keys.chunks_exact(96).enumerate() {
        if (signers >> i) & 1 == 1 {
            let key: &curve::G1 = key.try_into().ok()?;
            sum = Some(match sum {
                None => *key,
                Some(acc) => curve::g1_add(&acc, key)?,
            });
        }
    }
    sum
}

/// Decompress the keys of a committee whose root they must reproduce.
///
/// The syscall checks the curve equation and the subgroup, so a registered key can be added
/// without another check.
#[inline(never)]
pub fn expand_committee(root: &Hash, compressed: &[u8]) -> Result<Vec<u8>, SccpError> {
    let bad = SccpError::BadCommittee;
    let n = compressed.len() / 48;
    if compressed.len() != 48 * n || !committee_size_valid(n) || committee_root(compressed) != *root
    {
        return Err(bad);
    }
    let mut out = Vec::with_capacity(96 * n);
    let mut previous: Option<&[u8]> = None;
    for key in compressed.chunks_exact(48) {
        if previous.is_some_and(|p| p >= key) {
            return Err(bad);
        }
        previous = Some(key);
        let point = curve::g1_decompress(key.try_into().map_err(|_| bad)?).ok_or(bad)?;
        if curve::g1_is_identity(&point) {
            return Err(bad);
        }
        out.extend_from_slice(&point);
    }
    Ok(out)
}

/// The violation predicates of §5.1.2 on a verified CUR certificate, or 0.
pub fn violation(cur: &Current, verified: &Verified, stored: Option<&Hash>) -> u8 {
    let x = &verified.header;
    if stored.is_some_and(|id| *id != verified.id) {
        1
    } else if x.height < cur.start {
        2
    } else if x.rotation && x.height < cur.high {
        3
    } else {
        0
    }
}

/// One certificate of `submitCheckpoints`, after `verify_certificate`: latch, or record and rotate.
///
/// A certificate that changes nothing is refused with `NothingToDo`.
#[inline(never)]
pub fn apply_checkpoint(
    status: &mut Status,
    verified: &Verified,
    stored: Option<&Hash>,
    now_ms: u64,
) -> Result<Applied, SccpError> {
    let x = &verified.header;
    let reason = violation(&status.cur, verified, stored);
    if reason != 0 {
        status.equivocated = true;
        status.cur.until_ms = 0;
        let a = if reason == 1 {
            *stored.unwrap_or(&ZERO)
        } else {
            x.committee_root
        };
        return Ok(Applied::Latched {
            reason,
            a,
            b: verified.id,
        });
    }
    let new_checkpoint = stored.is_none();
    let raised = x.height > status.cur.high;
    status.cur.high = status.cur.high.max(x.height);
    if x.rotation {
        // X6 bounds the height and the generation of a rotation by 2^64 - 2.
        status.cur = Current {
            root: x.next_committee_root,
            generation: x.generation + 1,
            start: x.height + 1,
            high: x.height,
            until_ms: x.timestamp_ms.min(now_ms).saturating_add(x.validity_ms),
        };
    } else if !new_checkpoint && !raised {
        return Err(SccpError::NothingToDo);
    }
    Ok(Applied::Accepted {
        new_checkpoint,
        rotated: x.rotation,
    })
}

/// The use check of a stored checkpoint (§5.1.3): X1–X7, `Live`, then U1 or U2.
#[inline(never)]
pub fn use_checkpoint(status: &Status, x: &[u8; X_LEN], now_ms: u64) -> Result<Header, SccpError> {
    let header = Header::parse(x)?;
    status.require_live(now_ms)?;
    let cur = &status.cur;
    let current = header.generation == cur.generation && header.committee_root == cur.root;
    let handoff = header.rotation
        && header.generation.checked_add(1) == Some(cur.generation)
        && header.height.checked_add(1) == Some(cur.start)
        && header.next_committee_root == cur.root;
    (current || handoff)
        .then_some(header)
        .ok_or(SccpError::CommitteeNotAccepted)
}

/// Steps 3–5 of §5.1.5 for a mint, or §5.1.8 for `voidExpired`: the pause, the block reference,
/// the payload, the deadline and the leaf. Returns the transfer and its message id.
#[inline(never)]
pub fn verify_message<'a>(
    config: &Config,
    own: &Profile,
    destination: &Hash,
    status: &Status,
    header: &Header,
    proof: &MessageProof<'a>,
    usage: Use,
    now_ms: u64,
) -> Result<(Transfer<'a>, Hash), SccpError> {
    if usage == Use::Mint && status.is_paused(now_ms) {
        return Err(SccpError::MintingIsPaused);
    }
    proof.block.check(header)?;
    let transfer = parse_outbound(proof.payload, own, config.route_revision)?;
    if transfer.recipient.iter().all(|b| *b == 0)
        || transfer.recipient == own_account(own, destination)
    {
        return Err(SccpError::BadRecipient);
    }
    match usage {
        Use::Mint if now_ms > transfer.deadline_ms => return Err(SccpError::DeadlinePassed),
        Use::VoidExpired if now_ms <= transfer.deadline_ms => {
            return Err(SccpError::DeadlineNotReached);
        }
        _ => {}
    }
    let id = message_id(&lane(&config.taira_network_id, own, false), proof.payload);
    proof.block.check_leaf(
        transfer_leaf(&id, destination),
        proof.leaf_index,
        proof.path,
    )?;
    Ok((transfer, id))
}

/// The destination's own account in the form of a recipient.
fn own_account<'a>(own: &Profile, destination: &'a Hash) -> &'a [u8] {
    &destination[32 - own.account_len..]
}

/// `amount <= cap - supply`.
pub fn check_cap(config: &Config, supply: u128, amount: u128) -> Result<(), SccpError> {
    (amount <= config.max_wrapped_supply.saturating_sub(supply))
        .then_some(())
        .ok_or(SccpError::SupplyCapExceeded)
}

/// `applyControl` (§5.1.6) against the header of a usable checkpoint.
#[inline(never)]
pub fn apply_control(
    config: &Config,
    own: &Profile,
    destination: &Hash,
    status: &mut Status,
    header: &Header,
    control: &ControlProof,
    now_ms: u64,
) -> Result<(), SccpError> {
    if control.parliament_paused > 1 {
        return Err(SccpError::BadControl);
    }
    control.block.check(header)?;
    let lane = lane(&config.taira_network_id, own, false);
    let leaf = control.leaf(&lane, destination, config.route_revision);
    control
        .block
        .check_leaf(leaf, control.leaf_index, control.path)?;
    let track_ok = control.track == 1 || (control.track == 2 && control.fast_pause_until_ms != 0);
    if !track_ok || control.certificate_id == ZERO || control.effect_hash == ZERO {
        return Err(SccpError::BadControl);
    }
    if control.control_nonce <= status.control_nonce {
        return Err(SccpError::StaleControl);
    }
    status.parliament_paused = control.parliament_paused == 1;
    status.fast_pause_until_ms = control
        .fast_pause_until_ms
        .min(now_ms.saturating_add(MAX_FAST_PAUSE_MS));
    status.control_nonce = control.control_nonce;
    status.count_operation();
    Ok(())
}

/// Nonces of one consumed page.
pub const PAGE_NONCES: u64 = 2_048;
pub const PAGE_BYTES: usize = (PAGE_NONCES / 8) as usize;
/// Nonces of one `voidFrozen`.
pub const MAX_VOID_FROZEN: u64 = 256;

/// Mark `count` nonces from `first` consumed. They must lie in the page and none may be marked.
pub fn consume(page: &mut [u8; PAGE_BYTES], first: u64, count: u64) -> Result<(), SccpError> {
    let at = first % PAGE_NONCES;
    if count == 0 || count > PAGE_NONCES - at {
        return Err(SccpError::BadRange);
    }
    let taken = |page: &[u8; PAGE_BYTES], i: u64| page[(i / 8) as usize] & (1 << (i % 8)) != 0;
    if (at..at + count).any(|i| taken(page, i)) {
        return Err(SccpError::AlreadyConsumed);
    }
    for i in at..at + count {
        page[(i / 8) as usize] |= 1 << (i % 8);
    }
    Ok(())
}

/// The checks of `voidFrozen` before the consumed set (§5.1.8). The page bounds the range as well,
/// which also keeps `first + count` within `2^64`.
pub fn check_void_frozen(
    status: &Status,
    first: u64,
    count: u64,
    now_ms: u64,
) -> Result<(), SccpError> {
    if count == 0 || count > MAX_VOID_FROZEN || count > PAGE_NONCES - first % PAGE_NONCES {
        return Err(SccpError::BadRange);
    }
    if status.is_live(now_ms) {
        return Err(SccpError::NotFrozen);
    }
    Ok(())
}
