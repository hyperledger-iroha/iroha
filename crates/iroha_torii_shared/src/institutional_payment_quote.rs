//! Portable exact institutional quotes joined to native finality and same-cut eligibility.
use crate::validation_fee_api::{ValidationFeeCurrentPolicyProofV2, ValidationFeeVerifiedPageV2};
use iroha_crypto::Hash;
use iroha_data_model::{
    NetworkId,
    account::{AccountId, MultisigMember, MultisigPolicy},
    asset::AssetId,
    institutional_fee::{
        INSTITUTIONAL_FEE_APPROVAL_WINDOW_MS, InstitutionalFeeTermsV1,
        institutional_execution_expectation_hash_v1,
    },
    institutional_fee_projection::{InstitutionalMultisigSpecV1, InstitutionalProtocolStateV1},
    sumeragi_finality::SumeragiFinalityCheckpoint,
    validation_fee::{ValidationFeePolicyV1, honiara_month_bounds},
};
use iroha_executor_data_model::isi::multisig::MultisigSpec;
use norito::derive::{JsonDeserialize, JsonSerialize, NoritoDeserialize, NoritoSerialize};

/// Exact intent; operation kind never depends on inferred retail enrollment.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    JsonDeserialize,
    JsonSerialize,
    NoritoDeserialize,
    NoritoSerialize,
    norito::NoritoSchema,
)]
#[norito(deny_unknown_fields)]
#[norito_schema(
    name = "iroha_torii_shared::institutional_payment_quote::InstitutionalPaymentQuoteRequestV1"
)]
pub struct InstitutionalPaymentQuoteRequestV1 {
    /// Exact request layout, one.
    pub schema_version: u16,
    /// Exact operation label, `institutional_payment`.
    pub operation: String,
    /// Caller-selected full checkpoint height, encoded as a canonical positive decimal.
    pub trusted_checkpoint_height: String,
    /// Complete payer-owned asset holding, including native scope.
    pub source_asset_id: AssetId,
    /// Exact native beneficiary.
    pub destination_account_id: AccountId,
    /// Positive principal in exact governed minor units, encoded as decimal text.
    pub principal_minor_units: String,
}

fn positive_decimal(value: &str, label: &str) -> Result<u64, String> {
    if value.is_empty()
        || value.len() > 20
        || value.starts_with('0')
        || !value.bytes().all(|byte| byte.is_ascii_digit())
    {
        return Err(format!("{label} must be canonical positive uint64 text"));
    }
    value
        .parse::<u64>()
        .map_err(|_| format!("{label} exceeds uint64"))
}

impl InstitutionalPaymentQuoteRequestV1 {
    /// Validate explicit operation, amount, identities and checkpoint coordinates.
    /// # Errors
    /// Unsupported layout, noncanonical decimal, or noninstitutional/self-payment intent.
    pub fn validate(&self) -> Result<(u64, u64), String> {
        if self.schema_version != 1
            || self.operation != "institutional_payment"
            || self.source_asset_id.account().multisig_policy().is_none()
            || self.source_asset_id.account() == &self.destination_account_id
        {
            return Err(
                "quote requires one explicit institutional payer and distinct beneficiary".into(),
            );
        }
        Ok((
            positive_decimal(&self.trusted_checkpoint_height, "trusted_checkpoint_height")?,
            positive_decimal(&self.principal_minor_units, "principal_minor_units")?,
        ))
    }
}

/// Offered terms remain untrusted until the complete portable join succeeds.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    JsonDeserialize,
    JsonSerialize,
    NoritoDeserialize,
    NoritoSerialize,
    norito::NoritoSchema,
)]
#[norito(deny_unknown_fields)]
#[norito_schema(
    name = "iroha_torii_shared::institutional_payment_quote::InstitutionalPaymentQuoteResponseV1"
)]
pub struct InstitutionalPaymentQuoteResponseV1 {
    /// Exact response layout, one.
    pub schema_version: u16,
    /// Exact operation label, `institutional_payment`.
    pub operation: String,
    /// Complete native terms, never a maximum-price authorization.
    pub terms: InstitutionalFeeTermsV1,
    /// Exact canonical lowercase native terms commitment.
    pub terms_hash: String,
    /// Pricing, runtime and eligibility at one certified cut.
    pub policy_proof: ValidationFeeCurrentPolicyProofV2,
}

