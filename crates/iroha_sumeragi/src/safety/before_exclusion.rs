//! Exact, one-time hand-over of safety records with the release before exclusion witnesses.
//!
//! That release wrote the suite identity `v2` and every current field except
//! [`RecordedProposal::exclusion`] and [`SafetyRecord::alternate_tc`]. It never signed over an
//! exclusion, and an absent one adds no byte to the attachment digest (§3.3). Each of its
//! reservations, signatures and certificates therefore keeps its exact meaning when both
//! fields are absent. Nothing is dropped, raised or signed, in either direction.
//!
//! A start never calls this. The offline step converts a record only while its node is
//! stopped, and replaces the file atomically, so one record exists for a key at any time.
//! Nothing here writes a file.

use super::{
    BLS_SIGNATURE_SUITE, CERTIFIED_RESULT_CONTRACT, MAX_RECORD_BYTES, ML_DSA_SIGNATURE_SUITE,
    RecordError, RecordedProposal, RecordedTimeout, RecordedVote, SafetyRecord,
};
use crate::{
    crypto::Crypto,
    message::{Qc, TimeoutCert},
    types::{EpochId, Hash32, PublicKey, Signature},
};

const FORMER_BLS_SIGNATURE_SUITE: &[u8] = b"sumeragi/safety/signature-suite/v2\0SHA-256(preimage)\0BLS_SIG_BLS12381G2_XMD:SHA-256_SSWU_RO_POP_\0consensus-and-rs16-allowlist/v1";
const FORMER_ML_DSA_SIGNATURE_SUITE: &[u8] = b"sumeragi/safety/signature-suite/v2\0ML-DSA-65\0iroha.sumeragi.consensus.v1\0detached-roster-order\0consensus-and-rs16-allowlist/v1";

fn former_suite(key: &PublicKey) -> &'static [u8] {
    if key.is_mldsa() {
        FORMER_ML_DSA_SIGNATURE_SUITE
    } else {
        FORMER_BLS_SIGNATURE_SUITE
    }
}

#[derive(norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_sumeragi::SafetyRecordEnvelope")]
struct Envelope {
    signature_suite: Hash32,
    certified_result_contract: Hash32,
    record: Record,
}

#[derive(norito::Encode, norito::Decode)]
struct Proposal {
    view: u64,
    block_hash: Hash32,
    justify: Option<TimeoutCert>,
}

#[derive(norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_sumeragi::SafetyRecord")]
struct Record {
    instance: Hash32,
    epoch: EpochId,
    key: PublicKey,
    height: u64,
    parent_commit_qc: Option<Qc>,
    proposal: Option<Proposal>,
    proposal_signature: Option<Signature>,
    prepare: Option<RecordedVote>,
    prepare_signature: Option<Signature>,
    timeout: Option<RecordedTimeout>,
    lock: Option<Qc>,
    high_tc: Option<TimeoutCert>,
    first_prepare: Option<(RecordedVote, Signature)>,
}

impl From<Record> for SafetyRecord {
    fn from(record: Record) -> Self {
        Self {
            instance: record.instance,
            epoch: record.epoch,
            key: record.key,
            height: record.height,
            parent_commit_qc: record.parent_commit_qc,
            proposal: record.proposal.map(|proposal| RecordedProposal {
                view: proposal.view,
                block_hash: proposal.block_hash,
                justify: proposal.justify,
                exclusion: None,
            }),
            proposal_signature: record.proposal_signature,
            prepare: record.prepare,
            prepare_signature: record.prepare_signature,
            timeout: record.timeout,
            lock: record.lock,
            high_tc: record.high_tc,
            alternate_tc: None,
            first_prepare: record.first_prepare,
        }
    }
}

/// `None` when the record holds an exclusion witness, which the former layout cannot carry.
fn former(record: SafetyRecord) -> Option<Record> {
    if record.alternate_tc.is_some()
        || record
            .proposal
            .as_ref()
            .is_some_and(|proposal| proposal.exclusion.is_some())
    {
        return None;
    }
    Some(Record {
        instance: record.instance,
        epoch: record.epoch,
        key: record.key,
        height: record.height,
        parent_commit_qc: record.parent_commit_qc,
        proposal: record.proposal.map(|proposal| Proposal {
            view: proposal.view,
            block_hash: proposal.block_hash,
            justify: proposal.justify,
        }),
        proposal_signature: record.proposal_signature,
        prepare: record.prepare,
        prepare_signature: record.prepare_signature,
        timeout: record.timeout,
        lock: record.lock,
        high_tc: record.high_tc,
        first_prepare: record.first_prepare,
    })
}

/// Decode one exact former record with every check that a start applies to a current one.
fn decode(crypto: &dyn Crypto, bytes: &[u8]) -> Result<SafetyRecord, RecordError> {
    if bytes.len() > MAX_RECORD_BYTES {
        return Err(RecordError::TooLarge);
    }
    let split = bytes.len().checked_sub(32).ok_or(RecordError::TooShort)?;
    let (frame, checksum) = bytes.split_at(split);
    if crypto.hash(frame).as_bytes()[..] != checksum[..] {
        return Err(RecordError::Checksum);
    }
    let envelope: Envelope = norito::decode_canonical(frame).map_err(|_| RecordError::Decode)?;
    if envelope.signature_suite != crypto.hash(former_suite(&envelope.record.key))
        || envelope.certified_result_contract != crypto.hash(CERTIFIED_RESULT_CONTRACT)
    {
        return Err(RecordError::WrongProtocol);
    }
    let record = SafetyRecord::from(envelope.record);
    record.check_consistency()?;
    if !record.prepare_signature_verifies(crypto) || !record.proposal_signature_verifies(crypto) {
        return Err(RecordError::Inconsistent);
    }
    Ok(record)
}

/// Decode the former record in `bytes` and return it with its current encoding. The caller
/// compares the instance and the key with the place where it found the record.
///
/// # Errors
/// [`RecordError`] for anything but a complete, consistent former record. A current record is
/// refused, so a repeated call cannot convert twice.
pub fn adopt(crypto: &dyn Crypto, bytes: &[u8]) -> Result<(SafetyRecord, Vec<u8>), RecordError> {
    let record = decode(crypto, bytes)?;
    let current = record.encode(crypto)?;
    Ok((record, current))
}

/// The reverse of [`adopt`], for a return to the former release. It carries everything this
/// release has signed since.
///
/// # Errors
/// [`RecordError`] for anything but a complete, consistent current record, and
/// [`RecordError::Encode`] when it holds an exclusion witness.
pub fn give_back(
    crypto: &dyn Crypto,
    bytes: &[u8],
) -> Result<(SafetyRecord, Vec<u8>), RecordError> {
    let record = SafetyRecord::decode(crypto, bytes)?;
    let suite = former_suite(&record.key);
    let envelope = Envelope {
        signature_suite: crypto.hash(suite),
        certified_result_contract: crypto.hash(CERTIFIED_RESULT_CONTRACT),
        record: former(record.clone()).ok_or(RecordError::Encode)?,
    };
    let mut frame = norito::encode_canonical(&envelope).map_err(|_| RecordError::Encode)?;
    let checksum = crypto.hash(&frame);
    frame.extend_from_slice(checksum.as_bytes());
    Ok((record, frame))
}

const _: () = assert!(
    FORMER_BLS_SIGNATURE_SUITE.len() == BLS_SIGNATURE_SUITE.len()
        && FORMER_ML_DSA_SIGNATURE_SUITE.len() == ML_DSA_SIGNATURE_SUITE.len()
);
