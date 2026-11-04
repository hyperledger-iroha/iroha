//! Separately selected exact institutional payment protocol.
//!
//! The private execution context is minted only by native quorum verification. Neither
//! transaction metadata nor the frozen retail assessment format can request this service.

mod accounting;
mod capture;
pub(crate) use accounting::capture_accounting;
mod identity;
mod operational;
pub use operational::{operational_cancellation_original, operational_registered_spec};
pub(crate) mod keys;
pub(crate) use capture::capture_runtime_selection;
pub(crate) use identity::ensure_pending_payer_retained;
pub use keys::{InstitutionalProposalKeyV1, InstitutionalReceiptKeyV1};

use iroha_crypto::Hash;
use iroha_data_model::institutional_fee::InstitutionalFeeProposalV1;

/// Transaction-local exact-payment permit. No public constructor or cloning is available.
#[derive(Debug)]
pub(crate) struct InstitutionalExecutionContext {
    proposal: InstitutionalFeeProposalV1,
    execution_transaction_hash: Hash,
    principal_observed: bool,
}

use crate::{
    state::{StateReadOnly, StateTransaction, WorldReadOnly},
    tx::TransactionRejectionReason,
};
use iroha_data_model::{
    account::{
        AccountId,
        controller::{MultisigMember, MultisigPolicy},
    },
    asset::AssetId,
    institutional_fee::*,
    isi::error::InstructionExecutionError,
    runtime::{definition::DefinitionDescriptorV1, lifecycle::ExpectationV1},
    transaction::SignedTransaction,
    validation_fee::{RetailFeePaymentLegV1, RetailFeeQuoteRequestV1, ValidationFeePolicyV1},
};
use iroha_executor_data_model::isi::multisig::MultisigSpec;
use iroha_primitives::numeric::Quantity;
use mv::storage::StorageReadOnly;

fn invalid(reason: impl Into<String>) -> InstructionExecutionError {
    InstructionExecutionError::InvariantViolation(reason.into().into())
}
fn rejected(reason: impl Into<String>) -> TransactionRejectionReason {
    TransactionRejectionReason::Validation(iroha_data_model::ValidationFail::NotPermitted(
        reason.into(),
    ))
}

/// Check the retained genuine spec without depending on any current registration.
/// Hashing is exactly Hash::new(the complete canonical native MultisigSpec frame).
/// # Errors
/// Noncanonical encoding, controller/TTL mismatch, unknown approvals or impossible maker/checker quorum.
pub(crate) fn validate_retained_proposal_spec(
    proposal: &InstitutionalFeeProposalV1,
) -> Result<(), String> {
    let spec: MultisigSpec =
        norito::decode_canonical(&proposal.original_multisig_spec).map_err(|e| e.to_string())?;
    validate_retained_spec(proposal, &spec)
}
fn validate_retained_spec(
    proposal: &InstitutionalFeeProposalV1,
    spec: &MultisigSpec,
) -> Result<(), String> {
    proposal.validate()?;
    if proposal.original_multisig_spec.len()
        > iroha_data_model::institutional_fee_projection::MAX_INSTITUTIONAL_MULTISIG_SPEC_BYTES_V1
    {
        return Err("retained institutional spec exceeds its admitted frame bound".into());
    }
    if norito::encode_canonical(spec).map_err(|e| e.to_string())? != proposal.original_multisig_spec
    {
        return Err("retained multisig spec is not its exact canonical frame".into());
    }
    validate_spec_controller(&spec, &proposal.terms.account_id)?;
    if proposal
        .proposed_at_ms
        .checked_add(spec.transaction_ttl_ms.get())
        != Some(proposal.proposal_expires_at_ms)
    {
        return Err("retained native proposal TTL differs from original spec".into());
    }
    let maker_weight = spec
        .signatories
        .get(&proposal.proposer)
        .copied()
        .ok_or("maker is absent from original native spec")?;
    if u16::from(maker_weight) >= spec.quorum.get() {
        return Err("institutional maker could execute without an independent checker".into());
    }
    let mut weight = 0u32;
    for actor in &proposal.approvals {
        weight = weight
            .checked_add(u32::from(
                *spec
                    .signatories
                    .get(actor)
                    .ok_or("approval is absent from original native spec")?,
            ))
            .ok_or("approval weight overflow")?;
    }
    if proposal.status == InstitutionalFeeProposalStatusV1::Executed
        && (proposal.approvals.len() < 2 || weight < u32::from(spec.quorum.get()))
    {
        return Err("executed institutional payment lacks original distinct-party quorum".into());
    }
    if proposal.status == InstitutionalFeeProposalStatusV1::Pending
        && weight >= u32::from(spec.quorum.get())
    {
        return Err("pending institutional proposal already carries execution quorum".into());
    }
    Ok(())
}
fn read_retained_spec(
    stx: &StateTransaction<'_, '_>,
    proposal: &InstitutionalFeeProposalV1,
) -> Result<MultisigSpec, InstructionExecutionError> {
    let spec = norito::core::classify_decode_attempt(|| {
        norito::decode_canonical::<MultisigSpec>(&proposal.original_multisig_spec)
    })
    .map_err(|original| {
        stx.world.attempt_error_to_instruction_error(
            crate::execution_attempt::canonical_decode_attempt_error(original, |error| {
                invalid(error.into_error().to_string())
            }),
        )
    })?;
    validate_retained_spec(proposal, &spec).map_err(invalid)?;
    Ok(spec)
}

