//! Contiguous Global execution finality with a second, independent ML-DSA-65 quorum.
//!
//! The verifier starts with the original signed genesis and one independently selected
//! ML-DSA-65 key per native validator in consensus order. Each boundary's incumbent
//! quorum authorizes the complete ordered key assignment for the next native epoch.
//! Every successor still needs the original Sumeragi CommitQC, availability proof,
//! parent, execution result and schedule checks. A native checkpoint alone cannot seed
//! this verifier. A signing validator must also require the same locally executed
//! decision, independently approve the next key assignment and sign once per height.
//!
//! V1 signs the 48-byte SHA3-384 digest directly with the empty ML-DSA context.
//! The transcript below uses little-endian u64 integers, fixed-width hashes, and a
//! u64 byte length before each variable field. It binds the entire executed wire,
//! native header and result preimage. Valid node-local QC and availability witnesses
//! may differ for one decision, so they are verified separately at every read.

use iroha_crypto::{Algorithm, CryptoOperation, PublicKey, Signature};
use iroha_model_base::topology::is_valid_committee_size;
use iroha_sumeragi::types::quorum;
use sha3::{Digest, Sha3_384};

use super::{
    FinalityError, FinalityReadError, FinalityValidator, SumeragiFinalityProof,
    SumeragiFinalityVerifier, VerifiedSumeragiBlock, malformed, need,
};
use crate::{
    NetworkId,
    block::{SignedBlock, consensus::SumeragiRootScope},
    sumeragi::epoch::ValidatorEpochContextV1,
};

const DOMAIN: &[u8] = b"iroha:sumeragi-global-execution:ml-dsa-65:v1\0";

/// The unique message for a candidate successor and its proposed key transition.
/// This challenge carries no spending authority.
#[derive(Debug, Clone)]
pub struct PqChallengeV1 {
    message: [u8; 48],
    height: u64,
    network: NetworkId,
    keys: Vec<PublicKey>,
    committee: Vec<FinalityValidator>,
}

impl PqChallengeV1 {
    /// Exact ML-DSA-65 input. A successful quorum makes this the new tip digest.
    #[must_use]
    pub const fn message(&self) -> &[u8; 48] {
        &self.message
    }

    /// Native height to which this challenge applies.
    #[must_use]
    pub const fn height(&self) -> u64 {
        self.height
    }

    /// Network derived from the independently selected signed genesis.
    #[must_use]
    pub const fn network_id(&self) -> NetworkId {
        self.network
    }

    /// Incumbent ML-DSA-65 public keys in native slot order.
    #[must_use]
    pub fn keys(&self) -> &[PublicKey] {
        &self.keys
    }

    /// Authenticated native committee in the same order as [`Self::keys`].
    #[must_use]
    pub fn committee(&self) -> &[FinalityValidator] {
        &self.committee
    }

    /// Exact number of unique votes required by the native committee geometry.
    #[must_use]
    pub fn quorum(&self) -> usize {
        quorum(self.keys.len())
    }
}

#[derive(Debug, Clone)]
struct Tip {
    parent: [u8; 48],
    digest: [u8; 48],
    // Only present on the authenticated boundary. The incumbent remains responsible
    // for that height, including when the original proof is supplied again.
    next_keys: Option<Vec<PublicKey>>,
}

/// A bounded, locally verified prefix with no unverified checkpoint import.
/// The original signed genesis and initial ML-DSA-65 assignments are trust anchors.
#[derive(Debug, Clone)]
pub struct SumeragiPqVerifierV1 {
    native: SumeragiFinalityVerifier,
    network: NetworkId,
    genesis: [u8; 48],
    keys: Vec<PublicKey>,
    tip: Option<Tip>,
}

