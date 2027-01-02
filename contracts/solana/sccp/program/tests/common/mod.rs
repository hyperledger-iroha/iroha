//! Access to the fixtures that Rust, Solidity and Tolk already share.
#![allow(dead_code)]
use sccp_solana::{
    bls::{HINT_LEN, host},
    wire::{self, BlockRef, ControlProof, MessageProof, Profile},
};
use serde_json::Value;
use std::path::Path;

/// `ethereum-mainnet` (§2.1–§2.3). The shared rows are written for it, and the core takes the
/// profile as an argument, so the same rows run here.
pub const ETHEREUM: Profile = Profile {
    tag: 0x41,
    identity: {
        let mut word = [0; 32];
        word[31] = 1;
        word
    },
    domain: 1,
    account_codec: 2,
    account_len: 20,
    max_amount: u128::MAX,
    route_id: b"taira_eth_xor",
    token_name: "",
    token_symbol: "",
};

pub fn fixture(name: &str) -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../../fixtures/sccp")
        .join(name);
    serde_json::from_slice(&std::fs::read(&path).unwrap_or_else(|e| panic!("{path:?}: {e}")))
        .unwrap()
}

pub fn hex(v: &Value) -> Vec<u8> {
    let s = v
        .as_str()
        .unwrap_or_else(|| panic!("not a string: {v}"))
        .trim_start_matches("0x");
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

pub fn array<const N: usize>(v: &Value) -> [u8; N] {
    hex(v)
        .try_into()
        .unwrap_or_else(|b: Vec<u8>| panic!("{} bytes, expected {N}", b.len()))
}

/// Numbers are JSON integers or decimal strings.
pub fn number(v: &Value) -> u128 {
    v.as_u64()
        .map(u128::from)
        .unwrap_or_else(|| v.as_str().unwrap().parse().unwrap())
}

pub fn u64_of(v: &Value) -> u64 {
    number(v).try_into().unwrap()
}

pub fn path(v: &Value) -> Vec<u8> {
    v.as_array().unwrap().iter().flat_map(hex).collect()
}

pub fn with_message_proof<T>(v: &Value, f: impl FnOnce(&MessageProof) -> T) -> T {
    let (payload, leaf_path, history) = (
        hex(&v["payload"]),
        path(&v["path"]),
        path(&v["block"]["historyPath"]),
    );
    f(&MessageProof {
        payload: &payload,
        leaf_index: u64_of(&v["leafIndex"]) as u32,
        path: &leaf_path,
        block: block(&v["block"], &history),
    })
}

pub fn with_control_proof<T>(v: &Value, f: impl FnOnce(&ControlProof) -> T) -> T {
    let (leaf_path, history) = (path(&v["path"]), path(&v["block"]["historyPath"]));
    f(&ControlProof {
        control_nonce: u64_of(&v["controlNonce"]),
        track: u64_of(&v["track"]) as u8,
        parliament_paused: v["parliamentPaused"].as_bool().unwrap().into(),
        fast_pause_until_ms: u64_of(&v["fastPauseUntilMs"]),
        certificate_id: array(&v["certificateId"]),
        effect_hash: array(&v["effectHash"]),
        leaf_index: u64_of(&v["leafIndex"]) as u32,
        path: &leaf_path,
        block: block(&v["block"], &history),
    })
}

fn block<'a>(v: &Value, history: &'a [u8]) -> BlockRef<'a> {
    BlockRef {
        height: u64_of(&v["height"]),
        sccp_root: array(&v["sccpRoot"]),
        message_count: u64_of(&v["messageCount"]) as u32,
        history_index: u64_of(&v["historyIndex"]),
        history_path: history,
    }
}

/// The hint a relayer attaches to a certificate.
pub fn hint(instance: &[u8; 32], qc: &[u8; 116], x: &[u8; 221]) -> [u8; HINT_LEN] {
    host::hint(&wire::commit_message(instance, qc, x)).unwrap()
}
