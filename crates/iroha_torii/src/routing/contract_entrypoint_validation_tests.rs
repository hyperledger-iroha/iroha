use super::*;
use iroha_data_model::smart_contract::manifest::{ContractManifest, EntrypointDescriptor};
use iroha_data_model::{ValidationFail, query::error::QueryExecutionFail};
fn manifest_with_entrypoints(entrypoints: Option<Vec<EntrypointDescriptor>>) -> ContractManifest {
    ContractManifest {
        seiyaku_name: None,
        code_hash: None,
        abi_hash: None,
        compiler_fingerprint: Some("torii-tests".to_owned()),
        features_bitmap: Some(0),
        access_set_hints: None,
        entrypoints,
        states: None,
        kotoba: None,
        error_codes: None,
        provenance: None,
    }
}
fn expect_conversion(err: Error) -> String {
    match err {
        Error::Query(ValidationFail::QueryFailed(QueryExecutionFail::Conversion(message))) => {
            message
        }
        other => panic!("expected conversion error, got {other:?}"),
    }
}
fn expect_app_validation(err: Error, expected_code: &str) -> String {
    match err {
        Error::AppQueryValidation { code, message } => {
            assert_eq!(code, expected_code);
            message
        }
        other => panic!("expected app validation error, got {other:?}"),
    }
}
fn expect_app_not_found(err: Error, expected_code: &str) -> String {
    match err {
        Error::AppNotFound { code, message } => {
            assert_eq!(code, expected_code);
            message
        }
        other => panic!("expected app not-found error, got {other:?}"),
    }
}
fn expect_app_conflict(err: Error, expected_code: &str) -> String {
    match err {
        Error::AppConflict { code, message } => {
            assert_eq!(code, expected_code);
            message
        }
        other => panic!("expected app conflict error, got {other:?}"),
    }
}
#[test]
fn ensure_public_contract_entrypoint_rejects_missing_manifest_entrypoints() {
    let manifest = manifest_with_entrypoints(None);
    let err = ensure_public_contract_entrypoint(&manifest, "main").unwrap_err();
    let message = expect_conversion(err);
    assert!(message.contains("does not advertise callable entrypoints"));
}
#[test]
fn ensure_public_contract_entrypoint_rejects_non_public_targets() {
    let manifest = manifest_with_entrypoints(Some(vec![EntrypointDescriptor {
        name: "boot".to_owned(),
        kind: manifest::EntryPointKind::Hajimari,
        params: Vec::new(),
        argument_schema: None,
        return_type: None,
        return_schema: None,
        permission: None,
        read_keys: Vec::new(),
        write_keys: Vec::new(),
        access_hints_complete: Some(true),
        access_hints_skipped: Vec::new(),
        triggers: Vec::new(),
    }]));
    let err = ensure_public_contract_entrypoint(&manifest, "boot").unwrap_err();
    let message = expect_conversion(err);
    assert!(message.contains("is not a kotoage by-call entrypoint"));
}
#[test]
fn callable_contract_entrypoints_include_runtime_authorized_lifecycle_kinds() {
    let descriptors = vec![
        EntrypointDescriptor {
            name: "hajimari".to_owned(),
            kind: manifest::EntryPointKind::Hajimari,
            params: Vec::new(),
            argument_schema: None,
            return_type: None,
            return_schema: None,
            permission: None,
            read_keys: Vec::new(),
            write_keys: Vec::new(),
            access_hints_complete: Some(true),
            access_hints_skipped: Vec::new(),
            triggers: Vec::new(),
        },
        EntrypointDescriptor {
            name: "kaizen".to_owned(),
            kind: manifest::EntryPointKind::Kaizen,
            params: Vec::new(),
            argument_schema: None,
            return_type: None,
            return_schema: None,
            permission: None,
            read_keys: Vec::new(),
            write_keys: Vec::new(),
            access_hints_complete: Some(true),
            access_hints_skipped: Vec::new(),
            triggers: Vec::new(),
        },
        EntrypointDescriptor {
            name: "inspect".to_owned(),
            kind: manifest::EntryPointKind::View,
            params: Vec::new(),
            argument_schema: None,
            return_type: None,
            return_schema: None,
            permission: None,
            read_keys: Vec::new(),
            write_keys: Vec::new(),
            access_hints_complete: Some(true),
            access_hints_skipped: Vec::new(),
            triggers: Vec::new(),
        },
    ];
    let manifest = manifest_with_entrypoints(Some(descriptors));
    assert_eq!(
        ensure_callable_contract_entrypoint(&manifest, "hajimari")
            .unwrap()
            .kind,
        manifest::EntryPointKind::Hajimari
    );
    assert_eq!(
        ensure_callable_contract_entrypoint(&manifest, "kaizen")
            .unwrap()
            .kind,
        manifest::EntryPointKind::Kaizen
    );
    assert_eq!(
        ensure_contract_call_entrypoint(
            &manifest,
            "hajimari",
            Some(manifest::EntryPointKind::Hajimari),
        )
        .unwrap()
        .kind,
        manifest::EntryPointKind::Hajimari,
    );
    let wrong_lifecycle_kind = ensure_contract_call_entrypoint(
        &manifest,
        "kaizen",
        Some(manifest::EntryPointKind::Hajimari),
    )
    .unwrap_err();
    assert!(expect_conversion(wrong_lifecycle_kind).contains("not a hajimari entrypoint"));
    let err = ensure_callable_contract_entrypoint(&manifest, "inspect").unwrap_err();
    assert!(expect_conversion(err).contains("read-only"));
}
#[test]
fn lifecycle_permissions_are_defined_by_the_runtime() {
    let mut descriptor = EntrypointDescriptor {
        name: "hajimari".to_owned(),
        kind: manifest::EntryPointKind::Hajimari,
        params: Vec::new(),
        argument_schema: None,
        return_type: None,
        return_schema: None,
        permission: Some("SourceCannotOverrideLifecycle".to_owned()),
        read_keys: Vec::new(),
        write_keys: Vec::new(),
        access_hints_complete: Some(true),
        access_hints_skipped: Vec::new(),
        triggers: Vec::new(),
    };
    assert_eq!(
        contract_call_runtime_permission(descriptor.kind, descriptor.permission.as_deref()),
        Some(iroha_data_model::smart_contract::CONTRACT_HAJIMARI_PERMISSION_NAME)
    );
    descriptor.kind = manifest::EntryPointKind::Kaizen;
    assert_eq!(
        contract_call_runtime_permission(descriptor.kind, descriptor.permission.as_deref()),
        Some(iroha_data_model::smart_contract::CONTRACT_KAIZEN_PERMISSION_NAME)
    );
}
