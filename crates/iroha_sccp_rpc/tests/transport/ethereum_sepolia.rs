//! The Ethereum builder over the recorded Sepolia responses (`fixtures/sccp/rpc/eth_sepolia`),
//! whose beacon headers name their execution block only by hash.

use iroha_data_model::{bridge::SccpNetworkV1, sccp::light_client::SccpLightClientParamsV1};
use iroha_sccp::light_client::{
    self,
    profile::{ETHEREUM_SEPOLIA, SccpChainProfilesV1},
};
use iroha_sccp_rpc::builders::{
    AdvanceBudgetV1, BuildError, LightClientReplayV1, SourceChainBuilder as _,
    TairaLightClientView as _, ethereum::EthereumBuilder,
};

use super::*;

const NETWORK: SccpNetworkV1 = SccpNetworkV1::EthereumSepolia;
const FINALIZED: u64 = 12_446_285;

fn recorded_json(name: &str) -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sccp/rpc/eth_sepolia")
        .join(name);
    norito::json::parse_value(&fs::read_to_string(path).expect("recording")).expect("JSON")
}

fn body(value: &Value) -> Reply {
    Reply::json(&norito::json::to_string(value).expect("JSON"))
}

/// The beacon routes of the recording.
fn beacon_server() -> MockServer {
    MockServer::answering(|request| {
        let target = request.target.as_str();
        if target.starts_with("/eth/v1/beacon/light_client/bootstrap/") {
            body(&recorded_json("bootstrap.json"))
        } else if target.starts_with("/eth/v1/beacon/light_client/updates") {
            body(&recorded_json("updates.json"))
        } else if target == "/eth/v1/beacon/light_client/finality_update" {
            body(&recorded_json("finality_update.json"))
        } else {
            Reply::status(404, "application/json", b"{}")
        }
    })
}

/// The execution blocks of the recording by hash, each changed by `change`.
fn execution_server(change: impl Fn(&mut Value) + Send + Sync + 'static) -> MockServer {
    let blocks = [
        "bootstrap_block.json",
        "update_block_0.json",
        "update_block_1.json",
        &format!("block_{FINALIZED}.json"),
    ]
    .map(|name| {
        let mut block = recorded_json(name).get("result").expect("block").clone();
        // The recording drops the transaction hashes.
        block
            .as_object_mut()
            .expect("block object")
            .insert("transactions".into(), Value::Array(Vec::new()));
        block
    });
    MockServer::answering(move |request| {
        let (method, params) = rpc_call(request);
        assert_eq!(method, "eth_getBlockByHash");
        let mut block = blocks
            .iter()
            .find(|block| block.get("hash") == params.first())
            .cloned()
            .unwrap_or(Value::Null);
        change(&mut block);
        Reply::rpc_result(&norito::json::to_string(&block).expect("JSON"))
    })
}

fn builder(beacon_server: &MockServer, execution: &MockServer) -> EthereumBuilder {
    EthereumBuilder::new(ETHEREUM_SEPOLIA, beacon(beacon_server), evm(execution))
}

#[test]
fn gloas_headers_are_opened_with_blocks_of_the_execution_endpoint() {
    let (beacon_server, execution) = (beacon_server(), execution_server(|_| {}));
    let builder = builder(&beacon_server, &execution);
    let bootstrap = builder.bootstrap_at(&[1; 32]).expect("bootstrap");
    assert_eq!(bootstrap.network, NETWORK);
    let params = SccpLightClientParamsV1::defaults_for(NETWORK).expect("external network");
    let signed = recorded_json("finality_update.json")
        .get("data")
        .and_then(|data| data.get("signature_slot"))
        .and_then(Value::as_str)
        .and_then(|slot| slot.parse().ok())
        .expect("signature slot");
    let now = ETHEREUM_SEPOLIA.slot_start_ms(signed).expect("time") + 60_000;
    let initial = light_client::verify_bootstrap(NETWORK, &params, &bootstrap, now)
        .expect("the recorded bootstrap verifies");
    let mut replay =
        LightClientReplayV1::installed(SccpChainProfilesV1::latest(), NETWORK, &initial);
    let budget = AdvanceBudgetV1::for_params(&params, 262_144);
    let advance = builder.advance(&replay, budget).expect("advance");
    replay
        .advance(&advance, now)
        .expect("the recorded advance verifies");
    let head = replay.light_client().expect("installed").head;
    assert_eq!(head.latest_finalized.source_height, FINALIZED);
}

#[test]
fn a_missing_or_substituted_execution_block_opens_nothing() {
    let beacon_server = beacon_server();
    let absent = execution_server(|block| *block = Value::Null);
    assert!(matches!(
        builder(&beacon_server, &absent).bootstrap_at(&[1; 32]),
        Err(BuildError::NotServed(_))
    ));
    // A header that does not hash to the block hash it claims.
    let forged = execution_server(|block| {
        block.as_object_mut().expect("block object").insert(
            "stateRoot".into(),
            Value::from(format!("0x{}", "11".repeat(32))),
        );
    });
    assert!(matches!(
        builder(&beacon_server, &forged).bootstrap_at(&[1; 32]),
        Err(BuildError::Inconsistent(_))
    ));
    // A true header of another block.
    let other = recorded_json("update_block_0.json")
        .get("result")
        .expect("block")
        .clone();
    let substituted = execution_server(move |block| {
        *block = other.clone();
        block
            .as_object_mut()
            .expect("block object")
            .insert("transactions".into(), Value::Array(Vec::new()));
    });
    assert!(matches!(
        builder(&beacon_server, &substituted).bootstrap_at(&[1; 32]),
        Err(BuildError::Inconsistent(_))
    ));
}
