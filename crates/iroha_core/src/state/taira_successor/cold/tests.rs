use super::*;

#[test]
fn taira_cold_bounds_and_refusals_never_echo_input() {
    let budget = AllocationBudget::new(1024);
    for bytes in [&b"{}"[..], &b"not JSON"[..], &[0xff][..]] {
        assert!(inspect_fields(bytes, &budget).is_err());
        assert_eq!(
            inspect(bytes, 2, [0; 32], &budget).unwrap_err().field(),
            "state"
        );
    }
    let diagnostic = ColdError::decode(StateRestoreError::Serialization(
        json::Error::InvalidField {
            field: "state.world.accounts.secret".into(),
            message: "private".into(),
        },
    ));
    assert_eq!(diagnostic.field(), "accounts");
    assert_eq!(diagnostic.code(), 201);
    assert_eq!(diagnostic.to_string(), "cold inspection 201 (accounts)");
}

#[test]
fn taira_cold_nested_transfer_errors_keep_only_the_public_category() {
    use crate::state::sccp_snapshot_state::SccpRestoreError;
    for (name, expected) in [
        ("state.sccp.sccp_outbound_messages", 282),
        ("sccp_outbound_by_nonce", 282),
        ("state.sccp.sccp_light_client_profiles", 289),
        ("state.sccp.sccp_outbound_messages.private", 204),
        ("state.service_state", 204),
        ("unknown.private", 204),
    ] {
        let fault = ColdError::phase(
            StateRestoreError::Sccp(SccpRestoreError::Json(json::Error::InvalidField {
                field: name.into(),
                message: "private".into(),
            })),
            270,
        );
        assert_eq!(fault.code(), expected);
        assert_eq!(fault.field(), "sccp");
        assert!(!fault.to_string().contains("private"));
    }
}

#[test]
fn taira_cold_derived_rejections_retain_only_the_check_and_phase() {
    let classify = |field: &str, fallback| {
        ColdError::phase(
            StateRestoreError::Serialization(json::Error::InvalidField {
                field: field.into(),
                message: "private".into(),
            }),
            fallback,
        )
    };
    for (path, code) in [
        ("state.lane_manifests", 253),
        ("world.numeric_ledgers", 254),
        ("state.world.validator_committee", 255),
        ("world.global_beacon", 256),
        ("uaid_accounts", 262),
        ("account_scope_directory", 263),
        ("asset_definition_domains", 266),
    ] {
        assert_eq!(classify(path, 270).code(), code);
    }
    for fallback in [270, 271] {
        let unknown = classify("state.world.unknown.private", fallback);
        assert_eq!(unknown.code(), fallback);
        assert_eq!(unknown.field(), "world");
        assert!(!unknown.to_string().contains("private"));
        assert_eq!(classify("world.accounts.private", fallback).code(), 201);
    }
    for (path, code) in [
        ("validation_fee_rewards.rights.blocks", 272),
        ("validation_fee_rewards.service_height.revert", 275),
        ("state.service_state", 278),
        ("sccp_committee_generations", 279),
        ("sccp_outbound_messages", 282),
        ("sccp_light_client_sets", 288),
    ] {
        let fault = classify(path, 270);
        assert_eq!(fault.code(), code);
        assert_eq!(fault.field(), if code >= 279 { "sccp" } else { "world" });
        assert!(!fault.to_string().contains("private"));
        assert_ne!(classify(path, 271).code(), code);
    }
    assert_eq!(classify("sccp_light_client_sets.private", 270).code(), 270);
}

#[test]
fn taira_cold_schema_has_exact_top_level_and_dynamic_omissions() {
    let (state, world) = schema();
    assert_eq!(&state[..3], &["chain_id", "network_id", "world"]);
    assert!(state.contains(&"native_execution_tip"));
    assert!(world.contains(&"account_controllers"));
    assert!(!world.contains(&"public_lane_stake_shares"));
    assert!(omitted("{}").is_err());
    let world = crate::state::World::default();
    let selection = json::to_json(&world.runtime_selection).unwrap();
    let absent = omitted(&selection).unwrap();
    assert!(absent.contains(&("replay_game_sessions", None)));
    assert!(omitted(&format!(" {selection}")).is_err());
}

