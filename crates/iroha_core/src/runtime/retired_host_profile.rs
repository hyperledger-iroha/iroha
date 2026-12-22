//! Taira's original ABI V1 host profile: implemented for selection, never executed
//! (`specs/runtime/taira_keyed_state_v1.md`, "Host profile cutover").
//!
//! Taira's genesis founded its root on the ABI V1 host profile of the release it started on:
//! ABI hash `7531b45d…` and that VM's metering schedule, identity `d50c38a8…`. This release's VM
//! is a rewrite with another ABI hash and schedule, so the host profile it founds roots with and
//! executes is another definition. The release holds the old descriptor in its catalog so a
//! selection that names it loads, replays and takes certified steps, but while a selection
//! activates it no VM code is admitted or executed: no compatibility execution of old bytecode
//! and no alias of the old profile to this VM. Taira leaves it by its own certified step,
//! [`super::keyed_state::KeyedStateStep::HostProfileCutover`]. Stored code admitted under it
//! carries the old ABI hash in its header, which this VM knows no policy for, so it stays
//! refused after the cutover too; its owners redeploy.

use std::collections::BTreeMap;

use iroha_data_model::runtime::definition::{
    DefinitionDescriptorV1, DefinitionId, HostProfileDescriptorV1, RootSelectionV1,
};

use super::{CatalogError, ReleaseCatalog};

/// ABI hash of Taira's original ABI V1 (`specs/ivm_header.md` of release `2e0a9f61`).
pub const ABI_HASH: [u8; 32] = [
    0x75, 0x31, 0xb4, 0x5d, 0xd9, 0xd7, 0x9a, 0xab, 0xc3, 0xa0, 0xf6, 0x4a, 0xb3, 0x0a, 0x05, 0x3a,
    0xf8, 0x47, 0xdf, 0xe2, 0x48, 0x07, 0x8c, 0xff, 0x83, 0x9a, 0xb2, 0xe1, 0x4e, 0x32, 0x61, 0xa7,
];

/// `ivm::gas::schedule_hash()` of release `2e0a9f61`, Taira's original metering schedule.
pub const METERING: [u8; 32] = [
    0xaf, 0x5a, 0x27, 0xf5, 0xfc, 0x57, 0xeb, 0xfb, 0x9e, 0xae, 0x3c, 0x4f, 0x8a, 0x25, 0x09, 0x1c,
    0xe7, 0x8d, 0x97, 0xff, 0x77, 0x97, 0xdb, 0xc3, 0xb3, 0x04, 0xa0, 0x09, 0x10, 0x69, 0x73, 0x1f,
];

/// Identity of the retired profile: `abi.v1` in the runtime baseline catalog of `2e0a9f61`.
pub const ID: DefinitionId = DefinitionId([
    0xd5, 0x0c, 0x38, 0xa8, 0xd0, 0xd0, 0xa2, 0x29, 0xf5, 0x4a, 0x43, 0xf9, 0xf7, 0x56, 0x8f, 0xd4,
    0x55, 0x61, 0x77, 0x4c, 0xb5, 0x8f, 0x40, 0x66, 0x8e, 0xb7, 0x03, 0xae, 0x79, 0x61, 0x1b, 0x99,
]);

/// Offset of the ABI version in the fixed 49-byte program header the retired profile's VM wrote;
/// [`ABI_HASH`] follows it and ends the header. This release's header is one byte shorter.
const HEADER_ABI_VERSION_OFFSET: usize = 16;
const HEADER_ABI_HASH_OFFSET: usize = HEADER_ABI_VERSION_OFFSET + 1;
const HEADER_SIZE: usize = HEADER_ABI_HASH_OFFSET + ABI_HASH.len();

/// Why VM code is refused while a selection activates the retired profile. Every admission and
/// execution path returns this same text, so every validator refuses identically.
pub const REFUSAL: &str = "the root selects the retired Taira host profile abi.v1 \
     d50c38a8d0d0a229f54a43f9f7568fd45561774cb58f40668eb703ae79611b99, under which this release \
     admits and executes no VM code; the certified host profile cutover selects the profile this \
     release executes, and code admitted under the retired profile must be redeployed";

/// Why replay stops at certified block `height` when its re-execution diverges while its parent
/// root selects the retired profile: the release that certified it executed VM code under that
/// profile, which this release never does, so no retry reproduces the block. A node restores
/// from a snapshot at or above it instead.
#[must_use]
pub fn replay_divergence(height: u64) -> String {
    format!(
        "replayed block {height} diverges from its certified result while the root selects the \
         retired Taira host profile abi.v1 {ID}: the release that certified it executed VM code \
         under that profile, which this release never executes; restore from a snapshot at or \
         above height {height}"
    )
}

