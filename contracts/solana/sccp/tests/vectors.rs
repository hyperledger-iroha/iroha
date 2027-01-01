//! Replays the vectors of the independent Python reference on the state machine.

mod common;

use std::collections::{BTreeMap, BTreeSet};

use common::{certificate, instruction, keys, params, Json};
use sccp_taira_xor_solana::{
    hash::{hash_to_g2, hints, HINT_LEN},
    processor::tag,
    record::{checkpoint_id, CHECKPOINT, MINT, VOID},
    route::{params_hash, Certificate, Route, View, STATE_LEN},
    sys,
    wire::{transfer_leaf, Control, LeafProof, Reader, HEADER_LEN},
    Error,
};

#[test]
fn hash_to_the_curve_matches_the_reference() {
    for row in Json::read("solana_v1.json").get("hash_to_g2").list() {
        let (message, expected) = (row.get("message").array(), row.get("point").array::<192>());
        let given: [u8; HINT_LEN] = row.get("hints").array();
        assert_eq!(hash_to_g2(&message, &given), Ok(expected));
        let own = hints::for_message(&message).expect("hints");
        assert_eq!(
            hash_to_g2(&message, &own),
            Ok(expected),
            "hints of the wallet function"
        );
        for at in (0..HINT_LEN).step_by(37).chain([HINT_LEN - 1]) {
            let mut changed = given;
            changed[at] ^= 1;
            assert_eq!(
                hash_to_g2(&message, &changed),
                Err(Error::BadHint),
                "byte {at}"
            );
        }
        let mut other = message;
        other[0] ^= 1;
        assert_eq!(
            hash_to_g2(&other, &given),
            Err(Error::BadHint),
            "hints of another message"
        );
    }
}

#[test]
fn hash_to_the_curve_matches_blst() {
    for seed in 0..64_u8 {
        let message = sys::sha256(&[b"blst comparison", &[seed]]);
        let mut expected = [0_u8; 192];
        // SAFETY: every pointer names a live value of the size the function expects.
        unsafe {
            let mut point = blst::blst_p2::default();
            let dst = sccp_taira_xor_solana::hash::DST_SIG;
            blst::blst_hash_to_g2(
                &mut point,
                message.as_ptr(),
                message.len(),
                dst.as_ptr(),
                dst.len(),
                std::ptr::null(),
                0,
            );
            blst::blst_p2_serialize(expected.as_mut_ptr(), &point);
        }
        assert_eq!(
            hash_to_g2(&message, &hints::for_message(&message).expect("hints")),
            Ok(expected)
        );
    }
}

#[test]
fn addresses_and_messages_match_the_reference() {
    let vectors = Json::read("solana_v1.json");
    let addresses = vectors.get("addresses");
    let program: [u8; 32] = addresses.get("program").array();
    let route: [u8; 32] = addresses.get("route").array();
    let hash = params_hash(&addresses.get("params").array());
    let find = |seeds: &[&[u8]]| sys::find_address(seeds, &program).expect("an address");
    let number = |key: &str| u8::try_from(addresses.get(key).number()).expect("u8");
    assert_eq!(find(&[b"route", &hash]), (route, number("route_bump")));
    assert_eq!(
        find(&[b"mint", &route]),
        (addresses.get("mint").array(), number("mint_bump"))
    );
    assert_eq!(
        find(&[b"inbound", &route, &1_u64.to_be_bytes()]).0,
        addresses.get("inbound_1").array()
    );
    assert_eq!(
        find(&[b"checkpoint", &route, &1000_u64.to_be_bytes()]).0,
        addresses.get("checkpoint_1000").array()
    );
    let owner: [u8; 32] = vectors.get("burns").list()[0].get("sender").array();
    assert_eq!(
        find(&[b"burn", &route, &owner, &7_u64.to_be_bytes()]).0,
        addresses.get("burn_7").array()
    );

    let leaf = vectors.get("transfer_leaf");
    assert_eq!(
        transfer_leaf(&leaf.get("message_id").array(), &route),
        leaf.get("leaf").array()
    );

    // The first scenario deploys the route that the burns name.
    let deployment = vectors.get("scenarios").list()[0].get("deployment");
    let until = deployment.get("pin").get("until_ms").number();
    let mut destination = Destination::deploy(deployment, until - 1);
    for row in vectors.get("burns").list() {
        let mut state = Route::open(&mut destination.state).expect("a route");
        let mut burn = |used| {
            state.burn(
                &row.get("sender").array(),
                row.get("amount").number(),
                (row.get("nonce").number(), used),
                &row.get("recipient").bytes(),
                row.get("now_ms").number(),
            )
        };
        assert_eq!(burn(true), Err(Error::BadNonce));
        let record = burn(false).expect("a burn");
        assert_eq!(record, row.get("record").bytes());
        assert_eq!(record[48..80], row.get("message_id").bytes());
        assert_eq!(record[80..], row.get("payload").bytes());
        assert_eq!(checkpoint_id(&record), None);
    }
}

