//! Small authorization, signature and error-mapping helpers shared by ISI modules.

use std::collections::BTreeSet;

use iroha_crypto::{Algorithm, PublicKey, Signature};
use iroha_data_model::{
    IntoKeyValue,
    account::{Account, AccountId},
    isi::error::InstructionExecutionError,
    permission::Permission,
    query::error::QueryExecutionFail,
    role::RoleId,
};
use iroha_model_base::metadata::Metadata;
use iroha_primitives::json::Json;
use mv::storage::StorageReadOnly;

use crate::state::{StateTransaction, WorldReadOnly};

/// Whether `account` holds a permission that `wanted` accepts, directly or through a role.
pub fn account_holds(
    world: &impl WorldReadOnly,
    account: &AccountId,
    wanted: impl Fn(&Permission) -> bool,
) -> bool {
    world
        .account_permissions()
        .get(account)
        .is_some_and(|permissions| permissions.iter().any(&wanted))
        || world
            .account_roles_iter(account)
            .filter_map(|role| world.roles().get(role))
            .any(|role| role.permissions().any(&wanted))
}

/// Whether `authority` holds `permission` directly or through one of its roles in the
/// transaction's world view.
pub fn transaction_account_has_permission(
    state_transaction: &StateTransaction<'_, '_>,
    authority: &AccountId,
    permission: &str,
) -> bool {
    let required = Permission::new(permission.to_owned(), Json::new(()));
    if state_transaction
        .world
        .account_permissions
        .get(authority)
        .is_some_and(|permissions| permissions.iter().any(|candidate| candidate == &required))
    {
        return true;
    }
    state_transaction
        .world
        .account_roles_iter(authority)
        .filter_map(|role_id| state_transaction.world.roles.get(role_id))
        .any(|role| role.permissions().any(|candidate| candidate == &required))
}

/// Whether the registered `account` holds `permission` inherently or through one of its roles.
pub fn world_account_has_permission(
    world: &impl WorldReadOnly,
    account: &AccountId,
    permission: &Permission,
) -> bool {
    world.accounts().get(account).is_some()
        && (world.account_contains_inherent_permission(account, permission)
            || world
                .account_roles_iter(account)
                .filter_map(|id| world.roles().get(id))
                .any(|role| role.permissions().any(|token| token == permission)))
}

/// Remove every permission that `associated` accepts from all accounts and roles, and mark each
/// affected account dirty in the permission cache.
///
/// An account left without permissions loses its row; a role keeps its row and its assignments.
/// The two permission tables are read once by reference and the role assignments at most once, so
/// only the identities of changed rows are cloned.
pub fn remove_matching_permissions(
    state_transaction: &mut StateTransaction<'_, '_>,
    associated: impl Fn(&Permission) -> bool,
) {
    let holders: Vec<AccountId> = state_transaction
        .world
        .account_permissions
        .iter()
        .filter(|(_, permissions)| permissions.iter().any(&associated))
        .map(|(holder, _)| holder.clone())
        .collect();
    for holder in holders {
        let emptied = state_transaction
            .world
            .account_permissions
            .get_mut(&holder)
            .is_some_and(|permissions| {
                permissions.retain(|permission| !associated(permission));
                permissions.is_empty()
            });
        if emptied {
            state_transaction
                .world
                .account_permissions
                .remove(holder.clone());
        }
        state_transaction.invalidate_permission_cache_for_account(&holder);
    }
    let role_ids: BTreeSet<RoleId> = state_transaction
        .world
        .roles
        .iter()
        .filter(|(_, role)| role.permissions().any(&associated))
        .map(|(role_id, _)| role_id.clone())
        .collect();
    if role_ids.is_empty() {
        return;
    }
    for role_id in &role_ids {
        if let Some(role) = state_transaction.world.roles.get_mut(role_id) {
            role.permissions
                .retain(|permission| !associated(permission));
            role.permission_epochs
                .retain(|permission, _| role.permissions.contains(permission));
        }
    }
    let impacted_accounts: Vec<AccountId> = state_transaction
        .world
        .account_roles
        .iter()
        .filter(|(assignment, ())| role_ids.contains(&assignment.id))
        .map(|(assignment, ())| assignment.account.clone())
        .collect();
    state_transaction.invalidate_permission_cache_for(impacted_accounts.iter());
}

/// Surface a query failure unchanged and report any other instruction error as a conversion
/// failure.
#[inline]
pub fn instruction_error_as_query_failure(error: InstructionExecutionError) -> QueryExecutionFail {
    match error {
        InstructionExecutionError::Query(error) => error,
        error => QueryExecutionFail::Conversion(error.to_string()),
    }
}

/// Verify `signature` over `payload`, rejecting non-canonical Ed25519 and ML-DSA encodings
/// before the cryptographic check.
///
/// # Errors
///
/// Returns the parse or verification error from `iroha_crypto`.
#[inline]
pub fn verify_signature_for_signer(
    signature: &Signature,
    signer: &PublicKey,
    payload: &[u8],
) -> Result<(), iroha_crypto::Error> {
    match signer.try_algorithm() {
        Ok(Algorithm::Ed25519) => {
            iroha_crypto::ed25519_parse_signature(signature.payload())?;
        }
        Ok(suite @ (Algorithm::MlDsa | Algorithm::MlDsa87)) => {
            iroha_crypto::mldsa_parse_signature(suite, signature.payload())?;
        }
        _ => {}
    }
    signature.verify(signer, payload)
}

