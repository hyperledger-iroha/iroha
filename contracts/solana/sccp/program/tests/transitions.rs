//! The shared destination scenarios (`committee_transitions_v1.json`, `specs/sccp.md` §11.4 item 5)
//! on the core of the Solana destination.
//!
//! The EVM rows run under the EVM profile. Solana has no inline entry points: a relayer puts
//! `SubmitCheckpoint` and the use in one transaction. The rows of those calls are replayed here
//! from the same core functions, in the order of §5.1.5.
mod common;
use common::*;
use sccp_solana::{
    bls::HINT_LEN,
    error::SccpError,
    machine::*,
    wire::{self, Hash, Header, X_LEN},
};
use serde_json::Value;
use std::collections::BTreeMap;

struct Certified {
    qc: Option<[u8; 116]>,
    header: Option<[u8; X_LEN]>,
    signature: Option<[u8; 96]>,
    hint: [u8; HINT_LEN],
    root: Hash,
    keys: Vec<u8>,
}

#[derive(Clone)]
struct Model {
    config: Config,
    destination: Hash,
    status: Status,
    checkpoints: BTreeMap<u64, (Hash, [u8; X_LEN])>,
    consumed: BTreeMap<u64, [u8; PAGE_BYTES]>,
    supply: u128,
}

type Outcome = Result<(), String>;

fn name(e: SccpError) -> String {
    format!("{e:?}")
}

impl Model {
    fn verify(&self, c: &Certified) -> Result<Verified, String> {
        let qc = c.qc.as_ref().ok_or("BadCertificate")?;
        let header = c.header.as_ref().ok_or("BadHeader")?;
        let signature = c.signature.as_ref().ok_or("BadCertificate")?;
        let certificate = Certificate {
            qc,
            header,
            signature,
            hint: &c.hint,
        };
        let height = u64::from_be_bytes(header[48..56].try_into().unwrap());
        verify_certificate(
            &self.config,
            &self.status.cur,
            &Committee {
                root: &c.root,
                keys: &c.keys,
            },
            &certificate,
            self.checkpoints.get(&height).map(|(id, _)| id),
        )
        .map_err(name)
    }

    /// `submitCheckpoints` over a batch: Solana puts one certificate in each instruction and the
    /// transaction is the batch. Returns whether anything changed.
    fn submit(&mut self, batch: &[&Certified], now_ms: u64) -> Outcome {
        if batch.len() > 16 {
            return Err("TooManyCertificates".into());
        }
        if batch.is_empty() {
            return Err("NothingToDo".into());
        }
        self.status.require_live(now_ms).map_err(name)?;
        let mut changed = false;
        for c in batch {
            let verified = self.verify(c)?;
            let height = verified.header.height;
            let stored = self.checkpoints.get(&height).map(|(id, _)| *id);
            match apply_checkpoint(&mut self.status, &verified, stored.as_ref(), now_ms) {
                Ok(Applied::Latched { .. }) => return Ok(()),
                Ok(Applied::Accepted {
                    new_checkpoint,
                    rotated,
                }) => {
                    changed = true;
                    if new_checkpoint {
                        self.checkpoints
                            .insert(height, (verified.id, c.header.unwrap()));
                    }
                    if rotated && !self.status.is_live(now_ms) {
                        return Ok(());
                    }
                }
                Err(SccpError::NothingToDo) => {}
                Err(e) => return Err(name(e)),
            }
        }
        changed.then_some(()).ok_or("NothingToDo".into())
    }

    fn inline(&mut self, c: &Certified, now_ms: u64) -> Result<Header, String> {
        let verified = self.verify(c)?;
        let height = verified.header.height;
        let stored = self.checkpoints.get(&height).map(|(id, _)| *id);
        if violation(&self.status.cur, &verified, stored.as_ref()) != 0 {
            return Err("LatchRequired".into());
        }
        self.checkpoints
            .entry(height)
            .or_insert((verified.id, c.header.unwrap()));
        self.status.cur.high = self.status.cur.high.max(height);
        self.status.require_live(now_ms).map_err(name)?;
        Ok(verified.header)
    }

    fn stored(&self, x: &[u8], now_ms: u64) -> Result<Header, String> {
        let x: &[u8; X_LEN] = x.try_into().map_err(|_| "BadHeader")?;
        let height = u64::from_be_bytes(x[48..56].try_into().unwrap());
        match self.checkpoints.get(&height) {
            Some((id, _)) if *id == wire::checkpoint_id(x) => {}
            _ => return Err("UnknownCheckpoint".into()),
        }
        use_checkpoint(&self.status, x, now_ms).map_err(name)
    }

