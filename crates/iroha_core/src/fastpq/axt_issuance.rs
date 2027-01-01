//! Turn one finalized source call into signed AXT spends: check, prove, then sign.
//!
//! An operator exports an [`AxtIssuanceBundleV1`] from a replayed node State. Checking and
//! proving need no key; only [`VerifiedAxtIssuanceV1::sign`] uses the issuer key. Nothing here
//! submits a transaction, reserves a handle counter or grants spend authority: redemption
//! checks the source, the proof, the signatures and every current value again.

use std::collections::BTreeMap;

use fastpq_prover::{
    AXT_DEFAULT_PARAMETER, TransitionBatch, axt_proof_blob_from_bound_batch,
    bind_axt_batch_with_proof_metadata,
    gadgets::public_transfer_statement::{PublicTransferLimits, TransferSmtBuildLimits},
    set_axt_remote_spend_claims, set_axt_source_transfer_occurrences, transition_batch_from_model,
    verify_axt_bound_batch,
};
use iroha_allocation::{AllocationBudget, AllocationRefusal};
use iroha_crypto::{Hash, HashOf, KeyPair, PublicKey};
use iroha_data_model::{
    block::BlockHeader,
    fastpq::{
        FastpqExecutionEffectKindV1, FastpqPublicInputs, FastpqPublicTransferDeltaV1,
        FastpqTransitionBatch, TRANSFER_TRANSCRIPTS_METADATA_KEY, TransferTranscript,
    },
    nexus::{
        AssetHandleDraft, AxtAnchoredSpendDraftV1, AxtAnchoredSpendPairErrorV1,
        AxtAnchoredSpendPairV1, AxtAnchoredSpendV1, AxtAnchoredSpendValidationErrorV1,
        AxtDescriptor, AxtEffectBinding, AxtFastpqBinding, AxtFinalizedSpendAnchorV1,
        AxtHandleIssuerContextV1, AxtHandleReplayKey, AxtProofEnvelope, AxtRemoteSpendClaimV1,
        AxtSourceEvidenceV1, AxtSourceSuccessReceiptV1, AxtSourceTransferOccurrenceV1,
        AxtSpendNonceV1, GroupBinding, HandleBudget, HandleSubject,
        MAX_AXT_FINALIZED_TRANSACTION_WIRE_BYTES_V1, MAX_AXT_FINALIZED_TRANSACTIONS_V1, ProofBlob,
        RemoteSpendIntent, SpendOp, axt_source_transfer_digest_v1,
        compute_remote_spend_claim_commitment_v1, validate_descriptor,
    },
    smart_contract::ContractArtifactId,
};
use iroha_model_base::topology::LaneId;
use iroha_primitives::numeric::Quantity;
use mv::storage::StorageReadOnly as _;
use norito::{
    codec::{Decode, Encode},
    derive::{JsonDeserialize, JsonSerialize},
};

use super::{FastpqSourceOpeningBuildLimits, quantity_statement_from_finalized_transcripts};
use crate::{
    nexus::space_directory::{AxtIssuerResolutionError, resolve_axt_issuer_binding},
    smartcontracts::{
        code::registered_manifest::RegisteredManifest,
        ivm::{host_profile, profile},
    },
    state::{
        FinalizedAxtSourceTransferErrorV1, State, StateReadOnly as _, WorldReadOnly as _,
        consensus_lane_dataspace_at_height, transfer_leg_matches,
    },
};

/// Largest canonical bundle or unsigned issuance file.
pub const MAX_AXT_ISSUANCE_FRAME_BYTES_V1: usize = 8 * 1024 * 1024;
/// Bounds of one offline source read. They admit every block the network can certify, unlike
/// the smaller bounds of a caller that serves requests.
const MAX_SOURCE_WRITES: usize = 1 << 20;
const MAX_SOURCE_WRITE_BYTES: usize = 256 * 1024 * 1024;
const MAX_SOURCE_ENTRIES: u32 = 65_536;
const _: () = assert!(MAX_SOURCE_ENTRIES as usize == MAX_AXT_FINALIZED_TRANSACTIONS_V1);
/// The source manifest holds only counts and digests.
const MAX_SOURCE_MANIFEST_BYTES: usize = 4 * 1024;
/// Most transfers one source call may contain to be issued as spends.
const MAX_TRANSFERS: usize = 2;

/// Authenticated facts of one successful source call and its original transfer transcripts.
#[derive(Debug, Clone, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::fastpq::AxtTransferEvidenceV1")]
#[norito(decode_fields)]
pub struct AxtTransferEvidenceV1 {
    /// Finalized source block that every spend names.
    pub anchor: AxtFinalizedSpendAnchorV1,
    /// Success receipt recorded by the source execution.
    pub receipt: AxtSourceSuccessReceiptV1,
    /// Openings and committee certificate to carry with each spend.
    pub evidence: AxtSourceEvidenceV1,
    /// Original transfer transcripts of the call, in execution order.
    pub transcripts: Vec<TransferTranscript>,
}

