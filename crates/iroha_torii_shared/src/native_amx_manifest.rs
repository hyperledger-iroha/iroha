//! Exact Native AMX dataspace witness for one committed transaction.
//!
//! The server is only a witness source. A client must authenticate the supplied
//! execution commitment through independent protocol-4 finality before using
//! this leaf to bind a transaction to a restricted dataspace.

use std::num::NonZeroU64;

use iroha_crypto::{Hash, HashOf, MerkleProof, MerkleTree, MerkleTreeCommitment};
use iroha_data_model::{
    block::{
        BlockHeader,
        consensus_v2::{
            ExecutionCommitment, NATIVE_AMX_APPLICATION_MANIFEST_VERSION,
            NativeAmxApplicationManifestLeafV1, finality::V2FinalityArtifact,
        },
        execution_output::ExecutionOutputV1,
    },
    transaction::signed::{TransactionEntrypoint, TransactionResult},
};
use iroha_model_base::topology::DataSpaceId;
use norito::derive::{JsonDeserialize, JsonSerialize, NoritoDeserialize, NoritoSerialize};

/// Exact selective input/output inclusion without the signed transaction payload.
///
/// A scoped reader supplies the signed transaction independently. The SDK
/// reconstructs the complete `CommittedTransaction` from that input and these
/// proofs, then verifies both roots against an authenticated protocol-4 QC.
#[derive(
    JsonDeserialize, JsonSerialize, NoritoDeserialize, NoritoSerialize, Debug, Clone, PartialEq, Eq,
)]
#[norito(deny_unknown_fields)]
#[derive(norito::NoritoSchema)]
#[norito_schema(
    name = "iroha_torii_shared::native_amx_manifest::NativeAmxScopedTransactionInclusionV1"
)]
pub struct NativeAmxScopedTransactionInclusionV1 {
    /// Canonical carrier header identity.
    pub block_hash: HashOf<BlockHeader>,
    /// Exact requested input identity, without its signed payload.
    pub entrypoint_hash: HashOf<TransactionEntrypoint>,
    /// Selective path to the QC-authenticated external-input tree.
    pub entrypoint_proof: MerkleProof<TransactionEntrypoint>,
    /// Hash of the one full typed Network output.
    pub output_hash: HashOf<ExecutionOutputV1>,
    /// Selective path to the QC-authenticated typed-output tree.
    pub output_proof: MerkleProof<ExecutionOutputV1>,
    /// One exact typed output, including its result and owned completions.
    pub output: ExecutionOutputV1,
}

/// Response to one signed, dataspace-scoped query for a caller-supplied transaction.
#[derive(
    JsonDeserialize, JsonSerialize, NoritoDeserialize, NoritoSerialize, Debug, Clone, PartialEq, Eq,
)]
#[norito(deny_unknown_fields)]
#[derive(norito::NoritoSchema)]
#[norito_schema(
    name = "iroha_torii_shared::native_amx_manifest::NativeAmxScopedTransactionEvidenceV1"
)]
pub struct NativeAmxScopedTransactionEvidenceV1 {
    /// Selective input and full typed output, without the signed input payload.
    pub inclusion: NativeAmxScopedTransactionInclusionV1,
    /// Exact restricted route, all-member disclosure authorization, and QC path.
    pub witness: NativeAmxApplicationManifestWitnessV1,
}

/// One result-bearing Native AMX manifest leaf and its global CommitQC path.
#[derive(
    JsonDeserialize, JsonSerialize, NoritoDeserialize, NoritoSerialize, Debug, Clone, PartialEq, Eq,
)]
#[norito(deny_unknown_fields)]
#[derive(norito::NoritoSchema)]
#[norito_schema(
    name = "iroha_torii_shared::native_amx_manifest::NativeAmxApplicationManifestWitnessV1"
)]
pub struct NativeAmxApplicationManifestWitnessV1 {
    /// Exact canonical application carrier height.
    pub block_height: u64,
    /// Requested source transaction identity.
    pub entrypoint_hash: HashOf<TransactionEntrypoint>,
    /// Requested deterministic result identity.
    pub result_hash: HashOf<TransactionResult>,
    /// Complete canonical participant-route leaf. Other member hashes are
    /// disclosed only after the route checks their read authorization.
    pub leaf: NativeAmxApplicationManifestLeafV1,
    /// Zero-based position of this route leaf in the global manifest.
    pub leaf_index: u32,
    /// Inclusion path to the global execution commitment.
    pub proof: MerkleProof<NativeAmxApplicationManifestLeafV1>,
    /// Exact root carried by the global execution commitment.
    pub manifest_root: Hash,
    /// Exact nonzero leaf count carried by the global execution commitment.
    pub manifest_leaf_count: u32,
    /// Hash of the independently persisted, canonical finality artifact.
    pub finality_artifact_hash: HashOf<V2FinalityArtifact>,
}

