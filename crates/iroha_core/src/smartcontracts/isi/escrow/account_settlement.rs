//! Principal redemption from payer-authorized native locks in a certified APZ1 batch.
use super::*;
use iroha_data_model::nexus::account_bridge::{
    PrivateSettlementAccountBatchV1, PrivateSettlementAccountRowV1,
    private_settlement_account_funding_lock_id_v1,
};

/// Whether a funding lock's own millisecond expiry still applies.
#[derive(Clone, Copy, PartialEq, Eq)]
enum FundingExpiry {
    /// At Register: the lock must not have expired, since the pin suspends its expiry.
    Live,
    /// At Finalize: the pin suspended the expiry until the bundle's expiry height.
    Suspended,
}

/// Check every debit's funding lock against the plan and return the records in debit order.
///
/// Each lock must be the payer's own live lock of exactly the debited amount, bound to the
/// plan's evidence, with its custody holding at least that amount; the assets must be
/// distinct. Register and Finalize run the same check; only the millisecond expiry differs.
#[expect(
    clippy::suspicious_operation_groupings,
    reason = "a funding lock's recorded amount must equal its debit row's quantity"
)]
fn funding_locks(
    state: &mut StateTransaction<'_, '_>,
    batch: &PrivateSettlementAccountBatchV1,
    digest: [u8; 32],
    expiry: FundingExpiry,
) -> Result<Vec<AssetEscrowRecord>, Error> {
    let invalid = || validation_err("invalid private settlement account custody");
    let evidence =
        iroha_data_model::nexus::account_bridge::private_settlement_account_batch_authorization_v1(
            batch.network_id,
            &digest,
        );
    if state.network_id() != &batch.network_id {
        return Err(invalid());
    }
    let now_ms = state.block_unix_timestamp_ms();
    // Rows already passed the bounded, canonical batch and per-bucket conservation checks.
    let mut assets = BTreeSet::new();
    let mut records = Vec::with_capacity(batch.debits.len());
    for debit in &batch.debits {
        validate_bucket(state, debit)?;
        let id = private_settlement_account_funding_lock_id_v1(batch.network_id, &debit.ticket);
        let record = state.world.asset_escrows.get(&id).ok_or_else(invalid)?;
        if record.id != id
            || record.kind != AssetEscrowKind::Lock
            || record.status != AssetEscrowStatus::Locked
            || record.seller != *debit.bucket.account()
            || record.asset_definition != *debit.bucket.definition()
            || record.buyer.as_ref() != Some(&record.seller)
            || record.release_authority.as_ref() != Some(&record.seller)
            || record
                .expires_at_ms
                .is_none_or(|expires| expiry == FundingExpiry::Live && now_ms >= expires)
            || record.amount != debit.quantity
            || record.remaining_amount != record.amount
            || record.evidence_hashes.as_slice() != [evidence]
            || record.custody
                != escrow_custody_account_id(state.network_id(), &id, &record.asset_definition)
        {
            return Err(invalid());
        }
        let custody = state
            .world
            .resolve_asset_id_for_current_scope(&custody_asset(record))?;
        // The custody account is public once the lock exists, and a generic transfer
        // may credit it. Custody must hold at least the recorded amount; redemption
        // pays exactly that amount and any excess stays in the closed custody account,
        // as on the other native escrow paths.
        if custody.scope() != debit.bucket.scope()
            || !state
                .world
                .assets
                .get(&custody)
                .is_some_and(|held| held.as_ref() >= &record.remaining_amount)
            || !assets.insert(record.asset_definition.clone())
        {
            return Err(invalid());
        }
        records.push(record.clone());
    }
    Ok(records)
}

/// Verify, at Register, every funding lock of the plan as [`redeem`] will, and return
/// their ids in debit order for the bundle to pin.
///
/// A lock owned by native orderbook execution or by a controller is refused: once
/// pinned, only the bundle's Finalize may move it. A lock another bundle already pins
/// is refused when the pin rows are planned.
pub(in crate::smartcontracts::isi) fn pin_funding_locks(
    state: &mut StateTransaction<'_, '_>,
    batch: &PrivateSettlementAccountBatchV1,
    digest: [u8; 32],
) -> Result<Vec<EscrowId>, Error> {
    let records = funding_locks(state, batch, digest, FundingExpiry::Live)?;
    for record in &records {
        reject_native_orderbook_lock(state.world(), &record.id, "pinned")?;
        controlled::reject_generic_mutation(state.world(), &record.id)?;
    }
    Ok(records.into_iter().map(|record| record.id).collect())
}

