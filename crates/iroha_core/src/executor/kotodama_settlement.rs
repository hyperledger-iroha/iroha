//! Reconcile one deployed contract payment against the authoritative Network row and ledger.
//!
//! This is a read-only audit over execution snapshots. It does not run in consensus. The caller
//! supplies authenticated execution, a reviewed payment claim and the exact pair of World views
//! straddling that input. A block-start and block-end pair is suitable only when no other work
//! changes these ledgers. See `specs/kotodama_settlement.md`.

use iroha_crypto::{Hash, HashOf};
use iroha_data_model::{
    asset::{AssetBalancePolicy, AssetBalanceScope, AssetId},
    block::{ExternalExecutionContext, SignedBlock, lane_admission::RoutingDecision},
    nexus::{
        FeeSponsorBeneficiaryEpochBudgetWindow, FeeSponsorBlockBudgetWindow,
        FeeSponsorBudgetCounterKey, FeeSponsorBudgetWindow, FeeSponsorProgramEpochBudgetWindow,
        FeeSponsorProgramRevisionKey, FeeSponsorVaultKey,
    },
    smart_contract::ContractArtifactId,
    transaction::{Executable, FeeChargeKind, SignedTransaction, TransactionEntrypoint},
};
use iroha_primitives::numeric::Quantity;
use mv::storage::StorageReadOnly;

use super::{WorldReadOnly, controller_record, counter_spent, root_fees};

/// Independent expectation for one exact signed contract invocation.
#[derive(Debug, Clone)]
pub struct Payment {
    /// Outer input commitment, including the deployed code, arguments and signed fee intent.
    pub input: HashOf<TransactionEntrypoint>,
    /// Complete compared image from the reviewed `koto verify --bytecode` report.
    pub image_hash: Hash,
    /// Physical route selected for this input.
    pub route: RoutingDecision,
    /// Canonical principal debit, including the source partition.
    pub source: AssetId,
    /// Canonical credit, including the independently resolved destination partition.
    pub destination: AssetId,
    /// Exact positive principal, before charging the fee.
    pub amount: Quantity,
}

/// The principal and the charge have distinct commit conditions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// The expected principal movement committed.
    Applied,
    /// Business work rolled back. The receipt and the burn survived.
    ChargedRejection,
    /// Neither the principal nor the fee committed.
    UnchargedRejection,
}

/// Reconciled effects. A successful audit of a rejection is never a successful payment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settlement {
    /// Actual business disposition.
    pub outcome: Outcome,
    /// Physical account and partition debited for the burn, absent for zero charge.
    pub payer: Option<AssetId>,
    /// Exact actual fee, never the reserved maximum.
    pub charge: Quantity,
    /// Signed unused capacity. This is not a separate credit to the payer.
    pub unused_limit: Quantity,
}

