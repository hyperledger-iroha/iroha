//! Selective, consensus-verified transaction finality for restricted dataspaces.

use std::num::{NonZeroU32, NonZeroU64};

use eyre::{Result, eyre};
use iroha_crypto::{Hash, HashOf};
use iroha_data_model::{
    NetworkId,
    block::{
        BlockHeader,
        consensus_v2::{HeightContextId, finality::V2FinalityArtifact},
    },
    bridge::{BridgeFinalityProof, BridgeFinalityVerifier},
    query::CommittedTransaction,
    transaction::{SignedTransaction, TransactionEntrypoint, TransactionResult},
};
use iroha_model_base::topology::{DataSpaceId, LaneId};
use iroha_torii_shared::{
    PipelineTransactionDetailsResponse, native_amx_manifest::NativeAmxScopedTransactionEvidenceV1,
};
use norito::codec::{Decode, Encode};

use super::Client;

const MAX_PROTOCOL4_RECEIPT_BUNDLE_BYTES: usize = 64 * 1024 * 1024;
const PROTOCOL4_RECEIPT_BUNDLE_VERSION: u16 = 1;

/// Externally authenticated starting point for a protocol-4 finality walk.
///
/// This type validates no signer or release by itself. The caller must take all
/// three fields from the same approved, immutable deployment checkpoint or a
/// previously verified and durably retained successor. In particular, the
/// context id must never be copied from an unverified Torii response.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Protocol4FinalityCheckpoint {
    genesis_block_hash: HashOf<BlockHeader>,
    height: NonZeroU64,
    context_id: HeightContextId,
}

impl Protocol4FinalityCheckpoint {
    /// Package one independently trusted genesis and height-context pin.
    #[must_use]
    pub const fn new(
        genesis_block_hash: HashOf<BlockHeader>,
        height: NonZeroU64,
        context_id: HeightContextId,
    ) -> Self {
        Self {
            genesis_block_hash,
            height,
            context_id,
        }
    }

    /// Return the exact genesis-derived network identity.
    #[must_use]
    pub fn network_id(&self) -> NetworkId {
        NetworkId::from_genesis_hash(self.genesis_block_hash)
    }

    /// Return the independently pinned checkpoint height.
    #[must_use]
    pub const fn height(&self) -> NonZeroU64 {
        self.height
    }

    /// Return the independently pinned height-context id.
    #[must_use]
    pub const fn context_id(&self) -> HeightContextId {
        self.context_id
    }
}

/// Replayable evidence for one exact applied transaction, without a trust anchor.
///
/// Persist this bundle with the exact caller-signed transaction bytes and the
/// separately authenticated per-attempt checkpoint. Decoding this bundle is
/// never proof of finality; call [`Self::verify_applied`] after every reload.
#[derive(Clone, Debug, PartialEq, Eq, Decode, Encode, norito::NoritoSchema)]
#[norito(deny_unknown_fields)]
#[norito_schema(name = "iroha::client::Protocol4TransactionProofBundleV1")]
pub struct Protocol4TransactionProofBundleV1 {
    version: u16,
    evidence: NativeAmxScopedTransactionEvidenceV1,
    finality_chain: Vec<BridgeFinalityProof>,
}

impl Protocol4TransactionProofBundleV1 {
    /// Encode one bounded, canonical first-release proof bundle for durable storage.
    ///
    /// # Errors
    /// Returns an error if canonical encoding fails or the bundle exceeds the
    /// fixed first-release storage bound.
    pub fn canonical_bytes(&self) -> Result<Vec<u8>> {
        let bytes = norito::encode_canonical(self)?;
        if bytes.len() > MAX_PROTOCOL4_RECEIPT_BUNDLE_BYTES {
            return Err(eyre!(
                "protocol-4 proof bundle exceeds the fixed byte bound"
            ));
        }
        Ok(bytes)
    }