fn validate_spec_controller(spec: &MultisigSpec, account: &AccountId) -> Result<(), String> {
    let mut members = Vec::with_capacity(spec.signatories.len());
    for (actor, weight) in &spec.signatories {
        let key = actor
            .controller()
            .single_signatory()
            .ok_or("institutional native signer must be a single-key account")?;
        members
            .push(MultisigMember::new(key.clone(), u16::from(*weight)).map_err(|e| e.to_string())?);
    }
    let expected = AccountId::new_multisig(
        MultisigPolicy::new(spec.quorum.get(), members).map_err(|e| e.to_string())?,
    );
    if &expected != account {
        return Err("native multisig spec does not derive the exact payer controller".into());
    }
    Ok(())
}

/// Resolve only the compiled exact selector/service/binding closure at this committed cut.
/// # Errors
/// Unknown service profile or incomplete/mismatched selected protocol state.
pub(crate) fn selected_protocol(
    world: &impl WorldReadOnly,
) -> Result<
    Option<&'static crate::runtime::catalog::institutional_fee::InstitutionalProtocolDefinitions>,
    String,
> {
    let catalog = crate::runtime::release_catalog().map_err(|e| e.to_string())?;
    let selection = world.runtime_selection();
    if selection.services_profile == catalog.baseline.services_profile {
        return Ok(None);
    }
    selection
        .check_closure(&crate::runtime::change_set::PublishedDefinitions(
            world.runtime_definitions(),
        ))
        .map_err(|e| e.to_string())?;
    for id in selection
        .active
        .iter()
        .chain(&selection.installed_storage)
        .copied()
        .chain([
            selection.kernel,
            selection.commitment_profile,
            selection.services_profile,
        ])
    {
        if catalog.definitions.get(&id).is_none()
            || world.runtime_definitions().get(&id) != catalog.definitions.get(&id)
        {
            return Err(
                "selected institutional root contains an unsupported or mismatched definition"
                    .into(),
            );
        }
    }
    let candidate = catalog
        .institutional_protocol
        .as_ref()
        .ok_or("institutional services lack an approved compiled selector")?;
    if selection.services_profile != candidate.new_services
        || (!selection.active.contains(&candidate.selector_definition_id)
            || !selection.active.contains(&candidate.protocol_definition_id))
    {
        return Err("selected institutional services or selector differs".into());
    }
    for id in &selection.active {
        if let Some(DefinitionDescriptorV1::Implementation(_)) = catalog.definitions.get(id) {
            if *id != candidate.implementation
                && !candidate
                    .implementation_rebindings
                    .values()
                    .any(|mapped| mapped == id)
            {
                return Err(
                    "selected implementation lacks exact institutional services mapping".into(),
                );
            }
        }
    }
    for (wire, interface) in &catalog.institutional_payment.interfaces {
        if !selection.bindings.iter().any(|b| {
            b.wire_id == *wire
                && b.interface == *interface
                && b.implementation == candidate.implementation
        }) {
            return Err("selected institutional interface closure is incomplete".into());
        }
    }
    for id in catalog.institutional_payment.storage.values() {
        if !selection.installed_storage.contains(id) {
            return Err("institutional table is not installed".into());
        }
    }
    for id in [
        candidate.new_services,
        candidate.selector_definition_id,
        candidate.protocol_definition_id,
        candidate.implementation,
    ] {
        if world.runtime_definitions().get(&id) != catalog.definitions.get(&id) {
            return Err(
                "selected institutional published definition differs from compiled source".into(),
            );
        }
    }
    Ok(Some(candidate))
}