/// One route with its other accounts and token supply, changed only by calls that succeed.
#[derive(Clone)]
struct Destination {
    state: Vec<u8>,
    checkpoints: BTreeMap<u64, Vec<u8>>,
    inbound: BTreeMap<u64, Vec<u8>>,
    supply: u64,
}

impl Destination {
    fn deploy(deployment: &Json, now_ms: u64) -> Self {
        let mut state = vec![0; STATE_LEN];
        let own = deployment.get("destination_word").array();
        let keys = keys(deployment.get("pin").get("keys"));
        Route::init(
            &mut state,
            &params(deployment),
            &keys,
            (&own, 255),
            (&[9; 32], 254),
            now_ms,
        )
        .expect("a deployment");
        Self {
            state,
            checkpoints: BTreeMap::new(),
            inbound: BTreeMap::new(),
            supply: 0,
        }
    }

    /// Runs an instruction and returns the record that it leaves.
    fn call(&mut self, data: &[u8], now_ms: u64) -> Result<Option<Vec<u8>>, Error> {
        let mut next = self.clone();
        let record = next.apply(data, now_ms)?;
        *self = next;
        Ok(record)
    }

    fn apply(&mut self, data: &[u8], now_ms: u64) -> Result<Option<Vec<u8>>, Error> {
        let mut reader = Reader::new(&data[1..], Error::BadInstruction);
        let mut state = std::mem::take(&mut self.state);
        let mut route = Route::open(&mut state)?;
        // As the program: the checkpoint of the height that the given header names.
        let height = |header: &[u8; HEADER_LEN]| {
            u64::from_be_bytes(header[48..56].try_into().expect("eight bytes"))
        };
        let stored = |header: &[u8; HEADER_LEN]| {
            let record = self.checkpoints.get(&height(header))?;
            Some(*checkpoint_id(record).expect("a checkpoint"))
        };
        let mut inbound = None;
        let record = match data[0] {
            tag::SUBMIT => {
                let certificate = Certificate::read(&mut reader)?;
                let stored = stored(certificate.header);
                let new = route.submit(&certificate, reader.rest(), stored.as_ref(), now_ms)?;
                if let Some(record) = &new {
                    let height = height(certificate.header);
                    let old = self.checkpoints.insert(height, record.clone());
                    assert!(old.is_none() && record.starts_with(CHECKPOINT));
                }
                new
            }
            tag::FINALIZE | tag::VOID_EXPIRED => {
                let header = reader.array()?;
                let proof = LeafProof::read(&mut reader)?;
                let payload = reader.rest();
                let mut nonce = [0; 8];
                nonce.copy_from_slice(&payload[10..18]);
                let nonce = u64::from_be_bytes(nonce);
                let stored = stored(header);
                let proven = (header, stored.as_ref());
                let used = self.inbound.contains_key(&nonce);
                let record = if data[0] == tag::FINALIZE {
                    let (transfer, record) =
                        route.finalize(proven, payload, &proof, used, self.supply, now_ms)?;
                    self.supply += transfer.amount;
                    assert!(record.starts_with(MINT));
                    record
                } else {
                    let record = route.void_expired(proven, payload, &proof, used, now_ms)?;
                    assert!(record.starts_with(VOID));
                    record
                };
                inbound = Some(nonce);
                Some(record)
            }
            tag::VOID_FROZEN => {
                let nonce = reader.u64()?;
                let used = self.inbound.contains_key(&nonce);
                inbound = Some(nonce);
                Some(route.void_frozen(nonce, used, now_ms)?)
            }
            tag::APPLY_CONTROL => {
                let header = reader.array()?;
                let control = Control::read(&mut reader)?;
                let proof = LeafProof::read(&mut reader)?;
                let stored = stored(header);
                route.apply_control((header, stored.as_ref()), &control, &proof, now_ms)?;
                None
            }
            other => panic!("tag {other}"),
        };
        if let (Some(nonce), Some(record)) = (inbound, &record) {
            assert!(self.inbound.insert(nonce, record.clone()).is_none());
        }
        self.state = state;
        Ok(record)
    }

