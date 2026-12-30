//! Cache lookups may use another profile's authenticated header to diagnose a
//! mismatch. Only the requested profile can supply a result.

use super::*;
use ivm::IvmProfileId;
use ivm_abi::error::VmTrap;

const INTERFACE: IvmProfileId = IvmProfileId::C10_ABI_V1;
const NAMED: IvmProfileId = IvmProfileId::C10_RUNTIME_LIFECYCLE;
const GAS: u64 = 10_000;
const HEAP: u64 = ivm::Memory::HEAP_MAX_SIZE;

fn abi(profile: IvmProfileId) -> [u8; 32] {
    profile.abi_hash()
}

fn is_mismatch(error: &ivm::VMError, requested: IvmProfileId, bound: IvmProfileId) -> bool {
    matches!(
        error,
        ivm::VMError::Trap(VmTrap::ArtifactAbiHashMismatch { expected, actual })
            if *expected == abi(requested) && *actual == abi(bound)
    )
}

#[test]
fn keys_of_one_code_hash_differ_by_host_profile() {
    let hash = Hash::new(b"one artifact");
    let interface = SummaryKey::for_profile(INTERFACE, hash);
    let named = SummaryKey::for_profile(NAMED, hash);
    assert_ne!(interface, named);
    assert_eq!(
        interface,
        SummaryKey::new(hash),
        "tests address interface keys"
    );
    assert_eq!(interface, SummaryKey::for_profile(INTERFACE, hash));
    let carrier = SummaryKey::for_profile(IvmProfileId::C10_GENERIC_CARRIER, hash);
    let pair = SummaryKey::for_profile(IvmProfileId::C10_AXT_PAIR, hash);
    let keys = [interface, named, carrier, pair];
    assert_eq!(SummaryKey::every_profile(hash).collect::<Vec<_>>(), keys);
    assert_eq!(
        named.other_profiles().collect::<Vec<_>>(),
        [interface, carrier, pair]
    );
    assert_eq!(
        interface.other_profiles().collect::<Vec<_>>(),
        [named, carrier, pair]
    );
    assert_eq!(
        carrier.other_profiles().collect::<Vec<_>>(),
        [interface, named, pair]
    );
    assert_eq!(
        pair.other_profiles().collect::<Vec<_>>(),
        [interface, named, carrier]
    );
    let runtimes = keys.map(|key| RuntimeKey::for_profile(key.profile, hash, 1, 2));
    assert_eq!(runtimes[0], RuntimeKey::new(hash, 1, 2));
    assert_eq!(runtimes.map(|key| key.summary_key()), keys);
    assert_eq!(std::collections::BTreeSet::from(runtimes).len(), keys.len());
    assert_eq!(
        generic_program_profile(),
        INTERFACE,
        "contract-less programs exist only under the interface profile"
    );
}

#[test]
fn a_prepared_contract_is_resident_and_served_only_under_its_own_profile() {
    let _retention = super::tests::default_retention();
    let bytes = super::tests::minimal_program();
    let hash = ivm::contract_code_hash(&bytes);
    let cache = PreparedContractCache::with_capacity(4);
    let prepared = cache
        .get_or_prepare_for_profile(hash, &bytes, INTERFACE)
        .expect("prepare under the interface profile");
    assert_eq!(prepared.profile_id(), INTERFACE);
    cache.with_store(|store| {
        assert_eq!(
            store.entries.keys().copied().collect::<Vec<_>>(),
            [SummaryKey::for_profile(INTERFACE, hash)]
        );
    });

    // A lookup under another profile finds nothing and is not counted as a hit.
    let before = cache.stats();
    assert!(cache.get_for_profile(hash, NAMED).is_none());
    assert_eq!(cache.stats(), before);

    // Refusal under another policy must agree with cold admission.
    let warm = cache
        .get_or_prepare_for_profile(hash, &bytes, NAMED)
        .expect_err("the resident object belongs to another profile");
    let cold = PreparedContractCache::with_capacity(4)
        .get_or_prepare_for_profile(hash, &bytes, NAMED)
        .expect_err("the header declares another profile");
    assert_eq!(format!("{warm:?}"), format!("{cold:?}"));
    cache.with_store(|store| {
        assert_eq!(store.entries.len(), 1, "a refusal publishes nothing");
        assert!(store.preparing.is_empty());
    });
    assert_eq!(cache.stats().preparations, 1);

    // The entry still serves exactly its own profile.
    let again = cache
        .get_for_profile(hash, INTERFACE)
        .expect("the interface entry is resident");
    assert_eq!(again.code_hash(), hash);
    assert_eq!(again.profile_id(), prepared.profile_id());
}