fn require_new_admission(world: &impl WorldReadOnly, height: u64) -> Result<(), String> {
    use iroha_data_model::runtime::definition::RestrictionV1;
    let selected = selected_protocol(world)?.ok_or("institutional payment protocol is inactive")?;
    let catalog = crate::runtime::release_catalog().map_err(|e| e.to_string())?;
    let propose = catalog
        .institutional_payment
        .interfaces
        .get("iroha.institutional_fee.propose_payment.v1")
        .ok_or("compiled institutional propose interface is missing")?;
    if world.runtime_selection().restrictions.iter().any(|entry| {
        (entry.definition == *propose || entry.definition == selected.implementation)
            && match entry.restriction {
                RestrictionV1::Deprecated(_) => false,
                RestrictionV1::AdmissionClosed(at)
                | RestrictionV1::CompletionOnly(at)
                | RestrictionV1::Disabled(at) => at <= height,
            }
    }) {
        return Err("new institutional admission is closed by the governed selection".into());
    }
    Ok(())
}

fn exact_expectation(world: &impl WorldReadOnly) -> ExpectationV1 {
    let selection = world.runtime_selection();
    let mut definitions: Vec<_> = selection
        .active
        .iter()
        .chain(&selection.installed_storage)
        .copied()
        .collect();
    definitions.sort_unstable();
    definitions.dedup();
    ExpectationV1 {
        bindings: selection.bindings.clone(),
        services_profile: selection.services_profile,
        kernel: selection.kernel,
        commitment_profile: selection.commitment_profile,
        definitions,
        exact_bindings: true,
    }
}

fn read_error(
    world: &crate::state::WorldTransaction<'_, '_>,
    error: crate::execution_attempt::ExecutionAttemptError<String>,
) -> InstructionExecutionError {
    world.attempt_error_to_instruction_error(error.map_rejection(invalid))
}

/// Read direct native membership for authenticated quote access without granting payment authority.
/// # Errors
/// The original registered-account read is corrupt or locally unavailable; the caller must
/// preserve the distinction between deterministic refusal and an unfinished local read.
pub fn is_registered_signatory(
    world: &impl WorldReadOnly,
    account: &AccountId,
    signer: &AccountId,
) -> Result<bool, crate::execution_attempt::ExecutionAttemptError<String>> {
    crate::smartcontracts::isi::multisig::read_registered_account_state(world, account)
        .map(|state| state.is_some_and(|state| state.spec.signatories.contains_key(signer)))
        .map_err(|error| error.map_rejection(|error| error.to_string()))
}

fn eligible_spec(
    world: &impl WorldReadOnly,
    account: &AccountId,
) -> Result<(MultisigSpec, Vec<u8>), crate::execution_attempt::ExecutionAttemptError<String>> {
    use iroha_data_model::institutional_fee_projection::InstitutionalMultisigSpecV1;
    let eligibility = capture::account_eligibility(world, account)?;
    if eligibility.retail_enrolled {
        return Err("protected retail enrollment excludes institutional consent"
            .to_owned()
            .into());
    }
    let InstitutionalMultisigSpecV1::Present { canonical_frame } = eligibility.multisig_spec else {
        return Err(
            "native registration is missing, invalid or exceeds this protocol's bound"
                .to_owned()
                .into(),
        );
    };
    let spec = norito::core::classify_decode_attempt(|| {
        norito::decode_canonical::<MultisigSpec>(&canonical_frame)
    })
    .map_err(|original| {
        crate::execution_attempt::canonical_decode_attempt_error(original, |error| {
            error.into_error().to_string()
        })
    })?;
    Ok((spec, canonical_frame))
}

