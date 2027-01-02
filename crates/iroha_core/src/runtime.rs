//! Live runtime upgrades: the definitions this release executes and the selection each root runs
//! (`specs/live_runtime_upgrades.md`).
//!
//! A World of this release is founded on the baseline of [`catalog`]: its `runtime_definitions`
//! table holds the published definitions and its `runtime_selection` cell the one selection the
//! universal root executes. Execution resolves every instruction against that selection, and the
//! State commitment covers exactly the storage it installs.

pub mod attestation;
pub mod catalog;
pub(crate) mod change_set;
pub mod checkpoint;
pub(crate) mod child_admin;
pub mod committed_policy;
pub(crate) mod containment;
pub mod content_publish_permission;
pub(crate) mod deferred_consent;
mod draft_scope;
pub(crate) mod envelope;
pub(crate) mod execution;
pub(crate) mod generic_carriers;
pub mod ironwood;
pub mod keyed_state;
pub mod layout_upgrade;
pub mod lifecycle_activation;
pub mod lifecycle_preflight;
pub(crate) mod lifecycle_support;
pub mod migration;
pub(crate) mod multisig_registration;
pub(crate) mod native_amx_capture;
pub(crate) mod native_escrow_capture;
pub(crate) mod native_game_capture;
pub(crate) mod obligations;
mod parliament_candidate_activation;
pub(crate) mod restricted_dataspace_read;
pub(crate) mod retirement;
pub mod soracloud_service_permission;
pub(crate) mod sorafs_authority;
mod sorafs_reliability;
pub mod stock_replay;
pub use sorafs_reliability::sorafs_reliability_enabled;
/// The owner-authorized, all-four-certified one-time Taira SoraFS transition.
pub mod sorafs_repair;
pub mod state_row_permission;
pub mod state_scope_permission;
pub mod taira_activation;
pub mod taira_keyed_state;
pub mod taira_parliament_bootstrap;
pub mod taira_read_scope;
pub(crate) mod vault_deposit_query;

use iroha_data_model::runtime::{
    definition::{DefinitionDescriptorV1, DefinitionId, RestrictionV1, RootSelectionV1},
    lifecycle::RuntimeRejectionV1,
};
use mv::storage::Storage;

pub use catalog::citizen_referenda::{
    citizen_referenda_enabled, citizen_referenda_keyless_custody,
};
pub use catalog::kaigi_sessions::kaigi_sessions_enabled;
pub(crate) use catalog::private_settlement_padding::private_settlement_padding_enabled;
pub use catalog::single_rebind::application_polls_enabled;
pub(crate) use catalog::single_rebind::{
    commission_only_registration, inrou_watermarks_enabled, nomination_weighted_election,
};
pub use catalog::{
    CatalogError, ReleaseCatalog, commission_only_genesis_parameter, release_catalog,
};
pub use retirement::source_ownership;

/// Governed ABI V1 host for two signed AXT spends sharing one source proof.
pub const AXT_PAIR_MODULE: &str = ivm::syscalls::AXT_PAIR_HOST_PROFILE;

/// Selection to sign in an original child foundation recipe. This grants no
/// authority to install the recipe on an already running root.
///
/// # Errors
/// The release cannot construct or identify its exact child foundation.
pub fn child_foundation_selection_id()
-> Result<iroha_data_model::runtime::definition::SelectionId, CatalogError> {
    Ok(release_catalog()?.child_foundation()?.0.id()?)
}

/// Original signed child selection that reserves the fee custody account
/// before any ordinary credits. Sponsorship still needs governed activation.
///
/// # Errors
/// The release cannot construct its guarded child recipe.
pub fn guarded_child_foundation_selection_id()
-> Result<iroha_data_model::runtime::definition::SelectionId, CatalogError> {
    release_catalog()?.guarded_child_selection_id()
}

/// The definitions a new World is founded with: the baseline's.
///
/// # Errors
/// The release catalog cannot be built (a build defect).
pub(crate) fn founded_definitions()
-> Result<Storage<DefinitionId, DefinitionDescriptorV1>, CatalogError> {
    let catalog = release_catalog()?;
    Ok(catalog
        .baseline_definitions
        .iter()
        .map(|id| (*id, catalog.definitions[id].clone()))
        .collect())
}

/// The selection a new World is founded with: the baseline.
///
/// # Errors
/// The release catalog cannot be built (a build defect).
pub(crate) fn founded_selection() -> Result<RootSelectionV1, CatalogError> {
    Ok(release_catalog()?.baseline.clone())
}

