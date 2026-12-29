//! Exact hand-over of safety records with the release before the signature-suite change.
//!
//! That release wrote the suite identity `v1`, fixed 96-byte signatures and no first
//! Prepare. Its signed votes and timeouts are unchanged, but it hashed certificates
//! differently, so a proposal signature cannot be checked here. Nothing here writes a file.
//!
//! The rule for one key and the committed tip `t` of its instance, in both directions:
//! - A record at or below `t` is evidence. It gives no reason to sign.
//! - A record at `t + 1` may hold timeouts only. The highest signed view is carried, and
//!   the receiving release signs nothing at or below it.
//! - Every other record is refused: a proposal, a Prepare, a lock, a timeout or timeout
//!   certificate that carries a Prepare certificate, or a height above `t + 1`.

use core::fmt;

use super::{
    MAX_RECORD_BYTES, RecordError, RecordedProposal, RecordedTimeout, RecordedVote, SafetyRecord,
};
use crate::{
    crypto::Crypto,
    message::{Qc, TcEntry, TimeoutCert, VoteKind},
    types::{AggregateSignature, Bitmap, EpochId, Hash32, PublicKey, SIGNATURE_LEN, Signature},
};

/// Largest key of the predecessor's wire format.
const MAX_KEY_BYTES: usize = 128;
const SIGNATURE_SUITE: &[u8] = b"sumeragi/safety/signature-suite/v1\0SHA-256(preimage)\0BLS_SIG_BLS12381G2_XMD:SHA-256_SSWU_RO_POP_\0consensus-and-rs16-allowlist/v1";
const CERTIFIED_RESULT_CONTRACT: &[u8] = b"sumeragi/safety/certified-result/v1\0SHA-256(RESULT_TAG||SccpFinalityHeaderV1||H_iroha(RESULT_BODY_TAG||ExecutionResultCommitment))";

#[derive(norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_sumeragi::SafetyRecordEnvelope")]
struct Envelope {
    signature_suite: Hash32,
    certified_result_contract: Hash32,
    record: Record,
}

#[derive(Clone, Copy, norito::Encode, norito::Decode)]
struct FixedSignature([u8; SIGNATURE_LEN]);

#[derive(Clone, Copy, norito::Encode, norito::Decode)]
#[norito(decode_fields)]
struct FixedAggregate([u8; SIGNATURE_LEN]);

#[derive(norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_sumeragi::Qc")]
#[norito(decode_fields, decode_from_slice)]
struct Certificate {
    kind: VoteKind,
    instance: Hash32,
    epoch: EpochId,
    height: u64,
    view: u64,
    block_hash: Hash32,
    result: Hash32,
    signers: Bitmap,
    agg_sig: FixedAggregate,
}

#[derive(norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_sumeragi::TimeoutCert")]
#[norito(decode_fields)]
struct TimeoutCertificate {
    instance: Hash32,
    epoch: EpochId,
    height: u64,
    view: u64,
    entries: Vec<TcEntry>,
    agg_sig: FixedAggregate,
    high_pqc: Option<Certificate>,
}

#[derive(norito::Encode, norito::Decode)]
struct Proposal {
    view: u64,
    block_hash: Hash32,
    justify: Option<TimeoutCertificate>,
}

#[derive(norito::Encode, norito::Decode)]
struct Timeout {
    view: u64,
    high_pqc: Option<Certificate>,
}

#[derive(norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_sumeragi::SafetyRecord")]
struct Record {
    instance: Hash32,
    epoch: EpochId,
    key: PublicKey,
    height: u64,
    parent_commit_qc: Option<Certificate>,
    proposal: Option<Proposal>,
    proposal_signature: Option<FixedSignature>,
    prepare: Option<RecordedVote>,
    prepare_signature: Option<FixedSignature>,
    timeout: Option<Timeout>,
    lock: Option<Certificate>,
    high_tc: Option<TimeoutCertificate>,
}

