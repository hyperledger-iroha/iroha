use super::*;
use crate::smartcontracts::ivm as gates;
use iroha_allocation::AllocationBudget;
use iroha_crypto::Hash;
use iroha_data_model::ValidationFail;

const LIFECYCLE: SyscallPolicy = SyscallPolicy::AbiV1RuntimeLifecycle;
/// The refusal every deployed validator reports today for a baseline artifact.
const DEPLOYED_REFUSAL: &str = "unsupported IVM program ABI version 0";

fn own_world() -> crate::state::World {
    crate::state::World::new()
}
fn retired_world() -> crate::state::World {
    let mut world = crate::state::World::new();
    retired_host_profile::found_as_on_taira_for_test(&mut world);
    world
}
fn restored_world() -> crate::state::World {
    let world = crate::state::World::new();
    retired_host_profile::restore_for_test(&world);
    world
}
fn lifecycle_world() -> crate::state::World {
    let world = crate::state::World::new();
    for module in [
        crate::runtime::catalog::additions::RUNTIME_LIFECYCLE.module,
        crate::runtime::catalog::additions::CONTRACT_LIFECYCLE.module,
    ] {
        crate::runtime::activate_additions_for_testing(&world, module)
            .expect("activate the lifecycle additions");
    }
    world
}

/// The smallest self-describing contract of `profile`.
pub(crate) fn contract(profile: IvmProfileId) -> Vec<u8> {
    let source = gates::cache::tests::minimal_program();
    let parsed = ivm::ProgramMetadata::parse(&source).expect("minimal contract");
    let mut interface = parsed.contract_interface.expect("contract interface");
    interface.abi_hash = profile.abi_hash();
    let mut metadata = parsed.metadata;
    let mut code = source[parsed.code_offset..].to_vec();
    if profile.engine() == IvmEngine::Baseline {
        // The baseline requires a cycle bound of every program and has its own instruction encodings.
        metadata.max_cycles = 1_000;
        code.clear();
        use ivm_abi::baseline::{
            encoding::wide,
            instruction::wide::{arithmetic::ADDI, control::JALR, memory::STORE64},
        };
        for word in [
            wide::encode_store(STORE64, 12, 0, 0),
            wide::encode_ri(ADDI, 10, 12, 0),
            wide::encode_ri(ADDI, 11, 0, 1),
            wide::encode_ri(JALR, 0, 1, 0),
        ] {
            code.extend_from_slice(&word.to_le_bytes());
        }
    }
    let mut artifact = metadata.encode_for_profile(profile, 0);
    artifact.extend(interface.encode_section());
    artifact.extend(code);
    artifact
}
fn budget() -> AllocationBudget {
    AllocationBudget::new(64 * 1024 * 1024)
}

#[test]
fn the_baseline_engine_is_exactly_tairas_original_definition() {
    let descriptor = iroha_data_model::runtime::definition::HostProfileDescriptorV1 {
        abi_version: 1,
        abi_hash: IvmProfileId::BASELINE_ABI_V1.abi_hash(),
        metering: ivm::gas::schedule_hash_for(IvmEngine::Baseline).into(),
    };
    assert_eq!(
        DefinitionDescriptorV1::HostProfile(descriptor),
        retired_host_profile::descriptor(),
        "ABI and metering schedule of the restored engine"
    );
    assert_eq!(
        DefinitionDescriptorV1::HostProfile(descriptor)
            .id()
            .unwrap(),
        retired_host_profile::ID
    );
    // The interface stays this release's own profile.
    let interface = ResolvedIvmProfile::interface_default();
    assert_eq!(interface.id(), IvmProfileId::C10_ABI_V1);
    assert!(interface.is_implicit());
    assert!(!ResolvedIvmProfile::of_id(IvmProfileId::BASELINE_ABI_V1).is_implicit());
    assert!(!ResolvedIvmProfile::of_policy(LIFECYCLE).is_implicit());
}

#[test]
fn each_selection_selects_exactly_its_profiles() {
    let c10 = IvmProfileId::C10_ABI_V1;
    let baseline = IvmProfileId::BASELINE_ABI_V1;
    let lifecycle = IvmProfileId::C10_RUNTIME_LIFECYCLE;
    for (name, world, expected) in [
        ("own profile alone", own_world(), [true, false, false]),
        ("original profile alone", retired_world(), [false; 3]),
        ("both", restored_world(), [true, true, false]),
        ("own and lifecycle", lifecycle_world(), [true, false, true]),
    ] {
        let view = world.view();
        for (id, expected) in [c10, baseline, lifecycle].into_iter().zip(expected) {
            let profile = ResolvedIvmProfile::of_id(id);
            assert_eq!(is_selected(&view, profile), expected, "{name}: {id:?}");
            assert_eq!(resolve_selected(&view, id).is_some(), expected, "{name}");
            assert_eq!(
                resolve_abi_hash(&view, &id.abi_hash()),
                expected.then_some(profile),
                "{name}: {id:?}"
            );
            assert_eq!(gates::known_selected_abi(&view, &id.abi_hash()), expected);
            assert_eq!(
                gates::host_profile::ensure_at_height(&view, id, 5).is_ok(),
                expected,
                "{name}: {id:?} at invocation"
            );
            let bytes = contract(id);
            assert_eq!(
                resolve_artifact(&view, &bytes),
                if expected {
                    profile
                } else {
                    ResolvedIvmProfile::interface_default()
                },
                "{name}: {id:?}"
            );
            assert_eq!(
                gates::verify_contract_in_world(&view, &bytes, &budget()).is_ok(),
                expected,
                "{name}: {id:?} admission"
            );
        }
        assert_eq!(resolve_abi_hash(&view, &[0; 32]), None);
    }
}