/// Check the result, fee, principal, balances, supply and sponsor accounting for a direct payment.
///
/// This traverses the balance, definition and sponsor ledgers without copying them. It checks
/// the input and output commitments of the executed block, not its consensus certificate. The
/// source of truth for the work count is the authenticated receipt. The original fee policy
/// must be visible in `before`. The caller must check [`Settlement::outcome`] before releasing
/// goods or treating the payment as final.
///
/// # Errors
/// Rejects a different invocation or output, unsupported payment shape, missing evidence,
/// inconsistent receipt, unaccounted monetary mutation, or unrepresentable arithmetic.
pub fn verify_payment(
    before: &impl WorldReadOnly,
    after: &impl WorldReadOnly,
    block: &SignedBlock,
    index: u32,
    claim: &Payment,
) -> Result<Settlement, &'static str> {
    block
        .validate_output_merkle_cache()
        .map_err(|_| "invalid execution commitments")?;
    let input = block
        .network_entrypoint_at(index as usize)
        .ok_or("missing payment input")?;
    let (_, output) = block
        .network_execution_output_at(index)
        .ok_or("missing payment output")?;
    let result = output.result();
    if input.hash() != claim.input || block.header().height().get() <= 1 {
        return Err("payment requires the expected post-genesis input");
    }
    let mut routes = block
        .execution_context()
        .ok_or("missing routing commitment")?
        .external
        .iter()
        .filter(|context| context.entrypoint_hash == claim.input);
    if routes.next()
        != Some(&ExternalExecutionContext::new(
            claim.input,
            claim.route.lane_id,
            claim.route.dataspace_id,
        ))
        || routes.next().is_some()
    {
        return Err("expected exactly the selected single-route payment");
    }
    let TransactionEntrypoint::External(tx) = input else {
        return Err("payment requires a signed external invocation");
    };
    let Executable::ContractCall(call) = tx.instructions() else {
        return Err("payment requires a direct deployed contract call");
    };
    if before.contract_instances().get(&call.contract_address) != Some(&call.expected_code_hash)
        || after.contract_instances().get(&call.contract_address) != Some(&call.expected_code_hash)
    {
        return Err("payment artifact differs from the deployed contract");
    }
    let artifact = ContractArtifactId::for_address(&call.contract_address, call.expected_code_hash)
        .map_err(|_| "invalid contract address")?;
    let bytes = before
        .contract_code()
        .get(&artifact)
        .ok_or("missing contract image")?;
    if Hash::new(bytes) != claim.image_hash || after.contract_code().get(&artifact) != Some(bytes) {
        return Err("payment does not match the reviewed complete image");
    }
    let subject = crate::smartcontracts::code::try_borrow_bound_contract_subject_from_world(
        before,
        &call.contract_address,
    )
    .map_err(|_| "unavailable original contract binding")?
    .ok_or("inactive contract")?;
    if crate::smartcontracts::code::try_borrow_bound_contract_subject_from_world(
        after,
        &call.contract_address,
    )
    .map_err(|_| "unavailable resulting contract binding")?
        != Some(subject)
    {
        return Err("payment changed the contract subject");
    }
    if !output.completions().is_empty()
        || result.as_ref().is_ok_and(|steps| !steps.is_empty())
        || !result.batch_transfer_outcomes().is_empty()
    {
        return Err("payment cannot include callbacks or independently settled legs");
    }
    let height = block.header().height().get();
    let policy = before
        .parameters()
        .root_fees()
        .ok_or("missing original fee policy")?;
    let fees = root_fees::effective(before, policy).map_err(|_| "invalid original fee policy")?;
    let scope = fees
        .private_scope(Some(claim.route.dataspace_id))
        .map_err(|_| "wrong fee partition")?;
    let currency = fees.currency().map_err(|_| "unavailable fee currency")?;
    let intent = tx.fee_payment_intent();
    let limit = match intent.charge_limits() {
        [cap] if cap.kind == FeeChargeKind::Nexus && cap.asset_definition_id == currency => {
            cap.max_amount.clone()
        }
        [] => Quantity::zero(),
        _ => return Err("payment requires only the original Nexus fee currency"),
    };
    let receipt = result.nexus_fee_receipt();
    let charge = if let Some(burn) = receipt {
        burn.validate_for_network_input(input, height)
            .map_err(|_| "invalid signed Nexus charge")?;
        let work = &burn.schedule;
        if burn.fee_asset_id != currency
            || burn.lane_id != claim.route.lane_id
            || burn.dataspace_id != claim.route.dataspace_id
            || work.base_fee != policy.base_fee
            || work.per_byte_fee != policy.per_byte_fee
            || work.per_instruction_fee != policy.per_instruction_fee
            || work.per_gas_unit_fee != policy.per_gas_unit_fee
            || work.instruction_count != 0
        {
            return Err("receipt differs from the route, direct call or original fee schedule");
        }
        check_charged_gas(before, after, tx, work.gas_used)?;
        burn.fee_amount.clone()
    } else {
        if result.is_ok() && direct_charge_applies(policy) {
            return Err("priced payment lacks an actual charge");
        }
        Quantity::zero()
    };
    let account = if intent.sponsor_program().is_some() {
        if scope.is_some() && !charge.is_zero() {
            super::check_private_fee_payer(before, policy, tx.authority(), intent, height)
                .map_err(|_| "private fee sponsorship unavailable")?;
            let (program, revision) = intent.sponsor_program().expect("selected sponsor");
            let resolved = super::resolve_fee_sponsor_at_height(
                before,
                None,
                (program, revision),
                tx.authority(),
                tx.payload(),
                height,
                super::fee_sponsor_multisig::RuleContext::admission(
                    block
                        .header()
                        .creation_time()
                        .as_millis()
                        .try_into()
                        .map_err(|_| "invalid block time")?,
                ),
            )
            .map_err(|_| "ineligible private sponsor or operation")?;
            super::evaluate_fee_sponsor_capacity(
                before,
                &resolved,
                tx.authority(),
                height,
                &[super::FeeChargeBound {
                    kind: FeeChargeKind::Nexus,
                    asset_definition_id: currency.clone(),
                    max_bound: charge.clone(),
                }],
            )
            .map_err(|_| "private sponsor capacity differs from the charge")?;
        }
        &policy.sponsor_vault_custody_account_id
    } else {
        tx.authority()
    };
    let payer = AssetId::with_scope(
        currency,
        account.clone(),
        scope.map_or(AssetBalanceScope::Global, AssetBalanceScope::Dataspace),
    );
    let outcome = if result.is_ok() {
        Outcome::Applied
    } else if receipt.is_some() {
        Outcome::ChargedRejection
    } else {
        Outcome::UnchargedRejection
    };
    check_assets(before, after, claim, outcome, &payer, &charge)?;
    check_sponsor(before, after, tx, height, &payer, &charge)?;
    Ok(Settlement {
        outcome,
        payer: receipt.map(|_| payer),
        unused_limit: limit
            .checked_sub(&charge)
            .map_err(|_| "invalid unused fee limit")?,
        charge,
    })
}