impl SumeragiPqVerifierV1 {
    /// Select the original Global genesis, exact chain label and ordered validator keys.
    /// Callers must authenticate the signed genesis and the initial key pairing
    /// independently of any proof publisher.
    ///
    /// # Errors
    /// Invalid genesis or native committee, wrong network or root, bad chain label,
    /// absent ML-DSA support, an ML-DSA roster under a classical genesis signer,
    /// or an incomplete, duplicate or wrong-suite assignment.
    pub fn new(
        genesis: &SignedBlock,
        network: NetworkId,
        chain: &str,
        validators: Vec<FinalityValidator>,
        station: Vec<PublicKey>,
    ) -> Result<Self, FinalityReadError> {
        need(
            network == NetworkId::from_genesis_hash(genesis.hash())
                && !chain.is_empty()
                && chain.len() <= 1024
                && !chain.chars().any(char::is_control),
            "invalid Global PQ finality network or chain",
        )?;
        Algorithm::MlDsa
            .require_implementation(CryptoOperation::VerifySignature)
            .map_err(malformed)?;
        validate_keys(&station, validators.len())?;
        let native = SumeragiFinalityVerifier::new(genesis, chain, validators)?;
        need(
            native.root_scope() == SumeragiRootScope::Global
                && native.initial_epoch().network_id == network,
            "PQ finality requires the selected Global genesis",
        )?;
        // Native verification has already authenticated the single authority
        // of every genesis transaction and the block's index-zero signature.
        // A native PQ deployment must use that suite at the root as well.
        // Other deployments can still verify supplemental execution votes.
        if native.initial_epoch().committee.iter().any(|member| {
            member.validator.public_key().try_algorithm().ok() == Some(Algorithm::MlDsa)
        }) {
            need(
                genesis.external_transactions().next().is_some_and(|tx| {
                    tx.authority().single_key_algorithm() == Ok(Algorithm::MlDsa)
                }),
                "native ML-DSA finality requires an ML-DSA genesis authority",
            )?;
        }
        let proposal = genesis.canonical_resultless_proposal().map_err(malformed)?;
        let genesis = Sha3_384::digest(proposal.encode_wire().map_err(malformed)?).into();
        Ok(Self {
            native,
            network,
            genesis,
            keys: station,
            tip: None,
        })
    }

    /// Start the prefix with the result-only genesis proof. Its execution becomes
    /// quorum-bound through the first successor. No receipt is issued at height one.
    ///
    /// # Errors
    /// Repeated initialization, a different genesis, or an invalid genesis execution.
    pub fn verify_genesis(
        &mut self,
        proof: &SumeragiFinalityProof,
    ) -> Result<(), FinalityReadError> {
        need(
            self.tip.is_none() && proof.height() == 1,
            "PQ finality requires exactly one initial genesis proof",
        )?;
        let block = self.check_next(proof)?;
        let digest = self.digest(&block, &self.genesis, &self.keys, None)?;
        self.install(block, digest, None)?;
        Ok(())
    }

    /// Check the complete native successor and derive the exact vote input without
    /// advancing either prefix. Only a boundary requires a full next key assignment.
    ///
    /// # Errors
    /// Missing genesis, a gap or replay, an invalid native proof or key transition.
    pub fn challenge(
        &self,
        proof: &SumeragiFinalityProof,
        next_keys: Option<&[PublicKey]>,
    ) -> Result<PqChallengeV1, FinalityReadError> {
        let (_, message) = self.prepare(proof, next_keys)?;
        Ok(PqChallengeV1 {
            message,
            height: proof.height(),
            network: self.network,
            keys: self.signing_keys().to_vec(),
            committee: proof.committee.clone(),
        })
    }

    /// Authenticate the immediate successor and publish it with its key transition.
    /// Slots are zero-based, strictly increasing and must form an exact quorum.
    ///
    /// # Errors
    /// Any challenge refusal or invalid quorum. All refusals leave the prefix intact.
    pub fn verify(
        &mut self,
        proof: &SumeragiFinalityProof,
        next_keys: Option<&[PublicKey]>,
        votes: &[(u8, Signature)],
    ) -> Result<VerifiedSumeragiBlock, FinalityReadError> {
        let (block, message) = self.prepare(proof, next_keys)?;
        verify_votes(self.signing_keys(), &message, votes)?;
        self.install(block, message, next_keys.map(<[PublicKey]>::to_vec))
    }

    /// Reverify a witness of the latest quorum-authenticated execution. This does
    /// not assert that a peer has disclosed the network's newest height.
    ///
    /// # Errors
    /// An empty prefix, genesis, stale proof, invalid native witness, or changed
    /// executed bytes, header, result, committee or transition.
    pub fn verify_retained_tip(
        &self,
        proof: &SumeragiFinalityProof,
    ) -> Result<VerifiedSumeragiBlock, FinalityReadError> {
        let tip = self.tip.as_ref().ok_or_else(missing_genesis)?;
        need(
            proof.height() >= 2 && self.authenticated_height() == Some(proof.height()),
            "PQ finality requires the last quorum-authenticated successor",
        )?;
        let block = self.native.verify_retained_decision(proof)?;
        let digest = self.digest(&block, &tip.parent, &self.keys, tip.next_keys.as_deref())?;
        need(digest == tip.digest, "retained PQ decision differs")?;
        Ok(block)
    }