#[test]
fn taira_cold_full_native_fixture_diagnoses_independent_fields_but_rejects_foreign_history() {
    use crate::{
        snapshot::CapturedStateSnapshot,
        state::World,
        sumeragi::test_chain::{CertifiedTestChain, TestChainConfig},
    };

    // This test waits for every restored generation to refund its original
    // pool. Other tests may pin the process-wide reclamation epoch throughout
    // that wait, so check the same deadline in a dedicated test process.
    if crate::unit_test_support::run_in_isolated_harness(
        "state::taira_successor::cold::tests::taira_cold_full_native_fixture_diagnoses_independent_fields_but_rejects_foreign_history",
    ) {
        return;
    }

    let mut world = World::new();
    crate::runtime::keyed_state::install_for_test(&mut world);
    let mut chain = CertifiedTestChain::start(TestChainConfig::new(world, 1_000)).unwrap();
    chain.commit(Vec::new());
    let captured = CapturedStateSnapshot::capture(chain.state()).unwrap();
    let source = captured.as_json();
    let budget = AllocationBudget::new(512 << 20);
    let errors = inspect_fields(source.as_bytes(), &budget).unwrap();
    assert_eq!(errors, []);
    let mut seat = SnapshotResourcePolicy::default();
    let counted = needs(source.as_bytes(), seat).unwrap();
    assert_eq!(counted.payload_bytes, source.len());
    assert!(counted.decode_items > 0 && counted.transient_bytes > source.len());
    // A seat whose own counts are too small still learns the value that it needs.
    seat.max_decode_items = NonZeroUsize::MIN;
    seat.max_transient_bytes = NonZeroUsize::MIN;
    assert_eq!(needs(source.as_bytes(), seat), Ok(counted));
    // Its limits for one string or for the depth are refusals.
    seat.max_decode_depth = NonZeroUsize::MIN;
    assert_eq!(needs(source.as_bytes(), seat).unwrap_err().code(), 207);
    assert_eq!(needs(b"{}", seat).unwrap_err().code(), 207);
    assert!(
        inspect_contract_fields(source.as_bytes(), &budget)
            .unwrap()
            .is_empty()
    );
    // Typed storage can decode the map but each domain must still check its
    // own bytes. Diagnostics never return a logical key or a row value.
    // The test chain already contains SNS policies. Insert the two earlier
    // keys in canonical order and retain every existing row.
    let original = r#""smart_contract_state":{"revert":{},"blocks":{"#;
    assert_eq!(source.matches(original).count(), 1);
    let additions = r#""asset_uid_policy_v1/hidden":[1],"multisig/proposal/hidden":[2]"#;
    let poisoned = source.replacen(original, &format!("{original}{additions},"), 1);
    let errors = inspect_contract_fields(poisoned.as_bytes(), &budget).unwrap();
    assert_eq!(
        errors.iter().map(ColdError::code).collect::<Vec<_>>(),
        [246, 248]
    );
    assert!(
        errors
            .iter()
            .all(|error| error.field() == "smart_contract_state")
    );
    assert!(inspect(poisoned.as_bytes(), 2, [7; 32], &budget).is_err());
    assert_eq!(
        inspect(source.as_bytes(), 2, [7; 32], &budget)
            .unwrap_err()
            .code(),
        217
    );
    let malformed = source
        .replacen(r#""accounts":{"#, r#""accounts":{"invalid":true,"#, 1)
        .replacen(r#""assets":{"#, r#""assets":{"invalid":true,"#, 1);
    let errors = inspect_fields(malformed.as_bytes(), &budget).unwrap();
    assert!(errors.iter().any(|e| e.field() == "accounts"));
    assert!(errors.iter().any(|e| e.field() == "assets"));
    let tiny = AllocationBudget::new(1);
    assert_eq!(
        inspect_fields(source.as_bytes(), &tiny).unwrap_err().code(),
        400
    );
    assert_eq!(tiny.reserved_bytes(), 0);
    // Restored storage generations release their original pool through epoch retirement.
    let deadline = std::time::Instant::now() + crate::unit_test_support::HANG_LIMIT;
    while budget.reserved_bytes() != 0 {
        assert!(
            std::time::Instant::now() < deadline,
            "cold readback retained {} bytes",
            budget.reserved_bytes()
        );
        crossbeam_epoch::pin().flush();
        std::thread::yield_now();
    }
}
