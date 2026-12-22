//! Cache identities bind the profile that prepared an object: no key, lookup or eviction of one
//! profile reaches the object of another, whatever the code hash.

use super::*;
use ivm::{IvmEngine, IvmProfileId};

const INTERFACE: IvmProfileId = IvmProfileId::C10_ABI_V1;
const LIFECYCLE: IvmProfileId = IvmProfileId::C10_RUNTIME_LIFECYCLE;
const BASELINE: IvmProfileId = IvmProfileId::BASELINE_ABI_V1;
const GAS: u64 = 10_000;
const HEAP: u64 = ivm::Memory::HEAP_MAX_SIZE;

fn is_mismatch(error: &ivm::VMError, requested: IvmProfileId, bound: IvmProfileId) -> bool {
    matches!(
        error,
        ivm::VMError::ArtifactAbiHashMismatch { expected, actual }
            if *expected == requested.abi_hash() && *actual == bound.abi_hash()
    )
}

#[test]
fn keys_of_one_code_hash_differ_by_profile_and_engine_scope() {
    let hash = Hash::new(b"one artifact");
    let [interface, lifecycle, baseline] =
        [INTERFACE, LIFECYCLE, BASELINE].map(|profile| SummaryKey::for_profile(profile, hash));
    assert_eq!(interface, SummaryKey::new(hash), "tests address C10 keys");
    assert_ne!(interface, lifecycle);
    assert_ne!(interface, baseline);
    assert_ne!(lifecycle, baseline);
    let every: Vec<_> = SummaryKey::every_profile(hash).collect();
    assert_eq!(every.len(), 3);
    for key in [interface, lifecycle, baseline] {
        assert!(every.contains(&key));
    }
    // A mismatch is reported between the named policies of one engine alone. The baseline has one
    // profile, so its entries never answer for C10's, nor C10's for it.
    assert_eq!(
        interface.same_engine_foreign().collect::<Vec<_>>(),
        [lifecycle]
    );
    assert_eq!(
        lifecycle.same_engine_foreign().collect::<Vec<_>>(),
        [interface]
    );
    assert_eq!(baseline.same_engine_foreign().count(), 0);

    let runtime = RuntimeKey::for_profile(INTERFACE, hash, 1, 2);
    assert_eq!(runtime, RuntimeKey::new(hash, 1, 2));
    assert_eq!(runtime.summary_key(), interface);
    for (profile, key) in [(LIFECYCLE, lifecycle), (BASELINE, baseline)] {
        let other = RuntimeKey::for_profile(profile, hash, 1, 2);
        assert_ne!(runtime, other);
        assert_eq!(other.summary_key(), key);
    }
    assert_eq!(
        generic_program_profile(),
        INTERFACE,
        "contract-less programs exist only under the interface profile"
    );
}

#[test]
fn a_prepared_contract_is_resident_and_served_only_under_its_own_profile() {
    let _retention = super::tests::default_retention();
    for (own, foreign) in [(INTERFACE, BASELINE), (BASELINE, INTERFACE)] {
        let bytes = crate::smartcontracts::ivm::profile::tests::contract(own);
        let hash = ivm::contract_code_hash(&bytes);
        let cache = PreparedContractCache::with_capacity(4);
        let prepared = cache
            .get_or_prepare_for_profile(hash, &bytes, own)
            .expect("prepare under its own profile");
        assert_eq!(prepared.profile_id(), own);
        cache.with_store(|store| {
            assert_eq!(
                store.entries.keys().copied().collect::<Vec<_>>(),
                [SummaryKey::for_profile(own, hash)]
            );
        });

        // A lookup under the other engine finds nothing and is not counted as a hit.
        let before = cache.stats();
        assert!(cache.get_for_profile(hash, foreign).is_none());
        assert_eq!(cache.stats(), before);

        // The other engine's header check refuses the bytes, warm as cold.
        let warm = cache
            .get_or_prepare_for_profile(hash, &bytes, foreign)
            .expect_err("the resident object belongs to another profile");
        let cold = PreparedContractCache::with_capacity(4)
            .get_or_prepare_for_profile(hash, &bytes, foreign)
            .expect_err("the header declares another profile");
        assert_eq!(format!("{warm:?}"), format!("{cold:?}"));
        cache.with_store(|store| {
            assert_eq!(store.entries.len(), 1, "a refusal publishes nothing");
            assert!(store.preparing.is_empty());
        });
        assert_eq!(cache.stats().preparations, 1);

        // The entry still serves exactly its own profile.
        let again = cache
            .get_for_profile(hash, own)
            .expect("the entry is resident");
        assert_eq!(again.code_hash(), hash);
        assert_eq!(again.profile_id(), own);
    }
}

