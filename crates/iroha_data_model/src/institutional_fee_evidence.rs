//! Complete institutional accounting under the separately selected fee service.
//!
//! These are new wire types. Frozen retail evidence remains byte-for-byte unchanged.
//! The complete portable verifier additionally decodes the original native multisig
//! specification in `iroha_torii_shared`, which owns that dependency boundary.
use std::collections::BTreeMap;

use crate::{
    NetworkId,
    account::AccountId,
    fee_evidence::{FeeEvidenceTrustAnchorV1, FeeEvidenceWindowProofV1},
    institutional_fee::{
        InstitutionalFeeHeadV1, InstitutionalFeeProposalStatusV1, InstitutionalFeeProposalV1,
        InstitutionalFeeReceiptV1, InstitutionalFeeWindowPolicyV1,
        institutional_execution_expectation_hash_v1, protocol_descriptor_v1,
        selector_descriptor_v1,
    },
    institutional_fee_projection::{
        InstitutionalProtocolStateV1, InstitutionalRuntimeSelectionWitnessProofV1,
        MAX_INSTITUTIONAL_MULTISIG_SPEC_BYTES_V1,
    },
    runtime::{
        definition::{BindingV1, DefinitionId, SelectionId},
        lifecycle::RootScopeV1,
    },
};
use iroha_crypto::{Hash, HashOf, MerkleTree};
use iroha_schema::IntoSchema;
use norito::{Decode, Encode};

pub use crate::execution_witness::{
    INSTITUTIONAL_ACCOUNTING_RECORD_TAG_V1, INSTITUTIONAL_ACCOUNTING_WITNESS_KEY_V1,
};
/// This separately enforced corpus uses the existing native per-block fee-record count ceiling.
pub const MAX_INSTITUTIONAL_ACCOUNTING_RECORDS_V1: usize =
    crate::fee_evidence::MAX_FEE_EVIDENCE_RECORDS_V1 as usize;
/// Complete proof frame ceiling, including snapshot, exact originals and 256 siblings.
pub const MAX_INSTITUTIONAL_ACCOUNTING_BLOCK_BYTES_V1: usize =
    crate::fee_evidence::MAX_FEE_EVIDENCE_BLOCK_BYTES_V1;
/// Complete exported window cap, matching the existing offline accounting artifact bound.
pub const MAX_FEE_EVIDENCE_WINDOW_BYTES_V2: usize = 128 * 1024 * 1024;