fn current_policy_for_terms(
    stx: &StateTransaction<'_, '_>,
    terms: &InstitutionalFeeTermsV1,
) -> Result<ValidationFeePolicyV1, InstructionExecutionError> {
    terms.validate().map_err(invalid)?;
    let selected = selected_protocol(&stx.world)
        .map_err(invalid)?
        .ok_or_else(|| invalid("institutional payment protocol is inactive"))?;
    if terms.network_id != *stx.network_id()
        || terms.network_id != selected.selector.network_id
        || terms.selector_definition_id != selected.selector_definition_id
        || terms.selector_hash
            != selected
                .selector
                .selector_hash()
                .map_err(|e| invalid(e.to_string()))?
        || selected
            .selector
            .institutional_multisig_accounts
            .binary_search(&terms.account_id)
            .is_err()
        || terms.execution_expectation != exact_expectation(&stx.world)
    {
        return Err(invalid(
            "institutional terms do not match the exact selected protocol closure",
        ));
    }
    let (_, current_frame) =
        eligible_spec(&stx.world, &terms.account_id).map_err(|e| read_error(&stx.world, e))?;
    if Hash::new(&current_frame) != terms.multisig_spec_hash {
        return Err(invalid("native multisig spec changed after exact consent"));
    }
    let policy = crate::retail_fee::policy_at(
        &stx.world,
        stx.block_height(),
        stx.block_unix_timestamp_ms(),
    )
    .map_err(|e| read_error(&stx.world, e))?
    .ok_or_else(|| invalid("pricing policy is unavailable"))?;
    let quote = crate::retail_fee::quote(
        &stx.world,
        stx.block_height(),
        stx.block_unix_timestamp_ms(),
        &RetailFeeQuoteRequestV1 {
            account_id: terms.account_id.clone(),
            asset_definition_id: terms.source_asset_id.definition().clone(),
            transfers: vec![RetailFeePaymentLegV1 {
                destination_account_id: terms.destination_account_id.clone(),
                amount_minor_units: terms.principal_minor_units,
            }],
        },
    )
    .map_err(|e| read_error(&stx.world, e))?;
    if quote.retail_enrolled
        || quote.fee_minor != terms.fee_minor_units
        || quote.billing_month_start_ms != terms.billing_month_start_ms
        || quote.policy_revision != terms.pricing_policy_revision
        || Hash::prehashed(policy.policy_hash().map_err(|e| invalid(e.to_string()))?)
            != terms.pricing_policy_hash
        || terms.fee_destination_asset_id
            != AssetId::new(
                policy.ds_asset_id.clone(),
                policy.treasury_account_id.clone(),
            )
    {
        return Err(invalid(
            "original exact institutional price or earning policy changed",
        ));
    }
    Ok(policy)
}

/// The selected service admission retains frozen retail behavior for ordinary transactions.
pub(crate) fn service_admit(
    tx: &SignedTransaction,
    stx: &mut StateTransaction<'_, '_>,
) -> Result<(), TransactionRejectionReason> {
    if stx.institutional_fee_execution.is_some() {
        return Err(rejected("institutional execution context cannot be reused"));
    }
    selected_protocol(&stx.world).map_err(rejected)?;
    crate::retail_fee::admit(tx, stx)
}

/// Observe only the exact principal of a native quorum-derived permit; all other paths stay retail.
pub(crate) fn service_record_payment(
    stx: &mut StateTransaction<'_, '_>,
    source: &AssetId,
    destination: &AccountId,
    amount: &Quantity,
) -> Result<(), InstructionExecutionError> {
    let Some(context) = stx.institutional_fee_execution.as_mut() else {
        return crate::retail_fee::record_payment(stx, source, destination, amount);
    };
    let terms = &context.proposal.terms;
    let minor = iroha_data_model::fastpq::normalized_numeric_to_u64(amount.as_numeric(), 2);
    if context.principal_observed
        || source != &terms.source_asset_id
        || destination != &terms.destination_account_id
        || minor != Some(terms.principal_minor_units)
    {
        return Err(invalid(
            "institutional consent admits exactly one original principal leg",
        ));
    }
    context.principal_observed = true;
    Ok(())
}