/// Original terms admitted only by native proof verification; decoding JSON cannot construct it.
#[derive(Debug, Clone)]
pub struct VerifiedInstitutionalPaymentQuoteV1 {
    terms: InstitutionalFeeTermsV1,
    terms_hash: Hash,
    multisig_spec: MultisigSpec,
    page: ValidationFeeVerifiedPageV2,
}

impl VerifiedInstitutionalPaymentQuoteV1 {
    /// Exact immutable terms for the native proposal builder.
    #[must_use]
    pub fn terms(&self) -> &InstitutionalFeeTermsV1 {
        &self.terms
    }
    /// Exact native terms identity.
    #[must_use]
    pub fn terms_hash(&self) -> Hash {
        self.terms_hash
    }
    /// Same-cut registered signatories, weights, quorum and original proposal TTL.
    #[must_use]
    pub fn multisig_spec(&self) -> &MultisigSpec {
        &self.multisig_spec
    }
    /// Verified final policy/runtime cut; it is not a local receipt or proof of freshness.
    #[must_use]
    pub fn page(&self) -> &ValidationFeeVerifiedPageV2 {
        &self.page
    }
}

pub(crate) fn registered_spec(account: &AccountId, frame: &[u8]) -> Result<MultisigSpec, String> {
    let spec: MultisigSpec =
        norito::decode_canonical_with_limits(frame, norito::canonical_decode_limits(frame.len()))
            .map_err(|error| format!("original institutional multisig spec is invalid: {error}"))?;
    let members = spec
        .signatories
        .iter()
        .map(|(signer, weight)| {
            let key = signer
                .controller()
                .single_signatory()
                .ok_or("institutional signatory is not a single-key account")?;
            MultisigMember::new(key.clone(), u16::from(*weight)).map_err(|error| error.to_string())
        })
        .collect::<Result<Vec<_>, String>>()?;
    let policy =
        MultisigPolicy::new(spec.quorum.get(), members).map_err(|error| error.to_string())?;
    if &AccountId::new_multisig(policy) != account {
        return Err(
            "original multisig specification differs from the governed payer identity".into(),
        );
    }
    Ok(spec)
}

fn fee_minor(policy: &ValidationFeePolicyV1) -> Result<u64, String> {
    iroha_data_model::fastpq::normalized_numeric_to_u64(policy.fee.as_numeric(), 2)
        .filter(|amount| *amount > 0)
        .ok_or_else(|| "pricing policy has no exact positive institutional fee".into())
}