impl From<Certificate> for Qc {
    fn from(qc: Certificate) -> Self {
        Self {
            kind: qc.kind,
            instance: qc.instance,
            epoch: qc.epoch,
            height: qc.height,
            view: qc.view,
            block_hash: qc.block_hash,
            result: qc.result,
            signers: qc.signers,
            agg_sig: AggregateSignature(qc.agg_sig.0),
        }
    }
}

impl From<TimeoutCertificate> for TimeoutCert {
    fn from(tc: TimeoutCertificate) -> Self {
        Self {
            instance: tc.instance,
            epoch: tc.epoch,
            height: tc.height,
            view: tc.view,
            entries: tc.entries,
            agg_sig: AggregateSignature(tc.agg_sig.0),
            high_pqc: tc.high_pqc.map(Qc::from),
        }
    }
}

impl From<Record> for SafetyRecord {
    fn from(record: Record) -> Self {
        Self {
            instance: record.instance,
            epoch: record.epoch,
            key: record.key,
            height: record.height,
            parent_commit_qc: record.parent_commit_qc.map(Qc::from),
            proposal: record.proposal.map(|proposal| RecordedProposal {
                view: proposal.view,
                block_hash: proposal.block_hash,
                exclusion: None,
                justify: proposal.justify.map(TimeoutCert::from),
            }),
            proposal_signature: record.proposal_signature.map(|sig| Signature(sig.0)),
            alternate_tc: None,
            first_prepare: None,
            prepare: record.prepare,
            prepare_signature: record.prepare_signature.map(|sig| Signature(sig.0)),
            timeout: record.timeout.map(|timeout| RecordedTimeout {
                view: timeout.view,
                high_pqc: timeout.high_pqc.map(Qc::from),
            }),
            lock: record.lock.map(Qc::from),
            high_tc: record.high_tc.map(TimeoutCert::from),
        }
    }
}

/// `None` when the certificate has no fixed-width signature.
fn certificate(qc: Qc) -> Option<Certificate> {
    Some(Certificate {
        agg_sig: FixedAggregate(*qc.agg_sig.bls()?),
        kind: qc.kind,
        instance: qc.instance,
        epoch: qc.epoch,
        height: qc.height,
        view: qc.view,
        block_hash: qc.block_hash,
        result: qc.result,
        signers: qc.signers,
    })
}

/// The views one record holds at its height. It contains no signature, hash or key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Held {
    /// Height of the record.
    pub height: u64,
    /// View of the last proposal, signed or only reserved.
    pub proposal: Option<u64>,
    /// View of the last Prepare vote, signed or only reserved.
    pub prepare: Option<u64>,
    /// View of the locked Prepare certificate. A Commit vote is always for this view.
    pub lock: Option<u64>,
    /// View of the last timeout, signed or only reserved.
    pub timeout: Option<u64>,
    /// View of the Prepare certificate that this timeout carries.
    pub timeout_prepare_qc: Option<u64>,
    /// View of the highest timeout certificate seen.
    pub timeout_certificate: Option<u64>,
    /// View of the Prepare certificate that this timeout certificate carries.
    pub certificate_prepare_qc: Option<u64>,
}

impl Held {
    /// The views in `record`.
    pub fn of(record: &SafetyRecord) -> Self {
        let first = record.first_prepare.as_ref().map(|(vote, _)| vote.view);
        let certified = |tc: &TimeoutCert| tc.high_pqc.as_ref().map(|qc| qc.view);
        Self {
            height: record.height,
            proposal: record.proposal.as_ref().map(|proposal| proposal.view),
            prepare: record.prepare.map(|vote| vote.view).max(first),
            lock: record.lock.as_ref().map(|qc| qc.view),
            timeout: record.timeout_view(),
            timeout_prepare_qc: record.timeout.as_ref().and_then(RecordedTimeout::hq),
            timeout_certificate: record.high_tc.as_ref().map(|tc| tc.view),
            certificate_prepare_qc: record.high_tc.as_ref().and_then(certified),
        }
    }