    fn page(&mut self, nonce: u64) -> &mut [u8; PAGE_BYTES] {
        self.consumed
            .entry(nonce / PAGE_NONCES)
            .or_insert([0; PAGE_BYTES])
    }

    fn message(
        &mut self,
        x: &Header,
        proof: &Value,
        usage: Use,
        nonce: Option<u64>,
        now: u64,
    ) -> Outcome {
        with_message_proof(proof, |p| {
            let (transfer, _) = verify_message(
                &self.config,
                &ETHEREUM,
                &self.destination,
                &self.status,
                x,
                p,
                usage,
                now,
            )?;
            if nonce.is_some_and(|n| n != transfer.nonce) {
                return Err(SccpError::BadNonce);
            }
            let (nonce, amount) = (transfer.nonce, transfer.amount);
            consume(self.page(nonce), nonce, 1)?;
            if usage == Use::Mint {
                check_cap(&self.config, self.supply, amount)?;
                self.supply += amount;
            }
            self.status.count_operation();
            Ok(())
        })
        .map_err(name)
    }

    fn control(&mut self, x: &Header, proof: &Value, now_ms: u64) -> Outcome {
        with_control_proof(proof, |c| {
            apply_control(
                &self.config,
                &ETHEREUM,
                &self.destination,
                &mut self.status,
                x,
                c,
                now_ms,
            )
        })
        .map_err(name)
    }

    fn run(&mut self, step: &Value, pool: &BTreeMap<String, Certified>) -> Outcome {
        let now = u64_of(&step["now_ms"]);
        let one = || &pool[step["certificate"].as_str().unwrap()];
        let nonce = step.get("nonce").map(u64_of);
        let proof = &step["proof"];
        match step["call"].as_str().unwrap() {
            "views" => Ok(()),
            "submitCheckpoints" => {
                let ids = step["certificates"].as_array().unwrap();
                let batch: Vec<_> = ids.iter().map(|id| &pool[id.as_str().unwrap()]).collect();
                self.submit(&batch, now)
            }
            "finalizeFromTaira" => {
                let x = self.inline(one(), now)?;
                self.message(&x, proof, Use::Mint, None, now)
            }
            "voidExpired" => {
                let x = self.inline(one(), now)?;
                self.message(&x, proof, Use::VoidExpired, nonce, now)
            }
            "applyControl" => {
                let x = self.inline(one(), now)?;
                self.control(&x, proof, now)
            }
            "finalizeFromCheckpoint" => {
                let x = self.stored(&hex(&step["checkpoint"]["header"]), now)?;
                self.message(&x, proof, Use::Mint, None, now)
            }
            "voidExpiredFromCheckpoint" => {
                let x = self.stored(&hex(&step["checkpoint"]["header"]), now)?;
                self.message(&x, proof, Use::VoidExpired, nonce, now)
            }
            "applyControlFromCheckpoint" => {
                let x = self.stored(&hex(&step["checkpoint"]["header"]), now)?;
                self.control(&x, proof, now)
            }
            "voidFrozen" => {
                let (first, count) = (u64_of(&step["firstNonce"]), u64_of(&step["count"]));
                check_void_frozen(&self.status, first, count, now).map_err(name)?;
                consume(self.page(first), first, count).map_err(name)?;
                self.status.count_operation();
                Ok(())
            }
            other => panic!("unknown call {other}"),
        }
    }

    fn assert_state(&self, want: &Value, at: &str) {
        let c = &want["committee"];
        let cur = Current {
            root: array(&c["root"]),
            generation: u64_of(&c["generation"]),
            start: u64_of(&c["start"]),
            high: u64_of(&c["high"]),
            until_ms: u64_of(&c["until_ms"]),
        };
        assert_eq!(self.status.cur, cur, "{at}");
        assert_eq!(
            self.status.equivocated,
            want["equivocated"].as_bool().unwrap(),
            "{at}"
        );
        let p = &want["pause"];
        assert_eq!(
            self.status.parliament_paused,
            p["parliament_paused"].as_bool().unwrap(),
            "{at}"
        );
        assert_eq!(
            self.status.fast_pause_until_ms,
            u64_of(&p["fast_pause_until_ms"]),
            "{at}"
        );
        assert_eq!(
            self.status.control_nonce,
            u64_of(&p["control_nonce"]),
            "{at}"
        );
        assert_eq!(self.status.op_count, u64_of(&want["op_count"]), "{at}");
        assert_eq!(self.supply, number(&want["total_supply"]), "{at}");
        let stored: Vec<(u64, Hash)> = self
            .checkpoints
            .iter()
            .map(|(h, (id, _))| (*h, *id))
            .collect();
        let rows = want["checkpoints"].as_array().unwrap();
        let expected: Vec<(u64, Hash)> = rows
            .iter()
            .map(|r| (u64_of(&r["height"]), array(&r["id"])))
            .collect();
        assert_eq!(stored, expected, "{at}");
        let nonces: Vec<u64> = self
            .consumed
            .iter()
            .flat_map(|(page, bits)| {
                (0..PAGE_NONCES)
                    .filter(|i| bits[(*i / 8) as usize] & (1 << (i % 8)) != 0)
                    .map(move |i| page * PAGE_NONCES + i)
            })
            .collect();
        let expected: Vec<u64> = want["consumed"]
            .as_array()
            .unwrap()
            .iter()
            .map(u64_of)
            .collect();
        assert_eq!(nonces, expected, "{at}");
    }
}