    /// Decode a bounded canonical bundle as untrusted bytes.
    ///
    /// # Errors
    /// Returns an error for an empty, oversized, or noncanonical payload.
    pub fn from_canonical_bytes(bytes: &[u8]) -> Result<Self> {
        if bytes.is_empty() || bytes.len() > MAX_PROTOCOL4_RECEIPT_BUNDLE_BYTES {
            return Err(eyre!("protocol-4 proof bundle has invalid byte length"));
        }
        let bundle: Self = norito::decode_canonical_with_limits(
            bytes,
            norito::canonical_decode_limits(bytes.len()),
        )
        .map_err(|error| eyre!("protocol-4 proof bundle is not canonical: {error}"))?;
        if bundle.version != PROTOCOL4_RECEIPT_BUNDLE_VERSION {
            return Err(eyre!("protocol-4 proof bundle version is unsupported"));
        }
        Ok(bundle)
    }

    /// Verify this untrusted bundle from the caller's retained independent pin.
    ///
    /// The checkpoint must have been durably associated with this transaction
    /// before dispatch. A successor checkpoint from another completed attempt
    /// cannot verify a transaction at an older height. This method performs no
    /// network I/O and never trusts a checkpoint encoded in the bundle.
    ///
    /// # Errors
    /// Returns a closed error for any network, signature, height, proof-count,
    /// quorum, inclusion, result, or exact dataspace mismatch.
    pub fn verify_applied(
        &self,
        signed: &SignedTransaction,
        checkpoint: &Protocol4FinalityCheckpoint,
        expected_dataspace_id: DataSpaceId,
        max_finality_proofs: NonZeroU32,
    ) -> Result<VerifiedTransactionFinalityReceipt> {
        if self.version != PROTOCOL4_RECEIPT_BUNDLE_VERSION {
            return Err(eyre!("protocol-4 proof bundle version is unsupported"));
        }
        let expected_network_id = checkpoint.network_id();
        if signed.network_id() != Some(&expected_network_id)
            || signed.verify_signature().is_err()
            || self.evidence.witness.entrypoint_hash != signed.hash_as_entrypoint()
            || self.evidence.inclusion.entrypoint_hash != signed.hash_as_entrypoint()
        {
            return Err(eyre!(
                "protocol-4 bundle differs from the signed network input"
            ));
        }
        if expected_dataspace_id == DataSpaceId::UNIVERSAL {
            return Err(eyre!(
                "protocol-4 bundle requires an exact restricted dataspace"
            ));
        }
        let target_height = NonZeroU64::new(self.evidence.witness.block_height)
            .ok_or_else(|| eyre!("protocol-4 bundle has a zero target height"))?;
        let proof_count = target_height
            .get()
            .checked_sub(checkpoint.height.get())
            .and_then(|distance| distance.checked_add(1))
            .ok_or_else(|| eyre!("protocol-4 bundle target precedes the trusted checkpoint"))?;
        if proof_count > u64::from(max_finality_proofs.get())
            || self.finality_chain.len() != usize::try_from(proof_count)?
        {
            return Err(eyre!("protocol-4 bundle has an invalid proof-chain length"));
        }
        let mut verifier =
            BridgeFinalityVerifier::with_context(expected_network_id, checkpoint.context_id);
        for (offset, proof) in self.finality_chain.iter().enumerate() {
            let height = checkpoint
                .height
                .get()
                .checked_add(u64::try_from(offset)?)
                .and_then(NonZeroU64::new)
                .ok_or_else(|| eyre!("protocol-4 bundle proof height overflow"))?;
            if proof.block_header.height() != height
                || proof.finality_artifact.height != height.get()
            {
                return Err(eyre!(
                    "protocol-4 bundle proof height differs from its chain slot"
                ));
            }
            verifier
                .verify(proof)
                .map_err(|error| eyre!("protocol-4 bundle finality failed: {error}"))?;
        }
        let terminal = self
            .finality_chain
            .last()
            .ok_or_else(|| eyre!("protocol-4 bundle has no terminal proof"))?;
        verify_joined_transaction_evidence(
            signed,
            checkpoint,
            expected_dataspace_id,
            target_height,
            terminal,
            &self.evidence,
            &self.finality_chain,
        )
    }
}

