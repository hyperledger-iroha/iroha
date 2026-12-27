//! The debit owner's exact quote travels with the certified AMX leg.
//! Prepare escrows the entire debit. Only authenticated Commit earns a fee.

use super::*;
use iroha_data_model::{
    asset::{AssetBalancePolicy, AssetBalanceScope},
    sumeragi_amx::{AmxTransferEscrowV1, AmxTransferLegV1},
};
use std::borrow::Cow;

/// A restricted monetary definition on a signed participant has exactly one local
/// balance partition. Maintenance, payments and reward backing must all use it.
pub(crate) fn payment_asset(
    world: &impl WorldReadOnly,
    definition: &AssetDefinitionId,
    account: &AccountId,
) -> AssetId {
    if let Some(root) = world.sumeragi_amx_participant().canonical()
        && world
            .asset_definitions()
            .get(definition)
            .is_some_and(|asset| {
                asset.balance_scope_policy() == AssetBalancePolicy::DataspaceRestricted
            })
    {
        return AssetId::with_scope(
            definition.clone(),
            account.clone(),
            AssetBalanceScope::Dataspace(root.participant.dataspace),
        );
    }
    AssetId::new(definition.clone(), account.clone())
}

/// A pending Yes reserves its quoted allowance position until Commit or Abort.
/// This bounded scan uses the same canonical participant records as settlement.
pub(super) fn pending_assessments(
    world: &impl WorldReadOnly,
) -> impl Iterator<Item = &RetailFeeAssessmentV1> {
    world
        .sumeragi_amx_participant()
        .canonical()
        .into_iter()
        .flat_map(|state| &state.escrows)
        .filter(|record| record.settled.is_none())
        .filter_map(|record| record.leg.retail_assessment.as_ref())
}

/// Preserve the fee portion of every possible credit alongside its principal.
/// A wallet can receive a refund, a beneficiary receives principal only, and
/// the treasury can earn every assessed fee. The original registry's custody
/// is immutable across all policy revisions.
pub(crate) fn pending_native_amx_fees(
    world: &impl WorldReadOnly,
    id: &AssetId,
) -> Result<Option<Quantity>, FeeReadError> {
    let Some(state) = world.sumeragi_amx_participant().canonical() else {
        return Ok(None);
    };
    if id.scope() != &AssetBalanceScope::Dataspace(state.participant.dataspace) {
        return Ok(None);
    }
    let mut treasury = None;
    let mut sum = 0_u64;
    let mut reserved = false;
    for record in &state.escrows {
        if record.settled.is_some() || record.leg.source.definition() != id.definition() {
            continue;
        }
        let Some(assessment) = &record.leg.retail_assessment else {
            continue;
        };
        if treasury.is_none() {
            treasury = Some(
                registry(world)?
                    .and_then(|r| {
                        r.head()
                            .map(|entry| entry.policy.treasury_account_id.clone())
                    })
                    .ok_or_else(|| "pending AMX payment lost its treasury".to_owned())?,
            );
        }
        if Some(id.account()) == treasury.as_ref() || id.account() == record.leg.source.account() {
            sum = sum
                .checked_add(assessment.fee_minor)
                .ok_or_else(|| "native AMX reserved fees exceed monetary capacity".to_owned())?;
            reserved = true;
        }
        reserved |= id.account() == &record.leg.destination || id.account() == &record.custody;
    }
    Ok(reserved.then(|| quantity(sum)))
}