/// The retired descriptor, exactly as Taira's original release published it.
#[must_use]
pub fn descriptor() -> DefinitionDescriptorV1 {
    DefinitionDescriptorV1::HostProfile(HostProfileDescriptorV1 {
        abi_version: 1,
        abi_hash: ABI_HASH,
        metering: METERING,
    })
}

/// Whether `program` carries the fixed header of code admitted under the retired profile: the
/// program magic, ABI version 1 and exactly [`ABI_HASH`], at that header's own offsets.
///
/// It only identifies such code so that its owner can replace it; it admits nothing. A program of
/// this release is never identified: its ABI hash starts where this header has the version byte.
pub(crate) fn stamped_on(program: &[u8]) -> bool {
    program.len() >= HEADER_SIZE
        && program[..4] == ivm_abi::metadata::MAGIC[..]
        && program[HEADER_ABI_VERSION_OFFSET] == 1
        && program[HEADER_ABI_HASH_OFFSET..HEADER_SIZE] == ABI_HASH
}

/// Whether `selection` activates the retired profile.
#[must_use]
pub fn selected(selection: &RootSelectionV1) -> bool {
    selection.active.contains(&ID)
}

/// The host profile this release founds roots with and executes: its baseline's only one.
///
/// # Errors
/// The baseline does not activate exactly one host profile (a build defect).
pub fn executable(catalog: &ReleaseCatalog) -> Result<DefinitionId, CatalogError> {
    match super::attestation::active_host_profiles(&catalog.baseline, &catalog.definitions)
        .as_slice()
    {
        [id] => Ok(*id),
        _ => Err(CatalogError::Parameters(
            "the baseline activates exactly one host profile".into(),
        )),
    }
}

/// Make `selection`, composed by this release, the selection Taira's original release composed
/// in its place: the two releases' compositions differ in their host profile alone, so this
/// release's own profile is replaced by the retired one. A selection without it is unchanged.
///
/// # Errors
/// See [`executable`].
pub(crate) fn compose_as_on_taira(
    catalog: &ReleaseCatalog,
    selection: &mut RootSelectionV1,
) -> Result<(), CatalogError> {
    let own = executable(catalog)?;
    if let Some(index) = selection.active.iter().position(|id| *id == own) {
        selection.active.remove(index);
        if !selection.active.contains(&ID) {
            selection.active.push(ID);
        }
        selection.active.sort_unstable();
    }
    Ok(())
}

/// The selection Taira's original release founded Taira's root on: this release's baseline with
/// the retired profile in place of its own. A root's activated lineage begins at the selection it
/// was founded on, so Taira's begins here, where a root this release founds begins at its
/// baseline.
///
/// # Errors
/// See [`executable`].
pub fn founded(catalog: &ReleaseCatalog) -> Result<RootSelectionV1, CatalogError> {
    let mut founded = catalog.baseline.clone();
    compose_as_on_taira(catalog, &mut founded)?;
    Ok(founded)
}

/// What Taira's original release published where this release publishes `published`: the retired
/// profile in place of this release's own.
///
/// # Errors
/// See [`executable`].
pub(crate) fn publish_as_on_taira(
    catalog: &ReleaseCatalog,
    published: &mut BTreeMap<DefinitionId, DefinitionDescriptorV1>,
) -> Result<(), CatalogError> {
    if published.remove(&executable(catalog)?).is_some() {
        published.insert(ID, descriptor());
    }
    Ok(())
}

/// Found a test World the way Taira's original release founded Taira's: its baseline with the
/// retired profile in place of this release's own. Production roots never found on it.
#[cfg(any(test, feature = "iroha-core-tests"))]
pub fn found_as_on_taira_for_test(world: &mut crate::state::World) {
    use crate::state::StorageReadOnly as _;
    use mv::cell::Cell;
    let catalog = super::release_catalog().expect("compiled catalog");
    let mut selection = world.runtime_selection.view().get().clone();
    compose_as_on_taira(catalog, &mut selection).expect("compiled baseline host profile");
    let mut published: BTreeMap<_, _> = world
        .runtime_definitions
        .view()
        .iter()
        .map(|(id, definition)| (*id, definition.clone()))
        .collect();
    publish_as_on_taira(catalog, &mut published).expect("compiled baseline host profile");
    world.runtime_definitions = published.into_iter().collect();
    world.runtime_selection = Cell::new(selection);
}

