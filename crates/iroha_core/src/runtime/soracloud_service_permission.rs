//! Governed single-service administration. Each grant covers one operation on
//! an existing service. Creating services and allocating hosting quota remain
//! platform operations. Grants are direct, revocable and non-delegable.

use super::catalog::CatalogError;
use crate::{
    smartcontracts::isi::soracloud::soracloud_management_authority_is_authorized,
    state::{StorageReadOnly, WorldReadOnly},
};
use iroha_data_model::{
    NetworkId,
    account::AccountId,
    isi::error::InstructionExecutionError,
    permission::Permission,
    runtime::{
        definition::{
            DefinitionDescriptorV1, DefinitionError, DefinitionId, DefinitionLookup,
            PermissionDescriptorV1, RootSelectionV1, SchemaV1,
        },
        lifecycle::{ChangeSetV1, RootScopeV1, SelectionTransitionV1},
    },
};
use iroha_model_base::name::Name;
use iroha_primitives::json::Json;
use std::sync::LazyLock;

/// Exact name of the direct grant.
pub const NAME: &str = "CanManageSoracloudService";
/// Runtime module to select through a governed change set.
pub const MODULE: &str = "iroha.permission.soracloud_service.v1";

/// Operations are deliberately separate. A release can run code with access
/// to existing material, so grant it only to trusted service maintainers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operation {
    /// Upgrade an existing revision, advance a rollout or roll back.
    Release,
    /// Write or delete service configuration.
    Config,
    /// Write or delete encrypted secrets.
    Secret,
    /// Write a state binding under its existing policy.
    State,
}

impl Operation {
    /// Canonical Norito JSON pair of service name and verb.
    #[must_use]
    pub fn token(self, service: &Name) -> Permission {
        let verb = match self {
            Self::Release => "release",
            Self::Config => "config",
            Self::Secret => "secret",
            Self::State => "state",
        };
        Permission::new(
            NAME.into(),
            Json::new(vec![service.to_string(), verb.to_owned()]),
        )
    }
}

/// Exact definition installed by governance, outside the frozen baseline.
#[must_use]
pub fn descriptor() -> DefinitionDescriptorV1 {
    let layout = crate::state::authority_registry::V1_LAYOUT;
    DefinitionDescriptorV1::Permission(PermissionDescriptorV1 {
        name: NAME.into(),
        payload: SchemaV1::Codec(format!(
            "semantic:iroha.soracloud-service.name-operation.json.v1@{}.{}.{}",
            layout.major, layout.minor, layout.flags,
        )),
    })
}

static DEFINITION: LazyLock<Result<DefinitionId, DefinitionError>> =
    LazyLock::new(|| descriptor().id());

/// Whether the root recognizes this permission, including during restriction.
#[must_use]
pub fn selected(selection: &RootSelectionV1) -> bool {
    DEFINITION
        .as_ref()
        .is_ok_and(|id| selection.active.binary_search(id).is_ok())
}

/// Whether the permission currently authorizes grants and operations.
#[must_use]
pub fn active(selection: &RootSelectionV1) -> bool {
    selected(selection)
        && DEFINITION.as_ref().is_ok_and(|id| {
            !selection
                .restrictions
                .iter()
                .any(|entry| &entry.definition == id)
        })
}

fn revocable(selection: &RootSelectionV1) -> bool {
    iroha_data_model::isi::wire_id_of::<iroha_data_model::isi::RevokeBox>()
        .is_some_and(|wire| super::obligations::executable(selection, wire))
}

pub(crate) fn check_transition(
    world: &impl WorldReadOnly,
    current: &RootSelectionV1,
    next: &RootSelectionV1,
) -> Result<(), String> {
    let before = selected(current);
    let after = selected(next);
    if before == after && !(after && revocable(current) && !revocable(next)) {
        return Ok(());
    }
    let named = |p: &Permission| p.name() == NAME;
    if world
        .account_permissions()
        .iter()
        .any(|(_, ps)| ps.iter().any(named))
        || world
            .roles()
            .iter()
            .any(|(_, role)| role.permissions().any(named))
    {
        return Err(format!(
            "remove existing {NAME} grants before changing recognition or revocation"
        ));
    }
    Ok(())
}