/// Precheck the AMX custody aggregate and the exact eventual treasury credit.
/// Existing unsettled payments already occupy their maximum incoming capacity.
pub(crate) fn admit_native_amx_fee(
    world: &WorldTransaction<'_, '_>,
    leg: &AmxTransferLegV1,
) -> Result<bool, InstructionExecutionError> {
    let Some(assessment) = &leg.retail_assessment else {
        return Ok(true);
    };
    let registry = registry(world)
        .map_err(|error| world_read_error(world, error))?
        .ok_or_else(|| invalid("AMX payment has no fee registry"))?;
    let policy = &registry
        .registered_policies
        .iter()
        .find(|entry| entry.policy.policy_version == assessment.policy_revision)
        .ok_or_else(|| invalid("AMX payment has no earning policy"))?
        .policy;
    let participant = world
        .sumeragi_amx_participant()
        .canonical()
        .ok_or_else(|| invalid("AMX fee admission requires the original participant"))?;
    if participant.custody == policy.treasury_account_id
        || account_state(world, &participant.custody)
            .map_err(|error| world_read_error(world, error))?
            .is_some()
    {
        return Ok(false);
    }
    let custody = payment_asset(world, &policy.ds_asset_id, &participant.custody);
    let beneficiary = payment_asset(world, &policy.ds_asset_id, &leg.destination);
    let treasury = payment_asset(world, &policy.ds_asset_id, &policy.treasury_account_id);
    let total = native_amx_funding_amount(leg)?;
    // Materializing overdue maintenance during either balance update can
    // credit the same treasury. Include those existing earnings at admission.
    let mut earnings = assessment.fee_minor;
    for id in [&leg.source, &beneficiary] {
        if let Some(balance) = projected_balance(world, id, world.retail_fee_now_ms)
            .map_err(|error| world_read_error(world, error))?
        {
            let Some(due) = stored_balance(world, id)?.checked_sub(minor(&balance)?) else {
                return Ok(false);
            };
            let Some(credit) = earnings.checked_add(due) else {
                return Ok(false);
            };
            earnings = credit;
        }
    }
    let fee = quantity(earnings);
    let treasury_credit = if beneficiary == treasury {
        leg.amount
            .checked_add(&fee)
            .map_err(|_| invalid("AMX treasury overflow"))?
    } else {
        fee
    };
    for (id, amount) in [
        (&custody, total.as_ref()),
        (&beneficiary, &leg.amount),
        (&treasury, &treasury_credit),
    ] {
        if amount.is_zero() {
            continue;
        }
        match world.precheck_numeric_asset_credit_exact(id, amount) {
            Ok(candidate) if minor(&candidate).is_ok() => {}
            Ok(_) | Err(InstructionExecutionError::AssetTransferAdmission(_)) => return Ok(false),
            Err(error) => return Err(error),
        }
    }
    Ok(true)
}

/// Amount locked at Prepare and returned on Abort. Never collect a second
/// debit from the original wallet after global finality.
pub(crate) fn native_amx_funding_amount(
    leg: &AmxTransferLegV1,
) -> Result<Cow<'_, Quantity>, InstructionExecutionError> {
    let fee = leg.retail_assessment.as_ref().map_or(0, |a| a.fee_minor);
    if fee == 0 {
        return Ok(Cow::Borrowed(&leg.amount));
    }
    leg.amount
        .checked_add(&quantity(fee))
        .map(Cow::Owned)
        .map_err(|_| invalid("native AMX principal and assessed fee overflow"))
}

// An open Yes must remain deliverable to either beneficiary or payer. The
// principal and the retained payment fee must never touch sponsor backing.
fn disjoint_from_private_sponsor_custody(
    world: &impl WorldReadOnly,
    leg: &AmxTransferLegV1,
    treasury: Option<&AccountId>,
) -> bool {
    if !crate::runtime::catalog::private_sponsorship::custody_protected(world) {
        return true;
    }
    let Some(fees) = world.parameters().root_fees() else {
        return false;
    };
    let vault = &fees.sponsor_vault_custody_account_id;
    leg.source.definition() != &fees.fee_asset_id
        || (leg.source.account() != vault
            && &leg.destination != vault
            && treasury != Some(vault)
            && world
                .sumeragi_amx_participant()
                .canonical()
                .is_none_or(|p| &p.custody != vault))
}

