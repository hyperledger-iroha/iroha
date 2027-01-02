//! A beacon node that stands in for Sepolia's: it finalizes the newest block of a local EVM.
//!
//! The light client cannot tell it from the real one. It has Sepolia's genesis time, fork
//! schedule and domains and sync committees of 512 keys, whose signatures the production verifier
//! checks. Only the committees are made up, and the operator's bootstrap names the first of them.

use std::{
    collections::BTreeMap,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use eyre::{Result, bail, ensure, eyre};
use iroha_sccp::{
    ethereum_source::EthereumNativeLightClientBootstrapV1,
    test_support::ethereum::{
        SyntheticBeaconChainV1, SyntheticExecutionHeaderV1, SyntheticUpdateSpecV1,
        beacon_header_to_json, bootstrap_to_beacon_json, header_rlp_from_rpc_json,
        update_to_beacon_json,
    },
};
use norito::json::Value;

use crate::sccp_trial::{Answer, requests, serve};

const SLOTS_PER_PERIOD: u64 = 8_192;
const SYNC_COMMITTEE_SIZE: usize = 512;

struct BeaconNode {
    chain: SyntheticBeaconChainV1,
    evm: String,
    runtime: tokio::runtime::Runtime,
    /// The bootstraps of the headers that it called finalized, by their roots.
    bootstraps: BTreeMap<String, EthereumNativeLightClientBootstrapV1>,
}

impl BeaconNode {
    /// The newest block of the EVM and the slot in which the committee signs it.
    fn newest(&self) -> Result<(SyntheticExecutionHeaderV1, u64)> {
        let request = norito::json!({
            "jsonrpc": "2.0", "id": 1, "method": "eth_getBlockByNumber", "params": ["latest", false],
        });
        let body = self.runtime.block_on(async {
            reqwest::Client::new()
                .post(&self.evm)
                .header("Content-Type", "application/json")
                .body(norito::json::to_string(&request)?)
                .timeout(Duration::from_secs(10))
                .send()
                .await?
                .error_for_status()?
                .text()
                .await
                .map_err(eyre::Report::from)
        })?;
        let answer = norito::json::parse_value(&body)?;
        let block = answer
            .get("result")
            .filter(|block| !block.is_null())
            .ok_or_else(|| eyre!("the EVM has no newest block: {body}"))?;
        let execution = self.chain.register_header(&header_rlp_from_rpc_json(block));
        let now_ms = u64::try_from(SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis())?;
        let signed = self
            .chain
            .slot_at_unix_ms(now_ms)
            .max(self.chain.signature_slot_for(&execution));
        Ok((execution, signed))
    }

    fn answer(&mut self, target: &str) -> Result<Value> {
        let (path, query) = target.split_once('?').unwrap_or((target, ""));
        if path == "/eth/v1/beacon/headers/finalized" {
            let (execution, slot) = self.newest()?;
            let bootstrap = self.chain.bootstrap_wire(slot, &execution);
            let native = bootstrap.to_native()?;
            let header = native.header.beacon();
            let root = format!("0x{}", hex::encode(header.hash_tree_root()));
            self.bootstraps.insert(root.clone(), bootstrap);
            return Ok(norito::json!({
                "execution_optimistic": false,
                "finalized": true,
                "data": {
                    "root": root,
                    "canonical": true,
                    "header": {
                        "message": (beacon_header_to_json(header)),
                        "signature": (format!("0x{}", "00".repeat(96))),
                    },
                },
            }));
        }
        if let Some(root) = path.strip_prefix("/eth/v1/beacon/light_client/bootstrap/") {
            return self
                .bootstraps
                .get(root)
                .map(bootstrap_to_beacon_json)
                .ok_or_else(|| eyre!("unknown finalized header {root}"));
        }
        if path == "/eth/v1/beacon/light_client/finality_update" {
            let (execution, slot) = self.newest()?;
            return Ok(update_to_beacon_json(
                &self.chain.finality_update_for(execution, slot),
            ));
        }
        if path == "/eth/v1/beacon/light_client/updates" {
            let number = |name: &str| -> Result<u64> {
                query
                    .split('&')
                    .find_map(|pair| pair.strip_prefix(name)?.strip_prefix('='))
                    .ok_or_else(|| eyre!("no {name} in {target}"))?
                    .parse()
                    .map_err(Into::into)
            };
            let (finalized_execution, signature_slot) = self.newest()?;
            let current = signature_slot / SLOTS_PER_PERIOD;
            let (first, count) = (number("start_period")?, number("count")?);
            ensure!(
                first >= current,
                "the trial began before period {current}, and only its newest block is final"
            );
            // Any update of the period in progress teaches the committee of the next one.
            let update = self.chain.update(&SyntheticUpdateSpecV1 {
                attested_slot: signature_slot - 1,
                finalized_slot: signature_slot - 65,
                finalized_execution,
                signature_slot,
                include_next_committee: true,
                participants: SYNC_COMMITTEE_SIZE,
                signing_period: None,
                next_committee_period: None,
            });
            let served = first == current && count > 0;
            return Ok(Value::Array(
                served
                    .then(|| update_to_beacon_json(&update))
                    .into_iter()
                    .collect(),
            ));
        }
        bail!("unknown beacon route {target}")
    }
}

/// Serve the stand-in for the EVM behind `evm`, which may start later.
pub fn serve_beacon(evm: &str) -> Result<String> {
    let mut node = BeaconNode {
        chain: SyntheticBeaconChainV1::sepolia(),
        evm: evm.to_owned(),
        runtime: requests()?,
        bootstraps: BTreeMap::new(),
    };
    serve(move |target| {
        Ok(Answer {
            height: 0,
            content_type: "application/json",
            body: norito::json::to_vec(&node.answer(target)?)?,
        })
    })
}
