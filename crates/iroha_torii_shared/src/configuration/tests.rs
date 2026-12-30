//! Wire-format, validation, and nesting tests for Torii configuration.

use super::*;

const SNAPSHOT: &str = include_str!("../../../../fixtures/torii/configuration.json");

fn snapshot() -> Configuration {
    json::from_json(SNAPSHOT).expect("decode snapshot")
}

std::thread_local! {
    static FAST_BRIDGE_TAPE_BYTES: std::cell::Cell<usize> = const {
        std::cell::Cell::new(0)
    };
}

struct CountingLogger(Logger);

impl<'a> FastFromJson<'a> for CountingLogger {
    fn parse(walker: &mut TapeWalker<'a>, arena: &mut Arena) -> Result<Self, NoritoError> {
        FAST_BRIDGE_TAPE_BYTES.with(|bytes| {
            bytes.set(bytes.get().saturating_add(walker.input().len()));
        });
        <Logger as FastFromJson<'a>>::parse(walker, arena).map(Self)
    }
}

deserialize_via_fast!(CountingLogger);

fn complete_soranet_puzzle_summary_value() -> json::Value {
    norito::json!({
        "memory_kib": 65_536,
        "time_cost": 2,
        "lanes": 1,
    })
}

fn complete_soranet_pow_summary_value() -> json::Value {
    norito::json!({
        "difficulty": 6,
        "max_future_skew_secs": 300,
        "min_ticket_ttl_secs": 30,
        "ticket_ttl_secs": 300,
        "outbound_mint_capacity": 3,
        "inbound_verify_capacity": 3,
        "puzzle": (complete_soranet_puzzle_summary_value()),
    })
}

fn complete_soranet_handshake_summary_value() -> json::Value {
    norito::json!({
        "descriptor_commit_hex": "00",
        "client_capabilities_hex": "00",
        "relay_capabilities_hex": "00",
        "kem_id": 1,
        "sig_id": 1,
        "resume_hash_hex": null,
        "pow": (complete_soranet_pow_summary_value()),
    })
}

fn json_without_object_field(mut value: json::Value, field: &str) -> String {
    let removed = value
        .as_object_mut()
        .expect("test JSON value must be an object")
        .remove(field);
    assert!(removed.is_some(), "test JSON object is missing `{field}`");
    json::to_json(&value).expect("serialize test JSON value")
}

#[track_caller]
fn assert_rejected<T>(input: &str, reason: &str)
where
    T: JsonDeserialize + for<'a> FastFromJson<'a> + std::fmt::Debug,
{
    for result in [
        json::from_json::<T>(input),
        json::from_json_fast::<T>(input),
    ] {
        let error = result.expect_err("invalid configuration must fail");
        assert!(
            error.to_string().contains(reason),
            "expected {reason:?} for {input}, got {error}"
        );
    }
}

#[track_caller]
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
    let mut snapshot = snapshot();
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

#[test]
fn config_update_with_handshake_roundtrip() {
    let update = ConfigurationUpdate {
        logger: Logger {
            level: Level::INFO,
            filter: None,
        },
        network_acl: None,
        network: Some(NetworkUpdate {
            require_sm_handshake_match: Some(false),
            require_sm_openssl_preview_match: Some(true),
            lane_profile: None,
        }),
        soranet_handshake: Some(SoranetHandshakeUpdate {
            descriptor_commit_hex: Some("0a0b0c0d".to_string()),
            client_capabilities_hex: Some("010203".to_string()),
            relay_capabilities_hex: None,
            kem_id: Some(7),
            sig_id: Some(11),
            resume_hash_hex: Some(ResumeHashDirective::Set("deadbeef".to_string())),
            pow: Some(SoranetHandshakePowUpdate {
                difficulty: Some(4),
                max_future_skew_secs: Some(900),
                min_ticket_ttl_secs: Some(45),
                ticket_ttl_secs: Some(120),
                outbound_mint_capacity: Some(2),
                inbound_verify_capacity: Some(3),
                puzzle: Some(SoranetHandshakePuzzleUpdate {
                    memory_kib: Some(32 * 1024),
                    time_cost: Some(2),
                    lanes: Some(1),
                }),
            }),
        }),
        transport: None,
        compute_pricing: None,
    };
    let json = encode_checked(&update);
    let parsed: ConfigurationUpdate = norito::json::from_json(&json).expect("deserialize update");
    assert_eq!(parsed.logger.level, Level::INFO);
    let handshake = parsed
        .soranet_handshake
        .expect("handshake update should roundtrip");
    assert_eq!(handshake.descriptor_commit_hex.as_deref(), Some("0a0b0c0d"));
    assert_eq!(handshake.client_capabilities_hex.as_deref(), Some("010203"));
    assert_eq!(handshake.kem_id, Some(7));
    assert_eq!(handshake.sig_id, Some(11));
    assert_eq!(
        handshake.resume_hash_hex,
        Some(ResumeHashDirective::Set("deadbeef".to_string()))
    );
    let pow = handshake.pow.expect("pow update should be present");
    assert_eq!(pow.difficulty, Some(4));
    assert_eq!(pow.max_future_skew_secs, Some(900));
    assert_eq!(pow.min_ticket_ttl_secs, Some(45));
    assert_eq!(pow.ticket_ttl_secs, Some(120));
    assert_eq!(pow.outbound_mint_capacity, Some(2));
    assert_eq!(pow.inbound_verify_capacity, Some(3));
    let puzzle = pow.puzzle.expect("puzzle update should roundtrip");
    assert_eq!(puzzle.memory_kib, Some(32 * 1024));
    assert_eq!(puzzle.time_cost, Some(2));
    assert_eq!(puzzle.lanes, Some(1));
    let network = parsed.network.expect("network update should roundtrip");
    assert_eq!(network.require_sm_handshake_match, Some(false));
    assert_eq!(network.require_sm_openssl_preview_match, Some(true));
}

