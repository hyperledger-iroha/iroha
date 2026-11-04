//! Route the new protocol by its exact original payment and fee holdings.
//!
//! Routing is neither admission nor execution authority. In particular retained approval and
//! cancellation do not consult current selector eligibility, deadlines or containment policy.
use super::*;
use iroha_data_model::{
    asset::AssetId,
    institutional_fee::{InstitutionalFeeTermsV1, institutional_proposal_id_v1},
    isi::institutional_fee::{
        ApproveInstitutionalPaymentV1, CancelInstitutionalPaymentV1, ProposeInstitutionalPaymentV1,
    },
};

pub(super) fn is_instruction(instruction: &dyn Instruction) -> bool {
    let any = instruction.as_any();
    any.is::<ProposeInstitutionalPaymentV1>()
        || any.is::<ApproveInstitutionalPaymentV1>()
        || any.is::<CancelInstitutionalPaymentV1>()
}

fn unavailable(reason: impl Into<String>) -> RoutingResolveError {
    RoutingResolveError::OrdinaryRouteUnavailable {
        reason: reason.into(),
    }
}

fn original_encoding_error(error: norito::Error) -> RoutingResolveError {
    match crate::execution_attempt::norito_decode_attempt_error(error, |error| {
        unavailable(error.to_string())
    }) {
        crate::execution_attempt::ExecutionAttemptError::Deferred(reason) => {
            RoutingResolveError::Deferred(reason)
        }
        crate::execution_attempt::ExecutionAttemptError::Rejected(error) => error,
    }
}

fn terms<'a, W: WorldReadOnly>(
    instruction: &'a dyn Instruction,
    world: &'a W,
) -> Result<Option<&'a InstitutionalFeeTermsV1>, RoutingResolveError> {
    let any = instruction.as_any();
    if let Some(propose) = any.downcast_ref::<ProposeInstitutionalPaymentV1>() {
        propose.terms.validate().map_err(unavailable)?;
        return Ok(Some(&propose.terms));
    }
    let original = if let Some(approve) = any.downcast_ref::<ApproveInstitutionalPaymentV1>() {
        Some((&approve.account_id, approve.proposal_id, approve.terms_hash))
    } else {
        any.downcast_ref::<CancelInstitutionalPaymentV1>()
            .map(|cancel| (&cancel.account_id, cancel.proposal_id, cancel.terms_hash))
    };
    let Some((account, proposal_id, terms_hash)) = original else {
        return Ok(None);
    };
    let key = (account.clone(), <[u8; 32]>::from(proposal_id));
    let proposal = world
        .institutional_fee_proposals_v1()
        .get(&key)
        .ok_or_else(|| {
            unavailable("institutional routing requires the exact retained occurrence")
        })?;
    // One keyed original, never a whole-history scan or a fallback to the signer's account.
    // Recompute commitments through native encoding; unfinished reads retain Deferred.
    if proposal.schema_version != 1
        || proposal.proposal_id != proposal_id
        || &proposal.terms.account_id != account
        || proposal.terms_hash != terms_hash
        || proposal
            .terms
            .terms_hash()
            .map_err(original_encoding_error)?
            != terms_hash
        || institutional_proposal_id_v1(
            &proposal.terms.network_id,
            account,
            &proposal.proposal_nonce,
        )
        .map_err(original_encoding_error)?
            != proposal_id
    {
        return Err(unavailable(
            "institutional routing original identity or terms differ",
        ));
    }
    proposal.terms.validate().map_err(unavailable)?;
    Ok(Some(&proposal.terms))
}

pub(super) fn targets_with_view(
    instruction: &dyn Instruction,
    catalog: Option<&DataSpaceCatalog>,
    view: Option<&StateView<'_>>,
) -> Result<Option<BTreeSet<DataSpaceId>>, RoutingResolveError> {
    if !is_instruction(instruction) {
        return Ok(None);
    }
    let view =
        view.ok_or_else(|| unavailable("institutional routing requires original World state"))?;
    targets_with_world(
        instruction,
        catalog,
        view.world(),
        Some(state_view_ledger_time_ms(view)),
    )
}

pub(super) fn targets_with_world<W: WorldReadOnly>(
    instruction: &dyn Instruction,
    catalog: Option<&DataSpaceCatalog>,
    world: &W,
    ledger_time_ms: Option<u64>,
) -> Result<Option<BTreeSet<DataSpaceId>>, RoutingResolveError> {
    let Some(terms) = terms(instruction, world)? else {
        return Ok(None);
    };
    let definition = |id: &AssetDefinitionId| {
        // A missing definition is not permission to infer a route from actor aliases.
        if world.asset_definition(id).is_err() {
            return Err(unavailable(
                "institutional original asset definition is absent",
            ));
        }
        asset_balance_definition_route_target_with_world(id, catalog, world, ledger_time_ms)
    };
    let account = |id: &AccountId| account_dataspace_target(Some(world), id, ledger_time_ms);
    let mut targets = asset_balance_operation_concrete_dataspaces(
        definition(terms.source_asset_id.definition())?,
        asset_id_explicit_dataspace_target(&terms.source_asset_id),
        [
            account(terms.source_asset_id.account())?,
            account(&terms.destination_account_id)?,
        ],
    )?;
    // The collection primitive debits and credits these exact holdings. Include the treasury's
    // own explicit scope instead of manufacturing a Transfer destination from account aliases.
    for holding in [&terms.fee_source_asset_id, &terms.fee_destination_asset_id] {
        targets.extend(holding_targets(
            holding,
            definition(holding.definition())?,
            account(holding.account())?,
        )?);
    }
    if targets.is_empty() {
        return Err(unavailable(
            "institutional original has no exact native asset route",
        ));
    }
    Ok(Some(targets))
}

fn holding_targets(
    holding: &AssetId,
    definition: AssetBalanceDefinitionRouteTarget,
    account: Option<DataSpaceId>,
) -> Result<BTreeSet<DataSpaceId>, RoutingResolveError> {
    asset_balance_operation_concrete_dataspaces(
        definition,
        asset_id_explicit_dataspace_target(holding),
        [account],
    )
}