// A direct ContractCall has zero billable native instructions even when
// the guest queues effects. A global policy may price only instructions.
fn direct_charge_applies(policy: &iroha_data_model::block::consensus::RootFeePolicy) -> bool {
    !policy.base_fee.is_zero()
        || !policy.per_byte_fee.is_zero()
        || !policy.per_gas_unit_fee.is_zero()
}

fn check_charged_gas(
    before: &impl WorldReadOnly,
    after: &impl WorldReadOnly,
    tx: &SignedTransaction,
    charged: u64,
) -> Result<(), &'static str> {
    // The signed limit covers contract work and its nested writes. A first-use
    // authority record sits outside that limit, including on charged rejection.
    // Reconstruct only that extra component from the actual predecessor and
    // signed witness, and require the corresponding write to have committed.
    let prior = before.account_controller(tx.authority());
    let current = after.account_controller(tx.authority());
    let witness = tx
        .bound_authority_witness()
        .map_err(|_| "invalid payment authority witness")?;
    let step = controller_record::authority_record_step(prior, witness.view())
        .map_err(|_| "payment authority record disagrees with the signature")?;
    let record_gas = match step {
        controller_record::AuthorityRecordStep::Recorded if current == prior => 0,
        controller_record::AuthorityRecordStep::Write(record) if current == Some(&record) => {
            crate::gas::account_controller_record_gas(&record)
        }
        _ => return Err("authority record differs from the charged call"),
    };
    let limit = tx
        .fee_payment_intent()
        .gas_limit()
        .ok_or("charged contract call lacks a signed gas limit")?;
    if charged
        .checked_sub(record_gas)
        .is_none_or(|gas| gas > limit.get())
    {
        return Err("receipt gas differs from the authority record or signed gas limit");
    }
    Ok(())
}