/// Activate this release's additions on `world`'s universal root, in declaration order, up to and
/// including `through`, as their governed change sets do at block start: publish each addition's
/// definitions, install its storage (a cell at its published initial value) and move the
/// selection. Independent additions, including the C10 execution service, activate alone. An addition already active stays as it is.
///
/// Fixtures only. A network activates an addition through a governed change set
/// (`specs/runtime_upgrades.md`); no production World is founded on one.
///
/// # Errors
/// `through` is not an addition of this release, or one of the activations does not apply.
#[cfg(any(test, feature = "iroha-core-tests"))]
pub fn activate_additions_for_testing(
    world: &crate::state::World,
    through: &str,
) -> Result<(), String> {
    let catalog = release_catalog().map_err(|error| error.to_string())?;
    let last = catalog
        .additions
        .iter()
        .position(|addition| addition.module == through)
        .ok_or_else(|| format!("{through} is not an addition of this release"))?;
    // A change set's network scope does not shape the selection it produces.
    let network = iroha_data_model::NetworkId::from_genesis_hash(
        iroha_crypto::HashOf::from_untyped_unchecked(iroha_crypto::Hash::prehashed([0; 32])),
    );
    let mut block = world.block();
    let additions = if through == catalog::additions::ACCOUNT_SIGNING_KEYS.module
        || through == catalog::additions::SORAFS_AUTHORITY.module
        || through == catalog::additions::RESTRICTED_DATASPACE_READ.module
        || through == catalog::additions::PARLIAMENT_ANONYMOUS.module
        || through == catalog::additions::PARLIAMENT_ECONOMICS.module
        || through == catalog::additions::RUNTIME_LIFECYCLE.module
        || through == catalog::additions::DEFERRED_CONSENT.module
        || through == catalog::additions::NATIVE_ESCROW_CAPTURE.module
        || through == catalog::additions::NATIVE_AMX_CAPTURE.module
        || through == catalog::additions::NATIVE_GAME_CAPTURE.module
        || through == catalog::additions::CONTRACT_LIFECYCLE.module
        || through == catalog::additions::IVM_C10.module
        || through == catalog::additions::RUNTIME_RETIREMENT.module
        || through == catalog::additions::CHILD_ADMIN.module
        || through == catalog::additions::MULTISIG_REGISTRATION.module
        || through == catalog::additions::SCCP_RISK.module
        || through == catalog::additions::SCCP_TOKEN_REGISTRATION.module
        || through == catalog::additions::KAIGI_SESSIONS.module
        || through == catalog::additions::NPOS_ELECTION.module
        || through == catalog::additions::INROU_WATERMARKS.module
        || through == catalog::additions::APPLICATION_POLLS.module
        || through == catalog::additions::MLDSA_APPLICATION_POLLS.module
        || through == catalog::additions::MLDSA_THRESHOLD_POLLS.module
        || through == catalog::additions::STAKING_COMMISSION.module
        || through == catalog::additions::PRIVATE_SPONSORSHIP.module
        || through == catalog::additions::PRIVATE_FEE_CUSTODY.module
        || through == catalog::additions::CITIZEN_REFERENDA.module
        || through == catalog::additions::CITIZEN_REFERENDA_KEYLESS.module
        || through == catalog::additions::PRIVATE_SWAP.module
        || through == catalog::additions::KAGEMUSHA_REDEMPTION.module
        || through == catalog::additions::PRIVATE_SETTLEMENT_PADDING.module
        || through == catalog::additions::SORAFS_RELIABILITY.module
    {
        &catalog.additions[last..=last]
    } else {
        &catalog.additions[..=last]
    };
    for addition in additions {
        let current = block.runtime_selection.get().clone();
        if addition.module == catalog::additions::PRIVATE_SETTLEMENT_PADDING.module
            && private_settlement_padding_enabled(&current).map_err(|error| error.to_string())?
        {
            continue;
        }
        if current.active.contains(&addition.implementation)
            || ((addition.module == catalog::additions::ACCOUNT_SIGNING_KEYS.module
                || addition.module == catalog::additions::SCCP_TOKEN_REGISTRATION.module)
                && current.bindings.iter().any(|binding| {
                    catalog.native_module(&binding.implementation) == Some(addition.module)
                }))
            || (addition.module == catalog::additions::PARLIAMENT_ANONYMOUS.module
                && parliament_anonymous_installed(&current)?)
            || (addition.module == catalog::additions::PARLIAMENT_ECONOMICS.module
                && crate::smartcontracts::isi::producer_finance::installed(&current))
            || (addition.module == catalog::additions::IVM_C10.module
                && catalog::ivm_c10::selected(&current))
            || ((addition.module == catalog::additions::RESTRICTED_DATASPACE_READ.module
                || addition.module == catalog::additions::SCCP_RISK.module
                || addition.module == catalog::additions::KAIGI_SESSIONS.module
                || addition.module == catalog::additions::NPOS_ELECTION.module
                || addition.module == catalog::additions::INROU_WATERMARKS.module
                || addition.module == catalog::additions::APPLICATION_POLLS.module
                || addition.module == catalog::additions::MLDSA_APPLICATION_POLLS.module
                || addition.module == catalog::additions::MLDSA_THRESHOLD_POLLS.module
                || addition.module == catalog::additions::STAKING_COMMISSION.module
                || addition.module == catalog::additions::PRIVATE_SPONSORSHIP.module
                || addition.module == catalog::additions::PRIVATE_FEE_CUSTODY.module
                || addition.module == catalog::additions::CITIZEN_REFERENDA.module
                || addition.module == catalog::additions::CITIZEN_REFERENDA_KEYLESS.module
                || addition.module == catalog::additions::MULTISIG_REGISTRATION.module
                || addition.module == catalog::additions::SORAFS_RELIABILITY.module)
                && addition.rebinds.keys().all(|wire| {
                    current.bindings.iter().any(|binding| {
                        binding.wire_id == *wire
                            && catalog.native_module(&binding.implementation)
                                == Some(addition.module)
                    })
                }))
            || (addition.module == catalog::additions::SORAFS_AUTHORITY.module
                && sorafs_authority_enabled(&current).map_err(|error| error.to_string())?)
        {
            continue;
        }
        let published = change_set::PublishedDefinitions(&block.runtime_definitions);
        let change = catalog
            .activation(addition.module, &current, &published, network, 1, [0; 32])
            .map_err(|error| error.to_string())?;
        let applied = change
            .apply(&current, &published)
            .map_err(|error| error.to_string())?;
        catalog::private_sponsorship::check_governed_transition(
            &block,
            &current,
            &applied.selection,
            change.effective_height,
        )
        .map_err(|error| error.to_string())?;
        catalog::private_settlement_padding::check_transition(&block, &current, &applied.selection)
            .map_err(|error| error.to_string())?;
        if addition.module == catalog::additions::SORAFS_RELIABILITY.module {
            for (key, value) in
                sorafs_reliability::check_transition(&block, &current, &applied.selection, 0)?
            {
                block.smart_contract_state.insert(key, value);
            }
        }
        for (definition, descriptor) in applied.published {
            block.runtime_definitions.insert(definition, descriptor);
        }
        *block.runtime_selection.get_mut() = applied.selection;
        let mut transaction = block.transaction_without_telemetry(
            iroha_config::parameters::actual::LaneConfig::default(),
            0,
        );
        change_set::install_cells(&mut transaction, &change, catalog, 1)
            .map_err(|error| error.to_string())?;
        transaction.apply();
    }
    block.commit();
    Ok(())
}

