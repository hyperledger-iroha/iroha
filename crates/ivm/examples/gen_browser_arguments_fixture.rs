//! Regenerate the browser argument codec golden through the native compiled ABI owner.
use base64::{Engine as _, engine::general_purpose::STANDARD};
fn main() {
    let fixture: norito::json::Value = norito::json::from_str(include_str!(
        "../../../fixtures/kotodama/entrypoint_argument_record_v1.json"
    ))
    .expect("source fixture");
    let contract = fixture.get("contract").expect("contract");
    let entrypoint_name = contract
        .get("entrypoint")
        .and_then(|v| v.as_str())
        .expect("entrypoint");
    let source = contract
        .get("source")
        .and_then(|v| v.as_str())
        .expect("source");
    let artifact = ivm::KotodamaCompiler::new()
        .compile_source(source)
        .expect("native compilation");
    let metadata = ivm::ProgramMetadata::parse(&artifact).expect("native metadata");
    let interface = metadata
        .contract_interface
        .expect("native embedded interface");
    let schema = interface
        .entrypoints
        .iter()
        .find(|e| e.name == entrypoint_name)
        .expect("entrypoint")
        .argument_schema
        .as_ref()
        .expect("argument schema");
    let payload = fixture
        .get("torii_boundary")
        .expect("boundary")
        .get("payload")
        .expect("payload");
    let record = ivm::encode_argument_record_from_json(
        schema,
        &iroha_primitives::json::Json::from(payload.clone()),
    )
    .expect("native argument record");
    let schema_bytes = norito::encode_canonical(schema).expect("native schema");
    let network = "hash:32C903E5B3497E34C2B844EBFE8A39C19E6CF8F95D44C1FFB8BA9DCB42F91149#A2F0";
    let hash =
        hex::encode(iroha_data_model::smart_contract::contract_code_hash(&artifact).as_ref());
    let _prefix = iroha_data_model::account::address::ChainDiscriminantGuard::enter(753);
    let key = iroha_crypto::KeyPair::from_seed(vec![1; 32], iroha_crypto::Algorithm::Ed25519);
    let authority = iroha_data_model::account::AccountId::new(key.public_key().clone());
    let network_id: iroha_data_model::NetworkId = network.parse().expect("network");
    let address = iroha_data_model::smart_contract::ContractAddress::derive(
        &network_id,
        &authority,
        7,
        iroha_model_base::topology::DataSpaceId::new(753),
    )
    .expect("address");
    let alias = "apps_mint_request::cbsi".parse().expect("alias");
    let code_hash = iroha_data_model::smart_contract::contract_code_hash(&artifact);
    let call = iroha_data_model::smart_contract::multisig_call::build_multisig_contract_call(
        &authority,
        &address,
        &alias,
        entrypoint_name,
        &iroha_primitives::json::Json::from(payload.clone()),
        Some(
            iroha_data_model::transaction::executable::ContractArgumentRecord::try_new(
                record.clone(),
            )
            .expect("argument record"),
        ),
        &code_hash,
    )
    .expect("native contract call");
    let frames: Vec<String> = call
        .instructions
        .iter()
        .map(|value| STANDARD.encode(norito::encode_canonical(value).expect("instruction frame")))
        .collect();
    let call_json = format!(
        "{{\"authority\":{},\"contract_address\":{},\"instructions\":{},\"instruction_frames_b64\":{}}}",
        norito::json::to_json(&authority).expect("authority"),
        norito::json::to_json(&address.to_string()).expect("address"),
        norito::json::to_json(&call.instructions).expect("instructions"),
        norito::json::to_json(&frames).expect("frames")
    );
    let text = format!(
        "{{\"request\":{{\"network_id\":{network},\"network_prefix\":753,\"code_b64\":{artifact},\"code_hash_hex\":{hash},\"entrypoint\":{entrypoint},\"payload\":{payload}}},\"contract_call\":{call_json},\"response\":{{\"schema\":\"iroha.browser_arguments_codec.v1\",\"network_id\":{network},\"network_prefix\":753,\"code_hash_hex\":{hash},\"entrypoint\":{entrypoint},\"payload\":{payload},\"argument_record_b64\":{record},\"argument_schema_b64\":{schema}}}}}\n",
        network = norito::json::to_json(network).expect("network"),
        artifact = norito::json::to_json(&STANDARD.encode(artifact)).expect("artifact"),
        hash = norito::json::to_json(&hash).expect("hash"),
        entrypoint = norito::json::to_json(entrypoint_name).expect("entrypoint"),
        payload = norito::json::to_json(payload).expect("payload"),
        record = norito::json::to_json(&STANDARD.encode(record)).expect("record"),
        schema = norito::json::to_json(&STANDARD.encode(schema_bytes)).expect("schema")
    );
    std::fs::write(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/norito_rpc/browser_arguments_codec_v1.json"),
        text,
    )
    .expect("write golden");
}
