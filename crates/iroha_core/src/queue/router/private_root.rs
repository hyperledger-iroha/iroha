//! Local control owned by a committed independent private data space root.
//!
//! The Global root routes alias leases and parameter changes as universal control, and a few
//! native objects carry no data space at all: unlabeled accounts, roles and root-wide permission
//! tokens. A committed private root executes only its own data space, so each of these needs an
//! explicit owner there. This module is that owner: an instruction belongs to the root only when
//! every name, role, permission and parameter it touches resolves to the root's signed data space.
//! Data space names stay with the parent registry, and peers, executors, consensus metadata and
//! global services stay refused.
//!
//! Classification grants no authority. The native executor still authorizes each instruction
//! against the root's own permissions, leases and fee policy, and genesis keeps its separate
//! authenticated bootstrap projection ([`super::private_genesis_instruction_target`]).

use super::*;
use iroha_data_model::{
    alias_setup::AliasTargetV1,
    block::consensus::{RootFeePolicy, SumeragiRootScope},
    isi::{
        SetParameter,
        alias_setup::{EnsureAlias, RenewAliasLease},
    },
    parameter::Parameter,
    role::RoleId,
};
use iroha_executor_data_model::permission::{
    account::{CanModifyAccountMetadata, CanRegisterAccount},
    domain::{CanModifyDomainMetadata, CanUnregisterDomain},
    query::{CanReadAccountData, CanReadRestrictedDataspace},
};

/// Root-wide capability tokens owned by a private root.
///
/// Every instruction they authorize is itself scope-checked by the root, so none can reach a
/// foreign data space, the parent registry or a non-listed parameter. `CanReadAllLedgerData`
/// reads only this World: a private root executes its own data space alone. Peer, executor,
/// consensus, governance, SoraFS, SCCP and FX tokens are deliberately absent, and so are the
/// read capabilities rooted in `CanReadAllLedgerData` (certified originals, state rows).
const ROOT_WIDE_PERMISSIONS: [&str; 6] = [
    "CanManageRoles",
    "CanRegisterDomain",
    "CanReadAllLedgerData",
    "CanSetParameters",
    "CanManageSmartContractCode",
    "CanGrantSmartContractCodeManagement",
];

/// Committed parameters an independent private root may change after genesis.
///
/// Only the root's own fee policy is listed. Parameter publication still validates it for the
/// signed root scope (positive base and gas rates, no public exemptions) and keeps the fee
/// currency and sponsor custody immutable after genesis. Consensus metadata, Sumeragi timing,
/// crypto admission, staking and every other parameter remain owned by genesis or the parent.
#[must_use]
pub fn private_root_parameter_is_local(parameter: &Parameter) -> bool {
    matches!(parameter, Parameter::Custom(custom) if custom.id() == &RootFeePolicy::parameter_id())
}

/// Ownership of one name, role or permission relative to a private root.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ownership {
    /// Reviewed and resolved inside the signed root data space.
    Root,
    /// Reviewed, but names a foreign, parent, unresolved or malformed scope.
    Foreign,
    /// No private-root rule; the ordinary native route decides.
    Unreviewed,
}

impl Ownership {
    fn of(local: bool) -> Self {
        if local { Self::Root } else { Self::Foreign }
    }
}

/// Domain and account-alias leases inside the root are local. A data space name belongs to the
/// parent registry; the root's own name is seeded permanently by its signed genesis.
fn alias_target_ownership(target: &AliasTargetV1, root: DataSpaceId) -> Ownership {
    match target {
        AliasTargetV1::Dataspace(_) => Ownership::Foreign,
        AliasTargetV1::Domain(_) | AliasTargetV1::AccountAlias(_) => {
            Ownership::of(target.dataspace_id() == root)
        }
    }
}

/// Decode a reviewed token exactly. A non-canonical payload (for example an unknown field) can
/// never be a reviewed scope; original local decoder refusals remain deferrals.
fn exact_token<T>(permission: &Permission) -> Result<Option<T>, RoutingResolveError>
where
    T: norito::json::JsonDeserializeOwned + norito::json::JsonSerialize + Clone,
{
    let decoded = norito::core::classify_decode_attempt(|| {
        permission
            .payload()
            .try_into_any_norito::<T>()
            .and_then(|token| {
                iroha_primitives::json::Json::try_new(token.clone())
                    .map(|canonical| (token, canonical))
            })
    });
    match decoded {
        Ok((token, canonical)) => Ok((canonical == *permission.payload()).then_some(token)),
        Err(error) => {
            match crate::execution_attempt::canonical_decode_attempt_error(error, |_| ()) {
                crate::execution_attempt::ExecutionAttemptError::Deferred(reason) => {
                    Err(RoutingResolveError::Deferred(reason))
                }
                crate::execution_attempt::ExecutionAttemptError::Rejected(()) => Ok(None),
            }
        }
    }
}

