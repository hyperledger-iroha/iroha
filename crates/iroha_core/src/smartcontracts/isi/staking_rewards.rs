//! Additive principal and funded validation-fee custody floors for every asset debit.

use super::*;

/// Return the protected amount in this exact balance bucket for both fee admission and debits.
pub fn public_lane_reserve_floor(
    world: &impl WorldReadOnly,
    asset: &AssetId,
) -> Result<Quantity, Attempt<Error>> {
    let fees = if cfg!(all(test, sumeragi_core_mutation = "HC56")) {
        Quantity::zero()
    } else {
        crate::validation_fee_rewards::reserved_fee_custody(world, asset)?
    };
    match world.public_lane_stake_reserves().get(asset) {
        Some(stake) => Ok(quantity_add(stake, &fees)?),
        None => Ok(fees),
    }
}

/// Prevent debits from spending principal or funded fee obligations.
pub fn ensure_public_lane_reserves_after_debit(
    world: &impl WorldReadOnly,
    asset: &AssetId,
    balance_after: &Quantity,
) -> Result<(), Attempt<Error>> {
    if balance_after < &public_lane_reserve_floor(world, asset)? {
        return Err(Error::InvariantViolation(
            "asset debit would spend reserved public-lane stake custody or funded fee obligations"
                .into(),
        )
        .into());
    }
    Ok(())
}