    /// Whether no block was proposed, voted for or certified at this height, as far as this
    /// record shows.
    pub fn only_timeouts(&self) -> bool {
        self.proposal.is_none()
            && self.prepare.is_none()
            && self.lock.is_none()
            && self.timeout_prepare_qc.is_none()
            && self.certificate_prepare_qc.is_none()
    }
}

impl fmt::Display for Held {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "height={}", self.height)?;
        for (kind, view) in [
            ("proposal", self.proposal),
            ("prepare", self.prepare),
            ("lock", self.lock),
            ("timeout", self.timeout),
            ("timeout-prepare-qc", self.timeout_prepare_qc),
            ("timeout-certificate", self.timeout_certificate),
            ("certificate-prepare-qc", self.certificate_prepare_qc),
        ] {
            if let Some(view) = view {
                write!(f, " {kind}-view={view}")?;
            }
        }
        Ok(())
    }
}

/// Why a record may not be handed over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The bytes are not an exact record of this key, instance and release.
    Unreadable(RecordError),
    /// The record is above the next height, so the block store lost committed blocks.
    AboveNextHeight(Held),
    /// A block may be in progress at the next height.
    BlockInProgress(Held),
    /// No later view exists.
    LastView(Held),
}

impl From<RecordError> for Refusal {
    fn from(error: RecordError) -> Self {
        Self::Unreadable(error)
    }
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unreadable(error) => write!(f, "unreadable record: {error}"),
            Self::AboveNextHeight(held) => write!(f, "above the next height: {held}"),
            Self::BlockInProgress(held) => write!(f, "a block may be in progress: {held}"),
            Self::LastView(held) => write!(f, "no later view: {held}"),
        }
    }
}

impl std::error::Error for Refusal {}

/// Decode one exact predecessor record into the current type. Only the proposal signature
/// stays unverified: the current certificate digests differ from the ones it covers.
///
/// # Errors
/// [`RecordError`] for anything but a complete canonical record.
pub fn decode(crypto: &dyn Crypto, bytes: &[u8]) -> Result<SafetyRecord, RecordError> {
    if bytes.len() > MAX_RECORD_BYTES {
        return Err(RecordError::TooLarge);
    }
    let split = bytes.len().checked_sub(32).ok_or(RecordError::TooShort)?;
    let (frame, checksum) = bytes.split_at(split);
    if crypto.hash(frame).as_bytes()[..] != checksum[..] {
        return Err(RecordError::Checksum);
    }
    let envelope: Envelope = norito::decode_canonical(frame).map_err(|_| RecordError::Decode)?;
    if envelope.signature_suite != crypto.hash(SIGNATURE_SUITE)
        || envelope.certified_result_contract != crypto.hash(CERTIFIED_RESULT_CONTRACT)
    {
        return Err(RecordError::WrongProtocol);
    }
    let record = SafetyRecord::from(envelope.record);
    record.check_consistency()?;
    if record.key.as_bytes().len() > MAX_KEY_BYTES || !record.prepare_signature_verifies(crypto) {
        return Err(RecordError::Inconsistent);
    }
    Ok(record)
}

/// [`decode`] the record of `key` for `instance`.
///
/// # Errors
/// [`RecordError`] for anything but a complete canonical record of `key` and `instance`.
pub fn read(
    crypto: &dyn Crypto,
    instance: &Hash32,
    key: &PublicKey,
    bytes: &[u8],
) -> Result<SafetyRecord, RecordError> {
    let record = decode(crypto, bytes)?;
    if &record.instance != instance {
        return Err(RecordError::WrongInstance);
    }
    if &record.key != key {
        return Err(RecordError::WrongKey);
    }
    Ok(record)
}

/// What a record at or below the tip, or one with nothing but timeouts at the next
/// height, holds.
fn admit(record: &SafetyRecord, tip_height: u64) -> Result<Held, Refusal> {
    let held = Held::of(record);
    if held.height > tip_height.saturating_add(1) {
        return Err(Refusal::AboveNextHeight(held));
    }
    if held.height > tip_height && !held.only_timeouts() {
        return Err(Refusal::BlockInProgress(held));
    }
    Ok(held)
}

