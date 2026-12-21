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

    let mut world = World::new();
    crate::runtime::keyed_state::install_for_test(&mut world);
    let mut chain = CertifiedTestChain::start(TestChainConfig::new(world, 1_000)).unwrap();
    chain.commit(Vec::new());
    let captured = CapturedStateSnapshot::capture(chain.state()).unwrap();
    let source = captured.as_json();
    let budget = AllocationBudget::new(512 << 20);
    let errors = inspect_fields(source.as_bytes(), &budget).unwrap();
    assert_eq!(errors, []);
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
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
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