/// Private exact collection capability minted after native quorum and current-price checks.
pub(crate) struct InstitutionalCollectionPermit {
    policy: ValidationFeePolicyV1,
    source: AssetId,
    receipt_id: [u8; 32],
    month: u64,
    fee: u64,
}
impl InstitutionalCollectionPermit {
    /// Borrow exact immutable collection inputs; this method cannot mint a permit.
    pub(crate) fn collection(&self) -> (&ValidationFeePolicyV1, &AssetId, [u8; 32], u64, u64) {
        (
            &self.policy,
            &self.source,
            self.receipt_id,
            self.month,
            self.fee,
        )
    }
}

/// Finalize principal, original exact fee, receipt chain and terminal state in one overlay.
pub(crate) fn service_finalize(
    stx: &mut StateTransaction<'_, '_>,
) -> Result<(), TransactionRejectionReason> {
    let Some(context) = stx.institutional_fee_execution.take() else {
        return crate::retail_fee::finalize(stx);
    };
    if !context.principal_observed
        || stx.world.retail_fee_assessment.is_some()
        || !stx.world.retail_fee_observed_payments.is_empty()
    {
        return Err(rejected(
            "institutional principal missing or mixed with retail consent",
        ));
    }
    let proposal = &context.proposal;
    let now = stx.block_unix_timestamp_ms();
    if now < proposal.proposed_at_ms
        || now >= proposal.terms.expires_at_ms
        || now >= proposal.proposal_expires_at_ms
    {
        return Err(rejected("original institutional consent expired"));
    }
    let policy = current_policy_for_terms(stx, &proposal.terms).map_err(|e| {
        TransactionRejectionReason::Validation(iroha_data_model::ValidationFail::InstructionFailed(
            e,
        ))
    })?;
    let key = (
        proposal.terms.account_id.clone(),
        proposal.proposal_id.into(),
    );
    if stx.world.institutional_fee_proposals_v1.get(&key) != Some(proposal) {
        return Err(rejected("institutional original changed during execution"));
    }
    let head = stx
        .world
        .institutional_fee_heads_v1
        .get(&proposal.terms.account_id);
    let sequence = head
        .map_or(Some(1), |head| head.sequence.checked_add(1))
        .ok_or_else(|| rejected("institutional receipt sequence overflow"))?;
    let receipt_id =
        institutional_receipt_id_v1(proposal.proposal_id, context.execution_transaction_hash)
            .map_err(|e| rejected(e.to_string()))?;
    let receipt = InstitutionalFeeReceiptV1 {
        schema_version: 1,
        network_id: proposal.terms.network_id,
        account_id: proposal.terms.account_id.clone(),
        sequence,
        previous_receipt_hash: head.map(|head| head.receipt_hash),
        receipt_id,
        proposal_id: proposal.proposal_id,
        terms_hash: proposal.terms_hash,
        terms: proposal.terms.clone(),
        proposal_transaction_hash: proposal.proposal_transaction_hash,
        execution_transaction_hash: context.execution_transaction_hash,
        proposed_at_ms: proposal.proposed_at_ms,
        proposal_expires_at_ms: proposal.proposal_expires_at_ms,
        recorded_at_height: stx.block_height(),
        recorded_at_ms: now,
        scheduled_minor_units: proposal.terms.fee_minor_units,
        collected_minor_units: proposal.terms.fee_minor_units,
        waived_minor_units: 0,
    };
    receipt.validate().map_err(rejected)?;
    let permit = InstitutionalCollectionPermit {
        policy,
        source: proposal.terms.fee_source_asset_id.clone(),
        receipt_id: receipt_id.into(),
        month: proposal.terms.billing_month_start_ms,
        fee: proposal.terms.fee_minor_units,
    };
    crate::retail_fee::collect_institutional_fee(stx, &permit)?;
    let receipt_hash = receipt
        .receipt_hash()
        .map_err(|e| rejected(e.to_string()))?;
    if stx
        .world
        .institutional_fee_receipts_v1
        .get(&(receipt.account_id.clone(), sequence))
        .is_some()
    {
        return Err(rejected("institutional receipt replay"));
    }
    stx.world
        .institutional_fee_receipts_v1
        .insert((receipt.account_id.clone(), sequence).into(), receipt);
    stx.world.institutional_fee_heads_v1.insert(
        proposal.terms.account_id.clone(),
        InstitutionalFeeHeadV1 {
            schema_version: 1,
            account_id: proposal.terms.account_id.clone(),
            sequence,
            receipt_hash,
        },
    );
    let mut terminal = proposal.clone();
    terminal.status = InstitutionalFeeProposalStatusV1::Executed;
    read_retained_spec(stx, &terminal).map_err(|e| {
        TransactionRejectionReason::Validation(iroha_data_model::ValidationFail::InstructionFailed(
            e,
        ))
    })?;
    stx.world
        .institutional_fee_proposals_v1
        .insert(key.into(), terminal);
    crate::retail_fee::finalize(stx)
}