fn pool(doc: &Value, instance: &Hash) -> BTreeMap<String, Certified> {
    doc["certificates"]
        .as_object()
        .unwrap()
        .iter()
        .filter(|(_, row)| row["evm"].is_object())
        .map(|(id, row)| {
            let evm = &row["evm"];
            let compressed = hex(&evm["committee"]);
            let root = wire::committee_root(&compressed);
            let qc: Option<[u8; 116]> = hex(&evm["qc"]).try_into().ok();
            let header: Option<[u8; X_LEN]> = hex(&evm["header"]).try_into().ok();
            let signature = compress(&hex(&evm["signature"]));
            let hint = match (&qc, &header) {
                (Some(q), Some(x)) => hint(instance, q, x),
                _ => [0; HINT_LEN],
            };
            // A committee that cannot be registered has no account. Its root still answers step 4.
            let keys = expand_committee(&root, &compressed).unwrap_or_default();
            (
                id.clone(),
                Certified {
                    qc,
                    header,
                    signature,
                    hint,
                    root,
                    keys,
                },
            )
        })
        .collect()
}

/// The 192-byte calldata form of §3.7 (`x.c0 ‖ x.c1 ‖ y.c0 ‖ y.c1`) as the compressed point.
fn compress(evm: &[u8]) -> Option<[u8; 96]> {
    if evm.len() != 192 {
        return None;
    }
    let mut out = [0u8; 96];
    if evm.iter().all(|b| *b == 0) {
        out[0] = 0xc0;
        return Some(out);
    }
    out[..48].copy_from_slice(&evm[48..96]);
    out[48..].copy_from_slice(&evm[..48]);
    // (p - 1) / 2, big-endian.
    let mut half = [0u8; 48];
    let p = sccp_solana::bls::constants::P;
    for bit in 0..380 {
        let from = bit + 1;
        if (p[from / 28] >> (from % 28)) & 1 == 1 {
            half[47 - bit / 8] |= 1 << (bit % 8);
        }
    }
    let (y0, y1) = (&evm[96..144], &evm[144..]);
    let larger = if y1.iter().any(|b| *b != 0) {
        y1 > &half[..]
    } else {
        y0 > &half[..]
    };
    out[0] |= 0x80 | if larger { 0x20 } else { 0 };
    Some(out)
}

/// Run the EVM scenarios of `doc[list]`, checking the state after every step. Returns the counts
/// and the steps whose outcome has another name.
fn replay(doc: &Value, list: &str) -> (usize, usize, Vec<String>) {
    let instance = array(&doc[list][0]["deployment"]["consensus_instance"]);
    let pool = pool(doc, &instance);
    let (mut scenarios, mut steps, mut differences) = (0, 0, Vec::new());
    for scenario in doc[list].as_array().unwrap() {
        if scenario["flavor"] != "evm" {
            continue;
        }
        scenarios += 1;
        let title = scenario["name"].as_str().unwrap();
        let d = &scenario["deployment"];
        let pin = &d["pin"];
        let config = Config {
            taira_network_id: array(&d["taira_network_id"]),
            consensus_instance: array(&d["consensus_instance"]),
            network_tag: ETHEREUM.tag,
            route_revision: u64_of(&d["route_revision"]) as u32,
            max_wrapped_supply: number(&d["max_wrapped_supply"]),
            generation: u64_of(&pin["generation"]),
            committee_root: array(&pin["committee_root"]),
            start_height: u64_of(&pin["start_height"]),
            until_ms: u64_of(&pin["until_ms"]),
        };
        assert_eq!(config.consensus_instance, instance);
        let mut model = Model {
            config,
            destination: array(&d["destination_word"]),
            status: config.initial(),
            checkpoints: BTreeMap::new(),
            consumed: BTreeMap::new(),
            supply: 0,
        };
        for (i, step) in scenario["steps"].as_array().unwrap().iter().enumerate() {
            steps += 1;
            let at = format!("{title}[{i}] {}", step["call"]);
            let mut next = model.clone();
            let got = next.run(step, &pool);
            if got.is_ok() {
                model = next;
            }
            let got = got.err().unwrap_or("ok".into());
            // `views` rows list return values and have no outcome.
            let want = step["expected"]["outcome"].as_str().unwrap_or("ok");
            if got != want {
                differences.push(format!("{at}: {got} instead of {want}"));
            }
            model.assert_state(&step["state_after"], &at);
        }
    }
    (scenarios, steps, differences)
}

