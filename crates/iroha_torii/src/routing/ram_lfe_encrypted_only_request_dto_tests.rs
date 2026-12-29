use super::*;
#[test]
fn ram_lfe_execute_request_rejects_legacy_plaintext_fields() {
    let error = norito::json::from_str::<RamLfeExecuteRequestDto>(
        r#"{"encrypted_input":"ciphertext","input_hex":"74657374"}"#,
    )
    .unwrap_err();
    assert!(error.to_string().contains("input_hex"));
    let error = norito::json::from_str::<RamLfeExecuteRequestDto>(
        r#"{"encrypted_input":"ciphertext","plaintext":"test"}"#,
    )
    .unwrap_err();
    assert!(error.to_string().contains("plaintext"));
}
#[test]
fn ram_lfe_execute_request_rejects_missing_or_non_string_ciphertext() {
    let error = norito::json::from_str::<RamLfeExecuteRequestDto>(r#"{}"#).unwrap_err();
    assert!(error.to_string().contains("encrypted_input"));
    let error = norito::json::from_str::<RamLfeExecuteRequestDto>(r#"{"encrypted_input":123}"#)
        .unwrap_err();
    assert!(!error.to_string().is_empty());
    let error = norito::json::from_str::<RamLfeExecuteRequestDto>(r#"["ciphertext"]"#).unwrap_err();
    assert!(error.to_string().contains("object"));
}
#[test]
fn ram_lfe_execute_request_rejects_ciphertext_alias_fields() {
    let error =
        norito::json::from_str::<RamLfeExecuteRequestDto>(r#"{"encryptedInput":"ciphertext"}"#)
            .unwrap_err();
    assert!(error.to_string().contains("encryptedInput"));
    let error = norito::json::from_str::<RamLfeExecuteRequestDto>(
        r#"{"encrypted_input":"ciphertext","ciphertext":"legacy-alias"}"#,
    )
    .unwrap_err();
    assert!(error.to_string().contains("ciphertext"));
    let error = norito::json::from_str::<RamLfeExecuteRequestDto>(
        r#"{"encrypted_input":"ciphertext-a","encrypted_input":"ciphertext-b"}"#,
    )
    .unwrap_err();
    assert!(error.to_string().contains("encrypted_input"));
}
#[test]
fn identifier_resolve_request_rejects_legacy_plaintext_fields() {
    let error = norito::json::from_str::<IdentifierResolveRequestDto>(
        r#"{"policy_id":"policy","encrypted_input":"ciphertext","input_hex":"74657374"}"#,
    )
    .unwrap_err();
    assert!(error.to_string().contains("input_hex"));
    let error = norito::json::from_str::<IdentifierResolveRequestDto>(
        r#"{"policy_id":"policy","encrypted_input":"ciphertext","identifier":"alice"}"#,
    )
    .unwrap_err();
    assert!(error.to_string().contains("identifier"));
}
#[test]
fn identifier_resolve_request_requires_opening_and_encrypted_input() {
    let error = norito::json::from_str::<IdentifierResolveRequestDto>(
        r#"{"policy_id":"policy","encrypted_input":"ciphertext"}"#,
    )
    .unwrap_err();
    assert!(error.to_string().contains("output_opening"));
    let error = norito::json::from_str::<IdentifierResolveRequestDto>(r#"{"policy_id":"policy"}"#)
        .unwrap_err();
    assert!(error.to_string().contains("encrypted_input"));
    let error = norito::json::from_str::<IdentifierResolveRequestDto>(
        r#"{"encrypted_input":"ciphertext"}"#,
    )
    .unwrap_err();
    assert!(error.to_string().contains("policy_id"));
}
#[test]
fn identifier_resolve_request_rejects_malformed_encrypted_fields() {
    let error = norito::json::from_str::<IdentifierResolveRequestDto>(
        r#"{"policy_id":123,"encrypted_input":"ciphertext","output_opening":{}}"#,
    )
    .unwrap_err();
    assert!(!error.to_string().is_empty());
    let error = norito::json::from_str::<IdentifierResolveRequestDto>(
        r#"{"policy_id":"policy","encrypted_input":{"hex":"ciphertext"},"output_opening":{}}"#,
    )
    .unwrap_err();
    assert!(!error.to_string().is_empty());
    let error = norito::json::from_str::<IdentifierResolveRequestDto>(
            r#"{"policy_id":"policy-a","policy_id":"policy-b","encrypted_input":"ciphertext","output_opening":{}}"#,
        )
        .unwrap_err();
    assert!(error.to_string().contains("policy_id"));
    let error = norito::json::from_str::<IdentifierResolveRequestDto>(
            r#"{"policy_id":"policy","encrypted_input":"ciphertext-a","encrypted_input":"ciphertext-b","output_opening":{}}"#,
        )
        .unwrap_err();
    assert!(error.to_string().contains("encrypted_input"));
    let error = norito::json::from_str::<IdentifierResolveRequestDto>(
            r#"{"policy_id":"policy","encrypted_input":"ciphertext","output_opening":{},"output_opening":{}}"#,
        )
        .unwrap_err();
    assert!(error.to_string().contains("output_opening"));
    let error = norito::json::from_str::<IdentifierResolveRequestDto>(
            r#"{"policy_id":"policy","encrypted_input":"ciphertext","output_opening":{"payload":{"program_id":"p","program_id":"q"},"signature":"00"}}"#,
        )
        .unwrap_err();
    assert!(error.to_string().contains("program_id"));
    let error = norito::json::from_str::<IdentifierResolveRequestDto>(
            r#"{"policy_id":"policy","encrypted_input":"ciphertext","output_opening":"not-an-opening"}"#,
        )
        .unwrap_err();
    assert!(!error.to_string().is_empty());
}