/// Quote exact terms for the separately selected protocol, without creating consent or moving value.
/// # Errors
/// Inactive/unknown selection, ineligible controller/enrollment, malformed pricing or overflow.
pub fn quote_payment(
    world: &impl WorldReadOnly,
    network: iroha_data_model::NetworkId,
    height: u64,
    now_ms: u64,
    source: AssetId,
    destination: AccountId,
    principal_minor_units: u64,
) -> Result<InstitutionalFeeTermsV1, crate::execution_attempt::ExecutionAttemptError<String>> {
    use crate::execution_attempt::ExecutionAttemptError;
    require_new_admission(world, height)?;
    let selected =
        selected_protocol(world)?.ok_or("institutional payment protocol is inactive".to_owned())?;
    let account = source.account();
    if network != selected.selector.network_id
        || selected
            .selector
            .institutional_multisig_accounts
            .binary_search(account)
            .is_err()
    {
        return Err(
            "payer is not listed by the exact selected institutional policy"
                .to_owned()
                .into(),
        );
    }
    let (current_spec, original_spec) = eligible_spec(world, account)?;
    let policy = crate::retail_fee::policy_at(world, height, now_ms)?
        .ok_or("no active pricing policy".to_owned())?;
    let assessment = crate::retail_fee::quote(
        world,
        height,
        now_ms,
        &RetailFeeQuoteRequestV1 {
            account_id: account.clone(),
            asset_definition_id: source.definition().clone(),
            transfers: vec![RetailFeePaymentLegV1 {
                destination_account_id: destination.clone(),
                amount_minor_units: principal_minor_units,
            }],
        },
    )?;
    if assessment.retail_enrolled {
        return Err(ExecutionAttemptError::Rejected(
            "retail enrollment cannot request institutional terms".into(),
        ));
    }
    let (_, end) = iroha_data_model::validation_fee::honiara_month_bounds(now_ms)?;
    let expires_at_ms = now_ms
        .checked_add(INSTITUTIONAL_FEE_APPROVAL_WINDOW_MS)
        .ok_or("approval deadline overflow".to_owned())?
        .min(
            now_ms
                .checked_add(current_spec.transaction_ttl_ms.get())
                .ok_or("proposal deadline overflow".to_owned())?,
        )
        .min(end);
    let terms = InstitutionalFeeTermsV1 {
        schema_version: 1,
        network_id: network,
        selector_definition_id: selected.selector_definition_id,
        selector_hash: selected
            .selector
            .selector_hash()
            .map_err(|e| e.to_string())?,
        execution_expectation: exact_expectation(world),
        account_id: account.clone(),
        multisig_spec_hash: Hash::new(&original_spec),
        fee_source_asset_id: source.clone(),
        source_asset_id: source,
        destination_account_id: destination,
        principal_minor_units,
        fee_destination_asset_id: AssetId::new(
            policy.ds_asset_id.clone(),
            policy.treasury_account_id.clone(),
        ),
        pricing_policy_hash: Hash::prehashed(policy.policy_hash().map_err(|e| e.to_string())?),
        pricing_policy_revision: policy.policy_version,
        billing_month_start_ms: assessment.billing_month_start_ms,
        fee_minor_units: assessment.fee_minor,
        expires_at_ms,
    };
    terms.validate().map_err(|e| e.to_owned())?;
    Ok(terms)
}