#[test]
fn shared_evm_scenarios_have_the_same_outcomes_and_states() {
    let (scenarios, steps, differences) =
        replay(&fixture("committee_transitions_v1.json"), "scenarios");
    assert!(
        scenarios >= 32 && steps >= 138,
        "{scenarios} scenarios, {steps} steps"
    );
    assert_eq!(differences, EXPECTED_DIFFERENCES, "outcomes differ");
}

#[test]
fn shared_control_scenarios_have_the_same_outcomes_and_states() {
    let (scenarios, steps, differences) =
        replay(&fixture("control_v1.json"), "destination_effects");
    assert!(
        scenarios >= 10 && steps >= 20,
        "{scenarios} scenarios, {steps} steps"
    );
    assert_eq!(differences, Vec::<String>::new());
}

/// Refusals whose name differs because Solana encodes the same fault elsewhere.
const EXPECTED_DIFFERENCES: &[&str] = &[
    // A bad range is `BadRange`, as on TON.
    "expiry_then_refusal_then_void_frozen[6] \"voidFrozen\": BadRange instead of BadAmount",
    "expiry_then_refusal_then_void_frozen[7] \"voidFrozen\": BadRange instead of BadAmount",
    "expiry_then_refusal_then_void_frozen[8] \"voidFrozen\": BadRange instead of BadAmount",
    "void_frozen_range_before_frozen[0] \"voidFrozen\": BadRange instead of BadAmount",
    "void_frozen_range_before_frozen[1] \"voidFrozen\": BadRange instead of BadAmount",
    "void_frozen_range_before_frozen[2] \"voidFrozen\": BadRange instead of BadAmount",
    // The certificate's X is stored, so its signature is not read. These rows damage the EVM
    // forms of the signer keys and of the signature, which Solana does not take: it adds the
    // registered keys, and a compressed signature is decoded on the full path only, as on TON.
    "cheap_path_checks_encodings[1] \"submitCheckpoints\": NothingToDo instead of BadCommittee",
    "cheap_path_checks_encodings[2] \"submitCheckpoints\": NothingToDo instead of BadCommittee",
    "cheap_path_checks_encodings[3] \"submitCheckpoints\": NothingToDo instead of BadSignature",
];

#[test]
fn the_deployment_bounds_match() {
    let doc = fixture("committee_transitions_v1.json");
    let rows = doc["init_bounds"].as_array().unwrap();
    assert_eq!(rows.len(), 5);
    let base = Config {
        taira_network_id: [1; 32],
        consensus_instance: [2; 32],
        network_tag: 0x47,
        route_revision: 1,
        max_wrapped_supply: 1,
        generation: 1,
        committee_root: [3; 32],
        start_height: 1,
        until_ms: 0,
    };
    for row in rows {
        let config = Config {
            until_ms: u64_of(&row["until_ms"]),
            ..base
        };
        let got = config
            .check(u64_of(&row["now_ms"]))
            .map_or_else(name, |()| "ok".into());
        assert_eq!(got, row["expected"].as_str().unwrap(), "{}", row["label"]);
    }
    let good = Config {
        until_ms: 10,
        ..base
    };
    assert_eq!(good.check(9), Ok(()));
    for bad in [
        Config {
            taira_network_id: [0; 32],
            ..good
        },
        Config {
            consensus_instance: [0; 32],
            ..good
        },
        Config {
            route_revision: 0,
            ..good
        },
        Config {
            max_wrapped_supply: 0,
            ..good
        },
        Config {
            generation: 0,
            ..good
        },
        Config {
            committee_root: [0; 32],
            ..good
        },
        Config {
            start_height: 0,
            ..good
        },
    ] {
        assert_eq!(bad.check(9), Err(SccpError::BadConfig));
    }
}