/// Turn the predecessor record in `bytes` into the first current record of the same key,
/// where `tip_height` is the last committed height of its instance.
///
/// At the next height the result reserves a timeout one view above the highest signed one.
/// The key therefore first signs in a view it never signed in, and the validators leave that
/// view together. No certificate of the round is carried. The parent certificate and the
/// scheduling context are carried and must agree with the block store when the core starts.
///
/// A record at or below the tip is carried whole. The core classifies it as past and signs
/// nothing from it. If the store turned out to be shorter, every reservation would still hold.
///
/// # Errors
/// [`Refusal`] when the record is not exact or may belong to a block in progress.
pub fn take_over(
    crypto: &dyn Crypto,
    instance: &Hash32,
    key: &PublicKey,
    bytes: &[u8],
    tip_height: u64,
) -> Result<(Held, Vec<u8>), Refusal> {
    let mut record = read(crypto, instance, key, bytes)?;
    let held = admit(&record, tip_height)?;
    // It covers former certificate digests. The proposal itself stays reserved.
    record.proposal_signature = None;
    if held.height > tip_height {
        record.high_tc = None;
        if let Some(timeout) = record.timeout.as_mut() {
            timeout.view = timeout.view.checked_add(1).ok_or(Refusal::LastView(held))?;
        }
    }
    Ok((held, record.encode(crypto)?))
}

/// The reverse of [`take_over`] for a rollback before the next block exists. `bytes` is the
/// current record. The result is a predecessor record with a timeout one view above every
/// view the current release reserved, or `None` when that release signed nothing at the next
/// height, so the original record still holds.
///
/// The predecessor must not sign at or below the current record's timeout view. A quorum of
/// timeouts without a Prepare certificate justifies a new block in the following view, and
/// a voter does not compare that certificate with its own lock (§4.3). It also repeats its
/// recorded timeout after a restart, hence one view above and not the same view.
///
/// # Errors
/// [`Refusal`] when the record is not exact or may belong to a block in progress.
pub fn give_back(
    crypto: &dyn Crypto,
    instance: &Hash32,
    key: &PublicKey,
    bytes: &[u8],
    tip_height: u64,
) -> Result<(Held, Option<Vec<u8>>), Refusal> {
    let state = super::RecordState::Present(bytes.to_vec());
    let record = super::read_record(crypto, instance, key, &state)?.ok_or(RecordError::Decode)?;
    let held = admit(&record, tip_height)?;
    if held.height <= tip_height {
        return Ok((held, None));
    }
    let above = |view: u64| view.checked_add(1).ok_or(Refusal::LastView(held));
    let timeout = held.timeout.map(above).transpose()?;
    let parent = record.parent_commit_qc.map(certificate);
    let envelope = Envelope {
        signature_suite: crypto.hash(SIGNATURE_SUITE),
        certified_result_contract: crypto.hash(CERTIFIED_RESULT_CONTRACT),
        record: Record {
            instance: record.instance,
            epoch: record.epoch,
            key: record.key,
            height: record.height,
            parent_commit_qc: parent.map(|qc| qc.ok_or(RecordError::Encode)).transpose()?,
            proposal: None,
            proposal_signature: None,
            prepare: None,
            prepare_signature: None,
            timeout: timeout.map(|view| Timeout {
                view,
                high_pqc: None,
            }),
            lock: None,
            high_tc: None,
        },
    };
    let mut bytes = norito::encode_canonical(&envelope).map_err(|_| RecordError::Encode)?;
    let checksum = crypto.hash(&bytes);
    bytes.extend_from_slice(checksum.as_bytes());
    // The predecessor must read exactly this height and view.
    let returned = Held::of(&read(crypto, instance, key, &bytes)?);
    if returned.timeout != timeout || returned.height != held.height {
        return Err(RecordError::Encode.into());
    }
    Ok((held, Some(bytes)))
}

#[cfg(test)]
#[path = "predecessor/tests.rs"]
mod tests;