/// Replay safety: in the two states Taira has been in, a baseline artifact is refused with the
/// value the deployed release certified, whatever this release can now execute.
#[test]
fn outside_the_restoration_a_baseline_artifact_keeps_its_deployed_refusal() {
    let bytes = contract(IvmProfileId::BASELINE_ABI_V1);
    let hash = ivm::contract_code_hash(&bytes);
    let own = own_world();
    let refused = gates::verify_contract_in_world(&own.view(), &bytes, &budget())
        .err()
        .expect("refused");
    assert!(refused.to_string().contains(DEPLOYED_REFUSAL), "{refused}");
    assert!(matches!(
        gates::cache::PreparedContractCache::with_capacity(4).get_or_prepare_in_world(
            &own.view(),
            hash,
            &bytes
        ),
        Err(ivm::VMError::UnsupportedProgramAbiVersion { version: 0 })
    ));
    let retired = retired_world();
    let refused = gates::verify_contract_in_world(&retired.view(), &bytes, &budget())
        .err()
        .expect("refused");
    assert!(
        refused.to_string().contains(retired_host_profile::REFUSAL),
        "{refused}"
    );
    assert_eq!(
        gates::ensure_executable_host_profile(&retired.view()),
        Err(ValidationFail::NotPermitted(
            retired_host_profile::REFUSAL.into()
        ))
    );
}

#[test]
fn removing_or_disabling_either_half_ends_the_restoration() {
    use iroha_data_model::runtime::definition::{RestrictionEntryV1, RestrictionV1};
    let baseline = IvmProfileId::BASELINE_ABI_V1;
    let own = retired_host_profile::executable(crate::runtime::release_catalog().unwrap()).unwrap();
    for removed in [retired_host_profile::ID, own] {
        let world = restored_world();
        let mut block = world.block();
        block
            .runtime_selection
            .get_mut()
            .active
            .retain(|id| *id != removed);
        assert!(!gates::baseline_host_profile_restored(&block));
        assert_eq!(resolve_selected(&block, baseline), None);
        assert!(gates::host_profile::ensure_at_height(&block, baseline, 5).is_err());
    }
    // An effective restriction refuses the invocation while the definition stays selected.
    let world = restored_world();
    let mut block = world.block();
    block
        .runtime_selection
        .get_mut()
        .restrictions
        .push(RestrictionEntryV1 {
            definition: retired_host_profile::ID,
            restriction: RestrictionV1::Disabled(5),
        });
    assert!(gates::host_profile::ensure_at_height(&block, baseline, 4).is_ok());
    assert!(matches!(
        gates::host_profile::ensure_at_height(&block, baseline, 5),
        Err(ValidationFail::InstructionFailed(_))
    ));
    assert!(
        gates::host_profile::ensure_at_height(&block, IvmProfileId::C10_ABI_V1, 5).is_ok(),
        "this release's own profile is not affected"
    );
}

/// A node that prepared a baseline contract while it was selected answers exactly as a node that
/// never did, in every state.
#[test]
fn cache_warmth_never_changes_a_baseline_result() {
    let _retention = gates::cache::tests::default_retention();
    let bytes = contract(IvmProfileId::BASELINE_ABI_V1);
    let hash = ivm::contract_code_hash(&bytes);
    let warm = gates::cache::PreparedContractCache::with_capacity(4);
    let restored = restored_world();
    assert!(warm.get_in_world(&restored.view(), hash).unwrap().is_none());
    let prepared = warm
        .get_or_prepare_in_world(&restored.view(), hash, &bytes)
        .expect("the restored baseline prepares its contract");
    assert_eq!(prepared.profile_id(), IvmProfileId::BASELINE_ABI_V1);
    assert!(warm.get_in_world(&restored.view(), hash).unwrap().is_some());
    for world in [own_world(), retired_world(), lifecycle_world()] {
        let view = world.view();
        assert!(warm.get_in_world(&view, hash).unwrap().is_none());
        let cold = gates::cache::PreparedContractCache::with_capacity(4);
        assert_eq!(
            format!(
                "{:?}",
                warm.get_or_prepare_in_world(&view, hash, &bytes).err()
            ),
            format!(
                "{:?}",
                cold.get_or_prepare_in_world(&view, hash, &bytes).err()
            )
        );
        assert!(
            cold.get_or_prepare_in_world(&view, hash, &bytes).is_err(),
            "no other selection prepares it"
        );
    }
}