    /// Local progress, including height one during initialization.
    #[must_use]
    pub fn authenticated_height(&self) -> Option<u64> {
        self.native.authenticated_height()
    }

    /// Keys responsible for the retained height, or the original pins before genesis.
    #[must_use]
    pub fn keys(&self) -> &[PublicKey] {
        &self.keys
    }

    /// Digest of the last admitted decision, including the genesis seed at height one.
    #[must_use]
    pub fn tip_digest(&self) -> Option<&[u8; 48]> {
        self.tip.as_ref().map(|tip| &tip.digest)
    }

    /// True only for a native ML-DSA validator roster pinned from genesis.
    /// The digest relation forbids changes of the native signature suite.
    #[must_use]
    pub fn native_is_mldsa(&self) -> bool {
        self.native.initial_epoch().committee.iter().all(|member| {
            member.validator.public_key().try_algorithm().ok() == Some(Algorithm::MlDsa)
        })
    }

    fn signing_keys(&self) -> &[PublicKey] {
        self.tip
            .as_ref()
            .and_then(|tip| tip.next_keys.as_deref())
            .unwrap_or(&self.keys)
    }

    fn check_next(
        &self,
        proof: &SumeragiFinalityProof,
    ) -> Result<VerifiedSumeragiBlock, FinalityReadError> {
        need(
            self.authenticated_height().unwrap_or(0).checked_add(1) == Some(proof.height()),
            "PQ proof must immediately extend the authenticated prefix",
        )?;
        // Keep the checked graph private until every check, including PQ, succeeds.
        Ok(VerifiedSumeragiBlock(
            self.native.check(proof)?,
            self.native.root_scope(),
        ))
    }

    fn prepare(
        &self,
        proof: &SumeragiFinalityProof,
        next_keys: Option<&[PublicKey]>,
    ) -> Result<(VerifiedSumeragiBlock, [u8; 48]), FinalityReadError> {
        let parent = self.tip_digest().ok_or_else(missing_genesis)?;
        let block = self.check_next(proof)?;
        let digest = self.digest(&block, parent, self.signing_keys(), next_keys)?;
        Ok((block, digest))
    }

    fn install(
        &mut self,
        block: VerifiedSumeragiBlock,
        digest: [u8; 48],
        next_keys: Option<Vec<PublicKey>>,
    ) -> Result<VerifiedSumeragiBlock, FinalityReadError> {
        let parent = self.tip_digest().copied().unwrap_or(self.genesis);
        // The immutable check and this commit share the same exclusive caller.
        // Transfer its original graph through the native publication owner once.
        let verified = self.native.publish_successor::<FinalityReadError>(
            block.height(),
            |_| Ok(block.0),
            || Ok(()),
        )?;
        self.native.retain_recent_decisions(3);
        if let Some(keys) = self.tip.take().and_then(|tip| tip.next_keys) {
            self.keys = keys;
        }
        self.tip = Some(Tip {
            parent,
            digest,
            next_keys,
        });
        Ok(verified)
    }

    fn digest(
        &self,
        block: &VerifiedSumeragiBlock,
        parent: &[u8; 48],
        keys: &[PublicKey],
        next_keys: Option<&[PublicKey]>,
    ) -> Result<[u8; 48], FinalityError> {
        if block.height() > 1 {
            block.verify_global_scope(self.network, self.native.chain_id())?;
        }
        let certificate = block
            .block()
            .commit_certificate()
            .ok_or_else(|| FinalityError("missing native finality certificate".into()))?;
        let mut digest = Sha3_384::new();
        digest.update(DOMAIN);
        digest.update(self.network.as_bytes());
        framed(&mut digest, self.native.chain_id().as_bytes())?;
        digest.update(self.native.instance().0);
        digest.update(self.genesis);
        digest.update(parent);
        digest.update(block.height().to_le_bytes());
        digest.update(block.core_hash().0);
        digest.update(block.result().0);
        framed(&mut digest, certificate.consensus_header())?;
        framed(&mut digest, certificate.result_preimage())?;
        framed(&mut digest, &block.canonical_executed_wire()?)?;
        let schedule = &block.commitment().schedule;
        for epoch in
            std::iter::once(&schedule.current).chain(schedule.boundary.iter().map(|b| &b.next))
        {
            need(
                epoch.committee.iter().all(|m| {
                    let key = m.validator.public_key();
                    (key.try_algorithm().ok() == Some(Algorithm::MlDsa)) == self.native_is_mldsa()
                        && !keys.contains(key)
                        && next_keys.is_none_or(|next| !next.contains(key))
                }),
                "native validator suite changed or a finality key was reused",
            )?;
        }
        bind_rosters(
            &mut digest,
            &schedule.current,
            keys,
            schedule.boundary.as_ref().map(|boundary| &boundary.next),
            next_keys,
        )?;
        Ok(digest.finalize().into())
    }
}