/// Check the reviewed payment without mutating balances, receipts or usage.
/// Current direct owner approval commits to this complete leg via the transaction ID.
/// The carrier's own fee metadata is never used as authority for the customer.
pub(crate) fn native_amx_leg_supported(
    world: &impl WorldReadOnly,
    leg: &AmxTransferLegV1,
    height: u64,
    now_ms: u64,
) -> Result<bool, FeeReadError> {
    if !disjoint_from_private_sponsor_custody(world, leg, None) {
        return Ok(false);
    }
    let source = &leg.source;
    let payer = account_state(world, source.account())?;
    let payee = account_state(world, &leg.destination)?;
    let Some(registry) = registry(world)? else {
        return Ok(payer.is_none() && payee.is_none() && leg.retail_assessment.is_none());
    };
    registry.validate().map_err(|e| e.to_string())?;
    if registry
        .head()
        .is_none_or(|entry| entry.policy.ds_asset_id != *source.definition())
    {
        // Enrollment has no monetary effects outside the governed asset.
        return Ok(leg.retail_assessment.is_none());
    }
    let Some(assessment) = &leg.retail_assessment else {
        return Ok(false);
    };
    let Some(entry) = registry.effective_entry_at(height, now_ms) else {
        return Ok(false);
    };
    if assessment.account_id != *source.account()
        || !disjoint_from_private_sponsor_custody(
            world,
            leg,
            Some(&entry.policy.treasury_account_id),
        )
        || source.account() == &entry.policy.treasury_account_id
        || now_ms >= assessment.expires_at_ms
        || assessment.payments_used_before == u64::MAX
        || payer
            .as_ref()
            .is_some_and(|wallet| wallet.closed_at_ms.is_some())
        || payee
            .as_ref()
            .is_some_and(|wallet| wallet.closed_at_ms.is_some())
        || payment_asset(world, source.definition(), source.account()) != *source
        || pending_assessments(world).any(|pending| {
            pending.retail_enrolled
                && pending.account_id == assessment.account_id
                && pending.billing_month_start_ms == assessment.billing_month_start_ms
        })
    {
        return Ok(false);
    }
    let Ok(principal) = minor(&leg.amount) else {
        return Ok(false);
    };
    let Some(debit) = principal.checked_add(assessment.fee_minor) else {
        return Ok(false);
    };
    let request = RetailFeeQuoteRequestV1 {
        account_id: source.account().clone(),
        asset_definition_id: source.definition().clone(),
        transfers: vec![RetailFeePaymentLegV1 {
            destination_account_id: leg.destination.clone(),
            amount_minor_units: principal,
        }],
    };
    let mut expected = quote(world, height, now_ms, &request)?;
    if assessment.expires_at_ms > expected.expires_at_ms {
        return Ok(false);
    }
    // The owner can shorten the acceptance window, including the SDK clock margin.
    expected.expires_at_ms = assessment.expires_at_ms;
    if assessment != &expected {
        return Ok(false);
    }
    // Verify the same Parliament enactments and custody used at reward credit.
    let payout = crate::validation_fee::active_payout_binding_in_world_at_height(world, height)
        .map_err(|error| error.map_rejection(|reason| reason.to_string()))?;
    if assessment.fee_minor > 0 {
        ensure_reward_history_open(world, assessment.billing_month_start_ms)?;
        if !payout.is_some_and(|payout| payout.custody() == entry.policy.reward_custody) {
            return Ok(false);
        }
    }
    let stored = stored_balance(world, source).map_err(|e| e.to_string())?;
    if payer.is_some_and(|wallet| wallet.balance_minor != stored) {
        return Ok(false);
    }
    let balance = match projected_balance(world, source, now_ms)? {
        Some(balance) => minor(&balance).map_err(|e| e.to_string())?,
        None => stored,
    };
    Ok(balance >= debit)
}

/// Consume the assessed portion of a verified Commit in its principal overlay.
/// The recorded transaction is the complete AMX intent, independent of which
/// signed carrier delivered the decision or how long that delivery took.
pub(crate) fn commit_native_amx_payment(
    stx: &mut StateTransaction<'_, '_>,
    delivery: crate::smartcontracts::isi::asset::isi::DeliveredAmxPayment<'_>,
) -> Result<(), InstructionExecutionError> {
    collect_after_delivery(stx, delivery.into_record())
}