pub(crate) fn propose(
    instruction: iroha_data_model::isi::institutional_fee::ProposeInstitutionalPaymentV1,
    authority: &AccountId,
    stx: &mut StateTransaction<'_, '_>,
) -> Result<(), InstructionExecutionError> {
    if stx.institutional_fee_execution.is_some() {
        return Err(invalid(
            "cannot create consent during another institutional execution",
        ));
    }
    require_new_admission(&stx.world, stx.block_height()).map_err(invalid)?;
    current_policy_for_terms(stx, &instruction.terms)?;
    let account = instruction.terms.account_id.clone();
    let state =
        crate::smartcontracts::isi::multisig::read_registered_account_state(&stx.world, &account)
            .map_err(|e| {
                stx.world
                    .attempt_error_to_instruction_error(e.map_rejection(|e| invalid(e.to_string())))
            })?
            .ok_or_else(|| invalid("native multisig registration absent"))?;
    let weight = state
        .spec
        .signatories
        .get(authority)
        .copied()
        .ok_or_else(|| invalid("maker is not a native signatory"))?;
    if authority.multisig_policy().is_some() || u16::from(weight) >= state.spec.quorum.get() {
        return Err(invalid(
            "institutional payment requires maker plus independent checker",
        ));
    }
    let now = stx.block_unix_timestamp_ms();
    let deadline = now
        .checked_add(state.spec.transaction_ttl_ms.get())
        .ok_or_else(|| invalid("native proposal deadline overflow"))?;
    instruction
        .terms
        .validate_proposal_window(now, deadline)
        .map_err(invalid)?;
    let id = institutional_proposal_id_v1(
        &instruction.terms.network_id,
        &account,
        &instruction.proposal_nonce,
    )
    .map_err(|e| invalid(e.to_string()))?;
    let key = (account, id.into());
    if stx.world.institutional_fee_proposals_v1.get(&key).is_some() {
        return Err(invalid("institutional occurrence nonce already retained"));
    }
    let source_hash = stx
        .world
        .retail_fee_source_transaction_hash
        .ok_or_else(|| invalid("institutional proposal requires a signed transaction"))?;
    let proposal = InstitutionalFeeProposalV1 {
        schema_version: 1,
        proposal_id: id,
        proposal_nonce: instruction.proposal_nonce,
        terms_hash: instruction
            .terms
            .terms_hash()
            .map_err(|e| invalid(e.to_string()))?,
        terms: instruction.terms,
        original_multisig_spec: norito::encode_canonical(&state.spec)
            .map_err(|e| invalid(e.to_string()))?,
        proposer: authority.clone(),
        proposal_transaction_hash: Hash::prehashed(source_hash),
        proposed_at_ms: now,
        proposal_expires_at_ms: deadline,
        approvals: [authority.clone()].into_iter().collect(),
        status: InstitutionalFeeProposalStatusV1::Pending,
    };
    validate_retained_spec(&proposal, &state.spec).map_err(invalid)?;
    stx.world
        .institutional_fee_proposals_v1
        .insert(key.into(), proposal);
    Ok(())
}