/// The World snapshot members a selection leaves out because it does not install their storage
/// (`specs/live_runtime_upgrades.md` §5.5).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct UninstalledWorldMembers {
    /// Top-level World members, in registry order of their fields.
    pub(crate) members: Vec<&'static str>,
    /// Members inside a nested owner's member, by the owner's top-level member name.
    pub(crate) nested: Vec<(&'static str, Vec<&'static str>)>,
}

impl UninstalledWorldMembers {
    /// The members left out of the nested owner written as the top-level member `owner`.
    pub(crate) fn nested_in(&self, owner: &str) -> &[&'static str] {
        self.nested
            .iter()
            .find(|(member, _)| *member == owner)
            .map_or(&[], |(_, children)| children.as_slice())
    }

    /// Whether the selection installs every World field of this release.
    pub(crate) fn is_empty(&self) -> bool {
        self.members.is_empty() && self.nested.is_empty()
    }
}

/// Top-level World members that are nested owners whose snapshot reader applies the selection:
/// it refuses a member the selection does not install and reads an absent one as empty
/// (`crate::state::deserialize`). A new nested owner joins this list with such a reader.
pub(crate) const SELECTION_AWARE_OWNERS: &[&str] = &["triggers"];

/// Where a snapshot writes the canonical World field `field`: its top-level member and, for a
/// field of a nested owner, its member inside that owner's object.
///
/// A snapshot can leave out a field one owner deep, inside an owner of
/// [`SELECTION_AWARE_OWNERS`]. No World owner nests another owner, and [`catalog`] refuses an
/// addition whose field has no such member.
pub(crate) fn world_snapshot_member(field: &str) -> Option<(&'static str, Option<&'static str>)> {
    use crate::state::authority_registry::{Canonical, Role, WORLD_FIELDS};
    WORLD_FIELDS.iter().find_map(|top| {
        if top.id == field {
            return matches!(
                top.role,
                Role::Canonical(Canonical::Table { .. } | Canonical::Cell(_))
            )
            .then_some((top.member, None));
        }
        let Role::Canonical(Canonical::Owner(children)) = top.role else {
            return None;
        };
        if !SELECTION_AWARE_OWNERS.contains(&top.member) {
            return None;
        }
        children
            .iter()
            .find(|child| {
                child.id == field
                    && matches!(
                        child.role,
                        Role::Canonical(Canonical::Table { .. } | Canonical::Cell(_))
                    )
            })
            .map(|child| (top.member, Some(child.member)))
    })
}

