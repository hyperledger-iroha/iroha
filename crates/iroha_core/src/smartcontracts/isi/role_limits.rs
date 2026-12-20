//! Bound one role rewrite and one account's inherited permission traversal.
//! See specs/role_state_bounds.md for the encoding and cost model.
use crate::state::WorldReadOnly;
use iroha_data_model::{
    account::AccountId, isi::error::InstructionExecutionError, permission::Permission,
};

const ROLE_UNITS: usize = 65_536;
const ROLES_PER_ACCOUNT: usize = 64;

/// Charge the stored spelling twice (set and epoch key), plus both entries'
/// framing and epoch. Overflow always exceeds the limit.
fn units(token: &Permission) -> usize {
    let bytes = token
        .name()
        .len()
        .saturating_add(token.payload().get().len());
    64usize.saturating_add(bytes.saturating_mul(2))
}

pub(super) fn permissions<'a>(
    tokens: impl Iterator<Item = &'a Permission>,
) -> Result<(), InstructionExecutionError> {
    let mut remaining = ROLE_UNITS;
    for token in tokens {
        remaining = remaining.checked_sub(units(token)).ok_or_else(|| {
            InstructionExecutionError::InvariantViolation("role permission limit exceeded".into())
        })?;
    }
    Ok(())
}

pub(super) fn assignment(
    world: &impl WorldReadOnly,
    account: &AccountId,
) -> Result<(), InstructionExecutionError> {
    if world
        .account_roles_iter(account)
        .nth(ROLES_PER_ACCOUNT - 1)
        .is_some()
    {
        return Err(InstructionExecutionError::InvariantViolation(
            "account role limit exceeded".into(),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_primitives::json::Json;

    #[test]
    fn counts_utf8_and_stored_json_quotes() {
        let token = Permission::new("CanTransferAsset".into(), Json::new("é"));
        assert_eq!(units(&token), 64 + 2 * (16 + 4));
    }
}