fn collect_after_delivery(
    stx: &mut StateTransaction<'_, '_>,
    record: &AmxTransferEscrowV1,
) -> Result<(), InstructionExecutionError> {
    let Some(assessment) = record.leg.retail_assessment.as_ref() else {
        return Ok(());
    };
    let payer = record.leg.source.account();
    let registry = registry(&stx.world)
        .map_err(|error| world_read_error(&stx.world, error))?
        .ok_or_else(|| invalid("missing AMX earning policy registry"))?;
    let entry = registry
        .registered_policies
        .iter()
        .find(|entry| entry.policy.policy_version == assessment.policy_revision)
        .ok_or_else(|| invalid("missing retained AMX earning policy"))?;
    let policy = &entry.policy;
    if policy.ds_asset_id != *record.leg.source.definition()
        || !disjoint_from_private_sponsor_custody(
            &stx.world,
            &record.leg,
            Some(&policy.treasury_account_id),
        )
        || assessment.account_id != *payer
        || assessment.qualifying_payments != 1
        || record.custody == policy.treasury_account_id
        || record.custody == record.leg.destination
        || record.custody == *payer
    {
        return Err(invalid("AMX escrow changed its signed payment or custody"));
    }
    let period = assessment.billing_month_start_ms;
    let receipt_id = retail_fee_receipt_id_v1(
        payer,
        RetailFeeReceiptKindV1::Payment,
        period,
        Some(record.tx),
        None,
    )
    .map_err(invalid)?;
    if assessment.fee_minor > 0 {
        let custody = AssetId::with_scope(
            policy.ds_asset_id.clone(),
            record.custody.clone(),
            *record.leg.source.scope(),
        );
        let treasury = payment_asset(&stx.world, &policy.ds_asset_id, &policy.treasury_account_id);
        if treasury.scope() != custody.scope() {
            return Err(invalid(
                "AMX treasury differs from the signed balance scope",
            ));
        }
        let from = stored_balance(&stx.world, &custody)?;
        let to = stored_balance(&stx.world, &treasury)?;
        let remaining = from
            .checked_sub(assessment.fee_minor)
            .ok_or_else(|| invalid("AMX custody lost its assessed fee"))?;
        let credited = to
            .checked_add(assessment.fee_minor)
            .ok_or_else(|| invalid("AMX treasury credit overflow"))?;
        queue_collection_transcript(
            &mut stx.world,
            &custody,
            &policy.treasury_account_id,
            receipt_id,
            assessment.fee_minor,
            from,
            to,
        )?;
        set_balance(&mut stx.world, &custody, remaining)?;
        set_balance(&mut stx.world, &treasury, credited)?;
        stx.world
            .retail_fee_pending_credits
            .push((policy.clone(), period, assessment.fee_minor));
    }
    if assessment.retail_enrolled {
        let mut wallet = account_state(&stx.world, payer)
            .map_err(|error| world_read_error(&stx.world, error))?
            .ok_or_else(|| invalid("AMX lost its original enrolled payer"))?;
        // Monthly rollover has already closed any earlier allowance. Never
        // charge a late decision against the current month's free payments.
        if wallet.billing_month_start_ms == period {
            if wallet.payments_used != assessment.payments_used_before {
                return Err(invalid("AMX reserved payment position changed"));
            }
            wallet.payments_used = wallet
                .payments_used
                .checked_add(1)
                .ok_or_else(|| invalid("AMX wallet payment counter overflow"))?;
            write_account(&mut stx.world, &wallet)?;
        }
    }
    let mut receipt = RetailFeeReceiptV1 {
        receipt_id,
        account_id: payer.clone(),
        wallet_id: payer.clone(),
        sequence: 0,
        previous_receipt_hash: None,
        kind: RetailFeeReceiptKindV1::Payment,
        billing_month_start_ms: period,
        policy_revision: assessment.policy_revision,
        policy_hash: entry.policy_hash,
        scheduled_minor: assessment.fee_minor,
        collected_minor: assessment.fee_minor,
        waived_minor: 0,
        payment_count: assessment.qualifying_payments,
        source_transaction_hash: Some(record.tx),
        effective_at_ms: None,
        recorded_at_height: stx.world.retail_fee_height,
        assessment: Some(assessment.clone()),
    };
    store_receipt(&mut stx.world, &mut receipt)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::retail_fee_tests::{START, account, fixture, request, seed};
    use iroha_data_model::sumeragi_amx::native_transfer_effects_hash;

    #[test]
    fn private_fee_sponsor_custody_cannot_be_an_amx_party_or_treasury() {
        use iroha_data_model::block::BlockHeader;
        use iroha_test_samples::{ALICE_ID, BOB_ID};

        let (state, ds, currency) = crate::executor::root_fees::private_sponsor_fixture();
        let mut block = state.block(BlockHeader::new(2.try_into().unwrap(), None, None, 1, 0));
        let tx = block.transaction();
        let custody = crate::executor::root_fees::sponsor_vault_custody(&tx).unwrap();
        let leg = |payer: &AccountId, destination: &AccountId| AmxTransferLegV1 {
            source: AssetId::with_scope(
                currency.clone(),
                payer.clone(),
                AssetBalanceScope::Dataspace(ds),
            ),
            destination: destination.clone(),
            amount: Quantity::one(),
            retail_assessment: None,
        };
        let supported =
            |leg: &AmxTransferLegV1| native_amx_leg_supported(&tx.world, leg, 2, 1).unwrap();
        let ordinary = leg(&ALICE_ID, &BOB_ID);
        assert!(supported(&ordinary));
        assert!(!supported(&leg(custody, &BOB_ID)));
        assert!(!supported(&leg(&ALICE_ID, custody)));
        assert!(!disjoint_from_private_sponsor_custody(
            &tx.world,
            &ordinary,
            Some(custody)
        ));
    }

    fn leg_for(
        stx: &StateTransaction<'_, '_>,
        policy: &ValidationFeePolicyV1,
        now: u64,
    ) -> AmxTransferLegV1 {
        let owner = account(3);
        let request = request(policy, &owner, 1);
        AmxTransferLegV1 {
            source: payment_asset(&stx.world, &policy.ds_asset_id, &owner),
            destination: request.transfers[0].destination_account_id.clone(),
            retail_assessment: Some(quote(&stx.world, stx.block_height(), now, &request).unwrap()),
            amount: Quantity::from(1_u32),
        }
    }

    #[test]
    fn native_amx_rechecks_the_owner_exact_payment_and_enrollment_at_prepare() {
        let now = START + 1_000;
        fixture(now, |stx, policy| {
            let owner = account(3);
            seed(stx, &policy, &owner, 1_000, 50, START);
            let leg = leg_for(stx, &policy, now);
            let height = stx.block_height();
            let valid = |leg: &AmxTransferLegV1| {
                native_amx_leg_supported(&stx.world, leg, height, now).unwrap()
            };
            assert!(valid(&leg));
            assert_eq!(
                native_amx_funding_amount(&leg).unwrap().as_ref(),
                &quantity(110)
            );
            let assessment = leg.retail_assessment.as_ref().unwrap();
            for edit in [
                |leg: &mut AmxTransferLegV1| leg.retail_assessment = None,
                |leg: &mut AmxTransferLegV1| leg.destination = account(5),
                |leg: &mut AmxTransferLegV1| leg.amount = quantity(99),
                |leg: &mut AmxTransferLegV1| {
                    leg.retail_assessment.as_mut().unwrap().account_id = account(4)
                },
                |leg: &mut AmxTransferLegV1| leg.retail_assessment.as_mut().unwrap().fee_minor = 0,
                |leg: &mut AmxTransferLegV1| {
                    leg.retail_assessment.as_mut().unwrap().policy_revision += 1
                },
                |leg: &mut AmxTransferLegV1| {
                    leg.retail_assessment.as_mut().unwrap().retail_enrolled = false
                },
                |leg: &mut AmxTransferLegV1| {
                    leg.retail_assessment.as_mut().unwrap().expires_at_ms += 1
                },
            ] {
                let mut edited = leg.clone();
                edit(&mut edited);
                assert!(!valid(&edited));
            }
            assert!(
                !native_amx_leg_supported(&stx.world, &leg, height, assessment.expires_at_ms)
                    .unwrap()
            );
            let mut foreign = leg.clone();
            foreign.source =
                AssetId::new(policy.reward_custody.xor_asset_id.clone(), owner.clone());
            assert!(!valid(&foreign));
            foreign.retail_assessment = None;
            assert!(valid(&foreign));
            assert!(stx.world.retail_fee_pending_credits.is_empty());
            assert!(receipts(&stx.world, &owner, None, 10).unwrap().is_empty());

            seed(stx, &policy, &owner, 109, 50, START);
            assert!(!native_amx_leg_supported(&stx.world, &leg, height, now).unwrap());
            seed(stx, &policy, &owner, 1_000, 49, START);
            assert!(!native_amx_leg_supported(&stx.world, &leg, height, now).unwrap());
            let included = leg_for(stx, &policy, now);
            assert!(native_amx_leg_supported(&stx.world, &included, height, now).unwrap());
            assert_eq!(
                native_amx_funding_amount(&included).unwrap().as_ref(),
                &included.amount
            );
            close_account(stx, &owner).unwrap();
            assert!(!native_amx_leg_supported(&stx.world, &included, height, now).unwrap());
        });
    }

    #[test]
    fn native_amx_included_payment_advances_the_reserved_position_once() {
        let now = START + 1_000;
        fixture(now, |stx, policy| {
            let owner = account(3);
            seed(stx, &policy, &owner, 1_000, 49, START);
            let leg = leg_for(stx, &policy, now);
            let escrow = AmxTransferEscrowV1 {
                tx: [0x43; 32],
                effects_hash: native_transfer_effects_hash(&leg).unwrap(),
                leg,
                custody: account(5),
                settled: None,
            };
            set_balance(&mut stx.world, &escrow.leg.source, 900).unwrap();
            observe_balance(&mut stx.world, &escrow.leg.source).unwrap();
            collect_after_delivery(stx, &escrow).unwrap();
            finalize(stx).unwrap();
            let state = account_state(&stx.world, &owner).unwrap().unwrap();
            assert_eq!((state.balance_minor, state.payments_used), (900, 50));
            let receipt = receipts(&stx.world, &owner, None, 10).unwrap();
            assert_eq!(receipt.len(), 1);
            assert_eq!(
                (receipt[0].payment_count, receipt[0].collected_minor),
                (1, 0)
            );
            assert_eq!(receipt[0].assessment, escrow.leg.retail_assessment);
            assert!(collect_after_delivery(stx, &escrow).is_err());
            let treasury =
                payment_asset(&stx.world, &policy.ds_asset_id, &policy.treasury_account_id);
            assert!(stx.world.assets.get(&treasury).is_none());
        });
    }

    #[test]
    fn native_amx_projected_maintenance_cannot_be_spent_twice() {
        let now = honiara_month_bounds(START).unwrap().1 + 1_000;
        fixture(now, |stx, policy| {
            let owner = account(3);
            seed(stx, &policy, &owner, 199, 50, START);
            let leg = leg_for(stx, &policy, now);
            assert_eq!(leg.retail_assessment.as_ref().unwrap().fee_minor, 0);
            assert!(!native_amx_leg_supported(&stx.world, &leg, stx.block_height(), now).unwrap());
            assert_eq!(stored_balance(&stx.world, &leg.source).unwrap(), 199);
            assert!(receipts(&stx.world, &owner, None, 10).unwrap().is_empty());
            seed(stx, &policy, &owner, 200, 50, START);
            assert!(native_amx_leg_supported(&stx.world, &leg, stx.block_height(), now).unwrap());
            settle_balance_until(&mut stx.world, &leg.source, now).unwrap();
            assert_eq!(stored_balance(&stx.world, &leg.source).unwrap(), 100);
            finalize(stx).unwrap();
            let treasury =
                payment_asset(&stx.world, &policy.ds_asset_id, &policy.treasury_account_id);
            assert_eq!(stored_balance(&stx.world, &treasury).unwrap(), 100);
        });
    }

    #[test]
    fn native_amx_collection_uses_original_policy_after_month_rollover_and_backs_rewards() {
        let now = START + 1_000;
        let rollover = honiara_month_bounds(START).unwrap().1;
        fixture(rollover + 1_000, |stx, policy| {
            let owner = account(3);
            seed(stx, &policy, &owner, 1_000, 50, START);
            let leg = leg_for(stx, &policy, now);
            let escrow = AmxTransferEscrowV1 {
                tx: [0xA3; 32],
                effects_hash: native_transfer_effects_hash(&leg).unwrap(),
                leg,
                custody: account(5),
                settled: None,
            };
            let mut next = policy.clone();
            next.policy_version += 1;
            next.previous_policy_hash = Some(policy.policy_hash().unwrap());
            next.effective_from_ms = rollover;
            next.notice_published_at_ms = rollover - RETAIL_FEE_NOTICE_MS;
            next.retail_schedule.overage_minor = 35;
            let binding =
                crate::validation_fee::active_payout_binding_at_height(stx, stx.block_height())
                    .unwrap()
                    .unwrap();
            let updated =
                crate::validation_fee::tests::policy_registry(&[policy.clone(), next], &[binding]);
            updated.validate().unwrap();
            crate::validation_fee::tests::install_policy_registry_fixture(&updated, stx);
            assert_eq!(
                policy_at(&stx.world, stx.block_height(), rollover)
                    .unwrap()
                    .unwrap()
                    .policy_version,
                2
            );

            // Fee accounting begins with the exact post-delivery balances. The
            // certified movement tests cover principal and decision custody.
            let source = &escrow.leg.source;
            let custody = payment_asset(&stx.world, &policy.ds_asset_id, &escrow.custody);
            let treasury =
                payment_asset(&stx.world, &policy.ds_asset_id, &policy.treasury_account_id);
            set_balance(&mut stx.world, source, 890).unwrap();
            observe_balance(&mut stx.world, source).unwrap();
            set_balance(&mut stx.world, &custody, 10).unwrap();
            settle_balance_until(&mut stx.world, source, rollover).unwrap();
            let before = stored_balance(&stx.world, source).unwrap();
            assert_eq!(before, 790);
            collect_after_delivery(stx, &escrow).unwrap();
            finalize(stx).unwrap();
            assert_eq!(stored_balance(&stx.world, source).unwrap(), before);
            assert_eq!(stored_balance(&stx.world, &custody).unwrap(), 0);
            assert_eq!(stored_balance(&stx.world, &treasury).unwrap(), 110);
            let reserve =
                crate::validation_fee_rewards::reserved_fee_custody(&stx.world, &treasury).unwrap();
            assert_eq!(reserve, quantity(110));
            let wallet = account_state(&stx.world, &owner).unwrap().unwrap();
            assert_eq!(
                (wallet.billing_month_start_ms, wallet.payments_used),
                (rollover, 0)
            );
            let receipt = receipts(&stx.world, &owner, None, 10)
                .unwrap()
                .into_iter()
                .find(|receipt| receipt.kind == RetailFeeReceiptKindV1::Payment)
                .unwrap();
            assert_eq!(receipt.source_transaction_hash, Some(escrow.tx));
            assert_eq!(receipt.assessment, escrow.leg.retail_assessment);
            assert_eq!(receipt.policy_hash, policy.policy_hash().unwrap());
            assert_eq!((receipt.policy_revision, receipt.collected_minor), (1, 10));
        });
    }
}