/// The World members whose storage `selection` does not install, by snapshot member name
/// (`specs/live_runtime_upgrades.md` §5.5).
///
/// A World field a release addition adds stays out of snapshots until a change set installs its
/// storage, and a restore gives it its empty default, so the release before the addition keeps
/// reading this release's snapshots until activation. A field of a nested owner (the trigger
/// set) stays out of its owner's member in the same way.
///
/// # Errors
/// The release catalog cannot be built (a build defect), or an uninstalled field has no snapshot
/// member.
pub(crate) fn uninstalled_world_members(
    selection: &RootSelectionV1,
) -> Result<UninstalledWorldMembers, String> {
    let catalog = release_catalog().map_err(|error| error.to_string())?;
    let members = <crate::state::World as norito::json::FastJsonWrite>::json_object_field_order()
        .unwrap_or_default();
    // A field is installed when the selection installs a storage definition of its namespace,
    // whichever definition that is: an identity cutover replaces the definition a release
    // founded the field with by its successor over the same field.
    let mut installed = std::collections::BTreeSet::new();
    for storage in &selection.installed_storage {
        match catalog.definitions.get(storage) {
            Some(DefinitionDescriptorV1::Storage(descriptor)) => {
                installed.insert(descriptor.namespace.as_str());
            }
            _ => {
                return Err(format!(
                    "the selection installs storage {storage}, which this release does not \
                     implement"
                ));
            }
        }
    }
    let mut uninstalled = UninstalledWorldMembers::default();
    for field in catalog.world_storage.keys() {
        if installed.contains(*field) {
            continue;
        }
        let (member, child) = world_snapshot_member(field)
            .filter(|(member, _)| members.contains(member))
            .ok_or_else(|| format!("uninstalled World field {field} has no snapshot member"))?;
        match child {
            None => uninstalled.members.push(member),
            Some(child) => match uninstalled
                .nested
                .iter_mut()
                .find(|(owner, _)| *owner == member)
            {
                Some((_, children)) => children.push(child),
                None => uninstalled.nested.push((member, vec![child])),
            },
        }
    }
    Ok(uninstalled)
}

/// Candidate modules for [`draft_addition`]: the additions of this release in activation order,
/// then keyed State, AXT source receipts, the paired spend host, parameters and permissions.
/// Drafting still refuses a candidate whose execution custody is incomplete.
///
/// # Errors
/// The catalog cannot be built (a build defect).
pub fn draftable_modules() -> Result<Vec<&'static str>, CatalogError> {
    let catalog = release_catalog()?;
    let verifiers: std::collections::BTreeSet<_> =
        catalog.sccp_verifiers().map(|(name, _, _)| name).collect();
    Ok(catalog
        .additions
        .iter()
        .map(|addition| addition.module)
        .chain(verifiers)
        .chain([
            iroha_data_model::runtime::keyed_state::PROFILE_NAME,
            iroha_data_model::runtime::axt_source_receipts::MODULE,
            AXT_PAIR_MODULE,
            catalog::parameters::MODULE,
            content_publish_permission::MODULE,
            soracloud_service_permission::MODULE,
            state_scope_permission::MODULE,
            vault_deposit_query::MODULE,
        ])
        .collect())
}

/// The change set that moves the authenticated root of `world`, on `network`, from its committed
/// selection to the addition `module` of this release, effective at `effective_height`
/// ([`ReleaseCatalog::activation`]); SORA Parliament or the founded child's administrator
/// certificate authorizes scheduling, independently of validator support.
///
/// # Errors
/// `module` is not an addition of this release, or the change set does not apply to the
/// committed selection (an earlier addition is not active yet, or this one already is), or
/// the candidate would introduce an unfinished native export lifecycle.
pub fn draft_addition(
    world: &impl crate::state::WorldReadOnly,
    network: iroha_data_model::NetworkId,
    module: &str,
    effective_height: u64,
    qualification: [u8; 32],
) -> Result<iroha_data_model::runtime::lifecycle::ChangeSetV1, CatalogError> {
    let change =
        draft_addition_for_selection(world, network, module, effective_height, qualification)?;
    draft_scope::bind(world, network, change).map_err(|error| CatalogError::Addition {
        module: module.into(),
        reason: error.to_string(),
    })
}