/// Successful exact transaction result authenticated by a protocol-4 quorum.
///
/// Fields are private and this capability has no wire decoder. Persist the
/// original proof and trusted checkpoint if a restart must reproduce it; a
/// serialized projection of these getters is not verification evidence.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VerifiedTransactionFinalityReceipt {
    genesis_block_hash: HashOf<BlockHeader>,
    network_id: NetworkId,
    dataspace_id: DataSpaceId,
    lane_id: LaneId,
    signed_transaction_hash: HashOf<SignedTransaction>,
    entrypoint_hash: HashOf<TransactionEntrypoint>,
    result_hash: HashOf<TransactionResult>,
    result: TransactionResult,
    block_height: NonZeroU64,
    block_hash: HashOf<BlockHeader>,
    finality_artifact_hash: HashOf<V2FinalityArtifact>,
    application_manifest_root: Hash,
    context_id: HeightContextId,
    proof_bundle: Protocol4TransactionProofBundleV1,
}

impl VerifiedTransactionFinalityReceipt {
    /// Exact caller-signed transaction identity.
    #[must_use]
    pub const fn signed_transaction_hash(&self) -> HashOf<SignedTransaction> {
        self.signed_transaction_hash
    }

    /// Exact consensus entrypoint identity.
    #[must_use]
    pub const fn entrypoint_hash(&self) -> HashOf<TransactionEntrypoint> {
        self.entrypoint_hash
    }

    /// Hash of the full successful typed result authenticated by the QC.
    #[must_use]
    pub const fn result_hash(&self) -> HashOf<TransactionResult> {
        self.result_hash
    }

    /// Full successful typed result, including native per-leg receipts.
    #[must_use]
    pub const fn result(&self) -> &TransactionResult {
        &self.result
    }

    /// Exact native participant dataspace proven by the AMX route witness.
    #[must_use]
    pub const fn dataspace_id(&self) -> DataSpaceId {
        self.dataspace_id
    }

    /// Exact native participant lane proven by the AMX route witness.
    #[must_use]
    pub const fn lane_id(&self) -> LaneId {
        self.lane_id
    }

    /// Finalized global carrier height and header identity.
    #[must_use]
    pub const fn block_identity(&self) -> (NonZeroU64, HashOf<BlockHeader>) {
        (self.block_height, self.block_hash)
    }

    /// Exact consensus finality artifact that signed the execution commitment.
    #[must_use]
    pub const fn finality_artifact_hash(&self) -> HashOf<V2FinalityArtifact> {
        self.finality_artifact_hash
    }

    /// Exact QC-authenticated Native AMX application manifest root.
    #[must_use]
    pub const fn application_manifest_root(&self) -> Hash {
        self.application_manifest_root
    }

    /// Finalized context for later submissions after this receipt is retained.
    ///
    /// Preserve each older pending attempt's own at-or-before-dispatch trusted
    /// checkpoint; this successor cannot verify a transaction at an earlier
    /// height.
    #[must_use]
    pub const fn next_checkpoint(&self) -> Protocol4FinalityCheckpoint {
        Protocol4FinalityCheckpoint::new(
            self.genesis_block_hash,
            self.block_height,
            self.context_id,
        )
    }

    /// Return the original evidence for durable storage and offline recheck.
    #[must_use]
    pub const fn proof_bundle(&self) -> &Protocol4TransactionProofBundleV1 {
        &self.proof_bundle
    }

    /// Exact genesis-derived network identity.
    #[must_use]
    pub const fn network_id(&self) -> NetworkId {
        self.network_id
    }
}