#[test]
fn update_decodes_escaped_fields_and_price_family_names() {
    let input = r#"{
        "lo\u0067ger": {"\u006cevel": "INFO", "fi\u006cter": "mod\ntrace"},
        "ex\u0074ra": {"nested": [1, {"logger": false}]},
        "transport": {"norito_\u0072pc": {
            "allowed_c\u006cients": ["first", "second"], "enabled": true
        }},
        "compute_pricing": {
            "price_families": {"c\u0070u": {
                "cycles_per_unit": 7, "egress_bytes_per_unit": 2, "unit_\u006cabel": "cpu\tms"
            }},
            "default_price_family": "cpu"
        }
    }"#;
    for parsed in [
        json::from_json::<ConfigurationUpdate>(input),
        json::from_json_fast::<ConfigurationUpdate>(input),
    ] {
        let update = parsed.expect("decode nested update");
        assert_eq!(update.logger.level, Level::INFO);
        assert_eq!(update.logger.filter.as_deref(), Some("mod\ntrace"));
        let rpc = update.transport.unwrap().norito_rpc.unwrap();
        assert_eq!(rpc.allowed_clients.unwrap(), ["first", "second"]);
        assert_eq!(rpc.enabled, Some(true));
        let prices = update.compute_pricing.unwrap();
        let weights = &prices.price_families[&prices.default_price_family.unwrap()];
        assert_eq!(weights.cycles_per_unit.get(), 7);
        assert_eq!(weights.unit_label, "cpu\tms");
    }
}

#[test]
fn escaped_fields_keep_null_and_rejection_policies() {
    let update = json::from_json_fast::<ConfigurationUpdate>(
        r#"{"logger":{"level":"INFO","fil\u0074er":null},
            "soranet_handshake":{"resume_\u0068ash_hex":null}}"#,
    )
    .expect("decode explicit nulls");
    assert_eq!(update.logger.filter, None);
    assert_eq!(
        update.soranet_handshake.unwrap().resume_hash_hex,
        Some(ResumeHashDirective::Clear)
    );
    assert_rejected::<ConfigurationUpdate>(
        r#"{"logger":{"level":"INFO"},"confidential_\u0067as":{}}"#,
        "confidential_gas is read-only",
    );
    assert_rejected::<SoranetHandshakePowUpdate>(
        r#"{"req\u0075ired":false}"#,
        "unknown field `required` in SoraNet handshake PoW update",
    );
}

#[test]
fn fast_configuration_parser_requires_object_separators() {
    for input in [
        r#"{"logger" {"level":"INFO"}}"#,
        r#"{"logger":{"level":"INFO" "filter":null}}"#,
        r#"{"logger":{"level":"INFO",}}"#,
        r#"{"logger":{"level":"INFO"} "network":{}}"#,
        r#"{"logger":{"level":"INFO"},}"#,
    ] {
        assert!(
            json::from_json_fast::<ConfigurationUpdate>(input).is_err(),
            "unexpectedly accepted {input}"
        );
    }
}

