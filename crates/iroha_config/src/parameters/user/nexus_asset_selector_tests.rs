use super::*;

fn checked_nexus_contract_ed25519_key_fixture() -> KeyPair {
    KeyPair::try_random_with_algorithm(Algorithm::Ed25519)
        .expect("generate checked Nexus contract Ed25519 account key fixture")
}

#[test]
fn nexus_contract_fixture_uses_checked_ed25519_key_generation() {
    let key_pair = checked_nexus_contract_ed25519_key_fixture();
    let algorithm = key_pair
        .public_key()
        .try_algorithm()
        .expect("Nexus contract fixture account key advertises a valid algorithm");

    assert_eq!(algorithm, Algorithm::Ed25519);
}

#[test]
fn nexus_staking_parse_accepts_asset_alias_selector() {
    let cfg = NexusStaking {
        stake_asset_id: "xor#universal".to_owned(),
        ..NexusStaking::default()
    };

    let mut emitter = Emitter::new();
    let parsed = cfg
        .parse(&mut emitter)
        .expect("staking config should parse");

    assert_eq!(parsed.stake_asset_id, "xor#universal");
    assert!(emitter.into_result().is_ok());
}

#[test]
fn nexus_fees_parse_rejects_invalid_asset_selector() {
    let cfg = NexusFees {
        fee_asset_id: "invalid selector".to_owned(),
        ..NexusFees::default()
    };

    let mut emitter = Emitter::new();
    assert!(cfg.parse(&mut emitter).is_none());
    assert!(emitter.into_result().is_err());
}

#[test]
fn nexus_fees_parse_accepts_xor_alias_selector() {
    let cfg = NexusFees {
        fee_asset_id: "xor#universal".to_owned(),
        ..NexusFees::default()
    };

    let mut emitter = Emitter::new();
    let parsed = cfg.parse(&mut emitter).expect("fees config should parse");

    assert_eq!(parsed.fee_asset_id, "xor#universal");
    assert!(emitter.into_result().is_ok());
}

#[test]
fn nexus_fees_parse_uses_typed_sponsor_vault_custody_account() {
    let cfg = NexusFees::default();
    let mut emitter = Emitter::new();
    let parsed = cfg.parse(&mut emitter).expect("fees config should parse");

    assert_eq!(
        parsed.sponsor_vault_custody_account_id,
        defaults::nexus::fees::sponsor_vault_custody_account_id()
    );
    assert!(emitter.into_result().is_ok());
}

#[test]
fn nexus_fees_parse_rejects_invalid_sponsor_vault_custody_account() {
    let result = std::panic::catch_unwind(|| {
        let cfg = NexusFees {
            sponsor_vault_custody_account_id: "not-an-account".to_owned(),
            ..NexusFees::default()
        };
        let mut emitter = Emitter::new();
        let _ = cfg.parse(&mut emitter);
    });

    assert!(result.is_err());
}

#[test]
fn nexus_fees_parse_rejects_non_xor_asset_selector() {
    let cfg = NexusFees {
        fee_asset_id: "pkr#paynet".to_owned(),
        ..NexusFees::default()
    };

    let mut emitter = Emitter::new();
    assert!(cfg.parse(&mut emitter).is_none());
    assert!(emitter.into_result().is_err());
}

#[test]
fn nexus_fees_use_nominal_non_negative_quantities() {
    let cfg = NexusFees::default();
    for value in [
        &cfg.base_fee,
        &cfg.per_byte_fee,
        &cfg.per_instruction_fee,
        &cfg.per_gas_unit_fee,
    ] {
        value
            .as_numeric()
            .validate_decimal()
            .expect("fee quantity is canonical");
    }
    assert!(
        Quantity::try_from_numeric(iroha_primitives::numeric::Numeric::new(-1_i32, 0)).is_err()
    );
}