/// Issuing authority read at one State tip. Advisory: redemption reads it again.
#[derive(Debug, Clone, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::fastpq::AxtIssuanceAuthorityV1")]
#[norito(decode_fields)]
pub struct AxtIssuanceAuthorityV1 {
    /// Height of the block these values were read after.
    pub observed_height: u64,
    /// Hash of that block.
    pub observed_block: HashOf<BlockHeader>,
    /// Ledger slot of that block.
    pub observed_slot: u64,
    /// Exact context both issuer signatures commit to.
    pub context: AxtHandleIssuerContextV1,
    /// Key that must sign the handles and the spends.
    pub issuer_public_key: PublicKey,
    /// Lane the current policy selects.
    pub target_lane: LaneId,
    /// Current authorization generation.
    pub handle_era: u64,
    /// Next handle counter of the asset's data space.
    pub next_handle_counter: u64,
    /// Catalog alias of the asset's data space.
    pub source_dataspace: String,
    /// Deployed contract that will redeem the spends.
    pub target: ContractArtifactId,
    /// Length of one ledger slot in milliseconds.
    pub slot_length_ms: u64,
    /// Largest clock skew a handle may request, in milliseconds.
    pub max_clock_skew_ms: u64,
}

/// Everything the proving machine needs from the node.
#[derive(Debug, Clone, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::fastpq::AxtIssuanceBundleV1")]
#[norito(decode_fields)]
pub struct AxtIssuanceBundleV1 {
    /// Finalized source call.
    pub source: AxtTransferEvidenceV1,
    /// Current issuing authority.
    pub authority: AxtIssuanceAuthorityV1,
}

/// Terms the issuer chooses. Spends with equal terms share one cumulative budget.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Encode,
    Decode,
    JsonSerialize,
    JsonDeserialize,
    norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_core::fastpq::AxtIssuanceTermsV1")]
#[norito(deny_unknown_fields)]
pub struct AxtIssuanceTermsV1 {
    /// Descriptor the redeeming contract passes to `axt::begin`.
    pub descriptor: AxtDescriptor,
    /// Cumulative and per-use allowance.
    pub budget: HandleBudget,
    /// Composability group of the handles.
    pub group_binding: GroupBinding,
    /// Counter of the first handle, or `None` for the exported next counter.
    /// Name it when an earlier issuance for this data space is not redeemed yet.
    #[norito(required)]
    pub first_handle_counter: Option<u64>,
    /// Last ledger slot in which the spends can be redeemed.
    pub expiry_slot: u64,
    /// Clock skew the handles request, in milliseconds.
    #[norito(required)]
    pub max_clock_skew_ms: Option<u32>,
}

