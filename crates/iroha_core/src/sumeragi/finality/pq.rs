//! Validator-local ML-DSA-65 votes over executed, durable Sumeragi decisions.
//!
//! Provision one dedicated key and one private directory per validator and network.
//! A validator may resume only with the original directory. Never clone a signing
//! key across machines, restore an earlier directory image, or recreate the lock
//! for a used key. If the latest signing state is lost, retire the key.
//!
//! Use [`PqFinalitySignerV1::sign_frame`] to publish a bounded vote. Untrusted
//! mirrors may relay these frames to a [`PqVoteCollectorV1`] for an independently
//! selected proof. No mirror chooses a branch, roster or signing request.

pub mod archive;
pub mod publisher;
mod transport;
pub use transport::{PqVoteCollectorV1, PqVoteErrorV1};

pub mod service;

use std::{fs::File, io, num::NonZeroUsize, path::Path, sync::Mutex};

use iroha_crypto::{Algorithm, KeyPair, PublicKey, Signature};
use iroha_data_model::{
    NetworkId,
    query::error::QueryExecutionFail,
    sumeragi_finality::{
        FinalityReadError, SumeragiFinalityProof,
        pq::{PqChallengeV1, SumeragiPqVerifierV1},
    },
};
use iroha_fs::{PrivateDirectory, PublishMode};

use super::{CertifiedChain, NodeIdentity, ProofError, proof_from_certified};
use crate::{execution_attempt::ExecutionAttemptError, state::StateReadOnly};

const OWNER: &str = "pq-finality.lock";
const STATE: &str = "pq-finality.norito";
// The record has two public keys, a network and at most one fixed-size intent.
const MAX_RECORD_BYTES: usize = 8 * 1024;

