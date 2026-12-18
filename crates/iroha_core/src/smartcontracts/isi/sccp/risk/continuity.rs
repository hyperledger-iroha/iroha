//! Keep the ordinary execution paths needed to finish outstanding SCCP work.
//! These instructions have no kernel completion capability. A scheduled block
//! on either binding can outlast the enrollment window or a pending credit.

use super::{RootSelectionV1, SccpRouteActivationV1, WorldReadOnly, store};
use crate::runtime::{
    blocking_restriction, catalog::parliament_runtime_enactment, parliament_anonymous_installed,
};
use iroha_data_model::isi::{
    chain::Keepalive,
    governance::ProposeSccpRouteGovernance,
    sccp::{
        AdvanceSccpLightClientV1, ProveSccpForgedMintV1, ProveSccpRotationV1,
        ReportSccpLightClientEquivocationV1, SettleSccpV1, SubmitSccpForgeryEvidenceV1,
        SubmitSccpInboundMessageV1, SubmitSccpOutboundVoidV1,
    },
    wire_id_of,
};
use iroha_data_model::{
    governance::anonymous_ballot::CreateAnonymousParliamentAttemptV1, parameter::sccp_operator,
};
use mv::storage::StorageReadOnly as _;

/// Ordinary execution uses the same height and restriction predicate as runtime dispatch.
pub(in crate::smartcontracts::isi::sccp) fn executable(
    selection: &RootSelectionV1,
    wire: &str,
    height: u64,
) -> bool {
    let Ok(index) = selection
        .bindings
        .binary_search_by(|b| b.wire_id.as_str().cmp(wire))
    else {
        return false;
    };
    let binding = &selection.bindings[index];
    [binding.interface, binding.implementation]
        .iter()
        .all(|id| {
            selection.active.binary_search(id).is_ok()
                && blocking_restriction(selection, id, height).is_none()
        })
}

/// Each level also needs the completion paths of the preceding levels.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Required {
    None,
    Governance,
    Settlement,
    Proofs,
    Rotation,
}

/// Inspect the current obligation indexes and route records, never the message or proof history.
fn required(world: &(impl WorldReadOnly + ?Sized)) -> Required {
    let mut need = if world.sccp_reconciliation_due().iter().next().is_some() {
        // A window with no enrolled amounts still needs its finalized source cut.
        Required::Proofs
    } else if world.sccp_release_at().iter().next().is_some()
        || world.sccp_pending_counts().iter().next().is_some()
        || world.sccp_pending_refund_amount().iter().next().is_some()
    {
        Required::Settlement
    } else {
        Required::None
    };
    for (network, route) in store::routes::iter(world) {
        if route.stranded != 0 {
            need = need.max(Required::Governance);
        }
        for (&revision, row) in &route.revisions {
            if row.liability != 0 {
                need = need.max(Required::Settlement);
            }
            if row.activation == SccpRouteActivationV1::Retired {
                continue;
            }
            if row.activation == SccpRouteActivationV1::Staged
                && !row.ever_activated
                && row.quarantine.is_none()
                && row.liability == 0
            {
                // Removing an unactivated progress proof still needs the selected tables.
                if super::get(world, (*network, revision)) != Default::default() {
                    need = need.max(Required::Governance);
                }
                continue;
            }
            if super::super::reconciliation::is_reconciled(world, *network, revision) {
                need = need.max(Required::Governance);
            } else if row.quarantine.is_some() || row.destination_frozen {
                need = Required::Proofs;
            } else {
                // A forgery hold can arrive before the last proof or settlement.
                return Required::Rotation;
            }
        }
    }
    need
}

/// A route proposal still needs the selected Parliament family to complete.
/// Only the operator fixed and validated once at Global genesis can enact it
/// directly (§4.14.8). Actual authorization stays at the proposal handler.
fn governance_supported(
    world: &(impl WorldReadOnly + ?Sized),
    selection: &RootSelectionV1,
) -> bool {
    if store::parameters::get(world).is_some()
        && world
            .parameters()
            .custom()
            .contains_key(sccp_operator::parameter_id())
    {
        return true;
    }
    match parliament_anonymous_installed(selection) {
        Ok(false) => parliament_runtime_enactment::TIMED_OVN_ADMISSION_WIRE_IDS
            .into_iter()
            .all(|wire| executable(selection, wire, u64::MAX)),
        // Anonymous activation closes timed-OVN admission. Check its replacement
        // and the production credential, transition and result owner together.
        Ok(true) => {
            executable(
                selection,
                CreateAnonymousParliamentAttemptV1::WIRE_ID,
                u64::MAX,
            ) && parliament_runtime_enactment::require_production_support(selection).is_ok()
        }
        Err(_) => false,
    }
}

/// Obligations have no maximum completion height. Reject a committed future
/// blocker as well as a current one. Deprecation permits existing execution.
fn supports(
    world: &(impl WorldReadOnly + ?Sized),
    selection: &RootSelectionV1,
    need: Required,
) -> bool {
    let runs = |wire: Option<&str>| wire.is_some_and(|wire| executable(selection, wire, u64::MAX));
    (need < Required::Governance
        || (runs(wire_id_of::<Keepalive>())
            && runs(wire_id_of::<ProposeSccpRouteGovernance>())
            && governance_supported(world, selection)))
        && (need < Required::Settlement || runs(wire_id_of::<SettleSccpV1>()))
        && (need < Required::Proofs
            || [
                wire_id_of::<AdvanceSccpLightClientV1>(),
                wire_id_of::<ReportSccpLightClientEquivocationV1>(),
                wire_id_of::<SubmitSccpForgeryEvidenceV1>(),
                wire_id_of::<ProveSccpForgedMintV1>(),
                wire_id_of::<SubmitSccpInboundMessageV1>(),
                wire_id_of::<SubmitSccpOutboundVoidV1>(),
            ]
            .into_iter()
            .all(runs))
        && (need < Required::Rotation || runs(wire_id_of::<ProveSccpRotationV1>()))
}

/// A pre-existing restriction must not strand a newly activated or funded deployment.
pub(super) fn permits_exposure(world: &(impl WorldReadOnly + ?Sized)) -> bool {
    supports(world, world.runtime_selection(), Required::Rotation)
}

/// A new quarantine window needs its final source cut even with no claims.
pub(in crate::smartcontracts::isi::sccp) fn permits_reconciliation(
    world: &(impl WorldReadOnly + ?Sized),
) -> bool {
    supports(world, world.runtime_selection(), Required::Proofs)
}

/// An ordinary successor or emergency containment must keep completion executable.
pub(super) fn preserves(
    world: &(impl WorldReadOnly + ?Sized),
    successor: &RootSelectionV1,
    selected: bool,
) -> bool {
    if selected && supports(world, successor, Required::Rotation) {
        return true;
    }
    let need = required(world);
    need == Required::None || (selected && supports(world, successor, need))
}

#[cfg(test)]
mod tests;
