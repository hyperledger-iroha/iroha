//! Contract interface, recovery and action-state regressions.

use super::arguments::{Field, typed_arguments};
use super::*;
use crate::gui::{
    develop::tests_shop,
    tests::{run_headless_frame, text_position},
};
use iroha_data_model::smart_contract::entrypoint::{
    EntrypointValueKindV1 as Kind, EntrypointValueTypeNodeV1 as Node,
};
use mochi_core::developer::parse_contract_arguments;
use norito::json::Value;

fn inspection() -> ContractInspection {
    ContractInspection {
        instance: tests_shop(),
        pending: Ok(None),
    }
}

fn original() -> CallRecovery {
    CallRecovery {
        alias: "shop::universal".into(),
        address: "original-address".into(),
        entrypoint: "hajimari".into(),
        arguments: r#"{"cups":"3"}"#.into(),
        hash: "signed-call".into(),
        grant_hash: Some("signed-grant".into()),
        journal: "original-journal".into(),
        fee_limits: "0.25 test-asset".into(),
    }
}

fn frame(desktop: &mut Desktop) -> egui::FullOutput {
    let context = egui::Context::default();
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1050.0, 1800.0),
        )),
        ..Default::default()
    };
    run_headless_frame(&context, input, |ui| {
        egui::CentralPanel::default().show(ui, |ui| desktop.contract_calls(ui));
    })
}

#[test]
fn deployed_hook_uses_typed_arguments_and_views_have_no_sign_action() {
    let mut desktop = Desktop::model("unused".into());
    desktop.call.deployed(CallPrefill {
        alias: "test::universal".into(),
        deployment_hash: "test-deployment".into(),
        entrypoint: Some("hajimari".into()),
        arguments: Some(r#"{"cups":"0"}"#.into()),
    });
    desktop.call.loaded(Ok(inspection()));
    assert_eq!(desktop.call.entrypoint, "hajimari");
    assert_eq!(desktop.call.fields, Some(vec![Field::Text("0".into())]));
    assert!(desktop.select_call("hajimari", r#"{"cups":"3"}"#));
    assert!(!desktop.select_call("hajimari", r#"{"cups":3}"#));
    assert!(!desktop.select_call("unknown", "{}"));
    let output = frame(&mut desktop);
    assert!(text_position(&output, "Review call").is_some());
    assert!(text_position(&output, "Run view").is_none());
    desktop.call.reviewing = true;
    assert!(desktop.select_call("quote", "{}"));
    assert!(!desktop.call.reviewing);
    let output = frame(&mut desktop);
    assert!(text_position(&output, "Run view").is_some());
    assert!(text_position(&output, "Review call").is_none());
    assert!(text_position(&output, "Sign and submit call").is_none());
}

#[test]
fn verified_parameters_encode_exact_json_types_and_reject_malformed_json() {
    let instance = tests_shop();
    let entry = instance
        .entrypoints
        .iter()
        .find(|entry| entry.name == "hajimari")
        .unwrap();
    let text = typed_arguments(entry, &[Field::Text("42".into())]).unwrap();
    assert_eq!(
        parse_contract_arguments(&text).unwrap(),
        norito::json!({"cups":"42"})
    );
    assert!(typed_arguments(entry, &[]).is_err());
    assert!(typed_arguments(entry, &[Field::Json("{".into())]).is_err());
    assert_eq!(
        Field::from_value(Some(&Node::Leaf(Kind::Bool)), &Value::Bool(true)),
        Some(Field::Bool(true))
    );
    assert_eq!(Field::Bool(false).value().unwrap(), Value::Bool(false));
    assert_eq!(
        Field::DataSpace("42".into()).value().unwrap().as_u64(),
        Some(42)
    );
    assert!(Field::DataSpace("-1".into()).value().is_err());
    assert_eq!(Field::Json("42".into()).value().unwrap().as_u64(), Some(42));
    assert_eq!(
        Field::Json(r#"{"k":false}"#.into()).value().unwrap(),
        norito::json!({"k":false})
    );
}

#[test]
fn target_changes_clear_invocation_and_network_changes_clear_history() {
    let mut desktop = Desktop::model("unused".into());
    desktop.call.loaded(Ok(inspection()));
    desktop.select_call("hajimari", r#"{"cups":"17"}"#);
    desktop.call.record(Invocation {
        result: Ok("earlier read".into()),
        ..Default::default()
    });
    desktop.call.max_fee = "50".into();
    desktop.call.reviewing = true;
    desktop.call.deployed(CallPrefill {
        alias: "other::universal".into(),
        deployment_hash: "other-deployment".into(),
        entrypoint: None,
        arguments: None,
    });
    assert_eq!(desktop.call.alias, "other::universal");
    assert_eq!(desktop.call.arguments, "{}");
    assert!(desktop.call.entrypoint.is_empty());
    assert!(!desktop.call.reviewing && desktop.call.instance.is_none());
    assert_eq!(desktop.call.max_fee, "100");
    assert!(desktop.call.output.is_none());
    desktop.call.loaded(Ok(inspection()));
    assert!(desktop.call.output.as_ref().unwrap().is_err());
    assert!(
        desktop.call.instance.is_none(),
        "a retargeted alias must not prefill an old receipt"
    );
    desktop.call.open_alias("test::universal".into());
    desktop.call.loaded(Ok(inspection()));
    assert_eq!(
        desktop.call.entrypoint, "quote",
        "inspecting defaults to a free view"
    );
    assert_eq!(desktop.call.history.len(), 1);
    desktop.clear_network();
    assert!(desktop.call.history.is_empty());
    assert!(desktop.call.instance.is_none() && desktop.call.alias.is_empty());
}

#[test]
fn resumed_calls_keep_original_hashes_and_history_is_bounded() {
    let mut desktop = Desktop::model("unused".into());
    let pending = original();
    desktop.call.inspected(Ok(pending.clone()));
    let output = frame(&mut desktop);
    for text in ["Resume original call", "signed-call", "signed-grant"] {
        assert!(text_position(&output, text).is_some(), "{text}");
    }
    desktop.call.record(Invocation {
        mutated: true,
        resumed: true,
        result: Err("not settled".into()),
        recovery: Some(pending.clone()),
        ..Default::default()
    });
    assert_eq!(desktop.call.recovery, Some(pending.clone()));
    desktop.call.record(Invocation {
        mutated: true,
        resumed: true,
        result: Ok("applied".into()),
        hashes: vec![("Call", pending.hash.clone())],
        ..Default::default()
    });
    assert!(desktop.call.recovery.is_none());
    assert_eq!(desktop.call.history[0].hashes, vec![("Call", pending.hash)]);
    assert!(desktop.call.history[0].status == Status::Applied);
    assert!(desktop.call.history[1].status == Status::Unconfirmed);
    for i in 0..=HISTORY_LIMIT {
        desktop.call.record(Invocation {
            title: i.to_string(),
            result: Ok("杯".repeat(HISTORY_CHARS + 1)),
            ..Default::default()
        });
    }
    assert_eq!(desktop.call.history.len(), HISTORY_LIMIT);
    assert_eq!(desktop.call.history[0].title, HISTORY_LIMIT.to_string());
    assert_eq!(desktop.call.history.back().unwrap().title, "1");
    assert!(desktop.call.history[0].text.ends_with('…'));
    assert!(
        desktop
            .call
            .output
            .as_ref()
            .unwrap()
            .as_ref()
            .unwrap()
            .ends_with('杯')
    );
}