fn missing_genesis() -> FinalityError {
    FinalityError("PQ finality requires the original genesis proof first".into())
}

fn framed(digest: &mut Sha3_384, bytes: &[u8]) -> Result<(), FinalityError> {
    digest.update(u64::try_from(bytes.len()).map_err(malformed)?.to_le_bytes());
    digest.update(bytes);
    Ok(())
}

fn validate_keys(keys: &[PublicKey], size: usize) -> Result<(), FinalityError> {
    need(
        is_valid_committee_size(size) && keys.len() == size,
        "expected one PQ key for each native Global slot",
    )?;
    for (index, key) in keys.iter().enumerate() {
        let (algorithm, bytes) = key.try_to_bytes().map_err(malformed)?;
        need(
            algorithm == Algorithm::MlDsa
                && bytes.len() == iroha_crypto::ML_DSA_65_PUBLIC_KEY_BYTES
                && bytes.iter().any(|&byte| byte != 0)
                && !keys[..index].contains(key),
            "expected unique ML-DSA-65 validator keys",
        )?;
    }
    Ok(())
}

fn bind_rosters(
    digest: &mut Sha3_384,
    current: &ValidatorEpochContextV1,
    keys: &[PublicKey],
    successor: Option<&ValidatorEpochContextV1>,
    next_keys: Option<&[PublicKey]>,
) -> Result<(), FinalityError> {
    bind_epoch(digest, current, keys)?;
    digest.update([u8::from(successor.is_some())]);
    match (successor, next_keys) {
        (None, None) => Ok(()),
        (Some(epoch), Some(keys)) => bind_epoch(digest, epoch, keys),
        _ => Err(FinalityError(
            "PQ keys must transition exactly at native epoch boundaries".into(),
        )),
    }
}

fn bind_epoch(
    digest: &mut Sha3_384,
    epoch: &ValidatorEpochContextV1,
    keys: &[PublicKey],
) -> Result<(), FinalityError> {
    validate_keys(keys, epoch.committee.len())?;
    digest.update(epoch.authorization.epoch.to_le_bytes());
    digest.update(epoch.authorization.first_height.to_le_bytes());
    digest.update(epoch.authorization.last_height.to_le_bytes());
    digest.update(u64::try_from(keys.len()).map_err(malformed)?.to_le_bytes());
    for (member, key) in epoch.committee.iter().zip(keys) {
        framed(
            digest,
            member
                .validator
                .public_key()
                .try_to_bytes()
                .map_err(malformed)?
                .1,
        )?;
        framed(digest, &member.proof_of_possession)?;
        framed(digest, key.try_to_bytes().map_err(malformed)?.1)?;
    }
    Ok(())
}

fn verify_votes(
    keys: &[PublicKey],
    message: &[u8; 48],
    votes: &[(u8, Signature)],
) -> Result<(), FinalityError> {
    need(
        votes.len() == quorum(keys.len())
            && votes.windows(2).all(|pair| pair[0].0 < pair[1].0)
            && votes.iter().all(|(slot, signature)| {
                usize::from(*slot) < keys.len()
                    && signature.payload().len() == iroha_crypto::ML_DSA_65_SIGNATURE_BYTES
            }),
        "expected an exact ordered ML-DSA-65 quorum of distinct validator slots",
    )?;
    for (slot, signature) in votes {
        need(
            signature.verify(&keys[usize::from(*slot)], message).is_ok(),
            "invalid ML-DSA-65 Global finality vote",
        )?;
    }
    Ok(())
}

#[cfg(all(test, feature = "pqc"))]
#[path = "pq_tests.rs"]
mod tests;