#[test]
fn an_entry_filed_under_a_foreign_profile_key_is_never_served() {
    let _retention = super::tests::default_retention();
    let bytes = super::tests::minimal_program();
    let hash = ivm::contract_code_hash(&bytes);
    let cache = PreparedContractCache::with_capacity(4);
    let prepared = cache
        .get_or_prepare_for_profile(hash, &bytes, INTERFACE)
        .expect("prepare under the interface profile");
    // Simulate a defect that files the interface object under the named profile's key.
    let forged = SummaryKey::for_profile(NAMED, hash);
    cache.with_store(|store| {
        store.entries.insert(forged, prepared.clone());
    });
    assert!(
        cache.get_for_profile(hash, NAMED).is_none(),
        "the object's own profile is checked against the key"
    );
    let refusal = cache
        .get_or_prepare_for_profile(hash, &bytes, NAMED)
        .expect_err("a forged residency is not a preparation");
    assert!(is_mismatch(&refusal, NAMED, INTERFACE), "{refusal:?}");
    assert!(cache.get_for_profile(hash, INTERFACE).is_some());
}

#[test]
fn summaries_analyses_and_runtimes_are_keyed_by_the_summary_profile() {
    let _retention = super::tests::default_retention();
    let bytes = super::tests::minimal_program();
    let hash = ivm::contract_code_hash(&bytes);
    let mut cache = IvmCache::with_capacity(4);
    let summary = cache
        .summarize_program_with_hash_for_profile(hash, &bytes, INTERFACE)
        .expect("summarize under the interface profile");
    assert_eq!(summary.prepared_contract().profile_id(), INTERFACE);
    assert_eq!(summary.abi_hash, Hash::prehashed(INTERFACE.abi_hash()));
    let interface = SummaryKey::for_profile(INTERFACE, hash);
    let named = SummaryKey::for_profile(NAMED, hash);
    cache.with_local(|local| {
        assert!(local.summaries.contains_key(&interface));
        assert!(!local.summaries.contains_key(&named));
    });

    // Mismatches fail identically for an authentic entry under another policy
    // and a summary accidentally filed under the requested key.
    assert!(
        cache
            .cached_program_summary_for_profile(hash, INTERFACE)
            .expect("own profile")
            .is_some()
    );
    let refusal = cache
        .cached_program_summary_for_profile(hash, NAMED)
        .expect_err("the resident summary declares another ABI hash");
    assert!(is_mismatch(&refusal, NAMED, INTERFACE), "{refusal:?}");
    cache.with_local(|local| {
        local.summaries.insert(named, summary.clone());
    });
    let refusal = cache
        .cached_program_summary_for_profile(hash, NAMED)
        .expect_err("a forged summary is not served");
    assert!(is_mismatch(&refusal, NAMED, INTERFACE), "{refusal:?}");
    cache.with_local(|local| {
        local.summaries.remove(&named);
    });

    cache
        .analyze_program(&summary, &bytes)
        .expect("analyze the prepared contract");
    cache.with_local(|local| {
        assert_eq!(
            local.analyses.keys().copied().collect::<Vec<_>>(),
            [interface]
        );
    });

    let stack = stack_limit_for_gas(GAS);
    drop(
        cache
            .checkout_runtime(&summary, &bytes, GAS, HEAP)
            .expect("check out a runtime"),
    );
    cache.with_local(|local| {
        let keys: Vec<_> = local.runtime_templates.keys().copied().collect();
        assert_eq!(
            keys,
            [RuntimeKey::for_profile(
                interface.profile,
                hash,
                stack,
                HEAP
            )]
        );
        assert!(
            !local
                .runtime_templates
                .contains_key(&RuntimeKey::for_profile(named.profile, hash, stack, HEAP))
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
                .all(|key| key.profile == interface.profile && key.summary_key() == interface)
        );
    });
}

#[test]
fn generic_programs_are_summarized_and_run_under_the_interface_profile() {
    let _retention = super::tests::default_retention();
    let program = super::tests::minimal_generic_program();
    let mut cache = IvmCache::with_capacity(4);
    let summary = cache
        .summarize_generic_program(&program)
        .expect("valid generic program");
    let interface = super::super::profile::ResolvedIvmProfile::interface_default();
    assert_eq!(summary.profile, interface.id());
    assert_eq!(summary.abi_hash, Hash::prehashed(interface.abi()));
    assert_eq!(
        summary.meta_hash,
        Hash::new(summary.metadata.encode_for_profile(interface.id())),
        "the metadata hash is that of the interface profile's header"
    );
    let key = SummaryKey::for_profile(interface.id(), summary.code_hash);
    cache.with_local(|local| {
        assert_eq!(
            local.generic_summaries.keys().copied().collect::<Vec<_>>(),
            [key]
        );
    });
    assert!(
        cache
            .cached_generic_program_summary(summary.code_hash)
            .is_some()
    );
    let lease = cache
        .checkout_generic_runtime(&summary, GAS, HEAP)
        .expect("check out a generic runtime");
    assert_eq!(lease.profile_id(), interface.id());
    drop(lease);
    // A named profile requires a self-describing contract: a generic program is refused.
    assert!(
        cache
            .summarize_executable_for_profile(&program, NAMED)
            .is_err()
    );
}