impl InstitutionalPaymentQuoteResponseV1 {
    /// Verify the entire original request, finality, runtime, eligibility, pricing and terms.
    /// # Errors
    /// Any mismatch, absent proof, incomplete catch-up, inactive protocol or expired/altered window.
    pub fn verify(
        &self,
        request: &InstitutionalPaymentQuoteRequestV1,
        network: NetworkId,
        policy_genesis_hash: [u8; 32],
        checkpoint: &SumeragiFinalityCheckpoint,
    ) -> Result<
        (
            VerifiedInstitutionalPaymentQuoteV1,
            SumeragiFinalityCheckpoint,
        ),
        String,
    > {
        let (requested_checkpoint, principal) = request.validate()?;
        if self.schema_version != 1
            || self.operation != "institutional_payment"
            || requested_checkpoint != checkpoint.height()
        {
            return Err(
                "quote response differs from its exact request or selected checkpoint".into(),
            );
        }
        let (page, promoted) = self.policy_proof.verify_with_immutable_binding(
            network,
            policy_genesis_hash,
            checkpoint,
        )?;
        if page.more_available || page.projection.is_none() {
            return Err("institutional quote requires a complete final policy page".into());
        }
        let runtime = self
            .policy_proof
            .runtime_witness
            .as_ref()
            .ok_or("institutional runtime evidence is absent")?
            .commitment()?;
        let InstitutionalProtocolStateV1::Selected(selected) = &runtime.institutional_protocol
        else {
            return Err("institutional admission is inactive at this certified cut".into());
        };
        let payer = request.source_asset_id.account();
        let index = selected
            .selector
            .institutional_multisig_accounts
            .binary_search(payer)
            .map_err(|_| "payer is not in the exact governed institutional selector")?;
        let eligibility = &selected.account_eligibility[index];
        if eligibility.retail_enrolled {
            return Err("protected retail enrollment excludes institutional consent".into());
        }
        let InstitutionalMultisigSpecV1::Present { canonical_frame } = &eligibility.multisig_spec
        else {
            return Err("payer has no bounded valid native multisig registration".into());
        };
        let spec = registered_spec(payer, canonical_frame)?;
        let policy = self
            .policy_proof
            .current_policy()
            .ok_or("no pricing policy is effective at the certified quote cut")?;
        if request.source_asset_id.definition() != &policy.ds_asset_id {
            return Err("principal asset differs from the exact governed fee asset".into());
        }
        if institutional_execution_expectation_hash_v1(&self.terms.execution_expectation)
            .map_err(|e| e.to_string())?
            != selected.execution_expectation_hash
        {
            return Err(
                "quote execution expectation differs from the certified native closure".into(),
            );
        }
        let (month_start, month_end) = honiara_month_bounds(runtime.evaluated_timestamp_ms)?;
        let expires_at_ms = runtime
            .evaluated_timestamp_ms
            .checked_add(INSTITUTIONAL_FEE_APPROVAL_WINDOW_MS)
            .ok_or("institutional approval deadline overflow")?
            .min(
                runtime
                    .evaluated_timestamp_ms
                    .checked_add(spec.transaction_ttl_ms.get())
                    .ok_or("native proposal deadline overflow")?,
            )
            .min(month_end);
        let expected = InstitutionalFeeTermsV1 {
            schema_version: 1,
            network_id: network,
            selector_definition_id: selected.selector_definition_id,
            selector_hash: selected.selector_hash,
            execution_expectation: self.terms.execution_expectation.clone(),
            account_id: payer.clone(),
            multisig_spec_hash: Hash::new(canonical_frame),
            source_asset_id: request.source_asset_id.clone(),
            destination_account_id: request.destination_account_id.clone(),
            principal_minor_units: principal,
            fee_source_asset_id: request.source_asset_id.clone(),
            fee_destination_asset_id: AssetId::new(
                policy.ds_asset_id.clone(),
                policy.treasury_account_id.clone(),
            ),
            pricing_policy_hash: Hash::prehashed(policy.policy_hash().map_err(|e| e.to_string())?),
            pricing_policy_revision: policy.policy_version,
            billing_month_start_ms: month_start,
            fee_minor_units: fee_minor(policy)?,
            expires_at_ms,
        };
        expected.validate().map_err(str::to_owned)?;
        let expected_hash = expected.terms_hash().map_err(|e| e.to_string())?;
        if self.terms != expected || self.terms_hash != hex::encode(expected_hash.as_ref()) {
            return Err(
                "offered institutional terms differ from the complete certified exact payment"
                    .into(),
            );
        }
        Ok((
            VerifiedInstitutionalPaymentQuoteV1 {
                terms: expected,
                terms_hash: expected_hash,
                multisig_spec: spec,
                page,
            },
            promoted,
        ))
    }
}

#[cfg(test)]
#[path = "institutional_payment_quote_tests.rs"]
mod tests;