    fn view(&mut self) -> View {
        Route::open(&mut self.state).expect("a route").view()
    }

    fn check(&mut self, expected: &Json, place: &str) {
        let committee = expected.get("committee");
        let pause = expected.get("pause");
        let checkpoints: BTreeMap<u64, [u8; 32]> = expected
            .get("checkpoints")
            .list()
            .iter()
            .map(|row| (row.get("height").number(), row.get("id").array()))
            .collect();
        let stored: BTreeMap<u64, [u8; 32]> = self
            .checkpoints
            .iter()
            .map(|(height, record)| (*height, *checkpoint_id(record).expect("a checkpoint")))
            .collect();
        assert_eq!(stored, checkpoints, "{place}");
        let view = self.view();
        let wanted = View {
            root: committee.get("root").array(),
            keys: committee
                .find("keys")
                .map_or_else(|| view.keys.clone(), keys),
            generation: committee.get("generation").number(),
            start: committee.get("start").number(),
            high: committee.get("high").number(),
            until_ms: committee.get("until_ms").number(),
            equivocated: expected.get("equivocated").flag(),
            parliament_paused: pause.get("parliament_paused").flag(),
            fast_pause_until_ms: pause.get("fast_pause_until_ms").number(),
            control_nonce: pause.get("control_nonce").number(),
            operations: expected.get("op_count").number(),
        };
        assert_eq!(view, wanted, "{place}");
        assert_eq!(
            self.supply,
            expected.get("total_supply").number(),
            "{place}"
        );
        let consumed: BTreeSet<u64> = expected
            .find("consumed")
            .map_or(&[][..], Json::list)
            .iter()
            .map(Json::number)
            .collect();
        let used: BTreeSet<u64> = self.inbound.keys().copied().collect();
        assert_eq!(used, consumed, "{place}");
    }
}

fn outcome<T>(result: &Result<T, Error>) -> String {
    match result {
        Ok(_) => "ok".to_owned(),
        Err(error) => format!("{error:?}"),
    }
}

/// The names of the SCCP events that a step logged or should log.
fn event_names(step: &Json) -> Vec<String> {
    let expected = step.get("expected").get("events").list();
    let name = |event: &Json| event.get("event").text().to_owned();
    expected.iter().map(name).collect()
}

#[test]
fn scenarios_match_the_reference() {
    let vectors = Json::read("solana_v1.json");
    let mut steps = 0;
    for scenario in vectors.get("scenarios").list() {
        let deployment = scenario.get("deployment");
        let instance = deployment.get("consensus_instance").array();
        let mut destination = Destination::deploy(
            deployment,
            deployment.get("pin").get("until_ms").number() - 1,
        );
        destination.check(scenario.get("initial_state"), "the initial state");
        for (index, step) in scenario.get("steps").list().iter().enumerate() {
            let place = format!(
                "{} step {index} ({})",
                scenario.get("name").text(),
                step.get("call").text()
            );
            let data = instruction(&vectors, &instance, step);
            sys::take_log();
            let result = destination.call(&data, step.get("now_ms").number());
            let events: Vec<String> = sys::take_log()
                .into_iter()
                .map(|event| String::from_utf8(event[0].clone()).expect("a name"))
                .collect();
            assert_eq!(
                outcome(&result),
                step.get("expected").get("outcome").text(),
                "{place}"
            );
            if let Ok(record) = result {
                assert_eq!(events, event_names(step), "{place}");
                let expected = step.get("expected").find("record").map(Json::bytes);
                assert_eq!(record, expected, "{place}");
            }
            destination.check(step.get("state_after"), &place);
            steps += 1;
        }
    }
    assert!(steps > 100, "only {steps} steps");
}