/// Consume the exact outstanding funding locks and credit the authorized
/// account rows in the same State transaction as certified private settlement.
/// Debit and credit ordering comes only from the independent ticket sets.
///
/// `released` are the locks the bundle pinned at Register, which this Finalize just
/// unpinned; they must be exactly the plan's debit locks in debit order. The pin kept
/// each lock unchanged since Register, so its millisecond expiry is not consulted.
pub(in crate::smartcontracts::isi) fn redeem(
    state: &mut StateTransaction<'_, '_>,
    batch: &PrivateSettlementAccountBatchV1,
    digest: [u8; 32],
    released: &[EscrowId],
) -> Result<(), Error> {
    let invalid = || validation_err("invalid private settlement account custody");
    let evidence =
        iroha_data_model::nexus::account_bridge::private_settlement_account_batch_authorization_v1(
            batch.network_id,
            &digest,
        );
    let debits = funding_locks(state, batch, digest, FundingExpiry::Suspended)?;
    if !debits.iter().map(|record| &record.id).eq(released) {
        return Err(invalid());
    }
    let mut sources = debits
        .into_iter()
        .map(|record| (record.asset_definition.clone(), record))
        .collect::<BTreeMap<_, _>>();
    let mut payouts = Vec::with_capacity(batch.credits.len());
    for credit in &batch.credits {
        validate_bucket(state, credit)?;
        let record = sources
            .remove(credit.bucket.definition())
            .ok_or_else(invalid)?;
        if credit.quantity != record.remaining_amount {
            return Err(invalid());
        }
        payouts.push((record, credit));
    }
    if !sources.is_empty() {
        return Err(invalid());
    }
    for (mut record, credit) in payouts {
        let movement = VerifiedNativeEscrowMovement {
            purpose: VerifiedNativeEscrowPurpose::AccountSettlement {
                escrow_id: record.id,
                evidence,
            },
            source_id: custody_asset(&record),
            destination_id: party_asset(&record, credit.bucket.account()),
            amount: credit.quantity.clone(),
        };
        transfer_numeric_asset_for_escrow(state, movement)?;
        record.remaining_amount = Quantity::zero();
        record.status = AssetEscrowStatus::DrawnDown;
        record.closed_at_ms = Some(state.block_unix_timestamp_ms());
        state.world.insert_asset_escrow_entry(&record)?;
        state.world.emit_events(Some(EscrowEvent::Released(record)));
    }
    Ok(())
}

/// Refuse, at Register, a plan whose rows Finalize could not settle in the current State.
///
/// Every debit and credit row must resolve to its own bucket with the governed
/// denomination, by the same check [`redeem`] repeats at Finalize, and every credit
/// must name an existing account. State can still change between Register and
/// Finalize: an issuer may change the denomination and an asset or account policy may
/// refuse the credit, so this narrows but does not close the stall in APS-T21.
pub(in crate::smartcontracts::isi) fn ensure_settleable_plan(
    state: &mut StateTransaction<'_, '_>,
    batch: &PrivateSettlementAccountBatchV1,
) -> Result<(), Error> {
    for row in batch.debits.iter().chain(&batch.credits) {
        validate_bucket(state, row)?;
    }
    for credit in &batch.credits {
        state.world.account(credit.bucket.account())?;
    }
    Ok(())
}

fn validate_bucket(
    state: &mut StateTransaction<'_, '_>,
    row: &PrivateSettlementAccountRowV1,
) -> Result<(), Error> {
    let resolved = state
        .world
        .resolve_asset_id_for_current_scope(&AssetId::new(
            row.bucket.definition().clone(),
            row.bucket.account().clone(),
        ))?;
    let spec = state
        .numeric_spec_for(row.bucket.definition())
        .map_err(Error::from)?;
    if resolved != row.bucket || spec.scale() != Some(row.atomic_scale) {
        return Err(validation_err(
            "private settlement account bucket or denomination changed",
        ));
    }
    assert_numeric_spec_with(row.quantity.as_numeric(), spec).map(|_| ())
}
