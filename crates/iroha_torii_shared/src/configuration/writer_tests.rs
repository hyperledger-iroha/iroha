//! Wire spelling and omission rules for configuration snapshots and updates.

use super::*;

fn encode_checked(value: &impl json::JsonSerialize) -> String {
    let encoded = json::to_json(value).unwrap();
    assert_eq!(
        json::to_json_bounded(value, encoded.len()).unwrap(),
        encoded
    );
    assert!(matches!(
        json::to_json_bounded(value, encoded.len() - 1),
        Err(json::BoundedJsonError::BodyTooLarge)
    ));
    encoded
}

#[test]
fn snapshot_strings_are_escaped_exactly_once() {
    let mut snapshot: Configuration = json::from_json(include_str!(
        "../../../../fixtures/torii/configuration.json"
    ))
    .unwrap();
    let text = "a\"b\\c\n\u{000b}雪";
    snapshot.consensus.role = text.into();
    snapshot.transport.norito_rpc.stage = text.into();
    snapshot.network.soranet_handshake.descriptor_commit_hex = text.into();
    snapshot.network.soranet_handshake.resume_hash_hex = Some(text.into());

    let encoded = encode_checked(&snapshot);
    let decoded: Configuration = json::from_json_fast(&encoded).unwrap();
    assert_eq!(decoded.consensus.role, text);
    assert_eq!(decoded.transport.norito_rpc.stage, text);
    let handshake = decoded.network.soranet_handshake;
    assert_eq!(handshake.descriptor_commit_hex, text);
    assert_eq!(handshake.resume_hash_hex.as_deref(), Some(text));
}

#[test]
fn sparse_updates_preserve_field_order_and_explicit_resets() {
    let wire = concat!(
        r#"{"logger":{"level":"INFO","filter":null},"#,
        r#""network_acl":{"deny_keys":[],"allow_cidrs":["a\"b","c\\d"]},"#,
        r#""network":{"lane_profile":"home","require_sm_handshake_match":false},"#,
        r#""soranet_handshake":{"client_capabilities_hex":"a\nb","sig_id":0,"#,
        r#""pow":{"difficulty":0,"puzzle":{"lanes":0}}},"#,
        r#""transport":{"norito_rpc":{"enabled":false,"allowed_clients":[],"stage":"x\ty"}}}"#,
    );
    let update: ConfigurationUpdate = json::from_json_fast(wire).unwrap();
    assert_eq!(encode_checked(&update), wire);
}

#[test]
fn pricing_escapes_map_keys_and_omits_empty_families() {
    assert_eq!(encode_checked(&ComputePricingUpdate::default()), "{}");
    let wire = concat!(
        r#"{"logger":{"level":"INFO","filter":null},"compute_pricing":{"#,
        r#""price_families":{"c\"p\\u":{"cycles_per_unit":7,"#,
        r#""egress_bytes_per_unit":2,"unit_label":"cpu\tms"}},"#,
        r#""default_price_family":"c\"p\\u"}}"#,
    );
    let update: ConfigurationUpdate = json::from_json_fast(wire).unwrap();
    assert_eq!(encode_checked(&update), wire);
}

#[test]
fn resume_hash_update_distinguishes_omission_clear_and_set() {
    for (directive, wire) in [
        (None, "{}"),
        (
            Some(ResumeHashDirective::Clear),
            r#"{"resume_hash_hex":null}"#,
        ),
        (
            Some(ResumeHashDirective::Set("a\"b\\c".into())),
            r#"{"resume_hash_hex":"a\"b\\c"}"#,
        ),
    ] {
        let update = SoranetHandshakeUpdate {
            resume_hash_hex: directive,
            ..Default::default()
        };
        assert_eq!(encode_checked(&update), wire);
        let decoded: SoranetHandshakeUpdate = json::from_json(wire).unwrap();
        assert_eq!(decoded.resume_hash_hex, update.resume_hash_hex);
    }
}