/// Select the retired profile in place of this release's own inside a test transaction, as on
/// Taira before its host profile cutover.
#[cfg(test)]
pub(crate) fn select_for_test(transaction: &mut crate::state::StateTransaction<'_, '_>) {
    let catalog = super::release_catalog().expect("compiled catalog");
    let mut selection = transaction.world.runtime_selection.get().clone();
    compose_as_on_taira(catalog, &mut selection).expect("compiled baseline host profile");
    transaction
        .world
        .runtime_definitions
        .insert(ID, descriptor());
    *transaction.world.runtime_selection.get_mut() = selection;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn taira_world() -> crate::state::World {
        let mut world = crate::state::World::new();
        found_as_on_taira_for_test(&mut world);
        world
    }

    #[test]
    fn every_vm_gate_refuses_under_the_retired_profile_and_only_there() {
        use crate::smartcontracts::ivm as gates;
        use iroha_data_model::ValidationFail;
        let mut program = ivm::ProgramMetadata::default().encode();
        program.extend_from_slice(&ivm::encoding::wide::encode_halt().to_le_bytes());
        let baseline = crate::state::World::new();
        let taira = taira_world();
        let budget = iroha_allocation::AllocationBudget::new(64 * 1024 * 1024);
        let current = ivm::syscalls::compute_abi_hash(ivm::SyscallPolicy::AbiV1);
        {
            let view = baseline.view();
            assert!(!gates::retired_host_profile_selected(&view));
            assert!(gates::ensure_executable_host_profile(&view).is_ok());
            assert!(gates::named_policy_selected(
                &view,
                ivm::SyscallPolicy::AbiV1
            ));
            assert!(gates::known_selected_abi(&view, &current));
            assert!(
                gates::host_profile::ensure_at_height(&view, ivm::SyscallPolicy::AbiV1, 5).is_ok()
            );
        }
        let view = taira.view();
        assert!(gates::retired_host_profile_selected(&view));
        assert_eq!(
            gates::ensure_executable_host_profile(&view),
            Err(ValidationFail::NotPermitted(REFUSAL.into()))
        );
        for policy in [
            ivm::SyscallPolicy::AbiV1,
            ivm::SyscallPolicy::AbiV1RuntimeLifecycle,
        ] {
            assert!(!gates::named_policy_selected(&view, policy));
            assert!(!gates::known_selected_abi(
                &view,
                &ivm::syscalls::compute_abi_hash(policy)
            ));
            assert_eq!(
                gates::host_profile::ensure_at_height(&view, policy, 5),
                Err(ValidationFail::NotPermitted(REFUSAL.into()))
            );
        }
        assert!(!gates::known_selected_abi(&view, &ABI_HASH));
        let refused = gates::verify_contract_in_world(&view, &program, &budget)
            .err()
            .expect("no artifact verifies");
        assert!(
            refused.to_string().contains("retired Taira host profile"),
            "{refused}"
        );
        // A view of any contract is refused before its binding is read.
        let address = iroha_data_model::smart_contract::ContractAddress::derive(
            &iroha_data_model::NetworkId::from_genesis_hash(
                iroha_crypto::HashOf::from_untyped_unchecked(iroha_crypto::Hash::prehashed(
                    [0x25; 32],
                )),
            ),
            &iroha_test_samples::ALICE_ID,
            0,
            iroha_model_base::topology::DataSpaceId::UNIVERSAL,
        )
        .expect("contract address");
        assert_eq!(
            crate::smartcontracts::code::ensure_contract_ready_for_view(
                &view,
                &address,
                iroha_crypto::Hash::new(&program),
            ),
            Err(ValidationFail::NotPermitted(REFUSAL.into()))
        );
    }

    #[test]
    fn only_executables_that_reach_the_vm_are_refused() {
        use crate::smartcontracts::ivm::executable_runs_vm;
        use iroha_data_model::{
            isi::{InstructionBox, Log},
            level::Level,
            transaction::{Executable, IvmBytecode, executable::ExecutableBatchItem},
        };
        let instruction: InstructionBox = Log::new(Level::INFO, "native".to_owned()).into();
        assert!(!executable_runs_vm(&Executable::from(vec![
            instruction.clone()
        ])));
        assert!(!executable_runs_vm(&Executable::Batch(
            vec![ExecutableBatchItem::Instruction(instruction)].into()
        )));
        assert!(executable_runs_vm(&Executable::Ivm(
            IvmBytecode::from_compiled(Vec::new())
        )));
    }

    #[test]
    fn replay_names_the_retired_profile_and_the_restore_height() {
        let reason = replay_divergence(12_345);
        assert!(reason.contains("replayed block 12345"), "{reason}");
        assert!(
            reason.contains("d50c38a8d0d0a229f54a43f9f7568fd45561774cb58f40668eb703ae79611b99"),
            "{reason}"
        );
        assert!(reason.contains("at or above height 12345"), "{reason}");
    }

    #[test]
    fn the_retained_descriptor_is_exactly_the_profile_taira_was_founded_on() {
        assert_eq!(descriptor().id().unwrap(), ID);
        let catalog = super::super::release_catalog().unwrap();
        assert_eq!(catalog.definitions.get(&ID), Some(&descriptor()));
        assert!(
            !catalog.baseline_definitions.contains(&ID),
            "no root is founded on it"
        );
        let own = executable(catalog).unwrap();
        assert_ne!(own, ID);
        assert!(own.to_string().starts_with("ab5db8aa"), "{own}");
        let DefinitionDescriptorV1::HostProfile(own) = &catalog.definitions[&own] else {
            panic!("a host profile");
        };
        assert_eq!(own.abi_version, 1);
        assert_ne!(own.abi_hash, ABI_HASH, "this VM's ABI is another one");
        assert_ne!(own.metering, METERING, "and so is its schedule");
        // Every other root is founded, and its lineage begins, at the unchanged baseline.
        use crate::state::WorldReadOnly as _;
        let world = crate::state::World::new();
        let founded_here = world.view().runtime_selection().clone();
        assert_eq!(founded_here.id().unwrap(), catalog.baseline_id);
        assert!(!selected(&founded_here));
        let taira = founded(catalog).unwrap();
        assert!(selected(&taira));
        assert_ne!(taira.id().unwrap(), catalog.baseline_id);
    }

    #[test]
    fn the_retired_header_is_identified_exactly_and_never_in_a_program_of_this_release() {
        // The first 49 bytes of a contract Taira's original release stored.
        let mut retired = b"IVM\0\x01\x01\0\0".to_vec();
        retired.extend_from_slice(&1_000_000_u64.to_le_bytes());
        retired.push(1);
        retired.extend_from_slice(&ABI_HASH);
        assert_eq!(retired.len(), HEADER_SIZE);
        assert!(stamped_on(&retired));
        for len in 0..HEADER_SIZE {
            assert!(!stamped_on(&retired[..len]), "{len} bytes are no header");
        }
        // Every bit of the magic, the version and the hash is significant.
        for index in (0..4).chain(HEADER_ABI_VERSION_OFFSET..HEADER_SIZE) {
            for bit in 0..8 {
                let mut other = retired.clone();
                other[index] ^= 1 << bit;
                assert!(!stamped_on(&other), "byte {index} bit {bit}");
            }
        }
        // Both headers share the magic and the program version, so the ABI hash of this release's
        // programs decides: its first byte lies where the retired header has the version byte 1.
        for policy in [
            ivm::SyscallPolicy::AbiV1,
            ivm::SyscallPolicy::AbiV1RuntimeLifecycle,
        ] {
            let hash = ivm::syscalls::compute_abi_hash(policy);
            assert_ne!((hash[0], &hash[1..]), (1, &ABI_HASH[..31]));
            let mut own = ivm::ProgramMetadata::default().encode_for_policy(policy);
            assert_eq!(own[HEADER_ABI_VERSION_OFFSET..ivm::HEADER_SIZE], hash);
            own.extend_from_slice(&[0x61, 0xa7]);
            assert!(!stamped_on(&own));
        }
    }

    #[test]
    fn this_vm_knows_no_policy_for_the_retired_abi() {
        // Stored code admitted under the retired profile names its ABI hash in its header; with
        // no policy for it, nothing here can verify, prepare or execute that code.
        assert_eq!(ivm::syscalls::policy_for_abi_hash(&ABI_HASH), None);
        let world = crate::state::World::new();
        assert!(!crate::smartcontracts::ivm::known_selected_abi(
            &world.view(),
            &ABI_HASH
        ));
    }

    #[test]
    fn composing_as_on_taira_replaces_the_host_profile_alone() {
        let catalog = super::super::release_catalog().unwrap();
        let mut selection = catalog.baseline.clone();
        compose_as_on_taira(catalog, &mut selection).unwrap();
        assert!(selected(&selection));
        assert!(!selected(&catalog.baseline));
        assert_eq!(selection.active.len(), catalog.baseline.active.len());
        let mut published: BTreeMap<_, _> = catalog
            .baseline_definitions
            .iter()
            .map(|id| (*id, catalog.definitions[id].clone()))
            .collect();
        publish_as_on_taira(catalog, &mut published).unwrap();
        selection
            .check_closure(&published)
            .expect("the retired profile closes the founded selection");
        assert_eq!(
            super::super::attestation::active_host_profiles(&selection, &published),
            [ID]
        );
        let mut again = selection.clone();
        compose_as_on_taira(catalog, &mut again).unwrap();
        assert_eq!(again, selection, "a composed selection is unchanged");
    }
}