fn check_assets(
    before: &impl WorldReadOnly,
    after: &impl WorldReadOnly,
    claim: &Payment,
    outcome: Outcome,
    payer: &AssetId,
    charge: &Quantity,
) -> Result<(), &'static str> {
    if claim.amount.is_zero()
        || claim.source == claim.destination
        || claim.source.definition() != claim.destination.definition()
    {
        return Err("expected a positive transfer between distinct balances of one asset");
    }
    // Check named rows even when absent on both sides. Apply principal first, then fees.
    // In particular the receiver can be the payer and the payment can be in the fee asset.
    let keys = [&claim.source, &claim.destination, payer];
    for key in keys {
        let definition = before
            .asset_definitions()
            .get(key.definition())
            .ok_or("unregistered asset")?;
        if !matches!(
            (definition.balance_scope_policy(), key.scope()),
            (AssetBalancePolicy::Global, AssetBalanceScope::Global)
                | (
                    AssetBalancePolicy::DataspaceRestricted,
                    AssetBalanceScope::Dataspace(_)
                )
        ) {
            return Err("balance partition contradicts its asset policy");
        }
        let mut expected = before
            .assets()
            .get(key)
            .map_or_else(Quantity::zero, |q| q.0.clone());
        if outcome == Outcome::Applied {
            if key == &claim.source {
                expected = expected
                    .checked_sub(&claim.amount)
                    .map_err(|_| "unfunded principal")?;
            } else if key == &claim.destination {
                expected = expected
                    .checked_add(&claim.amount)
                    .map_err(|_| "principal credit overflow")?;
            }
        }
        if key == payer {
            expected = expected
                .checked_sub(charge)
                .map_err(|_| "unfunded fee burn")?;
        }
        if after
            .assets()
            .get(key)
            .map_or_else(Quantity::zero, |q| q.0.clone())
            != expected
        {
            return Err("principal or fee balance mismatch");
        }
    }
    // Check both directions so insertions and removals outside the frame cannot disappear.
    for (key, value) in before.assets().iter() {
        if !keys.contains(&key) && after.assets().get(key) != Some(value) {
            return Err("unrelated balance changed");
        }
    }
    for (key, _) in after.assets().iter() {
        if !keys.contains(&key) && before.assets().get(key).is_none() {
            return Err("unrelated balance created");
        }
    }
    for (id, prior) in before.asset_definitions().iter() {
        let current = after
            .asset_definitions()
            .get(id)
            .ok_or("asset definition removed")?;
        let expected = if id == payer.definition() {
            prior
                .total_quantity()
                .checked_sub(charge)
                .map_err(|_| "invalid burn supply")?
        } else {
            prior.total_quantity().clone()
        };
        if current.total_quantity() != &expected
            || current.balance_scope_policy() != prior.balance_scope_policy()
        {
            return Err("asset supply or balance policy mismatch");
        }
    }
    if after
        .asset_definitions()
        .iter()
        .any(|(id, _)| before.asset_definitions().get(id).is_none())
    {
        return Err("unexpected asset definition");
    }
    Ok(())
}