macro_rules! record {
    ($(#[$m:meta])* pub struct $name:ident { $($(#[$f:meta])* pub $field:ident: $ty:ty,)* }) => {
        #[derive(Debug, Clone, PartialEq, Eq, Encode, Decode, IntoSchema,
            crate::DeriveJsonSerialize, crate::DeriveJsonDeserialize, norito::NoritoSchema)]
        $(#[$m])*
        #[norito(deny_unknown_fields)]
        pub struct $name { $($(#[$f])* pub $field: $ty,)* }
    };
}
record! {
    /// Exact collected receipt joined to its immutable native proposal and original specification.
    #[norito_schema(name = "iroha_data_model::institutional_fee_evidence::InstitutionalFeeEvidenceRecordV1")]
    pub struct InstitutionalFeeEvidenceRecordV1 {
        /// The native receipt committed only after principal and exact fee execution.
        pub receipt: InstitutionalFeeReceiptV1,
        /// Original consent, maker/checker approvals and canonical native MultisigSpec bytes.
        pub proposal: InstitutionalFeeProposalV1,
    }
}
impl InstitutionalFeeEvidenceRecordV1 {
    /// Validate exact original linkage; typed specification/quorum validation is a separate layer.
    /// # Errors
    /// Any changed occurrence, terms, hash, time or terminal state.
    pub fn validate(&self) -> Result<(), String> {
        self.receipt.validate()?;
        self.proposal.validate()?;
        let r = &self.receipt;
        let p = &self.proposal;
        if p.status != InstitutionalFeeProposalStatusV1::Executed
            || p.original_multisig_spec.len() > MAX_INSTITUTIONAL_MULTISIG_SPEC_BYTES_V1
            || r.proposal_id != p.proposal_id
            || r.terms_hash != p.terms_hash
            || r.terms != p.terms
            || r.proposal_transaction_hash != p.proposal_transaction_hash
            || r.proposed_at_ms != p.proposed_at_ms
            || r.proposal_expires_at_ms != p.proposal_expires_at_ms
        {
            return Err("institutional receipt differs from its exact executed original".into());
        }
        Ok(())
    }
    /// Canonical durable receipt identity, independent of display/account string order.
    #[must_use]
    pub fn key(&self) -> (&AccountId, u64) {
        (&self.receipt.account_id, self.receipt.sequence)
    }
    /// Reserved exact key under which validators retain this original record.
    /// # Errors
    /// Canonical identity encoding fails.
    pub fn witness_key(&self) -> Result<Vec<u8>, norito::Error> {
        let mut key = vec![INSTITUTIONAL_ACCOUNTING_RECORD_TAG_V1];
        key.extend_from_slice(
            Hash::new(norito::encode_canonical(&(
                self.receipt.account_id.clone(),
                self.receipt.sequence,
            ))?)
            .as_ref(),
        );
        Ok(key)
    }
}
record! {
    /// Exact end-of-block commitment, including empty corpus and current original receipt heads.
    #[norito_schema(name = "iroha_data_model::institutional_fee_evidence::InstitutionalFeeEvidenceSnapshotV1")]
    pub struct InstitutionalFeeEvidenceSnapshotV1 {
        /// Exact first schema for this separately selected service.
        pub version: u16,
        /// Genesis-derived execution identity.
        pub network_id: NetworkId,
        /// Only the Universal Global root publishes this service.
        pub root_scope: RootScopeV1,
        /// Exact certified height.
        pub evaluated_height: u64,
        /// Exact execution header clock.
        pub evaluated_timestamp_ms: u64,
        /// Exact selected root identity, including containment.
        pub selection_id: SelectionId,
        /// Exact selected service profile.
        pub services_profile_id: DefinitionId,
        /// Immutable fixed protocol descriptor.
        pub protocol_definition_id: DefinitionId,
        /// Selected source-qualified implementation.
        pub implementation_definition_id: DefinitionId,
        /// Exact approve/cancel/propose native bindings, retained even during containment.
        pub bindings: Vec<BindingV1>,
        /// Immutable complete selector definition.
        pub selector_definition_id: DefinitionId,
        /// Complete original selector, retained even under admission containment.
        pub selector: InstitutionalFeeWindowPolicyV1,
        /// Domain-separated exact current closure, without publishing unrelated state.
        pub execution_expectation_hash: Hash,
        /// Complete ordered existing heads for the bounded original selector.
        pub account_heads: Vec<InstitutionalFeeHeadV1>,
        /// Complete ordered block corpus root; zero has a distinct domain-separated root.
        pub records_root: Hash,
        /// Exact number of records, never inferred from absence.
        pub records_count: u32,
    }
}
impl InstitutionalFeeEvidenceSnapshotV1 {
    /// Validate bounded immutable descriptor facts, exact head ordering and zero identity.
    /// # Errors
    /// Invalid scope, descriptor, selector, record count or heads.
    pub fn validate(&self) -> Result<(), String> {
        self.selector.validate().map_err(str::to_owned)?;
        if self.version != 1
            || self.evaluated_height == 0
            || self.root_scope != RootScopeV1::Universal
            || self.network_id != self.selector.network_id
            || self.selection_id.0 == [0; 32]
            || self.services_profile_id.0 == [0; 32]
            || self.implementation_definition_id.0 == [0; 32]
            || self.bindings.len() != 3
            || self
                .bindings
                .iter()
                .map(|binding| binding.wire_id.as_str())
                .ne([
                    "iroha.institutional_fee.approve_payment.v1",
                    "iroha.institutional_fee.cancel_payment.v1",
                    "iroha.institutional_fee.propose_payment.v1",
                ])
            || self.bindings.iter().any(|binding| {
                binding.interface.0 == [0; 32]
                    || binding.implementation != self.implementation_definition_id
            })
            || self.protocol_definition_id
                != protocol_descriptor_v1()
                    .map_err(|e| e.to_string())?
                    .id()
                    .map_err(|e| e.to_string())?
            || self.selector_definition_id
                != selector_descriptor_v1(&self.selector)
                    .map_err(|e| e.to_string())?
                    .id()
                    .map_err(|e| e.to_string())?
            || self.records_count as usize > MAX_INSTITUTIONAL_ACCOUNTING_RECORDS_V1
            || (self.records_count == 0 && self.records_root != empty_root())
            || self.account_heads.len() > self.selector.institutional_multisig_accounts.len()
            || self
                .account_heads
                .windows(2)
                .any(|w| w[0].account_id >= w[1].account_id)
        {
            return Err(
                "institutional accounting snapshot identity or finite bounds differ".into(),
            );
        }
        for head in &self.account_heads {
            head.validate().map_err(str::to_owned)?;
            if self
                .selector
                .institutional_multisig_accounts
                .binary_search(&head.account_id)
                .is_err()
            {
                return Err("institutional head is outside the exact selector".into());
            }
        }
        Ok(())
    }
    /// Bind the complete ordered record set without changing any selected/header fact.
    /// # Errors
    /// Invalid records, duplicates, wrong cut, selector or original closure.
    pub fn bind_records(
        &mut self,
        records: &[InstitutionalFeeEvidenceRecordV1],
    ) -> Result<(), String> {
        if records.len() > MAX_INSTITUTIONAL_ACCOUNTING_RECORDS_V1
            || records.windows(2).any(|w| w[0].key() >= w[1].key())
        {
            return Err("institutional corpus exceeds its count or native order".into());
        }
        for record in records {
            record.validate()?;
            let r = &record.receipt;
            if r.network_id != self.network_id
                || r.recorded_at_height != self.evaluated_height
                || r.recorded_at_ms != self.evaluated_timestamp_ms
                || r.terms.selector_definition_id != self.selector_definition_id
                || r.terms.selector_hash
                    != self.selector.selector_hash().map_err(|e| e.to_string())?
                || r.terms.execution_expectation.services_profile != self.services_profile_id
                || !r.terms.execution_expectation.exact_bindings
                || r.terms
                    .execution_expectation
                    .bindings
                    .iter()
                    .filter(|binding| {
                        self.bindings
                            .iter()
                            .any(|selected| selected.wire_id == binding.wire_id)
                    })
                    .ne(self.bindings.iter())
                || institutional_execution_expectation_hash_v1(&r.terms.execution_expectation)
                    .map_err(|e| e.to_string())?
                    != self.execution_expectation_hash
                || self
                    .selector
                    .institutional_multisig_accounts
                    .binary_search(&r.account_id)
                    .is_err()
            {
                return Err(
                    "institutional receipt belongs to another certified cut or selection".into(),
                );
            }
        }
        let mut tails = BTreeMap::<&AccountId, (u64, Hash)>::new();
        for record in records {
            let r = &record.receipt;
            if let Some((sequence, hash)) = tails.get(&r.account_id) {
                if sequence.checked_add(1) != Some(r.sequence)
                    || r.previous_receipt_hash != Some(*hash)
                {
                    return Err("institutional block corpus skips a receipt-chain original".into());
                }
            }
            tails.insert(
                &r.account_id,
                (r.sequence, r.receipt_hash().map_err(|e| e.to_string())?),
            );
        }
        for (account, (sequence, hash)) in tails {
            let head = self
                .account_heads
                .iter()
                .find(|head| &head.account_id == account)
                .ok_or("institutional block receipt has no ending native head")?;
            if head.sequence != sequence || head.receipt_hash != hash {
                return Err(
                    "institutional block receipt differs from its exact ending head".into(),
                );
            }
        }
        self.records_count = u32::try_from(records.len()).map_err(|_| "record count overflow")?;
        self.records_root = MerkleTree::<InstitutionalFeeEvidenceRecordV1>::root_from_typed_leaves(
            records.iter().map(HashOf::new),
        )
        .map_or_else(empty_root, Hash::from);
        self.validate()
    }
}
fn empty_root() -> Hash {
    Hash::new(b"iroha.institutional_fee.accounting.empty.v1")
}
record! {
    /// Mandatory inclusion of the exact new fixed snapshot under the certified ordinary-write root.
    #[norito_schema(name = "iroha_data_model::institutional_fee_evidence::InstitutionalFeeEvidenceWitnessProofV1")]
    pub struct InstitutionalFeeEvidenceWitnessProofV1 {
        /// Exact reserved key.
        pub key: Vec<u8>,
        /// Canonical bounded snapshot frame.
        pub value: Vec<u8>,
        /// Exactly 256 leaf-to-root sparse siblings.
        pub siblings: Vec<Hash>,
    }
}
impl InstitutionalFeeEvidenceWitnessProofV1 {
    /// Decode the exact bounded original snapshot; missing data is an error.
    /// # Errors
    /// Wrong key/depth, oversized/noncanonical bytes or invalid snapshot.
    pub fn commitment(&self) -> Result<InstitutionalFeeEvidenceSnapshotV1, String> {
        if self.key != INSTITUTIONAL_ACCOUNTING_WITNESS_KEY_V1
            || self.siblings.len() != 256
            || self.value.is_empty()
            || self.value.len() > MAX_INSTITUTIONAL_ACCOUNTING_BLOCK_BYTES_V1
        {
            return Err("institutional accounting witness namespace or bounds differ".into());
        }
        let value: InstitutionalFeeEvidenceSnapshotV1 = norito::decode_canonical_with_limits(
            &self.value,
            norito::canonical_decode_limits(self.value.len()),
        )
        .map_err(|e| e.to_string())?;
        value.validate()?;
        Ok(value)
    }
    /// Check exact ordinary SMT membership, without granting execution authority to raw JSON.
    #[must_use]
    pub fn verify(&self, root: Hash) -> bool {
        if self.commitment().is_err() {
            return false;
        }
        let path = Hash::new(&self.key);
        let mut leaf = vec![0];
        leaf.extend_from_slice(path.as_ref());
        leaf.extend_from_slice(Hash::new(&self.value).as_ref());
        let mut current = Hash::new(leaf);
        for (level, sibling) in self.siblings.iter().enumerate() {
            let bit = 255 - level;
            let (left, right) = if path.as_ref()[bit / 8] & (1_u8 << (bit % 8)) == 0 {
                (current, *sibling)
            } else {
                (*sibling, current)
            };
            let mut bytes = vec![1];
            bytes.extend_from_slice(left.as_ref());
            bytes.extend_from_slice(right.as_ref());
            current = Hash::new(bytes);
        }
        current == root
    }
}
record! {
    /// Every institutional receipt original at one certified block, including an authenticated zero.
    #[norito_schema(name = "iroha_data_model::institutional_fee_evidence::InstitutionalFeeEvidenceBlockProofV1")]
    pub struct InstitutionalFeeEvidenceBlockProofV1 {
        /// Complete corpus commitment under ordinary finality.
        pub snapshot_witness: InstitutionalFeeEvidenceWitnessProofV1,
        /// All records in native account/sequence order.
        pub records: Vec<InstitutionalFeeEvidenceRecordV1>,
    }
}
impl InstitutionalFeeEvidenceBlockProofV1 {
    /// Authenticate full corpus equality and bound the complete canonical proof before consumption.
    /// # Errors
    /// Missing/altered/duplicate originals, wrong root/cut or excessive frame size.
    pub fn verify(&self, root: Hash) -> Result<InstitutionalFeeEvidenceSnapshotV1, String> {
        if self.records.len() > MAX_INSTITUTIONAL_ACCOUNTING_RECORDS_V1
            || norito::canonical_frame_len(self).map_err(|e| e.to_string())?
                > MAX_INSTITUTIONAL_ACCOUNTING_BLOCK_BYTES_V1
            || !self.snapshot_witness.verify(root)
        {
            return Err("institutional complete corpus is unbounded or unauthenticated".into());
        }
        let snapshot = self.snapshot_witness.commitment()?;
        let mut observed = snapshot.clone();
        observed.bind_records(&self.records)?;
        if observed != snapshot {
            return Err("institutional receipt corpus is incomplete or changed".into());
        }
        Ok(snapshot)
    }
}
record! {
    /// Additional exact evidence for the same block as the frozen retail/reward corpus.
    #[norito_schema(name = "iroha_data_model::institutional_fee_evidence::InstitutionalFeeEvidenceAtCutV1")]
    pub struct InstitutionalFeeEvidenceAtCutV1 {
        /// Required same-cut selected-service/runtime witness, including authenticated containment.
        pub runtime_witness: InstitutionalRuntimeSelectionWitnessProofV1,
        /// Required exact corpus, never absent-to-zero substitution.
        pub accounting: InstitutionalFeeEvidenceBlockProofV1,
    }
}
record! {
    /// Separately versioned complete accounting window; no field or variant is added to V1.
    #[norito_schema(name = "iroha_data_model::institutional_fee_evidence::FeeEvidenceWindowProofV2")]
    pub struct FeeEvidenceWindowProofV2 {
        /// Exactly two.
        pub version: u16,
        /// Original unchanged finality, retail/reward evidence, registry and custody shapes.
        pub base: FeeEvidenceWindowProofV1,
        /// One mandatory institutional proof per original block, in exact same order.
        pub institutional: Vec<InstitutionalFeeEvidenceAtCutV1>,
    }
}
impl FeeEvidenceWindowProofV2 {
    /// Verify certified corpus/selection/pricing/conservation linkage.
    ///
    /// This lower-layer check is not the complete consumer API: callers must also use
    /// `iroha_torii_shared`'s opaque verifier to decode the genuine native spec and quorum.
    /// # Errors
    /// Any missing block, wrong original/cut, provenance, receipt chain or custody imbalance.
    pub fn verify_certified_corpus(&self, anchor: &FeeEvidenceTrustAnchorV1) -> Result<(), String> {
        if self.version != 2
            || self.institutional.len() != self.base.blocks.len()
            || self.base.blocks.len() > crate::sumeragi::finality::NATIVE_FINALITY_MAX_BLOCK_COUNT
            || norito::canonical_frame_len(self).map_err(|e| e.to_string())?
                > MAX_FEE_EVIDENCE_WINDOW_BYTES_V2
        {
            return Err("institutional accounting window is missing exact block evidence".into());
        }
        let roots = self.base.verify_records(anchor)?;
        let mut heads = BTreeMap::<AccountId, (u64, Hash)>::new();
        let mut credits = Vec::with_capacity(roots.len());
        let mut occurrences = std::collections::BTreeSet::new();
        for (index, ((block, cut), root)) in self
            .base
            .blocks
            .iter()
            .zip(&self.institutional)
            .zip(roots)
            .enumerate()
        {
            block
                .finality
                .decode_checked(crate::sumeragi_finality::CertifiedResultScope::TairaGlobal)
                .map_err(|e| {
                    format!("institutional accounting requires Global certification: {e}")
                })?;
            let snapshot = cut.accounting.verify(root)?;
            if !cut.runtime_witness.verify(root) {
                return Err(
                    "institutional runtime witness differs from accounting finality".into(),
                );
            }
            let runtime = cut.runtime_witness.commitment()?;
            if snapshot.network_id != anchor.network_id
                || runtime.network_id != anchor.network_id
                || snapshot.root_scope != runtime.root_scope
                || snapshot.evaluated_height != block.finality.height()
                || snapshot.evaluated_timestamp_ms
                    != u64::try_from(block.header().creation_time().as_millis())
                        .map_err(|_| "time overflow")?
                || snapshot.evaluated_height != runtime.evaluated_height
                || snapshot.evaluated_timestamp_ms != runtime.evaluated_timestamp_ms
                || snapshot.selection_id != runtime.selection_id
                || snapshot.services_profile_id != runtime.services_profile_id
            {
                return Err(
                    "institutional evidence differs from exact certified runtime cut".into(),
                );
            }
            if let InstitutionalProtocolStateV1::Selected(selected) =
                &runtime.institutional_protocol
            {
                if snapshot.protocol_definition_id != selected.protocol_definition_id
                    || snapshot.implementation_definition_id
                        != selected.implementation_definition_id
                    || snapshot.selector_definition_id != selected.selector_definition_id
                    || snapshot.selector != selected.selector
                    || snapshot.bindings != selected.bindings
                    || snapshot.execution_expectation_hash != selected.execution_expectation_hash
                {
                    return Err("institutional accounting selector differs from current authenticated runtime".into());
                }
            }
            let mut collected = 0u128;
            for record in &cut.accounting.records {
                let receipt = &record.receipt;
                if !occurrences.insert(receipt.proposal_id) {
                    return Err("institutional occurrence replayed across accounting blocks".into());
                }
                let registry = block
                    .registry
                    .as_ref()
                    .ok_or("institutional collection has no exact pricing registry")?;
                let policy = registry
                    .effective_entry_at(snapshot.evaluated_height, snapshot.evaluated_timestamp_ms)
                    .ok_or("institutional collection has no effective pricing policy")?;
                let terms = &receipt.terms;
                let exact_fee =
                    crate::fastpq::normalized_numeric_to_u64(policy.policy.fee.as_numeric(), 2)
                        .ok_or("institutional price is not exact fee minor units")?;
                if policy.policy.network_id != anchor.network_id
                    || terms.pricing_policy_hash.as_ref() != &policy.policy_hash
                    || terms.pricing_policy_revision != policy.policy.policy_version
                    || terms.fee_minor_units != exact_fee
                    || terms.source_asset_id.definition() != &policy.policy.ds_asset_id
                    || terms.fee_destination_asset_id
                        != crate::asset::AssetId::new(
                            policy.policy.ds_asset_id.clone(),
                            policy.policy.treasury_account_id.clone(),
                        )
                {
                    return Err("institutional collection differs from its exact effective price or treasury".into());
                }
                if index > 0 {
                    let previous = heads.get(&receipt.account_id).copied();
                    if receipt.sequence
                        != previous
                            .map_or(Some(1), |(n, _)| n.checked_add(1))
                            .ok_or("receipt sequence overflow")?
                        || receipt.previous_receipt_hash != previous.map(|(_, hash)| hash)
                    {
                        return Err(
                            "institutional receipt chain omitted or changed an original".into()
                        );
                    }
                    heads.insert(
                        receipt.account_id.clone(),
                        (
                            receipt.sequence,
                            receipt.receipt_hash().map_err(|e| e.to_string())?,
                        ),
                    );
                }
                collected = collected
                    .checked_add(u128::from(receipt.collected_minor_units))
                    .ok_or("institutional sum overflow")?;
            }
            let observed: BTreeMap<_, _> = snapshot
                .account_heads
                .iter()
                .map(|head| (head.account_id.clone(), (head.sequence, head.receipt_hash)))
                .collect();
            if index == 0 {
                heads = observed;
            } else if heads != observed {
                return Err(
                    "institutional ending heads differ from the complete window originals".into(),
                );
            }
            credits.push(collected);
        }
        crate::fee_evidence::verify_conservation_with_institutional_credits(
            self.base
                .blocks
                .iter()
                .zip(credits)
                .map(|(block, credit)| (block.evidence.records.as_slice(), credit)),
        )
    }
}

#[cfg(test)]
#[path = "institutional_fee_evidence_tests.rs"]
mod tests;