fn domain_ownership<W: WorldReadOnly>(
    domain: Option<DomainId>,
    root: DataSpaceId,
    dataspaces: &DataSpaceCatalog,
    world: &W,
    ledger_time_ms: u64,
) -> Result<Ownership, RoutingResolveError> {
    let Some(domain) = domain else {
        return Ok(Ownership::Foreign);
    };
    Ok(Ownership::of(
        domain_dataspace_target_with_world(&domain, Some(dataspaces), world, Some(ledger_time_ms))?
            == Some(root),
    ))
}

/// An account-scoped token is local when its exact account belongs to this root's World.
fn account_ownership<W: WorldReadOnly>(account: Option<AccountId>, world: &W) -> Ownership {
    Ownership::of(account.is_some_and(|account| world.accounts().get(&account).is_some()))
}

fn permission_ownership<W: WorldReadOnly>(
    permission: &Permission,
    root: DataSpaceId,
    dataspaces: &DataSpaceCatalog,
    world: &W,
    ledger_time_ms: u64,
) -> Result<Ownership, RoutingResolveError> {
    let name = permission.name();
    if ROOT_WIDE_PERMISSIONS.contains(&name) {
        // Unit capabilities have exactly one canonical payload.
        return Ok(Ownership::of(permission.payload().as_ref() == "null"));
    }
    match name {
        "CanReadRestrictedDataspace" => Ok(Ownership::of(
            exact_token::<CanReadRestrictedDataspace>(permission)?
                .is_some_and(|token| token.dataspace == root),
        )),
        "CanRegisterAccount" => domain_ownership(
            exact_token::<CanRegisterAccount>(permission)?.map(|token| token.domain),
            root,
            dataspaces,
            world,
            ledger_time_ms,
        ),
        "CanUnregisterDomain" => domain_ownership(
            exact_token::<CanUnregisterDomain>(permission)?.map(|token| token.domain),
            root,
            dataspaces,
            world,
            ledger_time_ms,
        ),
        "CanModifyDomainMetadata" => domain_ownership(
            exact_token::<CanModifyDomainMetadata>(permission)?.map(|token| token.domain),
            root,
            dataspaces,
            world,
            ledger_time_ms,
        ),
        "CanReadAccountData" => Ok(account_ownership(
            exact_token::<CanReadAccountData>(permission)?.map(|token| token.account),
            world,
        )),
        "CanModifyAccountMetadata" => Ok(account_ownership(
            exact_token::<CanModifyAccountMetadata>(permission)?.map(|token| token.account),
            world,
        )),
        // Alias, asset-definition, contract and space-directory tokens already have one exact
        // scope owner; it decides foreign scope here as well.
        _ => Ok(
            match dataspace_scoped_permission_target_with_world(
                permission,
                Some(dataspaces),
                world,
                Some(ledger_time_ms),
            )? {
                Some(dataspace) => Ownership::of(dataspace == root),
                None => Ownership::Unreviewed,
            },
        ),
    }
}

/// A role is local only when every permission it carries is reviewed and local, so a role can
/// never wrap an unreviewed or foreign capability. A reviewed capability outside the root makes
/// the role foreign control; an unreviewed one leaves it without a reviewed scope owner.
#[allow(single_use_lifetimes)]
fn permissions_ownership<'a, W: WorldReadOnly>(
    permissions: impl IntoIterator<Item = &'a Permission>,
    root: DataSpaceId,
    dataspaces: &DataSpaceCatalog,
    world: &W,
    ledger_time_ms: u64,
) -> Result<Ownership, RoutingResolveError> {
    let mut ownership = Ownership::Root;
    for permission in permissions {
        match permission_ownership(permission, root, dataspaces, world, ledger_time_ms)? {
            Ownership::Root => {}
            Ownership::Foreign => return Ok(Ownership::Foreign),
            Ownership::Unreviewed => ownership = Ownership::Unreviewed,
        }
    }
    Ok(ownership)
}

fn existing_role_ownership<W: WorldReadOnly>(
    role: &RoleId,
    root: DataSpaceId,
    dataspaces: &DataSpaceCatalog,
    world: &W,
    ledger_time_ms: u64,
) -> Result<Ownership, RoutingResolveError> {
    // A missing role has no reviewed scope owner to grant or revoke.
    let Some(role) = world.roles().get(role) else {
        return Ok(Ownership::Unreviewed);
    };
    permissions_ownership(role.permissions(), root, dataspaces, world, ledger_time_ms)
}