/// Register the protocol custody account on first use.
///
/// The custody account is a protocol account: it has no controller and never a
/// controller record, so no controller is checked (`specs/account_id_commitment.md`
/// section 7.3).
///
/// Returns `true` when the account was created by this call.
///
/// # Errors
///
/// Propagates a failed account lookup.
pub fn ensure_custody_account(
    custody: &AccountId,
    state_transaction: &mut StateTransaction<'_, '_>,
) -> Result<bool, InstructionExecutionError> {
    if state_transaction.world.account(custody).is_ok() {
        return Ok(false);
    }
    let account = Account {
        id: custody.clone(),
        metadata: Metadata::default(),
        label: None,
        uaid: None,
        opaque_ids: Vec::new(),
    };
    let (id, value) = account.into_key_value();
    state_transaction.world.accounts.insert(id, value);
    Ok(true)
}

#[cfg(test)]
mod tests {
    use std::{collections::BTreeMap, num::NonZeroU64};

    use iroha_data_model::{block::BlockHeader, role::Role};
    use iroha_test_samples::{ALICE_ID, BOB_ID, CARPENTER_ID};

    use super::*;
    use crate::{
        kura::Kura,
        query::store::LiveQueryStore,
        role::RoleIdWithOwner,
        state::{State, World},
    };

    fn state() -> State {
        State::new_for_testing(
            World::default(),
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
        )
    }

    fn header() -> BlockHeader {
        BlockHeader::new(
            NonZeroU64::new(2).expect("nonzero block height"),
            None,
            None,
            0,
            0,
        )
    }

    fn token(name: &str) -> Permission {
        Permission::new(name.to_owned(), Json::new(()))
    }

    fn add_role(
        stx: &mut StateTransaction<'_, '_>,
        name: &str,
        permissions: &[Permission],
        members: &[&AccountId],
    ) -> RoleId {
        let id: RoleId = name.parse().expect("role id");
        stx.world.roles.insert(
            id.clone(),
            Role {
                id: id.clone(),
                permissions: permissions.iter().cloned().collect(),
                permission_epochs: permissions
                    .iter()
                    .cloned()
                    .map(|permission| (permission, 1))
                    .collect(),
            },
        );
        for member in members {
            stx.world
                .account_roles
                .insert(RoleIdWithOwner::new((*member).clone(), id.clone()), ());
        }
        id
    }

    #[test]
    fn account_holds_direct_and_own_role_permissions_only() {
        let state = state();
        let mut block = state.block(header());
        let mut stx = block.transaction();
        let (direct, through_role) = (token("direct"), token("through_role"));
        stx.world
            .account_permissions
            .insert(ALICE_ID.clone(), BTreeSet::from([direct.clone()]));
        add_role(
            &mut stx,
            "BOB_ROLE",
            std::slice::from_ref(&through_role),
            &[&BOB_ID],
        );
        let holds = |account: &AccountId, wanted: &Permission| {
            account_holds(&stx.world, account, |permission| permission == wanted)
        };
        assert!(holds(&ALICE_ID, &direct));
        assert!(!holds(&ALICE_ID, &through_role));
        assert!(holds(&BOB_ID, &through_role));
        assert!(!holds(&BOB_ID, &direct));
        assert!(!holds(&CARPENTER_ID, &direct) && !holds(&CARPENTER_ID, &through_role));
    }

    #[test]
    fn matching_permissions_leave_every_holder_and_role_and_nothing_else_changes() {
        let state = state();
        let mut block = state.block(header());
        let mut stx = block.transaction();
        let (gone, kept) = (token("gone"), token("kept"));
        for (holder, permissions) in [
            (&*ALICE_ID, vec![gone.clone(), kept.clone()]),
            (&*BOB_ID, vec![gone.clone()]),
            (&*CARPENTER_ID, vec![kept.clone()]),
        ] {
            stx.world
                .account_permissions
                .insert(holder.clone(), permissions.into_iter().collect());
        }
        let both = [gone.clone(), kept.clone()];
        let changed = add_role(&mut stx, "CHANGED", &both, &[&ALICE_ID, &BOB_ID]);
        let emptied = add_role(&mut stx, "EMPTIED", &both[..1], &[&BOB_ID]);
        let untouched = add_role(&mut stx, "UNTOUCHED", &both[1..], &[&CARPENTER_ID]);
        let assignments = |stx: &StateTransaction<'_, '_>| {
            stx.world
                .account_roles
                .iter()
                .map(|(assignment, ())| (assignment.account.clone(), assignment.id.clone()))
                .collect::<Vec<_>>()
        };
        let before = assignments(&stx);

        remove_matching_permissions(&mut stx, |permission| permission == &gone);

        let kept_only = BTreeSet::from([kept.clone()]);
        assert_eq!(
            stx.world
                .account_permissions
                .iter()
                .map(|(holder, permissions)| (holder.clone(), permissions.clone()))
                .collect::<BTreeMap<_, _>>(),
            BTreeMap::from([
                (ALICE_ID.clone(), kept_only.clone()),
                (CARPENTER_ID.clone(), kept_only.clone()),
            ]),
            "an account left without permissions loses its row"
        );
        for (id, expected) in [
            (&changed, &kept_only),
            (&emptied, &BTreeSet::new()),
            (&untouched, &kept_only),
        ] {
            let role = stx.world.roles.get(id).expect("the role keeps its row");
            assert_eq!(&role.permissions, expected);
            assert_eq!(
                role.permission_epochs
                    .keys()
                    .cloned()
                    .collect::<BTreeSet<_>>(),
                *expected
            );
        }
        assert_eq!(assignments(&stx), before, "role assignments stay");
    }
}