#[test]
fn an_entry_filed_under_a_foreign_profile_key_is_never_served() {
    let _retention = super::tests::default_retention();
    let bytes = super::tests::minimal_program();
    let hash = ivm::contract_code_hash(&bytes);
    for foreign in [LIFECYCLE, BASELINE] {
        let cache = PreparedContractCache::with_capacity(4);
        let prepared = cache
            .get_or_prepare_for_profile(hash, &bytes, INTERFACE)
            .expect("prepare under the interface profile");
        // Simulate a defect that files the C10 object under another profile's key.
        cache.with_store(|store| {
            store
                .entries
                .insert(SummaryKey::for_profile(foreign, hash), prepared.clone());
        });
        assert!(
            cache.get_for_profile(hash, foreign).is_none(),
            "the object's own profile is checked against the key"
        );
        let refusal = cache
            .get_or_prepare_for_profile(hash, &bytes, foreign)
            .expect_err("a forged residency is not a preparation");
        assert!(is_mismatch(&refusal, foreign, INTERFACE), "{refusal:?}");
        assert!(cache.get_for_profile(hash, INTERFACE).is_some());
    }
}

#[test]
fn summaries_and_runtimes_are_keyed_by_the_summary_profile() {
    let _retention = super::tests::default_retention();
    for (own, foreign) in [(INTERFACE, BASELINE), (BASELINE, INTERFACE)] {
        let bytes = crate::smartcontracts::ivm::profile::tests::contract(own);
        let hash = ivm::contract_code_hash(&bytes);
        let mut cache = IvmCache::with_capacity(4);
        let summary = cache
            .summarize_program_with_hash_for_profile(hash, &bytes, own)
            .expect("summarize under its own profile");
        assert_eq!(summary.profile().id(), own);
        assert_eq!(summary.prepared_contract().profile_id(), own);
        let own_key = SummaryKey::for_profile(own, hash);
        let foreign_key = SummaryKey::for_profile(foreign, hash);
        cache.with_local(|local| {
            assert!(local.summaries.contains_key(&own_key));
            assert!(!local.summaries.contains_key(&foreign_key));
        });
        assert!(
            cache
                .cached_program_summary_for_profile(hash, own)
                .expect("own profile")
                .is_some()
        );
        assert!(
            cache
                .cached_program_summary_for_profile(hash, foreign)
                .expect("another engine's summary is not consulted")
                .is_none()
        );
        // A summary filed under a foreign key is refused by its own profile.
        cache.with_local(|local| {
            local.summaries.insert(foreign_key, summary.clone());
        });
        let refusal = cache
            .cached_program_summary_for_profile(hash, foreign)
            .expect_err("a forged summary is not served");
        assert!(is_mismatch(&refusal, foreign, own), "{refusal:?}");
        cache.with_local(|local| {
            local.summaries.remove(&foreign_key);
        });

        let stack = stack_limit_for_gas(GAS);
        drop(
            cache
                .checkout_runtime(&summary, &bytes, GAS, HEAP)
                .expect("check out a runtime"),
        );
        cache.with_local(|local| {
            assert_eq!(
                local.runtime_templates.keys().copied().collect::<Vec<_>>(),
                [RuntimeKey::for_profile(own, hash, stack, HEAP)]
            );
        });
        drop(
            summary
                .checkout_runtime(GAS, HEAP)
                .expect("check out a nested runtime"),
        );
        cache.prepared_contract_cache().with_store(|store| {
            assert!(
                store
                    .nested_runtimes
                    .keys()
                    .all(|key| key.summary_key() == own_key)
            );
        });
    }
}

#[test]
fn generic_programs_are_summarized_and_run_under_the_interface_profile() {
    let _retention = super::tests::default_retention();
    let program = super::tests::minimal_generic_program();
    let mut cache = IvmCache::with_capacity(4);
    let summary = cache
        .summarize_generic_program(&program)
        .expect("valid generic program");
    assert_eq!(summary.profile().id(), INTERFACE);
    assert_eq!(summary.abi_hash, Hash::prehashed(INTERFACE.abi_hash()));
    let key = SummaryKey::for_profile(INTERFACE, summary.code_hash);
    cache.with_local(|local| {
        assert_eq!(
            local.generic_summaries.keys().copied().collect::<Vec<_>>(),
            [key]
        );
    });
    let lease = cache
        .checkout_generic_runtime(&summary, GAS, HEAP)
        .expect("check out a generic runtime");
    assert_eq!(lease.engine(), IvmEngine::C10);
    drop(lease);
    // Every other profile requires a self-describing contract.
    for profile in [LIFECYCLE, BASELINE] {
        assert!(
            cache
                .summarize_executable_for_profile(&program, profile)
                .is_err()
        );
    }
    // A generic program in the baseline layout has no profile here at all.
    let mut generic = ivm::ProgramMetadata {
        max_cycles: 1_000,
        ..ivm::ProgramMetadata::default()
    }
    .encode_for_profile(BASELINE, 0);
    generic.extend_from_slice(&ivm_abi::baseline::encoding::encode_halt().to_le_bytes());
    for profile in [INTERFACE, LIFECYCLE, BASELINE] {
        assert!(
            cache
                .summarize_executable_for_profile(&generic, profile)
                .is_err()
        );
    }
}