#[test]
fn malformed_and_foreign_headers_are_refused_under_the_restoration() {
    let world = restored_world();
    let view = world.view();
    let interface = ResolvedIvmProfile::interface_default();
    let layout = IvmEngine::Baseline.header_layout();
    let good = contract(IvmProfileId::BASELINE_ABI_V1);
    let mut wrong_hash = good.clone();
    wrong_hash[layout.abi_hash_offset] ^= 1;
    let mut wrong_magic = good.clone();
    wrong_magic[0] ^= 1;
    let mut wrong_version = good.clone();
    wrong_version[layout.abi_version_offset] = 2;
    let mut no_cycles = good.clone();
    no_cycles[layout.budget_offset..layout.budget_offset + 8].fill(0);
    let mut swapped = contract(IvmProfileId::C10_ABI_V1);
    let c10 = IvmEngine::C10.header_layout();
    swapped[c10.abi_hash_offset..c10.size]
        .copy_from_slice(&IvmProfileId::BASELINE_ABI_V1.abi_hash());
    for (name, bytes, resolved) in [
        ("unknown hash", wrong_hash, interface),
        (
            "one byte short",
            good[..layout.size - 1].to_vec(),
            interface,
        ),
        ("empty", Vec::new(), interface),
        ("baseline hash in the C10 layout", swapped, interface),
    ] {
        assert_eq!(resolve_artifact(&view, &bytes), resolved, "{name}");
        assert!(
            gates::verify_contract_in_world(&view, &bytes, &budget()).is_err(),
            "{name}"
        );
    }
    // These name the baseline and are refused by its own parser or Core's cycle policy; none is
    // retried as C10.
    for (name, bytes) in [("magic", wrong_magic), ("ABI version", wrong_version)] {
        assert_eq!(
            resolve_artifact(&view, &bytes).engine(),
            IvmEngine::Baseline
        );
        assert!(
            gates::verify_contract_in_world(&view, &bytes, &budget()).is_err(),
            "{name}"
        );
    }
    let refused = gates::verify_contract_in_world(&view, &no_cycles, &budget()).and_then(|ok| {
        gates::validate_cycle_ceiling_for(
            ok.profile.engine(),
            &ok.metadata,
            std::num::NonZeroU64::MAX,
        )
        .map_err(|error| ivm::ContractArtifactError::invalid(error.to_string()))
    });
    assert!(refused.is_err(), "a baseline program declares its cycles");
}

/// The four deployed Digital Shekel policy contracts, byte for byte as signed and stored on chain.
///
/// They are not part of this repository. Set `TAIRA_BOI_ARTIFACTS` to the directory holding
/// `court-mandate.to`, `uid-policy.to`, `fi-liquidity-hapoalim.to` and `fi-liquidity-leumi.to`.
#[test]
#[ignore = "needs TAIRA_BOI_ARTIFACTS, the retained on-chain artifacts"]
fn the_retained_boi_contracts_verify_only_under_the_restoration() {
    let directory = std::path::PathBuf::from(
        std::env::var_os("TAIRA_BOI_ARTIFACTS").expect("TAIRA_BOI_ARTIFACTS names a directory"),
    );
    // Taira's address prefix: the artifacts embed account literals of that network.
    let _discriminant = iroha_data_model::account::address::ChainDiscriminantGuard::enter(369);
    for name in [
        "court-mandate",
        "uid-policy",
        "fi-liquidity-hapoalim",
        "fi-liquidity-leumi",
    ] {
        let bytes = std::fs::read(directory.join(format!("{name}.to"))).expect(name);
        let restored = restored_world();
        let verified = gates::verify_contract_in_world(&restored.view(), &bytes, &budget())
            .unwrap_or_else(|error| panic!("{name}: {error}"));
        assert_eq!(verified.profile, IvmProfileId::BASELINE_ABI_V1, "{name}");
        assert_eq!(
            verified.manifest.abi_hash,
            Some(Hash::prehashed(retired_host_profile::ABI_HASH)),
            "{name}"
        );
        gates::validate_cycle_ceiling_for(
            IvmEngine::Baseline,
            &verified.metadata,
            iroha_config::parameters::defaults::pipeline::IVM_MAX_CYCLES_UPPER_BOUND,
        )
        .unwrap_or_else(|error| panic!("{name}: {error}"));
        let refused = gates::verify_contract_in_world(&own_world().view(), &bytes, &budget())
            .err()
            .expect(name);
        assert!(
            refused.to_string().contains(DEPLOYED_REFUSAL),
            "{name}: {refused}"
        );
    }
}