fn draft_addition_for_selection(
    world: &impl crate::state::WorldReadOnly,
    network: iroha_data_model::NetworkId,
    module: &str,
    effective_height: u64,
    qualification: [u8; 32],
) -> Result<iroha_data_model::runtime::lifecycle::ChangeSetV1, CatalogError> {
    let published = change_set::PublishedDefinitions(world.runtime_definitions());
    if module == iroha_data_model::runtime::keyed_state::PROFILE_NAME {
        return keyed_state::next_change_set(
            network,
            world.runtime_selection(),
            &published,
            effective_height,
            qualification,
        )
        .map_err(|reason| CatalogError::Addition {
            module: module.to_owned(),
            reason,
        });
    }
    if module == catalog::parameters::MODULE {
        return release_catalog()?.parameter_activation(
            world.runtime_selection(),
            &published,
            network,
            effective_height,
            qualification,
        );
    }
    if module == state_scope_permission::MODULE {
        return state_scope_permission::activation(
            world.runtime_selection(),
            &published,
            network,
            effective_height,
            qualification,
        );
    }
    if module == soracloud_service_permission::MODULE {
        return soracloud_service_permission::activation(
            world.runtime_selection(),
            &published,
            network,
            effective_height,
            qualification,
        );
    }
    if module == content_publish_permission::MODULE {
        return content_publish_permission::activation(
            world.runtime_selection(),
            &published,
            network,
            effective_height,
            qualification,
        );
    }
    let catalog = release_catalog()?;
    let change = catalog.activation(
        module,
        world.runtime_selection(),
        &published,
        network,
        effective_height,
        qualification,
    )?;
    let successor = change
        .apply(world.runtime_selection(), &published)
        .map_err(|error| CatalogError::Addition {
            module: module.into(),
            reason: error.to_string(),
        })?;
    catalog::private_sponsorship::check_governed_transition(
        world,
        world.runtime_selection(),
        &successor.selection,
        change.effective_height,
    )?;
    catalog::private_settlement_padding::check_transition(
        world,
        world.runtime_selection(),
        &successor.selection,
    )?;
    if catalog::unqualified_native_activation(
        world.runtime_selection(),
        &successor.selection,
        &catalog.definitions,
    )
    .is_some()
    {
        return Err(CatalogError::Addition {
            module: module.into(),
            reason: catalog::UNQUALIFIED_NATIVE_REASON.into(),
        });
    }
    Ok(change)
}

/// Resolve `instruction` against the selection its root executes at `height` (§5.2).
///
/// The instruction's wire ID must be bound, and neither its interface nor the bound
/// implementation may have admission closed, be completion-only or be disabled at `height`
/// (§7.1), unless the instruction continues or completes a live obligation that the restriction
/// lets through (§7.2): `obligation_step` says how it acts on one, and runs only for a restricted
/// binding. Admission closure lets work already admitted continue; completion-only lets it
/// complete. Every node resolves an envelope against the same committed selection and State, so
/// the first envelope a transaction cannot execute is the same everywhere. The bound implementation is
/// native code of this release: a node whose release cannot execute the selection stops before
/// the height rather than reaching this check (§6).
///
/// An instruction without a wire ID never arrives in a transaction or contract: decoding
/// accepts only registered wire IDs. Native code constructs it as a private primitive inside its
/// own reference closure (§3.2), which the resolution of the instruction that invoked it covers.
///
/// Returns the implementation the selection binds the instruction's wire ID to, which executes
/// it, or `None` for a private primitive.
///
/// # Errors
/// The stable rejection of the live-upgrade mechanism.
pub(crate) fn resolve(
    instruction: &iroha_data_model::isi::InstructionBox,
    selection: &RootSelectionV1,
    height: u64,
    obligation_step: impl FnOnce() -> Option<obligations::Step>,
) -> Result<Option<DefinitionId>, iroha_data_model::isi::error::InstructionExecutionError> {
    let Some(wire_id) = iroha_data_model::isi::instruction_wire_id(instruction) else {
        return Ok(None);
    };
    let binding = selection
        .bindings
        .binary_search_by(|binding| binding.wire_id.as_str().cmp(wire_id))
        .map(|index| &selection.bindings[index])
        .map_err(|_| RuntimeRejectionV1::DefinitionInactive {
            wire_id: wire_id.to_owned(),
        })?;
    let mut obligation_step = Some(obligation_step);
    let mut step = None;
    for definition in [binding.interface, binding.implementation] {
        if let Some(restriction) = blocking_restriction(selection, &definition, height) {
            let step: Option<obligations::Step> =
                *step.get_or_insert_with(|| obligation_step.take().and_then(|step| step()));
            if !step.is_some_and(|step| step.runs_under(restriction)) {
                return Err(RuntimeRejectionV1::DefinitionRestricted {
                    definition,
                    restriction,
                }
                .into());
            }
        }
    }
    if ironwood::admission::direct(instruction) {
        ensure_privacy_protocol_storage_v1(
            iroha_data_model::privacy::PrivacyRuntimeProtocolIdV1::IronwoodHalo2ActionsV1,
            selection,
            wire_id,
        )?;
    }
    Ok(Some(binding.implementation))
}

