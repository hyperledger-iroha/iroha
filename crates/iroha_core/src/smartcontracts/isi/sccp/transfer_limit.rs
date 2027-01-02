//! The Parliament's limit on one outbound transfer (§4.4 step 3, §4.14.3).
//!
//! The enacted limits live in the reserved custom parameter `sccp_outbound_transfer_limits`, which
//! ordinary `SetParameter` cannot write. A route the Parliament has not decided on has the default.

use super::Error;
use crate::state::{StateTransaction, WorldReadOnly};
use iroha_data_model::{
    bridge::SccpNetworkV1,
    parameter::{Parameter, sccp_transfer_limits},
    sccp::governance::SccpSetOutboundTransferLimitActionV1,
};

fn refuse(reason: impl core::fmt::Display) -> Error {
    Error::InvariantViolation(format!("SCCP transfer limit: {reason}").into())
}

fn stored(
    world: &(impl WorldReadOnly + ?Sized),
) -> Result<Vec<SccpSetOutboundTransferLimitActionV1>, norito::json::Error> {
    world
        .parameters()
        .custom()
        .get(sccp_transfer_limits::parameter_id())
        .map_or_else(|| Ok(Vec::new()), sccp_transfer_limits::enacted)
}

/// The limit of every route, in network order, for `GET /v1/sccp/capabilities`.
pub(super) fn in_force(
    world: &(impl WorldReadOnly + ?Sized),
) -> Result<Vec<SccpSetOutboundTransferLimitActionV1>, norito::json::Error> {
    let limits = stored(world)?;
    Ok(super::store::routes::iter(world)
        .map(|(network, _)| SccpSetOutboundTransferLimitActionV1 {
            network: *network,
            max_amount: sccp_transfer_limits::in_force(&limits, *network),
        })
        .collect())
}

fn enacted(
    stx: &StateTransaction<'_, '_>,
) -> Result<Vec<SccpSetOutboundTransferLimitActionV1>, Error> {
    stored(&*stx.world).map_err(|error| {
        stx.world.attempt_error_to_instruction_error(
            crate::execution_attempt::json_decode_attempt_error(error, refuse),
        )
    })
}

/// The most one transfer to `network` may carry; `None` when the Parliament removed the limit.
pub(super) fn get(
    stx: &StateTransaction<'_, '_>,
    network: SccpNetworkV1,
) -> Result<Option<u128>, Error> {
    Ok(sccp_transfer_limits::in_force(&enacted(stx)?, network))
}

/// Enact one Parliament decision. A limit under the route's minimum would close it, which only a
/// pause may do.
pub(super) fn set(
    stx: &mut StateTransaction<'_, '_>,
    decision: SccpSetOutboundTransferLimitActionV1,
) -> Result<(), Error> {
    let minimum = super::store::parameters::get(&*stx.world)
        .as_ref()
        .ok_or_else(|| refuse("SCCP does not exist on this network"))?
        .min_outbound_amount;
    if super::store::routes::get(&*stx.world, &decision.network).is_none() {
        return Err(refuse(format_args!(
            "no route to {}",
            decision.network.profile_key()
        )));
    }
    if decision.max_amount.is_some_and(|limit| limit < minimum) {
        return Err(refuse(format_args!(
            "the limit is below the minimum transfer {minimum}"
        )));
    }
    let next = sccp_transfer_limits::after(enacted(stx)?, decision)
        .map(Parameter::Custom)
        .map_err(refuse)?;
    let prepared = stx
        .prepare_parameter_change(&next, None, None)
        .map_err(|original| stx.parameter_change_instruction_error(original))?;
    stx.world
        .install_parameter_change(prepared)
        .map_err(|original| stx.parameter_change_instruction_error(original))
}