/// An exact binding required for a protocol-4 dataspace claim is absent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeAmxManifestWitnessError {
    /// The response is structurally invalid or does not match the authenticated QC.
    InvalidCommitment,
    /// The carrier, finality artifact, or transaction identity differs.
    IdentityMismatch,
    /// The route does not name the caller's expected dataspace.
    DataspaceMismatch,
    /// The exact input/result pair is absent or duplicated in the route leaf.
    MemberMismatch,
}

impl NativeAmxApplicationManifestWitnessV1 {
    /// Verify the sole selected member and route against an independently
    /// authenticated protocol-4 execution commitment and finality artifact.
    ///
    /// This verifies neither the QC signature nor the caller's read permission;
    /// the SDK and Torii respectively own those separate checks.
    pub fn verify_for_transaction(
        &self,
        execution: &ExecutionCommitment,
        expected_dataspace: DataSpaceId,
        block_height: NonZeroU64,
        block_hash: HashOf<BlockHeader>,
        entrypoint_hash: HashOf<TransactionEntrypoint>,
        result_hash: HashOf<TransactionResult>,
        input_index: u32,
        finality_artifact_hash: HashOf<V2FinalityArtifact>,
    ) -> Result<(), NativeAmxManifestWitnessError> {
        use NativeAmxManifestWitnessError as Failure;
        if execution.validate().is_err()
            || self.leaf.validate().is_err()
            || execution.native_amx_application_manifest_version
                != NATIVE_AMX_APPLICATION_MANIFEST_VERSION
            || self.manifest_leaf_count == 0
            || self.leaf_index >= self.manifest_leaf_count
            || self.proof.leaf_index() != self.leaf_index
            || self.manifest_root != execution.native_amx_application_manifest_root
            || self.manifest_leaf_count != execution.native_amx_application_manifest_count
            || self.leaf.executed_block_wire_hash != execution.executed_block_wire_hash
        {
            return Err(Failure::InvalidCommitment);
        }
        let root = HashOf::<MerkleTree<NativeAmxApplicationManifestLeafV1>>::from_untyped_unchecked(
            self.manifest_root,
        );
        let leaf_count = NonZeroU64::new(u64::from(self.manifest_leaf_count))
            .ok_or(Failure::InvalidCommitment)?;
        if !self.proof.verify(
            &HashOf::new(&self.leaf),
            &MerkleTreeCommitment::new(root, leaf_count),
        ) {
            return Err(Failure::InvalidCommitment);
        }
        if self.block_height != block_height.get()
            || self.leaf.application_block_height != block_height.get()
            || self.leaf.application_block_hash != block_hash
            || self.entrypoint_hash != entrypoint_hash
            || self.result_hash != result_hash
            || self.finality_artifact_hash != finality_artifact_hash
        {
            return Err(Failure::IdentityMismatch);
        }
        if self.leaf.dataspace_id != expected_dataspace {
            return Err(Failure::DataspaceMismatch);
        }
        let members = self.leaf.members.iter().filter(|member| {
            member.entrypoint_index == u64::from(input_index)
                && member.entrypoint_hash == entrypoint_hash
                && member.result_hash == result_hash
        });
        if members.count() != 1 {
            return Err(Failure::MemberMismatch);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_data_model::block::consensus_v2::NativeAmxApplicationManifestMemberV1;
    use iroha_model_base::topology::LaneId;

    fn fixture() -> (
        NativeAmxApplicationManifestWitnessV1,
        ExecutionCommitment,
        HashOf<BlockHeader>,
    ) {
        let entrypoint_hash =
            HashOf::from_untyped_unchecked(Hash::new(b"Native AMX exact entrypoint"));
        let result_hash = HashOf::from_untyped_unchecked(Hash::new(b"Native AMX exact result"));
        let block_hash = HashOf::from_untyped_unchecked(Hash::new(b"Native AMX carrier header"));
        let wire_hash = Hash::new(b"Native AMX result-bearing wire");
        let leaf = NativeAmxApplicationManifestLeafV1 {
            version: NATIVE_AMX_APPLICATION_MANIFEST_VERSION,
            lane_id: LaneId::new(2),
            dataspace_id: DataSpaceId::new(3),
            lane_incarnation: Hash::new(b"Native AMX lane incarnation"),
            participant_height: 1,
            participant_view: 1,
            predecessor_height: 0,
            predecessor_descriptor_hash: None,
            descriptor_hash: Hash::new(b"Native AMX descriptor"),
            proposal_hash: Hash::new(b"Native AMX proposal"),
            settlement_hash: HashOf::from_untyped_unchecked(Hash::new(b"Native AMX settlement")),
            previous_native_settlement_hash: None,
            members: vec![NativeAmxApplicationManifestMemberV1 {
                entrypoint_index: 4,
                source_id: [0x42; Hash::LENGTH],
                entrypoint_hash,
                result_hash,
            }],
            application_block_height: 21,
            application_block_hash: block_hash,
            executed_block_wire_hash: wire_hash,
        };
        leaf.validate().expect("canonical Native AMX leaf");
        let tree = [HashOf::new(&leaf)].into_iter().collect::<MerkleTree<_>>();
        let root = Hash::from(tree.root().expect("nonempty Native AMX tree"));
        let ordinary_root = Hash::new(b"Native AMX ordinary state root");
        let execution =
            ExecutionCommitment::new_with_native_amx_application_manifest_without_merge_carrier(
                Hash::new(b"Native AMX parent root"),
                ordinary_root,
                ordinary_root,
                None,
                0,
                NATIVE_AMX_APPLICATION_MANIFEST_VERSION,
                root,
                1,
                128,
                wire_hash,
            )
            .expect("canonical Native AMX execution commitment");
        let witness = NativeAmxApplicationManifestWitnessV1 {
            block_height: 21,
            entrypoint_hash,
            result_hash,
            leaf,
            leaf_index: 0,
            proof: tree.get_proof(0).expect("Native AMX leaf path"),
            manifest_root: root,
            manifest_leaf_count: 1,
            finality_artifact_hash: HashOf::from_untyped_unchecked(Hash::new(
                b"Native AMX finality artifact",
            )),
        };
        (witness, execution, block_hash)
    }

    fn verify(
        witness: &NativeAmxApplicationManifestWitnessV1,
        execution: &ExecutionCommitment,
        block_hash: HashOf<BlockHeader>,
    ) -> Result<(), NativeAmxManifestWitnessError> {
        witness.verify_for_transaction(
            execution,
            DataSpaceId::new(3),
            NonZeroU64::new(21).unwrap(),
            block_hash,
            witness.entrypoint_hash,
            witness.result_hash,
            4,
            witness.finality_artifact_hash,
        )
    }

    #[test]
    fn exact_qc_manifest_witness_roundtrips_and_verifies() {
        let (witness, execution, block_hash) = fixture();
        assert_eq!(verify(&witness, &execution, block_hash), Ok(()));
        let framed = norito::encode_canonical(&witness).expect("canonical witness frame");
        let decoded: NativeAmxApplicationManifestWitnessV1 =
            norito::decode_canonical(&framed).expect("canonical witness decode");
        assert_eq!(decoded, witness);
        let json = norito::json::to_value(&witness).expect("witness JSON");
        let decoded: NativeAmxApplicationManifestWitnessV1 =
            norito::json::from_value(json).expect("witness JSON decode");
        assert_eq!(decoded, witness);
    }

    #[test]
    fn qc_manifest_witness_rejects_every_independent_binding_substitution() {
        let (witness, execution, block_hash) = fixture();
        let mut changed = witness.clone();
        changed.leaf.dataspace_id = DataSpaceId::new(4);
        assert_eq!(
            verify(&changed, &execution, block_hash),
            Err(NativeAmxManifestWitnessError::InvalidCommitment)
        );
        assert_eq!(
            witness.verify_for_transaction(
                &execution,
                DataSpaceId::new(4),
                NonZeroU64::new(21).unwrap(),
                block_hash,
                witness.entrypoint_hash,
                witness.result_hash,
                4,
                witness.finality_artifact_hash,
            ),
            Err(NativeAmxManifestWitnessError::DataspaceMismatch)
        );
        changed = witness.clone();
        changed.block_height = 22;
        assert_eq!(
            verify(&changed, &execution, block_hash),
            Err(NativeAmxManifestWitnessError::IdentityMismatch)
        );
        changed = witness.clone();
        changed.manifest_leaf_count = 2;
        assert_eq!(
            verify(&changed, &execution, block_hash),
            Err(NativeAmxManifestWitnessError::InvalidCommitment)
        );
        changed = witness.clone();
        changed.manifest_root = Hash::new(b"substituted Native AMX root");
        assert_eq!(
            verify(&changed, &execution, block_hash),
            Err(NativeAmxManifestWitnessError::InvalidCommitment)
        );
        changed = witness.clone();
        changed.leaf.members[0].result_hash =
            HashOf::from_untyped_unchecked(Hash::new(b"substituted Native AMX result"));
        assert_eq!(
            verify(&changed, &execution, block_hash),
            Err(NativeAmxManifestWitnessError::InvalidCommitment)
        );
        assert_eq!(
            witness.verify_for_transaction(
                &execution,
                DataSpaceId::new(3),
                NonZeroU64::new(21).unwrap(),
                block_hash,
                witness.entrypoint_hash,
                witness.result_hash,
                5,
                witness.finality_artifact_hash,
            ),
            Err(NativeAmxManifestWitnessError::MemberMismatch)
        );
        let wrong_finality =
            HashOf::from_untyped_unchecked(Hash::new(b"substituted Native AMX finality"));
        assert_eq!(
            witness.verify_for_transaction(
                &execution,
                DataSpaceId::new(3),
                NonZeroU64::new(21).unwrap(),
                block_hash,
                witness.entrypoint_hash,
                witness.result_hash,
                4,
                wrong_finality,
            ),
            Err(NativeAmxManifestWitnessError::IdentityMismatch)
        );
    }
}