/// Resolve `instruction` where it executes (§5.2, §7.1, §7.2): against the selection the root
/// executes at this height, with its restrictions and the live obligation the instruction acts
/// on. An instruction that is a committed terminal effect of a registered obligation, and what
/// it invokes, complete that obligation.
///
/// Every native path that executes an instruction calls it before any check that depends on
/// what the instruction is, so a restriction or a containment holds whichever path runs the
/// instruction.
///
/// Returns the implementation the selection binds, or `None` for a private primitive.
///
/// # Errors
/// The stable rejection the live-upgrade mechanism commits for the instruction.
pub(crate) fn resolve_executing(
    state_transaction: &crate::state::StateTransaction<'_, '_>,
    instruction: &iroha_data_model::isi::InstructionBox,
) -> Result<Option<DefinitionId>, iroha_data_model::isi::error::InstructionExecutionError> {
    deferred_consent::check_call(state_transaction, instruction)?;
    envelope::resolve_envelope(
        state_transaction.world.runtime_selection.get(),
        state_transaction._curr_block.height().get(),
        instruction,
        || {
            if let Some(step) = execution::native_step(state_transaction, instruction) {
                Some(step)
            } else if obligations::registry::captures_executing(state_transaction, instruction) {
                Some(obligations::Step::Complete)
            } else {
                obligations::step(instruction, &state_transaction.world)
            }
        },
    )
}

/// Require the successor storage contract for an Ironwood write, including private native calls.
pub(crate) fn ensure_privacy_protocol_storage_v1(
    protocol: iroha_data_model::privacy::PrivacyRuntimeProtocolIdV1,
    selection: &RootSelectionV1,
    operation: &str,
) -> Result<(), iroha_data_model::isi::error::InstructionExecutionError> {
    if protocol == iroha_data_model::privacy::PrivacyRuntimeProtocolIdV1::IronwoodHalo2ActionsV1
        && !ironwood::enabled(selection)
    {
        return Err(
            iroha_data_model::isi::error::InstructionExecutionError::InvalidParameter(
                iroha_data_model::isi::error::InvalidParameterError::SmartContract(format!(
                    "Ironwood protocol storage is inactive for {operation}; the committed selection does not admit {}",
                    protocol.canonical_label(),
                )),
            ),
        );
    }
    Ok(())
}

