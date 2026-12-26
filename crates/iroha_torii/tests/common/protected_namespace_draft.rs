//! Assertions shared by the handler and router tests for protected namespace drafts.

use iroha_data_model::{
    isi::{SetParameter, decode_instruction_from_pair},
    parameter::Parameter,
};

/// Decode the proposed update so the namespace contents are checked before submission.
pub(super) fn assert_namespace_draft(response: &norito::json::Value) {
    assert_eq!(response["ok"].as_bool(), Some(true));
    assert_eq!(response["submitted"].as_bool(), Some(false));
    assert_eq!(response["namespace_count"].as_u64(), Some(2));
    let instructions = response["tx_instructions"]
        .as_array()
        .expect("draft instructions");
    assert_eq!(instructions.len(), 1);
    let update = &instructions[0];
    let wire_id = update["wire_id"].as_str().expect("instruction identifier");
    let payload = hex::decode(update["payload_hex"].as_str().expect("instruction hex"))
        .expect("hexadecimal payload");
    let instruction = decode_instruction_from_pair(wire_id, &payload).expect("draft instruction");
    let set = instruction
        .as_any()
        .downcast_ref::<SetParameter>()
        .expect("set parameter");
    let Parameter::Custom(custom) = set.inner() else {
        panic!("expected a custom parameter");
    };
    assert_eq!(custom.id().name().as_ref(), "gov_protected_namespaces");
    let namespaces = custom
        .payload()
        .try_into_any_norito::<Vec<String>>()
        .expect("namespace list");
    assert_eq!(namespaces, ["apps", "system"]);
}