fn snapshot_value() -> json::Value {
    json::from_json(SNAPSHOT).expect("canonical configuration fixture")
}

#[test]
fn network_snapshot_requires_every_field() {
    let network = snapshot_value().get("network").unwrap().clone();
    for field in network.as_object().unwrap().keys() {
        let payload = json_without_object_field(network.clone(), field);
        assert_rejected::<Network>(&payload, &format!("missing {field}"));
    }
}

#[test]
fn network_reports_overflow_before_missing_fields() {
    for (input, reason) in [
        (r#"{"relay_ttl":256}"#, "u8 overflow"),
        (r#"{"chain_discriminant":65536}"#, "u16 overflow"),
        (r#"{"block_gossip_period_ms":4294967296}"#, "u32 overflow"),
        (r#"{"trust_min_score":-2147483649}"#, "i32 overflow"),
        (r#"{"trust_penalty_bad_gossip":2147483648}"#, "i32 overflow"),
    ] {
        assert_rejected::<Network>(input, reason);
    }
}

#[test]
fn network_accepts_integer_limits_but_requires_nonzero_gossip_sizes() {
    let mut network = snapshot().network;
    network.chain_discriminant = u16::MAX;
    network.block_gossip_period_ms = u32::MAX;
    network.trust_min_score = i32::MIN;
    network.relay_ttl = u8::MAX;
    let encoded = json::to_json(&network).unwrap();
    let decoded: Network = json::from_json_fast(&encoded).unwrap();
    assert_eq!(json::to_json(&decoded).unwrap(), encoded);

    let mut value = json::to_value(&network).unwrap();
    value
        .as_object_mut()
        .unwrap()
        .insert("block_gossip_size".into(), json::Value::from(0_u32));
    assert_rejected::<Network>(&json::to_json(&value).unwrap(), "missing block_gossip_size");
}

#[test]
fn acl_key_lists_validate_each_key_and_preserve_empty_lists() {
    let key = json::to_json(&snapshot().public_key).unwrap();
    for input in [
        format!(r#"{{"allow_keys":[{key}],"deny_keys":[]}}"#),
        format!(r#"{{"allow_keys":[],"deny_keys":[{key}]}}"#),
    ] {
        let acl: NetworkAcl = json::from_json_fast(&input).unwrap();
        assert_eq!(encode_checked(&acl), input);
    }
    for field in ["allow_keys", "deny_keys"] {
        let invalid = format!(r#"{{"{field}":[{key},"invalid"]}}"#);
        assert_rejected::<NetworkAcl>(&invalid, "invalid public key");
    }
}

#[test]
fn vpn_snapshot_requires_every_field() {
    let vpn = snapshot_value()
        .get("network")
        .unwrap()
        .get("soranet_vpn")
        .unwrap()
        .clone();
    for field in vpn.as_object().unwrap().keys() {
        let payload = json_without_object_field(vpn.clone(), field);
        assert_rejected::<SoranetVpnSummary>(&payload, &format!("missing {field}"));
    }
}

#[test]
fn nested_snapshot_summaries_require_every_field() {
    let snapshot = snapshot_value();
    for path in [
        vec!["network", "soranet_privacy"],
        vec!["transport", "norito_rpc"],
    ] {
        let mut summary = &snapshot;
        for key in &path {
            summary = summary.get(*key).expect("fixture summary");
        }
        for field in summary.as_object().unwrap().keys() {
            let mut incomplete = snapshot.clone();
            let mut cursor = &mut incomplete;
            for key in &path {
                cursor = cursor.as_object_mut().unwrap().get_mut(*key).unwrap();
            }
            cursor.as_object_mut().unwrap().remove(field);
            let payload = json::to_json(&incomplete).unwrap();
            assert_rejected::<Configuration>(&payload, field);
        }
    }
}

#[test]
fn complete_snapshot_roundtrips() {
    let snapshot = snapshot();
    let encoded = json::to_json_pretty(&snapshot).expect("encode snapshot");
    assert_eq!(format!("{encoded}\n"), SNAPSHOT);
    for decoded in [
        json::from_json_fast::<Configuration>(&encoded),
        json::from_json_fast_smart::<Configuration>(&encoded),
    ] {
        let decoded = decoded.expect("all configuration JSON paths must decode");
        assert_eq!(decoded.public_key, snapshot.public_key);
        assert_eq!(
            decoded.confidential_gas.proof_base,
            snapshot.confidential_gas.proof_base
        );
        assert_eq!(
            decoded.network.chain_discriminant,
            snapshot.network.chain_discriminant
        );
    }
}

#[test]
fn logger_filters_escape_json_and_roundtrip_without_a_logging_runtime() {
    let logger = Logger {
        level: Level::INFO,
        filter: Some("module[span{field=\"quoted\"}]=trace\n".to_owned()),
    };
    let encoded = json::to_json(&logger).expect("encode logger");
    let decoded: Logger = json::from_json(&encoded).expect("decode logger");
    assert_eq!(decoded.filter, logger.filter);
}

#[test]
fn lane_profiles_have_one_exact_label() {
    for profile in [LaneProfile::Core, LaneProfile::Home] {
        assert_eq!(LaneProfile::parse_label(profile.as_label()), Some(profile));
    }
    for label in ["CORE", "home ", "default", ""] {
        assert_eq!(LaneProfile::parse_label(label), None);
        let wire =
            format!(r#"{{"logger":{{"level":"INFO"}},"network":{{"lane_profile":"{label}"}}}}"#);
        assert_rejected::<ConfigurationUpdate>(&wire, "lane_profile must be exactly");
    }
}

#[test]
fn soranet_handshake_snapshot_requires_pow() {
    let payload = json_without_object_field(complete_soranet_handshake_summary_value(), "pow");

    assert_rejected::<SoranetHandshakeSummary>(
        &payload,
        "missing pow in SoraNet handshake summary",
    );
}

#[test]
fn soranet_handshake_summary_requires_every_non_null_scalar_field() {
    for field in [
        "descriptor_commit_hex",
        "client_capabilities_hex",
        "relay_capabilities_hex",
        "kem_id",
        "sig_id",
    ] {
        let payload = json_without_object_field(complete_soranet_handshake_summary_value(), field);
        assert_rejected::<SoranetHandshakeSummary>(
            &payload,
            &format!("missing {field} in SoraNet handshake summary"),
        );
    }
}

#[test]
fn soranet_pow_summary_requires_every_scalar_field() {
    for field in [
        "difficulty",
        "max_future_skew_secs",
        "min_ticket_ttl_secs",
        "ticket_ttl_secs",
        "outbound_mint_capacity",
        "inbound_verify_capacity",
    ] {
        let payload = json_without_object_field(complete_soranet_pow_summary_value(), field);
        assert_rejected::<SoranetHandshakePowSummary>(
            &payload,
            &format!("missing {field} in SoraNet handshake PoW summary"),
        );
    }
}

#[test]
fn soranet_puzzle_summary_requires_every_field() {
    for field in ["memory_kib", "time_cost", "lanes"] {
        let payload = json_without_object_field(complete_soranet_puzzle_summary_value(), field);
        assert_rejected::<SoranetHandshakePuzzleSummary>(
            &payload,
            &format!("missing {field} in SoraNet handshake puzzle summary"),
        );
    }
}

#[test]
fn soranet_pow_update_rejects_retired_required_field() {
    assert_rejected::<SoranetHandshakePowUpdate>(
        r#"{"required":false}"#,
        "unknown field `required` in SoraNet handshake PoW update",
    );
}

#[test]
fn soranet_puzzle_update_rejects_retired_enabled_field() {
    assert_rejected::<SoranetHandshakePuzzleUpdate>(
        r#"{"enabled":false}"#,
        "unknown field `enabled` in SoraNet handshake puzzle update",
    );
}

#[test]
fn soranet_pow_summary_rejects_retired_required_field() {
    assert_rejected::<SoranetHandshakePowSummary>(
        r#"{"required":true}"#,
        "unknown field `required` in SoraNet handshake PoW summary",
    );
}

#[test]
fn soranet_puzzle_summary_rejects_retired_enabled_field() {
    assert_rejected::<SoranetHandshakePuzzleSummary>(
        r#"{"memory_kib":65536,"time_cost":2,"lanes":1,"enabled":true}"#,
        "unknown field `enabled` in SoraNet handshake puzzle summary",
    );
}

#[test]
fn soranet_pow_summary_requires_puzzle_parameters() {
    let payload = json_without_object_field(complete_soranet_pow_summary_value(), "puzzle");
    assert_rejected::<SoranetHandshakePowSummary>(&payload, "missing puzzle");
}

#[test]
fn config_update_rejects_confidential_gas_override() {
    assert_rejected::<ConfigurationUpdate>(
        r#"{
            "logger": {"level": "INFO", "filter": null},
            "confidential_gas": {
                "proof_base": 1,
                "per_public_input": 2,
                "per_proof_byte": 3,
                "per_nullifier": 4,
                "per_commitment": 5
            }
        }"#,
        "confidential_gas is read-only",
    );
}

#[test]
fn vpn_summary_parse_rejects_unknown_exit_class() {
    let payload = r#"{"flow_label_bits":24,"lease_secs":600,"exit_class":"ultra-fast"}"#;
    assert_rejected::<SoranetVpnSummary>(payload, "unknown VPN exit class label");
}

#[test]
fn vpn_summary_parse_rejects_overflowing_lease() {
    let overflowing = u64::from(u32::MAX) + 10;
    let payload = format!(r#"{{"flow_label_bits":24,"lease_secs": {overflowing}}}"#);
    assert_rejected::<SoranetVpnSummary>(&payload, "exceeds u32::MAX");
}

#[test]
fn generic_collection_fast_bridge_builds_tapes_only_for_exact_elements() {
    const ELEMENT_COUNT: usize = 64;
    let element = r#"{"level":"INFO","filter":null}"#;
    let payload = format!("[{}]", vec![element; ELEMENT_COUNT].join(","));
    FAST_BRIDGE_TAPE_BYTES.with(|bytes| bytes.set(0));
    let parsed = norito::json::from_json::<Vec<CountingLogger>>(&payload)
        .expect("decode logger collection through the generic-to-fast bridge");
    assert_eq!(parsed.len(), ELEMENT_COUNT);
    assert!(
        parsed
            .iter()
            .all(|logger| logger.0.level == Level::INFO && logger.0.filter.is_none())
    );
    FAST_BRIDGE_TAPE_BYTES.with(|bytes| {
        assert_eq!(
            bytes.get(),
            ELEMENT_COUNT * element.len(),
            "each bridge invocation must build its tape from only its exact element"
        );
    });
}

#[test]
fn parse_via_fast_accepts_global_depth_boundary_and_rejects_next_level() {
    let boundary_wrappers = norito::json::MAX_JSON_VALUE_NESTING_DEPTH - 2;
    let boundary_nested = format!(
        "{}null{}",
        "[".repeat(boundary_wrappers),
        "]".repeat(boundary_wrappers)
    );
    let boundary_payload = format!(r#"{{"level":"INFO","unknown":{boundary_nested}}}"#);
    let mut boundary_parser = norito::json::Parser::new(&boundary_payload);
    let parsed = parse_via_fast::<Logger>(&mut boundary_parser)
        .expect("complete-document depth boundary must decode");
    assert_eq!(parsed.level, Level::INFO);
    assert_eq!(boundary_parser.position(), boundary_payload.len());
    let wrappers = norito::json::MAX_JSON_VALUE_NESTING_DEPTH - 1;
    let nested = format!("{}null{}", "[".repeat(wrappers), "]".repeat(wrappers));
    let payload = format!(r#"{{"unknown":{nested}}}"#);
    let mut parser = norito::json::Parser::new(&payload);
    assert!(matches!(
        parse_via_fast::<SoranetVpnSummary>(&mut parser),
        Err(json::Error::NestingDepthExceeded {
            depth,
            limit: norito::json::MAX_JSON_VALUE_NESTING_DEPTH,
            context: "JSON value",
        }) if depth == norito::json::MAX_JSON_VALUE_NESTING_DEPTH + 1
    ));
}

#[test]
fn puzzle_update_rejects_globally_overdeep_documents() {
    let wrappers = norito::json::MAX_JSON_VALUE_NESTING_DEPTH - 1;
    let nested = format!("{}null{}", "[".repeat(wrappers), "]".repeat(wrappers));
    let payload = format!(r#"{{"unknown":{nested}}}"#);
    let mut parser = norito::json::Parser::new(&payload);
    assert!(matches!(
        <SoranetHandshakePuzzleUpdate as JsonDeserialize>::json_deserialize(&mut parser),
        Err(json::Error::NestingDepthExceeded {
            depth,
            limit: norito::json::MAX_JSON_VALUE_NESTING_DEPTH,
            context: "JSON value",
        }) if depth == norito::json::MAX_JSON_VALUE_NESTING_DEPTH + 1
    ));
}