/// Join already chain-verified finality with exact private transaction and route evidence.
///
/// The only caller is the method below, after its `BridgeFinalityVerifier` has
/// accepted the terminal proof from the externally pinned checkpoint.
pub(super) fn verify_joined_transaction_evidence(
    signed: &SignedTransaction,
    checkpoint: &Protocol4FinalityCheckpoint,
    expected_dataspace_id: DataSpaceId,
    target_height: NonZeroU64,
    proof: &BridgeFinalityProof,
    evidence: &NativeAmxScopedTransactionEvidenceV1,
    finality_chain: &[BridgeFinalityProof],
) -> Result<VerifiedTransactionFinalityReceipt> {
    let network_id = checkpoint.network_id();
    if expected_dataspace_id == DataSpaceId::UNIVERSAL {
        return Err(eyre!(
            "a restricted transaction receipt requires a non-universal dataspace"
        ));
    }
    if signed.network_id() != Some(&network_id) || signed.verify_signature().is_err() {
        return Err(eyre!(
            "submitted transaction does not verify for the trusted network"
        ));
    }
    let signed_transaction_hash = signed.hash();
    let entrypoint_hash = signed.hash_as_entrypoint();
    let inclusion = &evidence.inclusion;
    let details = PipelineTransactionDetailsResponse {
        hash: entrypoint_hash.to_string(),
        transaction: CommittedTransaction {
            block_hash: inclusion.block_hash,
            entrypoint_hash: inclusion.entrypoint_hash,
            entrypoint_proof: inclusion.entrypoint_proof.clone(),
            entrypoint: TransactionEntrypoint::External(signed.clone()),
            output_hash: inclusion.output_hash,
            output_proof: inclusion.output_proof.clone(),
            output: inclusion.output.clone(),
        },
    };
    crate::query::validate_transaction_details_bindings(&details, entrypoint_hash)?;
    let transaction = &details.transaction;
    let TransactionEntrypoint::External(committed) = transaction.entrypoint() else {
        return Err(eyre!(
            "transaction details do not contain an external signed entrypoint"
        ));
    };
    if committed != signed
        || committed.hash() != signed_transaction_hash
        || details.hash != entrypoint_hash.to_string()
        || *transaction.entrypoint_hash() != entrypoint_hash
    {
        return Err(eyre!(
            "transaction details differ from the exact caller-signed transaction"
        ));
    }
    if proof.block_header.height() != target_height
        || proof.finality_artifact.height != target_height.get()
        || *transaction.block_hash() != proof.block_header.hash()
    {
        return Err(eyre!(
            "transaction details differ from the verified finality carrier"
        ));
    }
    let execution = &proof.finality_artifact.commit_qc.execution_commitment;
    if !transaction.verify_selective_in_authenticated_execution(
        &network_id,
        &proof.block_header,
        execution,
    ) {
        return Err(eyre!(
            "transaction input and typed output do not verify under the finality QC"
        ));
    }
    if transaction.result().is_err() {
        return Err(eyre!("finalized transaction result is a rejection"));
    }
    let result_hash = transaction.result().hash();
    let finality_artifact_hash = HashOf::new(&proof.finality_artifact);
    let witness = &evidence.witness;
    witness
        .verify_for_transaction(
            execution,
            expected_dataspace_id,
            target_height,
            proof.block_header.hash(),
            entrypoint_hash,
            result_hash,
            transaction.entrypoint_proof().leaf_index(),
            finality_artifact_hash,
        )
        .map_err(|error| eyre!("Native AMX route witness failed: {error:?}"))?;
    let receipt = VerifiedTransactionFinalityReceipt {
        genesis_block_hash: checkpoint.genesis_block_hash,
        network_id,
        dataspace_id: expected_dataspace_id,
        lane_id: witness.leaf.lane_id,
        signed_transaction_hash,
        entrypoint_hash,
        result_hash,
        result: transaction.result().clone(),
        block_height: target_height,
        block_hash: proof.block_header.hash(),
        finality_artifact_hash,
        application_manifest_root: witness.manifest_root,
        context_id: proof.finality_artifact.context_id(),
        proof_bundle: Protocol4TransactionProofBundleV1 {
            version: PROTOCOL4_RECEIPT_BUNDLE_VERSION,
            evidence: evidence.clone(),
            finality_chain: finality_chain.to_vec(),
        },
    };
    let _ = receipt.proof_bundle.canonical_bytes()?;
    Ok(receipt)
}