/// Classify one actually executed instruction against a committed private root after genesis.
///
/// `Some(true)`: the instruction is owned by `root`. `Some(false)`: it is a reviewed control
/// instruction naming something outside `root`. `None`: no private-root rule applies and the
/// ordinary native target decides.
///
/// # Errors
/// Returns the original local routing-read refusal as [`RoutingResolveError::Deferred`], or a
/// completed resolution error of an exact scoped permission.
pub(crate) fn private_root_instruction_ownership<W: WorldReadOnly>(
    instruction: &dyn Instruction,
    root: DataSpaceId,
    dataspaces: &DataSpaceCatalog,
    world: &W,
    ledger_time_ms: u64,
) -> Result<Option<bool>, RoutingResolveError> {
    let any = instruction.as_any();
    let ownership = if let Some(ensure) = any.downcast_ref::<EnsureAlias>() {
        alias_target_ownership(&ensure.intent.target(), root)
    } else if let Some(renew) = any.downcast_ref::<RenewAliasLease>() {
        alias_target_ownership(&renew.target, root)
    } else if let Some(set) = any.downcast_ref::<SetParameter>() {
        Ownership::of(private_root_parameter_is_local(set.inner()))
    } else if let Some(register) = any.downcast_ref::<RegisterBox>() {
        match register {
            // Accounts are universal identities; an unlabeled one is registered in this World.
            RegisterBox::Account(register) if register.object.label.is_none() => Ownership::Root,
            RegisterBox::Role(register) => permissions_ownership(
                register.object.inner.permissions(),
                root,
                dataspaces,
                world,
                ledger_time_ms,
            )?,
            _ => Ownership::Unreviewed,
        }
    } else if let Some(grant) = any.downcast_ref::<GrantBox>() {
        match grant {
            GrantBox::Permission(grant) => {
                permission_ownership(&grant.object, root, dataspaces, world, ledger_time_ms)?
            }
            GrantBox::RolePermission(grant) => {
                permission_ownership(&grant.object, root, dataspaces, world, ledger_time_ms)?
            }
            GrantBox::Role(grant) => {
                existing_role_ownership(&grant.object, root, dataspaces, world, ledger_time_ms)?
            }
        }
    } else if let Some(revoke) = any.downcast_ref::<RevokeBox>() {
        match revoke {
            RevokeBox::Permission(revoke) => {
                permission_ownership(&revoke.object, root, dataspaces, world, ledger_time_ms)?
            }
            RevokeBox::RolePermission(revoke) => {
                permission_ownership(&revoke.object, root, dataspaces, world, ledger_time_ms)?
            }
            RevokeBox::Role(revoke) => {
                existing_role_ownership(&revoke.object, root, dataspaces, world, ledger_time_ms)?
            }
        }
    } else {
        Ownership::Unreviewed
    };
    Ok(match ownership {
        Ownership::Root => Some(true),
        Ownership::Foreign => Some(false),
        Ownership::Unreviewed => None,
    })
}

/// Resolve an actually executed instruction for a committed private root after genesis.
///
/// Reviewed local control resolves to `root`; reviewed control naming anything else resolves to
/// global control, which a private root refuses. Every other instruction keeps its ordinary
/// native target.
///
/// # Errors
/// See [`private_root_instruction_ownership`] and [`native_instruction_execution_target`].
pub fn private_root_instruction_execution_target<W: WorldReadOnly>(
    instruction: &dyn Instruction,
    root: DataSpaceId,
    dataspaces: &DataSpaceCatalog,
    world: &W,
    ledger_time_ms: u64,
) -> Result<NativeExecutionTarget, RoutingResolveError> {
    match private_root_instruction_ownership(instruction, root, dataspaces, world, ledger_time_ms)?
    {
        Some(true) => Ok(NativeExecutionTarget {
            dataspace: Some(root),
            global: false,
        }),
        Some(false) => Ok(NativeExecutionTarget {
            dataspace: None,
            global: true,
        }),
        None => native_instruction_execution_target(instruction, dataspaces, world, ledger_time_ms),
    }
}

/// Role and permission control: role registration and every permission or role grant and
/// revocation. Outside a private root these keep their ordinary route; inside one they name only
/// the root's own roles and accounts, which the ordinary account-scope route cannot express (it
/// resolves an aliased holder or authority to the universal data space a private root lacks).
fn instruction_is_role_or_permission_control(instruction: &dyn Instruction) -> bool {
    let any = instruction.as_any();
    any.is::<GrantBox>()
        || any.is::<RevokeBox>()
        || matches!(
            any.downcast_ref::<RegisterBox>(),
            Some(RegisterBox::Role(_))
        )
}