/// The committee state machine does not depend on the external chain: every row of the shared file
/// that only submits certificates, and that a destination with stored keys can run, applies here.
#[test]
fn shared_committee_transitions_match() {
    let vectors = Json::read("committee_transitions_v1.json");
    let mut replayed = 0;
    for scenario in vectors.get("scenarios").list() {
        let steps = scenario.get("steps").list();
        let ton = scenario.get("flavor").text() == "ton";
        let submits_only = steps
            .iter()
            .all(|step| matches!(step.get("call").text(), "sccp_checkpoint" | "views"));
        if !(ton && submits_only || !ton && scenario.get("ton_replayable").flag()) {
            continue;
        }
        let deployment = scenario.get("deployment");
        let instance = deployment.get("consensus_instance").array();
        let mut destination = Destination::deploy(
            deployment,
            deployment.get("pin").get("until_ms").number() - 1,
        );
        for (index, step) in steps.iter().enumerate() {
            let place = format!("{} step {index}", scenario.get("name").text());
            if step.get("call").text() != "views" {
                let entry = vectors
                    .get("certificates")
                    .get(step.get("certificates").list()[0].text());
                let mut data = vec![tag::SUBMIT];
                data.extend(certificate(
                    &instance,
                    entry.get("evm"),
                    entry.get("ton").get("signature"),
                ));
                let following = step
                    .find("next_keys")
                    .map_or_else(|| entry.get("ton_next_keys"), |keys| &keys.list()[0]);
                if !following.is_null() {
                    data.extend(keys(
                        vectors.get("committees").get(following.text()).get("keys"),
                    ));
                }
                let result = destination.call(&data, step.get("now_ms").number());
                assert_eq!(
                    outcome(&result),
                    step.get("expected").get("outcome").text(),
                    "{place}"
                );
            }
            destination.check(step.get("state_after"), &place);
        }
        replayed += 1;
    }
    assert!(replayed > 10, "only {replayed} scenarios");
}

#[test]
fn deployment_bounds_match() {
    let vectors = Json::read("solana_v1.json");
    let deployment = vectors.get("scenarios").list()[0].get("deployment");
    let keys = keys(deployment.get("pin").get("keys"));
    let init = |params: &[u8; 132], keys: &[u8], now_ms| {
        Route::init(
            &mut vec![0; STATE_LEN],
            params,
            keys,
            (&[1; 32], 1),
            (&[2; 32], 2),
            now_ms,
        )
        .map(|_| ())
    };
    let good = params(deployment);
    for row in Json::read("committee_transitions_v1.json")
        .get("init_bounds")
        .list()
    {
        let mut params = good;
        params[124..].copy_from_slice(&row.get("until_ms").number().to_be_bytes());
        let result = init(&params, &keys, row.get("now_ms").number());
        assert_eq!(
            outcome(&result),
            row.get("expected").text(),
            "{}",
            row.get("label").text()
        );
    }
    let now = deployment.get("pin").get("until_ms").number() - 1;
    assert_eq!(init(&good, &keys, now), Ok(()));
    // Network id, instance, revision, supply cap, generation, committee root, start height.
    for range in [0..32, 32..64, 64..68, 68..76, 76..84, 84..116, 116..124] {
        let mut params = good;
        params[range.clone()].fill(0);
        assert_eq!(
            init(&params, &keys, now),
            Err(Error::BadConfig),
            "{range:?}"
        );
    }
    assert_eq!(init(&good, &keys[48..], now), Err(Error::BadCommittee));
    let mut swapped = keys[48..96].to_vec();
    swapped.extend_from_slice(&keys[..48]);
    swapped.extend_from_slice(&keys[96..]);
    assert_eq!(init(&good, &swapped, now), Err(Error::BadCommittee));
}

#[test]
fn syscall_numbers_match_the_loader() {
    // The numbers of `solana-define-syscall`, one name per length modulo 4.
    for (name, number) in [
        ("abort", 0xb6fc_1a11_u32),
        ("sol_log_", 0x2075_59bd),
        ("sol_sha256", 0x11f4_9d86),
        ("sol_memcpy_", 0x717c_c4a3),
    ] {
        assert_eq!(sccp_taira_xor_solana::sys::code(name), number, "{name}");
    }
}