/// Keep current and retained predecessor privacy records inside the installed storage grammar.
///
/// CorePrivacy can validate Ironwood candidate state in isolation. A restored or initially supplied
/// World cannot contain it until committed state selects the governed storage-schema successor.
pub(crate) fn validate_privacy_world_storage_v1(
    world: &mut crate::state::World,
) -> Result<(), String> {
    use crate::privacy_state::{
        PrivacyCommitmentKeyV1, PrivacyNullifierKeyV1, PrivacyRootProvenanceV1,
        PrivacyStateItemRecordV1,
    };
    use iroha_data_model::privacy::PrivacyRuntimeProtocolIdV1;
    use mv::storage::StorageReadOnly as _;

    if ironwood::enabled(world.runtime_selection.view().get()) {
        // The accumulator cache keys immutable selected identities. Cold restoration must
        // establish that the supplied registry has their exact compiled descriptor preimages;
        // ordinary governed publication cannot replace an existing content-addressed record.
        let catalog = release_catalog().map_err(|error| error.to_string())?;
        let definitions = world.runtime_definitions.view();
        for id in &world.runtime_selection.view().get().installed_storage {
            if definitions.get(id) != catalog.definitions.get(id) {
                return Err(format!(
                    "Ironwood restored storage definition {id} differs from its immutable compiled identity"
                ));
            }
        }
        return Ok(());
    }

    const IRONWOOD: PrivacyRuntimeProtocolIdV1 = PrivacyRuntimeProtocolIdV1::IronwoodHalo2ActionsV1;

    fn check<K: mv::Key, V: mv::Value>(
        storage: &mut Storage<K, V>,
        table: &str,
        key_has_ironwood: impl Fn(&K) -> bool,
        value_has_ironwood: impl Fn(&V) -> bool,
    ) -> Result<(), String> {
        // Exclusive history acquisition reads the original current/undo pair without allocating
        // a replacement map or consuming undo. Even an absent undo value retains its typed key.
        // Inspect raw fields: role-owned accessors can hide a mismatched namespace in an undo row.
        let history = storage.history();
        for (key, value) in history
            .current()
            .iter()
            .map(|(key, value)| (key, Some(value)))
            .chain(
                history
                    .revert_map()
                    .iter()
                    .map(|(key, value)| (key, value.as_ref())),
            )
        {
            if key_has_ironwood(key) || value.is_some_and(&value_has_ironwood) {
                return Err(format!(
                    "{table} contains Ironwood before its governed storage-schema transition"
                ));
            }
        }
        Ok(())
    }
    fn item_has_ironwood(item: &PrivacyStateItemRecordV1) -> bool {
        match item {
            PrivacyStateItemRecordV1::PublicReserveCustody { owner, .. } => {
                owner.namespace().protocol_id() == IRONWOOD
            }
            // These records contain no protocol tags or namespaces, including their nested
            // protocol-specific bootstrap, policy, revision and accumulator structures.
            PrivacyStateItemRecordV1::ZkAcePolicyGovernance { .. }
            | PrivacyStateItemRecordV1::BootleLanternIssuerPolicyGovernance { .. }
            | PrivacyStateItemRecordV1::VegaIssuerGovernance { .. }
            | PrivacyStateItemRecordV1::ZkX509TrustAnchorGovernance { .. }
            | PrivacyStateItemRecordV1::ZkX509CertificatePolicyGovernance { .. }
            | PrivacyStateItemRecordV1::ZkX509CrlGovernance { .. }
            | PrivacyStateItemRecordV1::ZkX509VerifiedCertificateNullifier { .. }
            | PrivacyStateItemRecordV1::OrchardPoolState { .. }
            | PrivacyStateItemRecordV1::OrchardVerifiedNullifier { .. }
            | PrivacyStateItemRecordV1::ProofManagedPoolBootstrap { .. }
            | PrivacyStateItemRecordV1::ProofManagedPoolBootstrapCommitment { .. }
            | PrivacyStateItemRecordV1::FcmpBootstrapOutput { .. }
            | PrivacyStateItemRecordV1::ProofManagedPoolVerifiedNullifier { .. }
            | PrivacyStateItemRecordV1::ProofManagedPoolVerifiedCommitment { .. }
            | PrivacyStateItemRecordV1::FcmpVerifiedOutput { .. }
            | PrivacyStateItemRecordV1::ZkAceVerifiedAuthorization { .. }
            | PrivacyStateItemRecordV1::ZkAmsGovernance { .. }
            | PrivacyStateItemRecordV1::ZkAmsVerifiedProof { .. } => false,
        }
    }
    fn root_has_ironwood(provenance: &PrivacyRootProvenanceV1) -> bool {
        match provenance {
            PrivacyRootProvenanceV1::ZkX509CaGovernance { namespace, .. } => {
                namespace.protocol_id() == IRONWOOD
            }
            PrivacyRootProvenanceV1::ProofManagedPoolBootstrap { protocol_id, .. }
            | PrivacyRootProvenanceV1::ProofManagedPoolSuccessor { protocol_id, .. } => {
                *protocol_id == IRONWOOD
            }
            PrivacyRootProvenanceV1::Governance { .. }
            | PrivacyRootProvenanceV1::ZkAmsRegistryBootstrap { .. }
            | PrivacyRootProvenanceV1::ZkAmsRegistrySuccessor { .. }
            | PrivacyRootProvenanceV1::OrchardPoolBootstrap { .. }
            | PrivacyRootProvenanceV1::OrchardPoolSuccessor { .. }
            | PrivacyRootProvenanceV1::VerifiedBootstrap { .. }
            | PrivacyRootProvenanceV1::VerifiedProof { .. }
            | PrivacyRootProvenanceV1::VerifiedPgcSuccessor { .. } => false,
        }
    }
    check(
        &mut world.privacy_protocol_policies,
        "world.privacy_protocol_policies",
        |key| key.protocol_id() == IRONWOOD,
        |policy| {
            policy.protocol_id == IRONWOOD
                || policy.current_limits.protocol_id() == IRONWOOD
                || policy
                    .pending_update
                    .as_ref()
                    .is_some_and(|pending| pending.next_limits.protocol_id() == IRONWOOD)
        },
    )?;
    check(
        &mut world.privacy_pgc_accounts,
        "world.privacy_pgc_accounts",
        |key| key.namespace().protocol_id() == IRONWOOD,
        |_| false,
    )?;
    check(
        &mut world.privacy_pgc_pool_invariants,
        "world.privacy_pgc_pool_invariants",
        |key| key.namespace().protocol_id() == IRONWOOD,
        |_| false,
    )?;
    check(
        &mut world.privacy_nullifiers,
        "world.privacy_nullifiers",
        |key| match key {
            PrivacyNullifierKeyV1::ZkAceReplay { .. } => false,
            PrivacyNullifierKeyV1::ZkAmsKeyImage { namespace, .. }
            | PrivacyNullifierKeyV1::ZkX509CertificateNullifier { namespace, .. }
            | PrivacyNullifierKeyV1::OrchardNullifier { namespace, .. }
            | PrivacyNullifierKeyV1::FcmpKeyImage { namespace, .. }
            | PrivacyNullifierKeyV1::ProofManagedNullifier { namespace, .. } => {
                namespace.protocol_id() == IRONWOOD
            }
        },
        item_has_ironwood,
    )?;
    check(
        &mut world.privacy_commitments,
        "world.privacy_commitments",
        |key| match key {
            PrivacyCommitmentKeyV1::OrchardPoolState { namespace }
            | PrivacyCommitmentKeyV1::ProofManagedPoolConfig { namespace }
            | PrivacyCommitmentKeyV1::ProofManagedPoolCommitment { namespace, .. }
            | PrivacyCommitmentKeyV1::FcmpOutput { namespace, .. }
            | PrivacyCommitmentKeyV1::ZkAmsIssuerPolicyRecord { namespace, .. }
            | PrivacyCommitmentKeyV1::ZkAmsPhc { namespace, .. }
            | PrivacyCommitmentKeyV1::ZkAmsSeedKey { namespace, .. } => {
                namespace.protocol_id() == IRONWOOD
            }
            PrivacyCommitmentKeyV1::PublicReserveCustody { protocol_id, .. } => {
                *protocol_id == IRONWOOD
            }
            PrivacyCommitmentKeyV1::ZkAcePolicy { .. }
            | PrivacyCommitmentKeyV1::BootleLanternIssuerPolicy { .. }
            | PrivacyCommitmentKeyV1::VegaIssuerRevision { .. }
            | PrivacyCommitmentKeyV1::ZkX509TrustAnchorRevision { .. }
            | PrivacyCommitmentKeyV1::ZkX509CertificatePolicyRevision { .. }
            | PrivacyCommitmentKeyV1::ZkX509CrlCurrent { .. } => false,
        },
        item_has_ironwood,
    )?;
    check(
        &mut world.privacy_roots,
        "world.privacy_roots",
        |key| key.namespace().protocol_id() == IRONWOOD,
        root_has_ironwood,
    )?;
    check(
        &mut world.privacy_root_heads,
        "world.privacy_root_heads",
        |key| key.namespace().protocol_id() == IRONWOOD,
        |head| root_has_ironwood(head.provenance()),
    )
}