pub(crate) fn guard_account_change(
    world: &impl WorldReadOnly,
    caller: &AccountId,
    token: &Permission,
    revoke: bool,
) -> Result<(), InstructionExecutionError> {
    if token.name() != NAME || !selected(world.runtime_selection()) {
        return Ok(());
    }
    let denied = || {
        InstructionExecutionError::InvariantViolation(
            "invalid Soracloud service grant, service or issuer".into(),
        )
    };
    // Keep cleanup possible even after the last manager loses its role.
    // Parameter authority can retire grants, never issue one or use a service.
    if revoke {
        let cleanup: Permission =
            iroha_executor_data_model::permission::parameter::CanSetParameters.into();
        if world.account_contains_inherent_permission(caller, &cleanup)
            || world.account_roles_iter(caller).any(|id| {
                world
                    .roles()
                    .get(id)
                    .is_some_and(|role| role.permissions().any(|p| p == &cleanup))
            })
        {
            return Ok(());
        }
    }
    if !soracloud_management_authority_is_authorized(world, caller) {
        return Err(denied());
    }
    if revoke {
        return Ok(());
    }
    let fields = token
        .payload()
        .try_into_any_norito::<Vec<String>>()
        .map_err(|_| denied())?;
    let [service, _] = fields.as_slice() else {
        return Err(denied());
    };
    let service: Name = service.parse().map_err(|_| denied())?;
    if !active(world.runtime_selection())
        || !revocable(world.runtime_selection())
        || world
            .soracloud_service_deployments()
            .get(&service)
            .is_none()
        || ![
            Operation::Release,
            Operation::Config,
            Operation::Secret,
            Operation::State,
        ]
        .into_iter()
        .any(|op| op.token(&service) == *token)
    {
        return Err(denied());
    }
    Ok(())
}

pub(crate) fn guard_role_grant(
    world: &impl WorldReadOnly,
    token: &Permission,
) -> Result<(), InstructionExecutionError> {
    if token.name() == NAME && selected(world.runtime_selection()) {
        return Err(InstructionExecutionError::InvariantViolation(
            "Soracloud service grants must be direct".into(),
        ));
    }
    Ok(())
}

/// Draft the governed activation on an existing execution root.
///
/// # Errors
/// Returns an error for an existing selection or an unavailable definition.
pub fn activation(
    current: &RootSelectionV1,
    published: &impl DefinitionLookup,
    network: NetworkId,
    effective_height: u64,
    qualification: [u8; 32],
) -> Result<ChangeSetV1, CatalogError> {
    let fail = |reason: String| CatalogError::Addition {
        module: MODULE.to_owned(),
        reason,
    };
    if selected(current) {
        return Err(fail(format!("{NAME} is already active")));
    }
    let id = descriptor().id()?;
    let descriptor = super::release_catalog()?
        .definitions
        .get(&id)
        .cloned()
        .ok_or_else(|| fail(format!("this release does not publish {NAME}")))?;
    let mut successor = current.clone();
    successor.active.push(id);
    successor.active.sort_unstable();
    let change_set = ChangeSetV1 {
        network,
        root: RootScopeV1::Universal,
        predecessor: current.id()?,
        successor: successor.id()?,
        effective_height,
        publish: if published.definition(&id).is_none() {
            vec![descriptor]
        } else {
            Vec::new()
        },
        transitions: vec![SelectionTransitionV1::Activate(id)],
        qualification,
    };
    change_set
        .apply(current, published)
        .map_err(|error| fail(error.to_string()))?;
    Ok(change_set)
}

/// Select the permission on `world` as its governed activation would at height 1.
///
/// # Errors
/// The activation cannot be drafted or does not apply.
#[cfg(any(test, feature = "iroha-core-tests"))]
pub fn activate_for_testing(world: &crate::state::World) -> Result<(), String> {
    // A change set's network scope does not shape the selection it produces.
    let network = NetworkId::from_genesis_hash(iroha_crypto::HashOf::from_untyped_unchecked(
        iroha_crypto::Hash::prehashed([0; 32]),
    ));
    let mut block = world.block();
    let current = block.runtime_selection.get().clone();
    let published = super::change_set::PublishedDefinitions(&block.runtime_definitions);
    let change =
        activation(&current, &published, network, 1, [0; 32]).map_err(|error| error.to_string())?;
    let applied = change
        .apply(&current, &published)
        .map_err(|error| error.to_string())?;
    for (definition, descriptor) in applied.published {
        block.runtime_definitions.insert(definition, descriptor);
    }
    *block.runtime_selection.get_mut() = applied.selection;
    block.commit();
    Ok(())
}
