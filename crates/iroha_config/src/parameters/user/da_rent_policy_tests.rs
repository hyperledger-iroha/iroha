use super::*;

const XOR_OVERFLOW: &str = "6703903964971298549787012499102923063739682910296196688861780721860882015036773488400937149083451713845015929093243025426876941405973284973216824503042048";

fn policy_json(base_rate: &str, egress_rate: &str) -> String {
    format!(
        r#"{{"base_rate_per_gib_month":{base_rate},"protocol_reserve_bps":2000,"pdp_bonus_bps":500,"potr_bonus_bps":250,"egress_credit_per_gib":{egress_rate}}}"#
    )
}

#[test]
fn da_rent_defaults_are_nominal_xor_quantities() {
    let defaults = DaRentPolicy::default();
    assert_eq!(defaults.base_rate_per_gib_month.to_string(), "0.25");
    assert_eq!(defaults.egress_credit_per_gib.to_string(), "0.0015");
    assert!(defaults.base_rate_per_gib_month.as_quantity().scale() <= 6);
    assert!(defaults.egress_credit_per_gib.as_quantity().scale() <= 6);
}

#[test]
fn da_rent_config_json_rejects_invalid_xor_quantities() {
    for invalid in [
        "1",
        "true",
        "\"-1\"",
        "\"+1\"",
        "\"01\"",
        "\"1.0\"",
        "\"0.0000000001\"",
        &format!("\"{XOR_OVERFLOW}\""),
    ] {
        let json = policy_json(invalid, "\"0\"");
        assert!(
            norito::json::from_str::<DaRentPolicy>(&json).is_err(),
            "invalid DA rent XOR config must fail: {invalid}"
        );
    }
}

#[test]
fn da_rent_config_preserves_wide_values_but_enforces_rate_scale() {
    let wide = "340282366920938463463374607431768211456";
    let parsed =
        norito::json::from_str::<DaRentPolicy>(&policy_json(&format!("\"{wide}\""), "\"0\""))
            .expect("wide exact XOR config");
    assert_eq!(
        parsed.into_policy().base_rate_per_gib_month.to_string(),
        wide
    );

    let scale_nine =
        norito::json::from_str::<DaRentPolicy>(&policy_json("\"0.000000001\"", "\"0\""))
            .expect("scale-nine value satisfies the nominal XOR boundary");
    assert!(
        std::panic::catch_unwind(|| scale_nine.into_policy()).is_err(),
        "DA rate policy must retain its stricter six-decimal accounting scale"
    );
}

#[test]
fn da_rent_config_rejects_retired_micro_aliases() {
    let legacy = r#"{"base_rate_per_gib_month_micro":250000,"protocol_reserve_bps":2000,"pdp_bonus_bps":500,"potr_bonus_bps":250,"egress_credit_per_gib_micro":1500}"#;
    assert!(
        norito::json::from_str::<DaRentPolicy>(legacy).is_err(),
        "implicit micro-XOR compatibility aliases must stay retired"
    );
}
