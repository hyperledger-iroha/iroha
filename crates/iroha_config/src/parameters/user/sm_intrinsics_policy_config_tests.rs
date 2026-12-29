use std::str::FromStr;

use super::SmIntrinsicsPolicyConfig;

#[test]
fn parses_force_disable_and_enable() {
    assert!(matches!(
        SmIntrinsicsPolicyConfig::from_str("force-disable"),
        Ok(SmIntrinsicsPolicyConfig::ForceDisable)
    ));
    assert!(matches!(
        SmIntrinsicsPolicyConfig::from_str("force-enable"),
        Ok(SmIntrinsicsPolicyConfig::ForceEnable)
    ));
}

#[test]
fn rejects_unknown_policy() {
    assert!(SmIntrinsicsPolicyConfig::from_str("neon-only").is_err());
}