impl Client {
    /// Fetch and verify one exact successful restricted-dataspace transaction.
    ///
    /// The signed scoped response supplies only an untrusted target-height
    /// locator. The SDK checks every height from the caller's external
    /// checkpoint through that target, then joins the caller-supplied signed
    /// transaction to a selective typed result and its Native AMX dataspace
    /// witness. The caller must set an absolute request deadline and a positive
    /// maximum proof count; an incomplete walk, unknown admission outcome, or
    /// missing route proof fails closed. This method never submits or resubmits
    /// a transaction.
    ///
    /// # Errors
    /// Returns a closed error for missing trust/deadline, wrong network or
    /// dataspace, proof gaps, invalid quorum/finality, incorrect transaction
    /// identity, rejected execution, missing authorization, or a route witness
    /// that does not bind the exact QC.
    pub fn get_verified_protocol4_transaction_finality_receipt(
        &self,
        signed: &SignedTransaction,
        checkpoint: &Protocol4FinalityCheckpoint,
        expected_dataspace_id: DataSpaceId,
        max_finality_proofs: NonZeroU32,
    ) -> Result<VerifiedTransactionFinalityReceipt> {
        if self.http_transport.deadline().is_none() {
            return Err(eyre!(
                "protocol-4 receipt verification requires an absolute request deadline"
            ));
        }
        self.ensure_activation_evidence_deadline()?;
        let expected_network_id = checkpoint.network_id();
        if self.network_id != expected_network_id
            || signed.network_id() != Some(&expected_network_id)
            || signed.verify_signature().is_err()
        {
            return Err(eyre!(
                "protocol-4 checkpoint, SDK, and transaction networks differ"
            ));
        }
        if expected_dataspace_id == DataSpaceId::UNIVERSAL {
            return Err(eyre!(
                "protocol-4 receipt requires an exact restricted dataspace"
            ));
        }
        self.ensure_data_model_compatibility()?;
        let entrypoint_hash = signed.hash_as_entrypoint();
        let evidence = self
            .get_native_amx_scoped_transaction_evidence(entrypoint_hash, expected_dataspace_id)
            .map_err(|error| eyre!("signed Native AMX scoped evidence unavailable: {error}"))?;
        self.ensure_activation_evidence_deadline()?;
        if evidence.witness.entrypoint_hash != entrypoint_hash
            || evidence.inclusion.entrypoint_hash != entrypoint_hash
        {
            return Err(eyre!(
                "scoped transaction evidence differs from the caller-signed transaction"
            ));
        }
        let target_height = NonZeroU64::new(evidence.witness.block_height)
            .ok_or_else(|| eyre!("scoped transaction evidence has a zero target height"))?;
        let proof_count = target_height
            .get()
            .checked_sub(checkpoint.height.get())
            .and_then(|distance| distance.checked_add(1))
            .ok_or_else(|| eyre!("transaction target precedes the trusted checkpoint"))?;
        if proof_count > u64::from(max_finality_proofs.get()) {
            return Err(eyre!(
                "transaction finality exceeds the caller's proof-walk bound"
            ));
        }
        let mut verifier =
            BridgeFinalityVerifier::with_context(expected_network_id, checkpoint.context_id);
        let mut finality_chain = Vec::new();
        for offset in 0..proof_count {
            let height = NonZeroU64::new(checkpoint.height.get() + offset)
                .ok_or_else(|| eyre!("protocol-4 proof height overflow"))?;
            let proof = self.get_next_bridge_finality_proof(height, &mut verifier)?;
            finality_chain.push(proof);
            self.ensure_activation_evidence_deadline()?;
        }
        let proof = finality_chain
            .last()
            .ok_or_else(|| eyre!("empty protocol-4 finality chain"))?;
        verify_joined_transaction_evidence(
            signed,
            checkpoint,
            expected_dataspace_id,
            target_height,
            proof,
            &evidence,
            &finality_chain,
        )
    }
}