/// The restriction of `definition` that stops new work at `height`, if any (§7.1).
///
/// Deprecation never stops execution. [`resolve`] still lets a live obligation's continuations or
/// completions through admission closure and completion-only ([`obligations::Step::runs_under`]).
pub(crate) fn blocking_restriction(
    selection: &RootSelectionV1,
    definition: &DefinitionId,
    height: u64,
) -> Option<RestrictionV1> {
    let index = selection
        .restrictions
        .binary_search_by(|entry| entry.definition.cmp(definition))
        .ok()?;
    let restriction = selection.restrictions[index].restriction;
    match restriction {
        RestrictionV1::Deprecated(_) => None,
        RestrictionV1::AdmissionClosed(from)
        | RestrictionV1::CompletionOnly(from)
        | RestrictionV1::Disabled(from) => (from <= height).then_some(restriction),
    }
}

/// Whether the root's selection installs the anonymous Parliament family
/// (`iroha.governance.parliament.anonymous.v1`): its attempt table is installed storage.
/// Only such a root runs the family's block-start items and reserves their output partition
/// (`specs/parliament_private_ballot_design.md` §12.3).
///
/// # Errors
/// As [`uninstalled_world_members`]: the release catalog cannot be built, or the selection
/// installs storage this release does not implement.
pub(crate) fn parliament_anonymous_installed(selection: &RootSelectionV1) -> Result<bool, String> {
    Ok(!uninstalled_world_members(selection)?
        .members
        .contains(&"parliament_anonymous_attempts"))
}

/// Both kinds of signerless input share the global lane and its bounded
/// verifier budget. Only Parliament owns its attempts and block-start work.
pub(crate) fn anonymous_ballots_installed(selection: &RootSelectionV1) -> Result<bool, String> {
    Ok(parliament_anonymous_installed(selection)?
        || application_polls_enabled(selection).map_err(|error| error.to_string())?)
}

/// Whether the root selected this release's exact nondelegable SoraFS services.
///
/// # Errors
/// The selected services profile is unsupported.
pub fn sorafs_authority_enabled(selection: &RootSelectionV1) -> Result<bool, CatalogError> {
    release_catalog()?.service_enabled(
        selection.services_profile,
        sorafs_authority::SERVICE,
        iroha_crypto::Hash::new(sorafs_authority::SERVICE_CLOSURE).into(),
    )
}

/// Check the unchanged native inventory precondition for the SoraFS authority addition.
///
/// This read-only observation neither authorizes a change set nor establishes governance
/// approval, qualification or activation readiness. Activation itself repeats the same check
/// on its actual World. No query permission or runtime selection is changed by this call.
///
/// # Errors
/// Returns the exact original native activation-inventory failure without reinterpretation.
pub fn validate_sorafs_authority_activation_inventory(
    world: &impl crate::state::WorldReadOnly,
) -> Result<(), String> {
    crate::smartcontracts::isi::sorafs_authority::validate_activation_inventory(world)
}

#[cfg(test)]
mod merged_tests;
#[cfg(test)]
mod tests;

/// Output semantics are selected by committed immutable services, never by row shape.
/// # Errors
/// The selected profile is absent or its lifecycle closure is unsupported by this release.
pub fn trigger_lifecycle_enabled(selection: &RootSelectionV1) -> Result<bool, CatalogError> {
    release_catalog()?.service_enabled(
        selection.services_profile,
        "trigger_lifecycle",
        iroha_crypto::Hash::new(iroha_data_model::runtime::TRIGGER_LIFECYCLE_SERVICE_CLOSURE)
            .into(),
    )
}