/// A refused local vote. No signature is released on any error.
#[derive(Debug, thiserror::Error)]
pub enum PqSigningErrorV1 {
    /// Private storage is unavailable, busy or has changed ownership.
    #[error("PQ finality signing storage: {0}")]
    Storage(#[from] io::Error),
    /// The existing signing record is missing required data, corrupt or changed.
    #[error("PQ finality signing record is invalid or changed")]
    Record,
    /// The installed keys do not match the local identity or the authenticated seat.
    #[error("PQ finality requires a local consensus validator and its dedicated ML-DSA-65 key")]
    Identity,
    /// The verifier has no authenticated successor, or State and Kura disagree.
    #[error("no matching durable executed successor for PQ finality")]
    Source,
    /// The native reader rejected the local block or deferred acquisition.
    #[error(transparent)]
    Native(#[from] ProofError),
    /// The contiguous portable verifier refused the proof or roster.
    #[error(transparent)]
    Finality(#[from] FinalityReadError),
    /// A vote would regress or disagree with the retained signing decision.
    #[error("PQ finality vote conflicts with durable signing intent")]
    Conflict,
    /// Signing or self-verification failed after reserving the decision.
    #[error("ML-DSA-65 signing or verification failed: {0}")]
    Signature(#[from] iroha_crypto::Error),
}

type Result<T> = std::result::Result<T, PqSigningErrorV1>;

#[derive(Clone, Copy, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::sumeragi::finality::pq::IntentV1")]
struct IntentV1 {
    height: u64,
    slot: u8,
    message: [u8; 48],
}

#[derive(Clone, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::sumeragi::finality::pq::RecordV1")]
struct RecordV1 {
    network: NetworkId,
    validator: PublicKey,
    signing_key: PublicKey,
    last: Option<IntentV1>,
}

impl RecordV1 {
    fn read(directory: &PrivateDirectory) -> Result<Self> {
        let bytes = directory.read(STATE, MAX_RECORD_BYTES)?;
        let record: Self =
            norito::decode_canonical(&bytes).map_err(|_| PqSigningErrorV1::Record)?;
        if record.last.is_some_and(|vote| vote.height < 2) {
            return Err(PqSigningErrorV1::Record);
        }
        Ok(record)
    }

    fn persist(&self, directory: &PrivateDirectory, mode: PublishMode) -> Result<()> {
        let bytes = norito::encode_canonical(self).map_err(|_| PqSigningErrorV1::Record)?;
        if bytes.len() > MAX_RECORD_BYTES {
            return Err(PqSigningErrorV1::Record);
        }
        directory.write_atomic(STATE, &bytes, mode)?;
        Ok(())
    }

    fn intent(&self, challenge: &PqChallengeV1) -> Result<IntentV1> {
        if challenge.network_id() != self.network {
            return Err(PqSigningErrorV1::Source);
        }
        let seat = challenge
            .committee()
            .iter()
            .position(|validator| validator.public_key == self.validator)
            .filter(|&seat| challenge.keys().get(seat) == Some(&self.signing_key))
            .ok_or(PqSigningErrorV1::Identity)?;
        Ok(IntentV1 {
            height: challenge.height(),
            slot: u8::try_from(seat).map_err(|_| PqSigningErrorV1::Identity)?,
            message: *challenge.message(),
        })
    }

    // The contiguous verifier may have advanced without our participation.
    // At the same height only the original vote is legal, including its slot.
    fn reserve(
        &mut self,
        directory: &PrivateDirectory,
        vote: IntentV1,
        parent: &[u8; 48],
    ) -> Result<()> {
        if let Some(last) = self.last {
            if last == vote {
                return Ok(());
            }
            if vote.height <= last.height
                || (vote.height.checked_sub(1) == Some(last.height) && parent != &last.message)
            {
                return Err(PqSigningErrorV1::Conflict);
            }
        }
        let mut next = self.clone();
        next.last = Some(vote);
        next.persist(directory, PublishMode::Replace)?;
        *self = next;
        Ok(())
    }
}

/// Exclusive local signer for one validator's dedicated ML-DSA-65 key.
///
/// Keep this handle for the lifetime of the signer. The process lock uses a
/// separate file so replacing the signing record cannot release ownership.
pub struct PqFinalitySignerV1 {
    directory: PrivateDirectory,
    owner: File,
    record: Mutex<RecordV1>,
    key_pair: KeyPair,
}

// The only source for both the signer and the polling publisher. A local
// candidate lives within one State read and is never supplied by a mirror.
struct LocalCandidate {
    target: NonZeroUsize,
    proof: SumeragiFinalityProof,
    challenge: PqChallengeV1,
    parent: [u8; 48],
}

impl LocalCandidate {
    fn read(
        view: &impl StateReadOnly,
        verifier: &SumeragiPqVerifierV1,
        next_keys: Option<&[PublicKey]>,
        beacon: Option<&[u8]>,
    ) -> Result<Self> {
        Self::read_while(view, verifier, next_keys, beacon, &|| true)
    }

    fn read_while(
        view: &impl StateReadOnly,
        verifier: &SumeragiPqVerifierV1,
        next_keys: Option<&[PublicKey]>,
        beacon: Option<&[u8]>,
        ready: &dyn Fn() -> bool,
    ) -> Result<Self> {
        let height = verifier
            .authenticated_height()
            .and_then(|height| height.checked_add(1))
            .filter(|&height| height >= 2)
            .ok_or(PqSigningErrorV1::Source)?;
        let parent = *verifier.tip_digest().ok_or(PqSigningErrorV1::Source)?;
        let target = usize::try_from(height)
            .ok()
            .and_then(NonZeroUsize::new)
            .ok_or(PqSigningErrorV1::Source)?;
        let proof = current_proof(view, verifier, target, height, ready)?;
        let challenge = verifier.challenge_with_beacon(&proof, next_keys, beacon)?;
        if challenge.height() != height
            || challenge.network_id() != *view.network_id()
            || challenge.committee() != proof.committee.as_slice()
        {
            return Err(PqSigningErrorV1::Source);
        }
        Ok(Self {
            target,
            proof,
            challenge,
            parent,
        })
    }
}

impl PqFinalitySignerV1 {
    /// Provision a fresh, previously unused signing key in an empty private directory.
    ///
    /// # Errors
    /// Refuses unsupported algorithms, existing contents or uncertain durability.
    /// Do not use this method for restart or recovery.
    pub fn create(
        path: &Path,
        network_id: NetworkId,
        identity: &NodeIdentity,
        key_pair: KeyPair,
    ) -> Result<Self> {
        Self::create_for_validator(path, network_id, identity.node_id.public_key(), key_pair)
    }

    /// Enroll a new, unused signing key offline before the validator starts.
    /// Pin the native public key independently. The running validator must
    /// match the same identity when it reopens the durable signing record.
    ///
    /// # Errors
    /// As for [`Self::create`]. Never provision a previously used key here.
    pub fn create_for_validator(
        path: &Path,
        network_id: NetworkId,
        validator: &PublicKey,
        key_pair: KeyPair,
    ) -> Result<Self> {
        check_algorithms(validator, &key_pair)?;
        let directory = PrivateDirectory::open_or_create(path)?;
        if !directory.entries(1)?.is_empty() {
            return Err(PqSigningErrorV1::Record);
        }
        let owner = directory.create_lock(OWNER)?;
        owner.try_lock().map_err(io::Error::from)?;
        directory.require_same_lock(OWNER, &owner)?;
        let record = RecordV1 {
            network: network_id,
            validator: validator.clone(),
            signing_key: key_pair.public_key().clone(),
            last: None,
        };
        record.persist(&directory, PublishMode::CreateNew)?;
        directory.sync()?;
        directory.require_same_lock(OWNER, &owner)?;
        Ok(Self {
            directory,
            owner,
            record: Mutex::new(record),
            key_pair,
        })
    }

    /// Resume with the original validator identity, signing key and durable state.
    ///
    /// # Errors
    /// Missing storage, an active writer, a changed identity or corrupt state
    /// prevents startup. This method never initializes or repairs missing files.
    pub fn open(path: &Path, identity: &NodeIdentity, key_pair: KeyPair) -> Result<Self> {
        check_algorithms(identity.node_id.public_key(), &key_pair)?;
        let directory = PrivateDirectory::open(path)?;
        let owner = directory.open_existing_lock(OWNER)?;
        owner.try_lock().map_err(io::Error::from)?;
        directory.require_same_lock(OWNER, &owner)?;
        let record = RecordV1::read(&directory)?;
        if &record.validator != identity.node_id.public_key()
            || &record.signing_key != key_pair.public_key()
        {
            return Err(PqSigningErrorV1::Identity);
        }
        // Reconcile a rename that could have completed just before an earlier
        // process stopped. No exact retry can sign until the name is durable.
        directory.sync()?;
        directory.require_same_lock(OWNER, &owner)?;
        Ok(Self {
            directory,
            owner,
            record: Mutex::new(record),
            key_pair,
        })
    }

    /// Sign the immediate successor of the locally authenticated PQ prefix.
    ///
    /// The caller supplies a verifier anchored to the configured genesis roster.
    /// Supply only the locally selected next roster at an epoch handoff. No remote
    /// block, height or digest is accepted. Returns the original local proof, the
    /// authenticated zero-based validator slot and its signature.
    ///
    /// # Errors
    /// Refuses an unavailable or mismatched original execution, an unverified
    /// transition, a different seat, equivocation or any storage/signing error.
    /// On an ambiguous write, reopen the original directory and retry the same
    /// decision. A reserved vote remains binding even when signing fails.
    pub fn sign(
        &self,
        view: &impl StateReadOnly,
        verifier: &SumeragiPqVerifierV1,
        next_keys: Option<&[PublicKey]>,
    ) -> Result<(SumeragiFinalityProof, u8, Signature)> {
        self.sign_with_beacon(view, verifier, next_keys, None)
    }

    /// Sign only after authenticating the original public beacon frame required
    /// by this height in the local durable native execution.
    ///
    /// # Errors
    /// Same signing errors as [`Self::sign`], including missing or extraneous evidence.
    pub fn sign_with_beacon(
        &self,
        view: &impl StateReadOnly,
        verifier: &SumeragiPqVerifierV1,
        next_keys: Option<&[PublicKey]>,
        beacon: Option<&[u8]>,
    ) -> Result<(SumeragiFinalityProof, u8, Signature)> {
        let candidate = LocalCandidate::read(view, verifier, next_keys, beacon)?;
        let (vote, signature) = self.sign_reserved(view, &candidate)?;
        Ok((candidate.proof, vote.slot, signature))
    }

    fn sign_reserved(
        &self,
        view: &impl StateReadOnly,
        candidate: &LocalCandidate,
    ) -> Result<(IntentV1, Signature)> {
        // Serialize the check, durable reservation and signature as one local
        // operation. A crash between reservation and signing permits only retry.
        let mut record = self.record.lock().map_err(|_| PqSigningErrorV1::Record)?;
        self.recheck(&record)?;
        let challenge = &candidate.challenge;
        let vote = record.intent(challenge)?;
        require_durable(view, candidate.target, &candidate.proof)?;
        record.reserve(&self.directory, vote, &candidate.parent)?;
        self.recheck(&record)?;
        let signature = Signature::try_new(self.key_pair.private_key(), challenge.message())?;
        signature.verify(self.key_pair.public_key(), challenge.message())?;
        self.directory.require_same_lock(OWNER, &self.owner)?;
        Ok((vote, signature))
    }

    fn recheck(&self, record: &RecordV1) -> Result<()> {
        self.directory.require_same_lock(OWNER, &self.owner)?;
        if &RecordV1::read(&self.directory)? != record {
            return Err(PqSigningErrorV1::Record);
        }
        Ok(())
    }
}

fn check_algorithms(validator: &PublicKey, key_pair: &KeyPair) -> Result<()> {
    if !matches!(
        validator.try_algorithm(),
        Ok(Algorithm::BlsNormal | Algorithm::MlDsa)
    ) || validator == key_pair.public_key()
        || key_pair.algorithm() != Algorithm::MlDsa
    {
        return Err(PqSigningErrorV1::Identity);
    }
    Ok(())
}

// Cold recovery may need a long reverse walk. Check for revocation before
// admitting each original frame and before reserving a new signing intent.
pub(super) fn require_ready(
    ready: &dyn Fn() -> bool,
) -> std::result::Result<(), ExecutionAttemptError<QueryExecutionFail>> {
    if ready() {
        Ok(())
    } else {
        Err(ExecutionAttemptError::Deferred(
            ivm::error::ExecutionDeferral::VerificationCancelled.into(),
        ))
    }
}

pub(super) fn native_read_error(error: ExecutionAttemptError<QueryExecutionFail>) -> ProofError {
    match error {
        ExecutionAttemptError::Rejected(error) => ProofError::NativeExecution(error),
        ExecutionAttemptError::Deferred(local) => ProofError::Deferred(local),
    }
}

// Every caller immediately verifies the returned proof or challenge against
// the same contiguous verifier. Only the pinned archive can select this suffix.
fn current_proof(
    view: &impl StateReadOnly,
    verifier: &SumeragiPqVerifierV1,
    target: NonZeroUsize,
    height: u64,
    ready: &dyn Fn() -> bool,
) -> Result<SumeragiFinalityProof> {
    use iroha_data_model::sumeragi_finality::pq::{TAIRA_CHAIN_ID_V1, TAIRA_NETWORK_ID_V1};
    let Some(encoding) = verifier.taira_encoding_boundary() else {
        return original_proof(view, target, height, ready);
    };
    if view.network_id().as_bytes() != &TAIRA_NETWORK_ID_V1
        || view.chain_id().as_ref() != TAIRA_CHAIN_ID_V1
        || view.kura().taira_encoding_boundary() != Some(encoding)
        || height <= encoding.last_archived
        || verifier
            .authenticated_height()
            .and_then(|h| h.checked_add(1))
            != Some(height)
    {
        return Err(PqSigningErrorV1::Source);
    }
    execution_proof(view, target, height, ready)
}

// Start at the authenticated local State tip or its execution checkpoint.
// Stop at the target receipt. The contiguous portable verifier already owns
// the authenticated parent, even when that parent uses the historical format.
#[inline(never)]
fn execution_proof(
    view: &impl StateReadOnly,
    target: NonZeroUsize,
    height: u64,
    ready: &dyn Fn() -> bool,
) -> Result<SumeragiFinalityProof> {
    use iroha_data_model::{
        block::consensus::SumeragiRootScope, sumeragi_finality::FinalityValidator,
    };
    let mut current = None;
    view.canonical_history()
        .visit_executed_backwards_from_checkpoints(
            target,
            target,
            |_, _| require_ready(ready),
            |receipt| {
                current = Some(receipt);
                Ok(core::ops::ControlFlow::Break(()))
            },
        )
        .map_err(native_read_error)?;
    let receipt = current.ok_or(PqSigningErrorV1::Source)?;
    if height < 2 || receipt.height() != height || receipt.root_scope() != SumeragiRootScope::Global
    {
        return Err(PqSigningErrorV1::Source);
    }
    let proof = SumeragiFinalityProof {
        block_header: receipt.block().header(),
        block_wire: receipt
            .block()
            .encode_wire()
            .map_err(|error| ProofError::Encoding(error.to_string()))?,
        committee: receipt
            .commitment()
            .schedule
            .current
            .committee
            .iter()
            .map(|member| FinalityValidator {
                public_key: member.validator.public_key().clone(),
                proof_of_possession: member.proof_of_possession.clone(),
            })
            .collect(),
    };
    if !proof
        .decode_checked(receipt.root_scope().into())?
        .matches_native_execution_decision(
            &receipt.block_hash(),
            receipt.core_hash().0,
            receipt.result().0,
            receipt.commitment(),
        )
    {
        return Err(PqSigningErrorV1::Source);
    }
    Ok(proof)
}

// This State-only reader authenticates both header and execution result through
// the original publication tip and checks the target's native QC and availability.
#[inline(never)]
fn original_proof(
    view: &impl StateReadOnly,
    target: NonZeroUsize,
    height: u64,
    ready: &dyn Fn() -> bool,
) -> Result<SumeragiFinalityProof> {
    if target.get() > view.block_hashes().len() {
        return Err(PqSigningErrorV1::Source);
    }
    let chain = CertifiedChain::new(view).map_err(ProofError::from)?;
    let certified = chain
        .certified_from_execution_checkpoints(target, |_, _| require_ready(ready))
        .map_err(native_read_error)?;
    Ok(proof_from_certified(certified, height)?)
}

fn require_durable(
    view: &impl StateReadOnly,
    target: NonZeroUsize,
    proof: &SumeragiFinalityProof,
) -> Result<()> {
    let hash = proof.block_header.hash();
    if view.block_hashes().get(target.get() - 1) != Some(&hash)
        || view
            .kura()
            .exact_durable_blocks_count()
            .map_err(|_| PqSigningErrorV1::Source)?
            < target.get()
        || view.kura().get_durable_block_hash(target) != Some(hash)
    {
        return Err(PqSigningErrorV1::Source);
    }
    Ok(())
}

#[cfg(test)]
mod tests;