pub(crate) fn approve(
    instruction: iroha_data_model::isi::institutional_fee::ApproveInstitutionalPaymentV1,
    authority: &AccountId,
    stx: &mut StateTransaction<'_, '_>,
) -> Result<(), InstructionExecutionError> {
    if stx.institutional_fee_execution.is_some()
        || stx.world.retail_fee_assessment.is_some()
        || !stx.world.retail_fee_observed_payments.is_empty()
    {
        return Err(invalid(
            "institutional approval cannot mix payment consents",
        ));
    }
    let key = (
        instruction.account_id.clone(),
        instruction.proposal_id.into(),
    );
    let mut proposal = stx
        .world
        .institutional_fee_proposals_v1
        .get(&key)
        .cloned()
        .ok_or_else(|| invalid("institutional occurrence absent"))?;
    let spec = read_retained_spec(stx, &proposal)?;
    if proposal.status != InstitutionalFeeProposalStatusV1::Pending
        || proposal.terms_hash != instruction.terms_hash
    {
        return Err(invalid(
            "institutional occurrence is terminal or original terms differ",
        ));
    }
    let now = stx.block_unix_timestamp_ms();
    if now < proposal.proposed_at_ms
        || now >= proposal.terms.expires_at_ms
        || now >= proposal.proposal_expires_at_ms
    {
        return Err(invalid("original institutional consent expired"));
    }
    current_policy_for_terms(stx, &proposal.terms)?;
    if !spec.signatories.contains_key(authority) || !proposal.approvals.insert(authority.clone()) {
        return Err(invalid(
            "checker is not a distinct unrecorded native signatory",
        ));
    }
    let weight: u32 = proposal
        .approvals
        .iter()
        .map(|actor| u32::from(spec.signatories[actor]))
        .sum();
    if weight < u32::from(spec.quorum.get()) {
        stx.world
            .institutional_fee_proposals_v1
            .insert(key.into(), proposal);
        return Ok(());
    }
    if proposal.approvals.len() < 2 {
        return Err(invalid("independent native checker missing"));
    }
    let source_hash = stx
        .world
        .retail_fee_source_transaction_hash
        .ok_or_else(|| invalid("institutional approval requires a signed transaction"))?;
    let terms = &proposal.terms;
    let amount: Quantity = format!(
        "{}.{:02}",
        terms.principal_minor_units / 100,
        terms.principal_minor_units % 100
    )
    .parse()
    .map_err(|e| invalid(format!("exact principal cannot be represented: {e}")))?;
    let transfer: iroha_data_model::isi::InstructionBox =
        iroha_data_model::isi::Transfer::asset_quantity(
            terms.source_asset_id.clone(),
            amount,
            terms.destination_account_id.clone(),
        )
        .into();
    let payer = terms.account_id.clone();
    stx.world
        .institutional_fee_proposals_v1
        .insert(key.into(), proposal.clone());
    stx.institutional_fee_execution = Some(InstitutionalExecutionContext {
        proposal,
        execution_transaction_hash: Hash::prehashed(source_hash),
        principal_observed: false,
    });
    crate::smartcontracts::isi::execute_borrowed_instruction(&transfer, &payer, stx)
}

pub(crate) fn cancel(
    instruction: iroha_data_model::isi::institutional_fee::CancelInstitutionalPaymentV1,
    authority: &AccountId,
    stx: &mut StateTransaction<'_, '_>,
) -> Result<(), InstructionExecutionError> {
    if stx.institutional_fee_execution.is_some() || authority != &instruction.account_id {
        return Err(invalid(
            "cancellation requires the exact native account quorum authority",
        ));
    }
    selected_protocol(&stx.world)
        .map_err(invalid)?
        .ok_or_else(|| invalid("institutional protocol is inactive"))?;
    let key = (instruction.account_id, instruction.proposal_id.into());
    let mut proposal = stx
        .world
        .institutional_fee_proposals_v1
        .get(&key)
        .cloned()
        .ok_or_else(|| invalid("institutional occurrence absent"))?;
    read_retained_spec(stx, &proposal)?;
    if proposal.status != InstitutionalFeeProposalStatusV1::Pending
        || proposal.terms_hash != instruction.terms_hash
    {
        return Err(invalid(
            "cancellation original differs or occurrence is already terminal",
        ));
    }
    // No live-fee or deadline check: canceling the exact original cannot perform its payment.
    proposal.status = InstitutionalFeeProposalStatusV1::Canceled;
    stx.world
        .institutional_fee_proposals_v1
        .insert(key.into(), proposal);
    Ok(())
}

#[cfg(test)]
mod tests;

#[cfg(test)]
pub(crate) use tests::{with_executed_original, with_pending_original};
