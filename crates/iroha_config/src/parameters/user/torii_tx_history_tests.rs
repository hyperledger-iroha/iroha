use super::*;

#[test]
fn torii_tx_history_parse_accepts_asset_alias_selector() {
    let parsed = ToriiTxHistory {
        mandatory_aliases_path: None,
        allowed_asset_definition_id: Some("xor#universal".to_owned()),
        jwt: None,
    }
    .parse();

    assert_eq!(
        parsed.allowed_asset_definition_id.as_deref(),
        Some("xor#universal")
    );
}

#[test]
fn torii_tx_history_parse_rejects_invalid_asset_selector() {
    let panic = std::panic::catch_unwind(|| {
        ToriiTxHistory {
            mandatory_aliases_path: None,
            allowed_asset_definition_id: Some("not a selector".to_owned()),
            jwt: None,
        }
        .parse();
    });

    assert!(panic.is_err(), "expected invalid selector to panic");
}