/// Whether an instruction may be private-root local control: universal control on the Global
/// root (alias leases, parameters), or role and permission control.
fn instruction_may_be_private_root_control(instruction: &dyn Instruction) -> bool {
    instruction_routes_to_universal_dataspace(instruction)
        || instruction_is_role_or_permission_control(instruction)
}

/// Whether a signed transaction is private-root local control that ordinary routing cannot
/// express: at least one alias lease, allow-listed parameter, role registration or permission or
/// role grant/revocation owned by `root`, with every other top-level instruction also resolving
/// inside `root`. Raw VM work, proved overlays and contract calls never take this route.
///
/// Role and permission control without a reviewed scope owner keeps its previous treatment (it
/// may accompany local control but is not itself local control); execution refuses it. Every
/// transaction this classified as local control before role and permission control joined it is
/// still classified so, which keeps the lane routing of committed history unchanged.
///
/// # Errors
/// Returns the original local routing-read refusal or a completed scoped-permission error.
pub(crate) fn private_root_local_control_transaction<W: WorldReadOnly>(
    tx: &dyn TransactionRoutingView,
    root: DataSpaceId,
    dataspaces: &DataSpaceCatalog,
    world: &W,
    ledger_time_ms: u64,
) -> Result<bool, RoutingResolveError> {
    let mut instructions = Vec::new();
    match transaction_executable(tx) {
        Some(Executable::Instructions(items)) => instructions.extend(items.iter()),
        Some(Executable::Batch(items)) => {
            for item in items {
                match item {
                    ExecutableBatchItem::Instruction(instruction) => instructions.push(instruction),
                    ExecutableBatchItem::ContractCall(_) => return Ok(false),
                }
            }
        }
        _ => return Ok(false),
    }
    let mut local_control = false;
    for instruction in instructions {
        let instruction = &**instruction;
        let ownership = private_root_instruction_ownership(
            instruction,
            root,
            dataspaces,
            world,
            ledger_time_ms,
        )?;
        if instruction_routes_to_universal_dataspace(instruction) {
            if ownership != Some(true) {
                return Ok(false);
            }
            local_control = true;
            continue;
        }
        // The same target as `private_root_instruction_execution_target`, from this ownership.
        let target = match ownership {
            Some(true) => {
                local_control |= instruction_is_role_or_permission_control(instruction);
                continue;
            }
            Some(false) => return Ok(false),
            None => {
                native_instruction_execution_target(instruction, dataspaces, world, ledger_time_ms)?
            }
        };
        if target.global || target.dataspace.is_some_and(|dataspace| dataspace != root) {
            return Ok(false);
        }
    }
    Ok(local_control)
}

/// Physical route of private-root local control at its committed root, or `None` when the
/// ordinary policy evaluation applies (Global roots, ordinary work, foreign control).
///
/// The probe is structural first, so ordinary transactions never read the root scope here.
pub(super) fn private_root_local_control_plan<W: WorldReadOnly>(
    lane_catalog: &LaneCatalog,
    dataspace_catalog: &DataSpaceCatalog,
    tx: &dyn TransactionRoutingView,
    world: &W,
    ledger_time_ms: Option<u64>,
) -> Result<Option<RoutingPlan>, RoutingResolveError> {
    let Some(now_ms) = ledger_time_ms else {
        return Ok(None);
    };
    if !tx.any_matching_instruction(&mut |instruction| {
        instruction_may_be_private_root_control(instruction)
    }) {
        return Ok(None);
    }
    let Some(SumeragiRootScope::Dataspace { dataspace_id, .. }) =
        crate::sumeragi::lanes::routing::read_routing_root_scope(world)?
    else {
        return Ok(None);
    };
    if !private_root_local_control_transaction(tx, dataspace_id, dataspace_catalog, world, now_ms)?
    {
        return Ok(None);
    }
    canonical_dataspace_route(dataspace_id, lane_catalog, dataspace_catalog)
        .map(|route| Some(RoutingPlan::single(route)))
}

/// A node whose lane catalog has no universal lane cannot route universal, role or permission
/// control statelessly: only its committed root scope can say whether that control is a private
/// root's own. Nodes with a universal lane keep their stateless routes.
pub(super) fn control_requires_root_scope(
    tx: &dyn TransactionRoutingView,
    lane_catalog: &LaneCatalog,
) -> bool {
    !lane_catalog
        .lanes()
        .iter()
        .any(|lane| is_canonical_dataspace_lane(lane, DataSpaceId::UNIVERSAL))
        && tx.any_matching_instruction(&mut |instruction| {
            instruction_may_be_private_root_control(instruction)
        })
}

#[cfg(test)]
mod tests;
