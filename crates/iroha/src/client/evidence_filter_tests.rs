//! Tests for the `client` module's evidence filter tests surface.

use super::*;

#[test]
fn evidence_filter_apply_sets_expected_params() {
    let filter = SumeragiEvidenceListFilter {
        limit: Some(25),
        offset: Some(10),
        kind: Some("InvalidQc"),
    };
    let params = filter.param_entries();
    assert_eq!(
        params,
        vec![
            ("limit", "25".to_string()),
            ("offset", "10".to_string()),
            ("kind", "InvalidQc".to_string())
        ]
    );
}

#[test]
fn evidence_filter_apply_no_params() {
    let filter = SumeragiEvidenceListFilter::default();
    let params = filter.param_entries();
    assert!(params.is_empty());
}

#[test]
fn evidence_filter_param_entries_preserve_adversarial_kind_literal() {
    let injected_kind = "InvalidQc&limit=999&offset=999";
    let filter = SumeragiEvidenceListFilter {
        limit: Some(1),
        offset: Some(0),
        kind: Some(injected_kind),
    };

    assert_eq!(
        filter.param_entries(),
        vec![
            ("limit", "1".to_string()),
            ("offset", "0".to_string()),
            ("kind", injected_kind.to_string())
        ]
    );
}

#[test]
fn evidence_filter_param_entries_preserve_control_characters_and_equals() {
    let injected_kind = "InvalidQc=1%0a\r\nX-Iroha-Injected: yes";
    let filter = SumeragiEvidenceListFilter {
        limit: Some(u32::MAX),
        offset: Some(u32::MAX - 1),
        kind: Some(injected_kind),
    };

    assert_eq!(
        filter.param_entries(),
        vec![
            ("limit", u32::MAX.to_string()),
            ("offset", (u32::MAX - 1).to_string()),
            ("kind", injected_kind.to_string())
        ]
    );
}

#[test]
fn evidence_filter_param_entries_preserve_zero_values_and_blank_kind() {
    let filter = SumeragiEvidenceListFilter {
        limit: Some(0),
        offset: Some(0),
        kind: Some(""),
    };

    assert_eq!(
        filter.param_entries(),
        vec![
            ("limit", "0".to_string()),
            ("offset", "0".to_string()),
            ("kind", String::new())
        ]
    );
}
