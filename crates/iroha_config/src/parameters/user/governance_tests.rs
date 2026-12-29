use super::*;

#[test]
fn debug_trace_pipeline_defaults_false() {
    let cfg = Governance::default();
    assert!(!cfg.debug_trace_pipeline);
    let parsed = cfg.parse();
    assert!(!parsed.debug_trace_pipeline);
}

#[test]
fn debug_trace_pipeline_roundtrips() {
    let mut cfg = Governance::default();
    cfg.debug_trace_pipeline = true;
    let parsed = cfg.parse();
    assert!(parsed.debug_trace_pipeline);
}

#[test]
fn jdg_signature_schemes_defaults_to_simple_threshold() {
    let cfg = Governance::default();
    let parsed = cfg.parse();
    assert!(
        parsed
            .jdg_signature_schemes
            .contains(&JdgSignatureScheme::SimpleThreshold)
    );
}

#[test]
fn jdg_signature_schemes_accepts_aliases() {
    let mut cfg = Governance::default();
    cfg.jdg_signature_schemes = vec!["simple".to_string(), "bls-aggregate".to_string()];
    let parsed = cfg.parse();
    assert!(
        parsed
            .jdg_signature_schemes
            .contains(&JdgSignatureScheme::SimpleThreshold)
    );
    assert!(
        parsed
            .jdg_signature_schemes
            .contains(&JdgSignatureScheme::BlsNormalAggregate)
    );
}