fn check_sponsor(
    before: &impl WorldReadOnly,
    after: &impl WorldReadOnly,
    tx: &SignedTransaction,
    height: u64,
    payer: &AssetId,
    charge: &Quantity,
) -> Result<(), &'static str> {
    let mut retired = arrayvec::ArrayVec::<FeeSponsorBudgetCounterKey, 3>::new();
    let charged = if let Some((program, revision)) = tx
        .fee_payment_intent()
        .sponsor_program()
        .filter(|_| !charge.is_zero())
    {
        let key = FeeSponsorVaultKey {
            program_id: program.clone(),
            asset_definition_id: payer.definition().clone(),
        };
        let vault = before
            .fee_sponsor_vaults()
            .get(&key)
            .ok_or("missing sponsor vault")?;
        let remaining = vault
            .balance
            .checked_sub(charge)
            .map_err(|_| "unfunded sponsor vault")?;
        let current = after
            .fee_sponsor_vaults()
            .get(&key)
            .ok_or("sponsor vault removed")?;
        if current.key != key || vault.key != key || current.balance != remaining {
            return Err("sponsor vault differs from the burn");
        }
        let revision_key = FeeSponsorProgramRevisionKey::new(program.clone(), revision);
        let budget = before
            .fee_sponsor_program_revisions()
            .get(&revision_key)
            .and_then(|spec| {
                spec.asset_budgets
                    .iter()
                    .find(|b| &b.asset_definition_id == payer.definition())
            })
            .ok_or("missing signed sponsor budget")?;
        let epoch = (height - 1) / budget.epoch_length_blocks.get();
        if super::private_sponsorship_enabled(before) {
            retired = super::expired_private_sponsor_counters(
                before,
                program,
                payer.definition(),
                height,
                epoch,
            );
            if retired
                .iter()
                .any(|key| after.fee_sponsor_budget_counters().get(key).is_some())
            {
                return Err("private sponsor retained an expired budget counter");
            }
        }
        let windows = [
            FeeSponsorBudgetWindow::Block(FeeSponsorBlockBudgetWindow { height }),
            FeeSponsorBudgetWindow::ProgramEpoch(FeeSponsorProgramEpochBudgetWindow { epoch }),
            FeeSponsorBudgetWindow::BeneficiaryEpoch(FeeSponsorBeneficiaryEpochBudgetWindow {
                epoch,
                beneficiary: tx.authority().clone(),
            }),
        ]
        .map(|window| FeeSponsorBudgetCounterKey {
            program_id: program.clone(),
            asset_definition_id: payer.definition().clone(),
            window,
        });
        for (window, maximum) in windows.iter().zip([
            &budget.per_block,
            &budget.per_program_epoch,
            &budget.per_beneficiary_epoch,
        ]) {
            let expected = counter_spent(before, window)
                .checked_add(charge)
                .map_err(|_| "sponsor spend overflow")?;
            if &expected > maximum
                || charge > &budget.per_transaction
                || remaining < budget.reserve_floor
                || after
                    .fee_sponsor_budget_counters()
                    .get(window)
                    .is_none_or(|entry| &entry.key != window || entry.spent != expected)
            {
                return Err("sponsor accounting disagrees with the charged budget");
            }
        }
        Some((key, windows))
    } else {
        None
    };
    let untouched_vault =
        |key: &FeeSponsorVaultKey| charged.as_ref().is_none_or(|(selected, _)| selected != key);
    let untouched_counter = |key: &FeeSponsorBudgetCounterKey| {
        !retired.contains(key)
            && charged
                .as_ref()
                .is_none_or(|(_, windows)| !windows.contains(key))
    };
    if before
        .fee_sponsor_vaults()
        .iter()
        .filter(|(k, _)| untouched_vault(k))
        .ne(after
            .fee_sponsor_vaults()
            .iter()
            .filter(|(k, _)| untouched_vault(k)))
        || before
            .fee_sponsor_budget_counters()
            .iter()
            .filter(|(k, _)| untouched_counter(k))
            .ne(after
                .fee_sponsor_budget_counters()
                .iter()
                .filter(|(k, _)| untouched_counter(k)))
    {
        return Err("unexpected sponsor debit or budget movement");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{Quantity, direct_charge_applies};

    #[test]
    fn missing_success_receipt_is_allowed_only_when_direct_rates_are_zero() {
        let mut policy = iroha_config::parameters::defaults::nexus::fees::genesis_policy();
        policy.base_fee = Quantity::zero();
        policy.per_byte_fee = Quantity::zero();
        policy.per_gas_unit_fee = Quantity::zero();
        policy.per_instruction_fee = Quantity::zero();
        assert!(!direct_charge_applies(&policy));
        policy.per_instruction_fee = Quantity::one();
        assert!(!direct_charge_applies(&policy));
        policy.base_fee = Quantity::one();
        assert!(direct_charge_applies(&policy));
        policy.base_fee = Quantity::zero();
        policy.per_byte_fee = Quantity::one();
        assert!(direct_charge_applies(&policy));
        policy.per_byte_fee = Quantity::zero();
        policy.per_gas_unit_fee = Quantity::one();
        assert!(direct_charge_applies(&policy));
    }
}
