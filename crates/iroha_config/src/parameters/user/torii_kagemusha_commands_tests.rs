use super::*;

fn sample() -> ToriiKagemushaCommands {
    let key_pair = KeyPair::from_seed(vec![0x41; 32], Algorithm::Ed25519);
    ToriiKagemushaCommands {
        enabled: true,
        private_key: Some(ExposedPrivateKey(key_pair.private_key().clone())),
        minimum_xor_balance: Quantity::from(25_u32),
        max_tx_value: defaults::torii::kagemusha_commands::max_tx_value(),
        operation_registry_max_entries:
            defaults::torii::kagemusha_commands::OPERATION_REGISTRY_MAX_ENTRIES,
        operation_registry_max_bytes:
            defaults::torii::kagemusha_commands::OPERATION_REGISTRY_MAX_BYTES,
    }
}

#[test]
fn parses_minimal_kagemusha_submission_authority() {
    let parsed = sample().parse().expect("enabled configuration");
    assert_eq!(
        parsed.operation_registry_max_entries.get(),
        defaults::torii::kagemusha_commands::OPERATION_REGISTRY_MAX_ENTRIES
    );
    assert_eq!(parsed.minimum_xor_balance, Quantity::from(25_u32));
    assert!(!parsed.max_tx_value.is_zero());
}

#[test]
fn rejects_zero_minimum_xor_balance() {
    let mut config = sample();
    config.minimum_xor_balance = Quantity::zero();
    assert!(std::panic::catch_unwind(|| config.parse()).is_err());
}

#[test]
fn rejects_zero_operation_registry_limits() {
    let mut config = sample();
    config.operation_registry_max_entries = 0;
    assert!(std::panic::catch_unwind(|| config.parse()).is_err());
}

#[test]
fn rejects_zero_maximum_transaction_value() {
    let mut config = sample();
    config.max_tx_value = Quantity::zero();
    assert!(std::panic::catch_unwind(|| config.parse()).is_err());
}