/// Failure to check, prove or sign an issuance. No spend exists after a failure.
#[derive(Debug, thiserror::Error)]
pub enum AxtIssuanceErrorV1 {
    /// The anchor, receipt, opening or context of the bundle disagree.
    #[error("AXT issuance source mismatch: {0}")]
    SourceMismatch(&'static str),
    /// Only a call with one or two transfers can be issued.
    #[error("AXT issuance needs a source call with one or two transfers, found {0}")]
    TransferCount(usize),
    /// The transcripts differ from the certified quantity effects.
    #[error("AXT issuance transcripts differ from the certified quantity effects")]
    TranscriptMismatch,
    /// All transfers must move one asset incarnation inside its own data space.
    #[error("AXT issuance transfers must all move one asset inside its data space")]
    MixedAssets,
    /// One proof carries one amount.
    #[error("AXT issuance of two transfers needs equal amounts")]
    UnequalAmounts,
    /// The amount is zero, fractional or wider than 128 bits.
    #[error("AXT issuance needs a positive whole amount that fits 128 bits")]
    UnsupportedAmount,
    /// A chosen term cannot be redeemed.
    #[error("AXT issuance terms are invalid: {0}")]
    InvalidTerms(&'static str),
    /// Current State lacks a value the spends must name.
    #[error("AXT issuance authority is missing: {0}")]
    MissingAuthority(&'static str),
    /// The source call has no complete certified evidence.
    #[error("AXT issuance source cannot be read: {0}")]
    Source(FinalizedAxtSourceTransferErrorV1),
    /// The data space's current issuer could not be resolved.
    #[error("AXT issuer resolution failed: {0}")]
    Issuer(#[from] AxtIssuerResolutionError),
    /// The proof tree memory could not be reserved.
    #[error("AXT issuance memory reservation failed: {0}")]
    Allocation(#[from] AllocationRefusal),
    /// Another proof is being produced in this process. Retry unchanged.
    #[error("another FASTPQ proof is in progress; retry the unchanged request")]
    ProducerBusy,
    /// The prover or proof verifier refused the statement.
    #[error("AXT issuance proof failed: {0}")]
    Prover(fastpq_prover::Error),
    /// The values around the proof differ from the ones it was made for.
    #[error("AXT issuance proof does not match its transfers, terms and authority")]
    ArtifactMismatch,
    /// The key is not the data space's current issuer key.
    #[error("the signing key is not the exported issuer key")]
    IssuerKeyMismatch,
    /// Signing the handle failed.
    #[error("AXT handle signing failed: {0}")]
    Handle(iroha_crypto::Error),
    /// The signed spend is inconsistent.
    #[error("AXT spend signing failed: {0}")]
    Spend(AxtAnchoredSpendValidationErrorV1),
    /// The signed spends fail the checks the redeeming host applies.
    #[error("the signed AXT spends fail the redemption checks: {0}")]
    Redemption(ivm::VMError),
    /// Two spends do not fit one contract argument.
    #[error("AXT spend pair failed: {0}")]
    Pair(AxtAnchoredSpendPairErrorV1),
    /// A file exceeds [`MAX_AXT_ISSUANCE_FRAME_BYTES_V1`].
    #[error("AXT issuance file has {0} bytes, more than {MAX_AXT_ISSUANCE_FRAME_BYTES_V1}")]
    TooLarge(usize),
    /// Canonical encoding or decoding failed.
    #[error("AXT issuance encoding failed: {0}")]
    Codec(#[from] norito::Error),
}

use AxtIssuanceErrorV1 as Error;

fn prover_error(error: fastpq_prover::Error) -> Error {
    match error {
        fastpq_prover::Error::ProducerBusy => Error::ProducerBusy,
        error => Error::Prover(error),
    }
}

/// Encode one issuance file within the shared size limit.
///
/// # Errors
/// Returns the encoding error or [`AxtIssuanceErrorV1::TooLarge`].
pub fn encode_axt_issuance_v1<T: norito::NoritoSerialize>(value: &T) -> Result<Vec<u8>, Error> {
    let bytes = norito::encode_canonical(value)?;
    if bytes.len() > MAX_AXT_ISSUANCE_FRAME_BYTES_V1 {
        return Err(Error::TooLarge(bytes.len()));
    }
    Ok(bytes)
}

impl AxtIssuanceBundleV1 {
    /// Check that the source call and the authority belong together and can be issued.
    ///
    /// # Errors
    /// Refuses an inconsistent bundle, a count other than one or two transfers, mixed assets
    /// and unequal, zero, fractional or oversized amounts.
    pub fn validate(&self) -> Result<(), Error> {
        self.checked().map(|_| ())
    }

    /// The ordered transfers and their common amount.
    fn checked(&self) -> Result<(Vec<&Leg>, u128), Error> {
        check_source(self)?;
        let legs = check_transfers(&self.source)?;
        if legs[0].source.asset.incarnation != self.authority.context.asset_definition_incarnation {
            return Err(Error::SourceMismatch("asset registration"));
        }
        let amount = &legs[0].amount;
        let committed = Some(amount)
            .filter(|amount| amount.scale() == 0)
            .and_then(|amount| amount.as_numeric().try_mantissa_u128())
            .filter(|amount| *amount != 0)
            .ok_or(Error::UnsupportedAmount)?;
        Ok((legs, committed))
    }
}

impl State {
    /// Collect one finalized source call and its current issuing authority for `target`.
    ///
    /// This is the complete node side of issuing, for a stopped node's replayed State. It
    /// re-reads the certified prefix up to `finalized_height`, so it can take minutes. It
    /// writes nothing, uses no key and grants no authority.
    ///
    /// # Errors
    /// Refuses absent or rejected calls, missing evidence, missing authority and calls that
    /// cannot be issued.
    pub fn axt_issuance_bundle_v1(
        &self,
        finalized_height: u64,
        source_tx_index: u32,
        source_call: Hash,
        target: &ContractArtifactId,
    ) -> Result<AxtIssuanceBundleV1, Error> {
        let source = self
            .axt_transfer_evidence_v1(
                finalized_height,
                source_tx_index,
                source_call,
                FastpqSourceOpeningBuildLimits {
                    max_ordinary_writes: MAX_SOURCE_WRITES,
                    max_ordinary_write_bytes: MAX_SOURCE_WRITE_BYTES,
                    max_executed_entries: MAX_SOURCE_ENTRIES,
                    max_statements: MAX_SOURCE_ENTRIES,
                    manifest_decode: norito::canonical_decode_limits(MAX_SOURCE_MANIFEST_BYTES),
                },
                finalized_height,
                finalized_height.saturating_mul(MAX_AXT_FINALIZED_TRANSACTION_WIRE_BYTES_V1),
            )
            .map_err(Error::Source)?;
        let authority = self.axt_issuance_authority_v1(&source, target)?;
        let bundle = AxtIssuanceBundleV1 { source, authority };
        bundle.validate()?;
        Ok(bundle)
    }

    /// Read every current value the redemption of `source` by `target` will check.
    ///
    /// All values come from one view. They can change before redemption, which reads them
    /// again. This reserves no counter and grants no authority.
    ///
    /// # Errors
    /// Reports the first value that is absent or no longer fits the source call.
    pub fn axt_issuance_authority_v1(
        &self,
        source: &AxtTransferEvidenceV1,
        target: &ContractArtifactId,
    ) -> Result<AxtIssuanceAuthorityV1, Error> {
        let view = self.view();
        let (world, nexus) = (view.world(), view.nexus());
        let missing = Error::MissingAuthority;
        let dataspace = source.anchor.dataspace_id;
        if source.anchor.network_id != *self.network_id_ref() {
            return Err(Error::SourceMismatch("network"));
        }
        let observed_height =
            u64::try_from(view.height()).map_err(|_| missing("observed height"))?;
        let next_height = observed_height
            .checked_add(1)
            .ok_or_else(|| missing("next height"))?;
        let block = view
            .latest_block()
            .map_err(|_| missing("observed block"))?
            .ok_or_else(|| missing("observed block"))?;
        let policy = world
            .axt_policies()
            .get(&dataspace)
            .copied()
            .filter(|policy| policy.manifest_root != [0; 32])
            .ok_or_else(|| missing("active data space policy"))?;
        if policy.target_lane != source.anchor.lane_id
            || consensus_lane_dataspace_at_height(policy.target_lane, nexus, next_height)
                != Some(dataspace)
        {
            return Err(missing("active lane of the source call"));
        }
        let counter = world
            .axt_handle_counters()
            .get(&dataspace)
            .copied()
            .ok_or_else(|| missing("handle counter"))?;
        let asset = transfers(&source.evidence)
            .next()
            .ok_or(Error::TransferCount(0))?
            .1
            .source
            .asset
            .clone();
        if world.asset_definitions().get(&asset.definition).is_none()
            || world.axt_asset_incarnations().get(&asset.definition) != Some(&asset.incarnation)
        {
            return Err(missing("registered asset of the source call"));
        }
        let issuer = resolve_axt_issuer_binding(world, dataspace, policy.manifest_root)?;
        let (code_hash, abi_hash) = RegisteredManifest::get(world, target)
            .ok_or_else(|| missing("deployed target contract"))?
            .hashes();
        if code_hash != Some(target.code_hash) {
            return Err(missing("target contract code"));
        }
        let abi = abi_hash
            .and_then(|hash| profile::resolve_abi_hash(world, hash.as_ref()))
            .ok_or_else(|| missing("selected target contract ABI"))?;
        host_profile::ensure_at_height(world, abi.id(), next_height)
            .map_err(|_| missing("permitted target contract ABI"))?;
        Ok(AxtIssuanceAuthorityV1 {
            observed_height,
            observed_block: block.hash(),
            observed_slot: block.header().creation_time_ms / nexus.axt.slot_length_ms.get(),
            context: AxtHandleIssuerContextV1 {
                network_id: source.anchor.network_id,
                asset_dsid: dataspace,
                asset_definition_incarnation: asset.incarnation,
                issuer: issuer.issuer,
                issuer_manifest_root: policy.manifest_root,
                code_root: target.code_hash.into(),
                abi_version: 1,
                abi_hash: abi.abi(),
            },
            issuer_public_key: issuer.public_key,
            target_lane: policy.target_lane,
            handle_era: counter.authorization_generation(),
            next_handle_counter: counter.next(),
            source_dataspace: nexus
                .dataspace_catalog
                .by_id(dataspace)
                .ok_or_else(|| missing("data space catalog entry"))?
                .alias
                .clone(),
            target: *target,
            slot_length_ms: nexus.axt.slot_length_ms.get(),
            max_clock_skew_ms: nexus.axt.max_clock_skew_ms,
        })
    }
}

type Leg = iroha_data_model::fastpq::FastpqExecutionTransferV1;

/// Transfers of the certified effect tape in order, each with its authority digest.
fn transfers(evidence: &AxtSourceEvidenceV1) -> impl Iterator<Item = (Hash, &Leg)> {
    let effects = evidence.effects.effects.iter();
    effects.filter_map(|effect| match &effect.kind {
        FastpqExecutionEffectKindV1::Transfer(leg) => Some((effect.authority_digest, leg)),
        _ => None,
    })
}

/// One spend before it is signed.
#[derive(Debug, Clone, PartialEq, Eq)]
struct SpendDraft {
    handle: AssetHandleDraft,
    intent: RemoteSpendIntent,
    occurrence: AxtSourceTransferOccurrenceV1,
}

/// A checked issuance with its complete proof statement. It contains no key and no proof.
#[derive(Debug)]
pub struct PreparedAxtIssuanceV1 {
    bundle: AxtIssuanceBundleV1,
    terms: AxtIssuanceTermsV1,
    drafts: Vec<SpendDraft>,
    binding: AxtFastpqBinding,
    batch: TransitionBatch,
    tree_bytes: usize,
}

/// A proved issuance that still needs the issuer's signatures.
///
/// The file repeats the bundle and the terms, so signing rebuilds and compares every value
/// instead of trusting the proving machine.
#[derive(Debug, Clone, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::fastpq::AxtUnsignedIssuanceV1")]
#[norito(decode_fields)]
pub struct AxtUnsignedIssuanceV1 {
    /// Original exported bundle.
    pub bundle: AxtIssuanceBundleV1,
    /// Terms the proof commits to.
    pub terms: AxtIssuanceTermsV1,
    /// Shared proof of all transfers.
    pub proof: ProofBlob,
}

fn check_source(bundle: &AxtIssuanceBundleV1) -> Result<(), Error> {
    let AxtIssuanceBundleV1 { source, authority } = bundle;
    let (anchor, receipt) = (&source.anchor, &source.receipt);
    let leaf = &source.evidence.opening.leaf;
    let context = &authority.context;
    for (what, matches) in [
        ("anchor", anchor.validate().is_ok()),
        (
            "source data space",
            leaf.dataspace_id == anchor.dataspace_id,
        ),
        (
            "transaction set",
            leaf.tx_set_hash == *anchor.transaction_set_digest.as_ref(),
        ),
        (
            "receipt anchor",
            receipt.finalized_anchor_digest == anchor.digest_v1(),
        ),
        (
            "receipt call",
            receipt.source_tx_commitment == *leaf.entry_hash.as_ref()
                && receipt.source_tx_index == leaf.entry_index,
        ),
        (
            "issuer context",
            context.validate().is_ok()
                && context.network_id == anchor.network_id
                && context.asset_dsid == anchor.dataspace_id,
        ),
        (
            "target contract",
            context.code_root == *authority.target.code_hash.as_ref(),
        ),
        ("target lane", authority.target_lane == anchor.lane_id),
    ] {
        if !matches {
            return Err(Error::SourceMismatch(what));
        }
    }
    Ok(())
}

/// Require the exact ordered transfers of the call: one or two, one asset, equal whole amounts.
fn check_transfers(source: &AxtTransferEvidenceV1) -> Result<Vec<&Leg>, Error> {
    let count = source
        .transcripts
        .iter()
        .map(|transcript| transcript.deltas.len())
        .sum::<usize>();
    if !(1..=MAX_TRANSFERS).contains(&count) {
        return Err(Error::TransferCount(count));
    }
    let call = source.evidence.opening.leaf.entry_hash;
    let mut effects = transfers(&source.evidence);
    let mut legs = Vec::with_capacity(count);
    for transcript in &source.transcripts {
        if transcript.batch_hash != call || transcript.deltas.is_empty() {
            return Err(Error::TranscriptMismatch);
        }
        for delta in &transcript.deltas {
            let (authority, leg) = effects.next().ok_or(Error::TranscriptMismatch)?;
            if authority != transcript.authority_digest || !transfer_leg_matches(leg, delta) {
                return Err(Error::TranscriptMismatch);
            }
            legs.push(leg);
        }
    }
    if effects.next().is_some() {
        return Err(Error::TranscriptMismatch);
    }
    let first = legs[0];
    if legs.iter().any(|leg| {
        leg.source.asset != first.source.asset
            || ivm_abi::axt::validate_remote_spend_asset_scope(
                source.anchor.dataspace_id,
                leg.source.scope,
            )
            .is_err()
    }) {
        return Err(Error::MixedAssets);
    }
    if legs.iter().any(|leg| leg.amount != first.amount) {
        return Err(Error::UnequalAmounts);
    }
    Ok(legs)
}

/// Refuse terms that redemption would refuse, before the slow proof. Returns the first counter.
fn check_terms(
    terms: &AxtIssuanceTermsV1,
    authority: &AxtIssuanceAuthorityV1,
    amount: &Quantity,
    legs: usize,
) -> Result<u64, Error> {
    let invalid = Error::InvalidTerms;
    if validate_descriptor(&terms.descriptor).is_err()
        || !terms
            .descriptor
            .dsids
            .contains(&authority.context.asset_dsid)
    {
        return Err(invalid(
            "the descriptor must be canonical and name the asset's data space",
        ));
    }
    if terms.group_binding.composability_group_id.is_empty() || terms.group_binding.epoch_id == 0 {
        return Err(invalid("the group needs an identifier and a nonzero epoch"));
    }
    let mut total = amount.clone();
    for _ in 1..legs {
        total = total
            .checked_add(amount)
            .map_err(|_| Error::UnsupportedAmount)?;
    }
    if total > terms.budget.remaining {
        return Err(invalid("the transfers exceed the cumulative budget"));
    }
    if terms
        .budget
        .per_use
        .as_ref()
        .is_some_and(|cap| amount > cap)
    {
        return Err(invalid("a transfer exceeds the per-use budget"));
    }
    if terms.expiry_slot <= authority.observed_slot {
        return Err(invalid("the expiry slot has already passed"));
    }
    if terms
        .max_clock_skew_ms
        .is_some_and(|skew| u64::from(skew) > authority.max_clock_skew_ms)
    {
        return Err(invalid("the clock skew exceeds the network maximum"));
    }
    let first = terms
        .first_handle_counter
        .unwrap_or(authority.next_handle_counter);
    if authority.handle_era == 0 || first < authority.next_handle_counter || first == 0 {
        return Err(invalid("the first handle counter was already used"));
    }
    // Redemption also advances past the last counter.
    first
        .checked_add(legs as u64)
        .ok_or_else(|| invalid("the handle counter is exhausted"))?;
    Ok(first)
}

/// Check a bundle and its terms and build the complete proof statement. Uses no key.
///
/// # Errors
/// Refuses an inconsistent bundle, a source call that cannot be issued and terms that
/// redemption would refuse.
///
/// # Panics
/// Never on validated input: the transfer count is at most two.
#[allow(clippy::too_many_lines)]
pub fn prepare_axt_issuance_v1(
    bundle: AxtIssuanceBundleV1,
    terms: AxtIssuanceTermsV1,
) -> Result<PreparedAxtIssuanceV1, Error> {
    let (legs, committed) = bundle.checked()?;
    let AxtIssuanceBundleV1 { source, authority } = &bundle;
    let AxtTransferEvidenceV1 {
        anchor,
        receipt,
        evidence,
        transcripts,
    } = source;
    let context = authority.context;
    let asset = &legs[0].source.asset;
    let amount = &legs[0].amount;
    let first_counter = check_terms(&terms, authority, amount, legs.len())?;

    // Rebuild the same chronological statement the redeeming State reconstructs. Its balance
    // roots are distinct from the complete World roots in the certified source header.
    let leaf = &evidence.opening.leaf;
    let updates = 2 * legs.len();
    let limits = TransferSmtBuildLimits::for_update_limit(updates)
        .ok_or(AllocationRefusal::DemandOverflow)?;
    let tree_bytes = limits
        .allocation_bytes(updates, updates)
        .map_err(prover_error)?;
    let budget = AllocationBudget::new(tree_bytes);
    let mut reservation = budget.try_reserve_bytes(tree_bytes)?;
    let (statement, witnesses) = quantity_statement_from_finalized_transcripts(
        FastpqPublicInputs {
            dsid: super::dataspace_id_bytes(leaf.dataspace_id),
            slot: leaf.slot,
            perm_root: leaf.perm_root,
            tx_set_hash: leaf.tx_set_hash,
            old_root: [0; 32],
            new_root: [0; 32],
        },
        transcripts,
        PublicTransferLimits::default(),
        limits,
        &budget,
        &mut reservation,
    )
    .map_err(prover_error)?
    .into_parts();

    let axt_binding = terms.descriptor.binding()?;
    let mut private = transcripts.clone();
    let mut drafts = Vec::with_capacity(legs.len());
    let mut bound = Vec::with_capacity(legs.len());
    for (transcript_index, transcript) in private.iter_mut().enumerate() {
        for (delta_index, delta) in transcript.deltas.iter_mut().enumerate() {
            let ordinal = drafts.len();
            let [from, to] = witnesses
                .pairs()
                .get(ordinal)
                .ok_or(Error::TranscriptMismatch)?;
            delta.from_smt_witness.clone_from(from);
            delta.to_smt_witness.clone_from(to);
            let intent = RemoteSpendIntent {
                asset_dsid: anchor.dataspace_id,
                op: SpendOp {
                    asset_definition_id: asset.definition.clone(),
                    kind: "transfer".into(),
                    from: delta.from_account.to_string(),
                    to: delta.to_account.to_string(),
                    amount: Some(delta.amount.clone()),
                },
            };
            let handle = AssetHandleDraft {
                asset_definition_id: asset.definition.clone(),
                scope: vec![intent.op.kind.clone()],
                subject: HandleSubject {
                    account: intent.op.from.clone(),
                    origin_dsid: Some(anchor.dataspace_id),
                },
                budget: terms.budget.clone(),
                handle_era: authority.handle_era,
                sub_nonce: first_counter + ordinal as u64,
                group_binding: terms.group_binding.clone(),
                target_lane: authority.target_lane,
                axt_binding,
                manifest_view_root: context.issuer_manifest_root,
                expiry_slot: terms.expiry_slot,
                max_clock_skew_ms: terms.max_clock_skew_ms,
            };
            let claim = AxtRemoteSpendClaimV1::new(
                AxtHandleReplayKey::from_parts(
                    anchor.dataspace_id,
                    context.asset_definition_incarnation,
                    *handle.axt_binding.as_bytes(),
                    handle.handle_era,
                    handle.sub_nonce,
                    handle.target_lane,
                ),
                asset.definition.clone(),
                &intent.op.kind,
                intent.op.from.clone(),
                intent.op.to.clone(),
                delta.amount.clone(),
            );
            let index = |value| u32::try_from(value).expect("at most two transfers");
            let occurrence = AxtSourceTransferOccurrenceV1 {
                source_tx_commitment: receipt.source_tx_commitment,
                source_success_receipt_digest: receipt.digest_v1(),
                source_tx_index: receipt.source_tx_index,
                transcript_index: index(transcript_index),
                delta_index: index(delta_index),
                pair_ordinal: index(ordinal),
                transfer_digest: axt_source_transfer_digest_v1(&FastpqPublicTransferDeltaV1::from(
                    &*delta,
                )),
                remote_spend_claim_commitment: compute_remote_spend_claim_commitment_v1(&claim),
            };
            bound.push((claim, occurrence));
            drafts.push(SpendDraft {
                handle,
                intent,
                occurrence,
            });
        }
    }
    drop(witnesses);
    drop(reservation);

    // The claims and their occurrences share the canonical commitment order. The drafts keep
    // the order in which the contract consumes the spends.
    bound.sort_unstable_by_key(|(_, occurrence)| occurrence.remote_spend_claim_commitment);
    let (claims, occurrences): (Vec<_>, Vec<_>) = bound.into_iter().unzip();
    let binding = AxtFastpqBinding {
        parameter: AXT_DEFAULT_PARAMETER.to_owned(),
        source_dsid: anchor.dataspace_id.as_u64(),
        source_dataspace: authority.source_dataspace.clone(),
        source_receipt_id: hex::encode(receipt.digest_v1()),
        source_tx_commitment: hex::encode(receipt.source_tx_commitment),
        claim_type: "tx_predicate".into(),
        claim_digest: hex::encode(Hash::new(norito::encode_canonical(&claims)?).as_ref()),
        witness_commitment: hex::encode(Hash::new(norito::encode_canonical(&statement)?).as_ref()),
        policy_commitment: hex::encode(context.issuer_manifest_root),
        verified_effect_type: "transfer".into(),
        corridor: "ordinary".into(),
        verifier_id: "fastpq".into(),
        verifier_version: "v1".into(),
        target_dsids: vec![authority.target.dataspace_id.as_u64()],
        effect_binding: Some(AxtEffectBinding {
            destination_domain: None,
            destination_account_id: None,
            vault_account_id: None,
            issuance_account_id: None,
            source_asset_definition_id: Some(asset.definition.to_string()),
            destination_asset_definition_id: None,
            source_amount_i64: None,
            destination_amount_i64: None,
        }),
        remote_spend_intent_commitments: claims
            .iter()
            .map(compute_remote_spend_claim_commitment_v1)
            .collect(),
    };
    let mut batch = transition_batch_from_model(&FastpqTransitionBatch {
        parameter: binding.parameter.clone(),
        public_inputs: statement.public_inputs,
        transitions: statement.transitions,
        metadata: BTreeMap::from([
            ("entry_hash".into(), receipt.source_tx_commitment.to_vec()),
            (
                TRANSFER_TRANSCRIPTS_METADATA_KEY.into(),
                norito::to_bytes(&private)?,
            ),
        ]),
    });
    batch.sort();
    set_axt_remote_spend_claims(&mut batch, &binding, &claims).map_err(prover_error)?;
    set_axt_source_transfer_occurrences(&mut batch, &binding, &occurrences)
        .map_err(prover_error)?;
    bind_axt_batch_with_proof_metadata(
        &mut batch,
        &binding,
        context.issuer_manifest_root,
        Some(anchor.da_manifest_digest.into()),
        Some(committed),
        Some(terms.expiry_slot),
    )
    .map_err(prover_error)?;
    Ok(PreparedAxtIssuanceV1 {
        bundle,
        terms,
        drafts,
        binding,
        batch,
        tree_bytes,
    })
}

impl PreparedAxtIssuanceV1 {
    /// Counter of the first handle. A pair also uses the next one.
    #[must_use]
    pub fn first_handle_counter(&self) -> u64 {
        self.drafts[0].handle.sub_nonce
    }

    /// The checked bundle.
    #[must_use]
    pub fn bundle(&self) -> &AxtIssuanceBundleV1 {
        &self.bundle
    }

    /// The checked terms.
    #[must_use]
    pub fn terms(&self) -> &AxtIssuanceTermsV1 {
        &self.terms
    }

    /// Transfers in the order the contract must consume them.
    pub fn transfers(&self) -> impl ExactSizeIterator<Item = &SpendOp> {
        self.drafts.iter().map(|draft| &draft.intent.op)
    }

    /// Produce and check the shared proof. This can take minutes.
    ///
    /// # Errors
    /// Returns [`AxtIssuanceErrorV1::ProducerBusy`] while another proof runs in this process;
    /// the same value can be proved again afterwards.
    pub fn prove(&self) -> Result<AxtUnsignedIssuanceV1, Error> {
        self.prove_with(|batch, binding, bytes| {
            let budget = AllocationBudget::new(bytes);
            let mut reservation = budget.try_reserve_bytes(bytes)?;
            fastpq_prover::prove_axt_bound_batch(batch, binding, &budget, &mut reservation)
        })
    }

    /// Prove with a caller that queues for the process-wide producer permit.
    pub(crate) fn prove_with(
        &self,
        produce: impl FnOnce(
            &TransitionBatch,
            &AxtFastpqBinding,
            usize,
        ) -> fastpq_prover::Result<Vec<u8>>,
    ) -> Result<AxtUnsignedIssuanceV1, Error> {
        let proof = produce(&self.batch, &self.binding, self.tree_bytes).map_err(prover_error)?;
        Ok(AxtUnsignedIssuanceV1 {
            bundle: self.bundle.clone(),
            terms: self.terms.clone(),
            proof: self.blob(proof)?,
        })
    }

    /// Wrap a proof with this statement's public metadata. Does not verify the proof.
    fn blob(&self, proof: Vec<u8>) -> Result<ProofBlob, Error> {
        axt_proof_blob_from_bound_batch(
            &self.batch,
            proof,
            self.bundle.authority.context.issuer_manifest_root,
            Some(self.bundle.source.anchor.da_manifest_digest.into()),
            Some(self.terms.expiry_slot),
        )
        .map_err(prover_error)
    }
}

impl AxtUnsignedIssuanceV1 {
    /// Rebuild the statement from the carried bundle and terms and verify the proof against it.
    ///
    /// This does not authenticate source finality. The operator pins the digest of the export,
    /// and redemption verifies the certificate again.
    ///
    /// # Errors
    /// Refuses every value the proving step would refuse and a proof of anything else.
    pub fn verify(self) -> Result<VerifiedAxtIssuanceV1, Error> {
        let prepared = prepare_axt_issuance_v1(self.bundle, self.terms)?;
        let envelope: AxtProofEnvelope = norito::decode_canonical(&self.proof.payload)?;
        verify_axt_bound_batch(&prepared.batch, &envelope.proof, &prepared.binding)
            .map_err(prover_error)?;
        if prepared.blob(envelope.proof)? != self.proof {
            return Err(Error::ArtifactMismatch);
        }
        Ok(VerifiedAxtIssuanceV1 {
            prepared,
            proof: self.proof,
        })
    }
}

/// An issuance whose complete statement was rebuilt and whose proof was verified here.
#[derive(Debug)]
pub struct VerifiedAxtIssuanceV1 {
    prepared: PreparedAxtIssuanceV1,
    proof: ProofBlob,
}

impl VerifiedAxtIssuanceV1 {
    /// The checked issuance, for showing its values before signing.
    #[must_use]
    pub fn issuance(&self) -> &PreparedAxtIssuanceV1 {
        &self.prepared
    }

    /// Sign each handle and spend in the order the contract consumes them.
    ///
    /// The nonce is the hash of the transfer occurrence, so signing the same issuance again
    /// authorizes the same use. The network also records each redeemed source transfer
    /// permanently, so at most one issuance of a transfer can be redeemed.
    ///
    /// # Errors
    /// Refuses any key but the exported issuer key, and signed spends that the redeeming host
    /// would refuse.
    pub fn sign(&self, issuer: &KeyPair) -> Result<Vec<AxtAnchoredSpendV1>, Error> {
        let PreparedAxtIssuanceV1 {
            bundle: AxtIssuanceBundleV1 { source, authority },
            terms,
            drafts,
            ..
        } = &self.prepared;
        if issuer.public_key() != &authority.issuer_public_key {
            return Err(Error::IssuerKeyMismatch);
        }
        let mut spends = Vec::with_capacity(drafts.len());
        for draft in drafts {
            let nonce = AxtSpendNonceV1::try_new(
                Hash::new(norito::encode_canonical(&draft.occurrence)?).into(),
            )
            .map_err(|_| Error::ArtifactMismatch)?;
            let handle = draft
                .handle
                .clone()
                .sign_by_issuer_v1(authority.context, issuer.private_key())
                .map_err(Error::Handle)?;
            ivm_abi::axt::validate_model_asset_handle(&handle).map_err(Error::Redemption)?;
            ivm_abi::axt::validate_model_remote_spend_intent(&draft.intent)
                .map_err(Error::Redemption)?;
            let spend = AxtAnchoredSpendDraftV1 {
                handle,
                amount: draft.intent.op.amount.clone(),
                intent: draft.intent.clone(),
                proof: Some(self.proof.clone()),
                amount_commitment: None,
                source_receipt: source.receipt,
                source_occurrence: draft.occurrence,
            }
            .sign_by_issuer_v1(
                source.anchor,
                terms.expiry_slot,
                nonce,
                issuer.private_key(),
            )
            .map_err(Error::Spend)?
            .with_source_evidence(&source.evidence)?;
            spend
                .verify_issuer_signatures_v1(
                    authority.context,
                    source.anchor,
                    &authority.issuer_public_key,
                )
                .map_err(Error::Spend)?;
            spends.push(spend);
        }
        crate::block::valid::check_axt_spend_claims(&spends).map_err(Error::Redemption)?;
        Ok(spends)
    }
}

/// Encode the `bytes` argument with which a contract redeems all spends of one proof.
///
/// One spend becomes the pointer value for `AxtAnchoredSpendV1::parse`. Two spends become the
/// frame for `axt::stage_anchored_pair`, because one proof cannot be split between two calls.
///
/// # Errors
/// Refuses another count, two spends that do not share one source and proof, and an argument
/// above the network's size limit.
pub fn axt_redemption_argument_v1(spends: &[AxtAnchoredSpendV1]) -> Result<Vec<u8>, Error> {
    if let [spend] = spends {
        return ivm_abi::pointer_abi::encode_tlv(
            ivm_abi::pointer_abi::PointerType::AxtAnchoredSpendV1,
            &norito::encode_canonical(spend)?,
        )
        .map_err(Error::Redemption);
    }
    let pair = spends
        .try_into()
        .map_err(|_| Error::TransferCount(spends.len()))?;
    let pair = AxtAnchoredSpendPairV1::from_spends(pair).map_err(Error::Pair)?;
    Ok(norito::encode_canonical(&pair)?)
}

#[cfg(test)]
pub(crate) mod tests;
