//! The shared encodings and negative rows of `fixtures/sccp` (`specs/sccp.md` §11.3–§11.4).
mod common;
use common::*;
use sccp_solana::{
    error::SccpError,
    machine::*,
    wire::{self, *},
};
use serde_json::Value;

fn rows<'a>(doc: &'a Value, list: &str) -> &'a [Value] {
    doc[list].as_array().unwrap()
}

/// The certificate of a row in its TON form, which has the compressed points that Solana takes.
/// A part of another length has no Solana encoding and is `BadInstruction` there.
fn check_row(row: &Value, doc: &Value) -> Result<(), String> {
    let (ton, pin) = (&row["ton"], &row["pin"]);
    let context = &doc["verification_context"];
    let mut qc = hex(&ton["qc_fixed_cell"]);
    qc.extend(
        u32::try_from(number(&ton["signers"]))
            .map_err(|_| "Length")?
            .to_be_bytes(),
    );
    let mut x = hex(&ton["x_head"]);
    x.extend(hex(&ton["x_tail"]));
    let signature: [u8; 96] = hex(&ton["signature"]).try_into().map_err(|_| "Length")?;
    let qc: [u8; QC_LEN] = qc.try_into().map_err(|_| "Length")?;
    let x: [u8; X_LEN] = x.try_into().map_err(|_| "Length")?;

    let named = pin.get("keys").filter(|k| k.is_array());
    let compressed = match named {
        Some(keys) => path(keys),
        None => path(&doc["committees"][row["committee"].as_str().unwrap()]["keys"]),
    };
    let config = Config {
        taira_network_id: array(&context["taira_network_id"]),
        consensus_instance: array(&context["consensus_instance"]),
        network_tag: ETHEREUM.tag,
        route_revision: 1,
        max_wrapped_supply: 1,
        generation: u64_of(&pin["generation"]),
        committee_root: array(&pin["committee_root"]),
        start_height: u64_of(&pin["start_height"]),
        until_ms: u64_of(&pin["until_ms"]),
    };
    let root = wire::committee_root(&compressed);
    let keys = expand_committee(&root, &compressed).map_err(|e| format!("registration: {e:?}"))?;
    let hint = hint(&config.consensus_instance, &qc, &x);
    let certificate = Certificate {
        qc: &qc,
        header: &x,
        signature: &signature,
        hint: &hint,
    };
    let committee = Committee {
        root: &root,
        keys: &keys,
    };
    let verified = verify_certificate(
        &config,
        &config.initial().cur,
        &committee,
        &certificate,
        None,
    );
    verified
        .map(|v| assert!(v.full))
        .map_err(|e| format!("{e:?}"))
}

#[test]
fn every_shared_certificate_has_its_outcome() {
    let doc = fixture("finality_v1.json");
    let rust = fixture("finality_rust_v1.json");
    let (mut checked, mut good) = (0, 0);
    for (doc, list) in [
        (&doc, "certificates"),
        (&doc, "negative_certificates"),
        (&doc, "flavor_specific_certificates"),
        (&rust, "negative_certificates"),
    ] {
        for row in rows(doc, list) {
            let label = row["label"].as_str().unwrap();
            let Some(want) = row["expected"]["ton"].as_str() else {
                continue; // damages an encoding that only EVM calldata has
            };
            let want = match label {
                // Key faults never reach a certificate: such a committee cannot be registered.
                "key_flag_infinity_0xc0"
                | "key_flag_uncompressed"
                | "signer_x_ge_p"
                | "signer_zero_coordinates"
                | "signer_key_outside_g1"
                | "signer_keys_outside_g1_cancelling" => "registration: BadCommittee",
                "retired_qc_extension"
                | "qc_length_115"
                | "header_length_220"
                | "ton_signature_length_95" => "Length",
                _ => want,
            };
            let got = check_row(row, doc).err().unwrap_or("ok".into());
            assert_eq!(got, want, "{label}");
            checked += 1;
            good += usize::from(got == "ok");
        }
    }
    assert_eq!((checked, good), (55, 13));
}

#[test]
fn headers_parse_exactly_when_the_reference_accepts_them() {
    let doc = fixture("finality_v1.json");
    for row in rows(&doc, "certificates") {
        let (x, f) = (hex(&row["evm"]["header"]), &row["header_fields"]);
        let h = Header::parse(&x).unwrap();
        assert_eq!(h.height, u64_of(&f["height"]));
        assert_eq!(h.timestamp_ms, u64_of(&f["timestamp_ms"]));
        assert_eq!(h.rotation, u64_of(&f["flags"]) == 3);
        assert_eq!(u128::from(h.message_count), number(&f["message_count"]));
        assert_eq!(h.sccp_root, array(&f["sccp_root"]));
        assert_eq!(h.history_size, u64_of(&f["history_size"]));
        assert_eq!(h.history_root, array(&f["history_root"]));
        assert_eq!(
            (h.generation, h.validity_ms),
            (u64_of(&f["generation"]), u64_of(&f["validity_ms"]))
        );
        assert_eq!(h.next_committee_root, array(&f["next_committee_root"]));
        assert_eq!(checkpoint_id(&x), array(&row["checkpoint_id"]));
        assert_eq!(
            commit_message(
                &[0x77; 32],
                &array(&row["evm"]["qc"]),
                &x.clone().try_into().unwrap()
            ),
            array(&row["m"])
        );
        for length in [0, 16, 220] {
            assert_eq!(Header::parse(&x[..length]), Err(SccpError::BadHeader));
        }
        let longer = [&x[..], &[0]].concat();
        assert_eq!(Header::parse(&longer), Err(SccpError::BadHeader));
    }
}

#[test]
fn payloads_and_message_ids_match() {
    let doc = fixture("payload_v1.json");
    let taira = array(&doc["taira_network_id"]);
    let mut seen = 0;
    for row in rows(&doc, "directions") {
        let label = row["label"].as_str().unwrap();
        let own = match label {
            "sora-taira->ethereum-mainnet" | "ethereum-mainnet->sora-taira" => &ETHEREUM,
            "sora-taira->solana-testnet" | "solana-testnet->sora-taira" => &SOLANA_TESTNET,
            _ => continue,
        };
        seen += 1;
        let payload = hex(&row["payload"]);
        let revision = u64_of(&row["route_revision"]) as u32;
        let inbound = label.ends_with("->sora-taira");
        let lane = lane(&taira, own, inbound);
        assert_eq!(lane.to_vec(), hex(&row["lane_bytes"]), "{label}");
        assert_eq!(
            message_id(&lane, &payload),
            array(&row["message_id"]),
            "{label}"
        );
        let (nonce, amount) = (u64_of(&row["nonce"]), number(&row["amount"]));
        let (sender, recipient) = (hex(&row["sender"]), hex(&row["recipient"]));
        if inbound {
            assert_eq!(
                inbound_payload(own, revision, nonce, amount, &sender, &recipient),
                payload
            );
            assert_eq!(
                parse_outbound(&payload, own, revision),
                Err(SccpError::BadPayload)
            );
        } else {
            let deadline_ms = u64_of(&row["deadline_ms"]);
            let want = Transfer {
                nonce,
                deadline_ms,
                amount,
                recipient: &recipient,
            };
            assert_eq!(parse_outbound(&payload, own, revision), Ok(want), "{label}");
            assert_eq!(
                parse_outbound(&payload, own, revision + 1),
                Err(SccpError::BadPayload)
            );
            let other = if own == &ETHEREUM {
                &SOLANA_TESTNET
            } else {
                &ETHEREUM
            };
            assert_eq!(
                parse_outbound(&payload, other, revision),
                Err(SccpError::BadPayload)
            );
        }
    }
    assert!(seen >= 2);
    for row in rows(&doc, "rejected_payloads") {
        let label = row["label"].as_str().unwrap();
        let payload = hex(&row["payload"]);
        for own in [&ETHEREUM, &SOLANA_TESTNET] {
            // A zero recipient is `BadRecipient`, which `verify_message` reports.
            let got = parse_outbound(&payload, own, 1);
            let zero = got
                .as_ref()
                .is_ok_and(|t| t.recipient.iter().all(|b| *b == 0));
            assert!(
                got.is_err() || (zero && row["error"] == "BadRecipient"),
                "{label}"
            );
        }
    }
}

#[test]
fn the_largest_amount_is_a_u64() {
    let mut payload = inbound_payload(&SOLANA_TESTNET, 1, 0, 1, &[9; 32], b"home");
    // The same fields outbound: domains, deadline, codecs and accounts.
    let outbound = |amount: u128| {
        let mut p = vec![2, 1, 0, 0, 0, 0, 0, 0, 0, 8];
        p.extend([0; 8]);
        p.extend(1u32.to_be_bytes());
        p.extend(5u64.to_be_bytes());
        p.extend([0; 4]);
        p.extend(b"\x01\x00\x03xor");
        p.extend(amount.to_be_bytes());
        p.extend(b"\x03\x00\x04home\x08\x00\x20");
        p.extend([9; 32]);
        p.extend(b"\x01\x00\x18taira_solana_testnet_xor");
        p
    };
    let max = u128::from(u64::MAX);
    assert_eq!(
        parse_outbound(&outbound(max), &SOLANA_TESTNET, 1)
            .unwrap()
            .amount,
        max
    );
    for amount in [0, max + 1, u128::MAX] {
        assert_eq!(
            parse_outbound(&outbound(amount), &SOLANA_TESTNET, 1),
            Err(SccpError::BadPayload)
        );
    }
    payload.push(0);
    assert!(parse_outbound(&payload, &SOLANA_TESTNET, 1).is_err());
}

#[test]
fn commitment_and_history_trees_match() {
    let doc = fixture("commitment_tree_v1.json");
    let leaves: Vec<Hash> = rows(&doc, "leaves").iter().map(array).collect();
    let mut paths = 0;
    for tree in rows(&doc, "trees") {
        let (count, root) = (u64_of(&tree["count"]), Some(array(&tree["root"])));
        for (i, siblings) in rows(tree, "paths").iter().enumerate() {
            if siblings.is_null() {
                continue;
            }
            let (row, index) = match siblings.get("index") {
                Some(index) => (&siblings["path"], u64_of(index)),
                None => (siblings, i as u64),
            };
            let siblings = path(row);
            let leaf = leaves[index as usize];
            assert_eq!(
                merkle_root(leaf, index, count, &siblings),
                root,
                "{count}/{index}"
            );
            paths += 1;
            // A path of another length has no root.
            assert_eq!(
                merkle_root(leaf, index, count, &[&siblings[..], &[0; 32]].concat()),
                None
            );
            if let Some(shorter) = siblings.len().checked_sub(32) {
                assert_eq!(merkle_root(leaf, index, count, &siblings[..shorter]), None);
            }
            assert_eq!(merkle_root(leaf, count, count, &siblings), None);
        }
    }
    assert!(paths > 40, "{paths} paths");
    for row in rows(&doc, "negatives") {
        let got = merkle_root(
            array(&row["leaf"]),
            u64_of(&row["index"]),
            u64_of(&row["count"]),
            &path(&row["path"]),
        );
        assert_ne!(got, Some(array(&row["expected_root"])), "{}", row["label"]);
        let computed = row["result"].get("computed_root").map(array);
        assert_eq!(got, computed, "{}", row["label"]);
    }

    let doc = fixture("history_v1.json");
    let leaves: Vec<Hash> = rows(&doc, "leaves")
        .iter()
        .map(|r| {
            let leaf = history_leaf(
                u64_of(&r["height"]),
                &array(&r["sccp_root"]),
                u64_of(&r["message_count"]) as u32,
            );
            assert_eq!(leaf, array(&r["leaf"]));
            leaf
        })
        .collect();
    for size in rows(&doc, "sizes") {
        for (i, siblings) in rows(size, "paths").iter().enumerate() {
            let root = merkle_root(leaves[i], i as u64, u64_of(&size["size"]), &path(siblings));
            assert_eq!(root, Some(array(&size["root"])));
        }
    }
}

#[test]
fn control_leaves_and_refusals_match() {
    let doc = fixture("control_v1.json");
    let taira: Hash = array(&doc["taira_network_id"]);
    let config = Config {
        taira_network_id: taira,
        consensus_instance: [1; 32],
        network_tag: ETHEREUM.tag,
        route_revision: 1,
        max_wrapped_supply: 1,
        generation: 1,
        committee_root: [1; 32],
        start_height: 1,
        until_ms: 1_000,
    };
    let word: Hash = array(&doc["destination_words"]["ethereum-mainnet"]);
    let block = BlockRef {
        height: 5,
        sccp_root: ZERO,
        message_count: 1,
        history_index: 0,
        history_path: &[],
    };
    let control = |r: &Value| ControlProof {
        control_nonce: u64_of(&r["control_nonce"]),
        track: number(&r["track"]) as u8,
        parliament_paused: number(&r["parliament_paused"]) as u8,
        fast_pause_until_ms: u64_of(&r["fast_pause_until_ms"]),
        certificate_id: array(&r["certificate_id"]),
        effect_hash: array(&r["effect_hash"]),
        leaf_index: 0,
        path: &[],
        block,
    };
    let mut leaves = 0;
    for row in rows(&doc, "controls")
        .iter()
        .chain(rows(&doc, "spec_examples"))
    {
        if row["target"] != "ethereum-mainnet" && row["target"] != "solana-testnet" {
            continue;
        }
        let own = if row["target"] == "solana-testnet" {
            &SOLANA_TESTNET
        } else {
            &ETHEREUM
        };
        let revision = u64_of(&row["route_revision"]) as u32;
        let leaf = control(row).leaf(
            &lane(&taira, own, false),
            &array(&row["destination_word"]),
            revision,
        );
        assert_eq!(leaf, array(&row["leaf"]));
        leaves += 1;
    }
    assert!(leaves > 5, "{leaves}");
    // The refusals of a leaf that Taira certified against its own recording rules.
    for row in rows(&doc, "rejected") {
        let Some(want) = row["destination"].as_str() else {
            continue;
        };
        let mut proof = control(row);
        proof.block.sccp_root = array(&row["unchecked_leaf"]);
        let header = Header {
            network_id: taira,
            height: 5,
            timestamp_ms: 1,
            rotation: false,
            message_count: 1,
            sccp_root: proof.block.sccp_root,
            history_size: 0,
            history_root: ZERO,
            generation: 1,
            committee_root: [1; 32],
            validity_ms: 0,
            next_committee_root: ZERO,
        };
        let mut status = config.initial();
        let got = apply_control(&config, &ETHEREUM, &word, &mut status, &header, &proof, 1);
        assert_eq!(format!("{:?}", got.unwrap_err()), want, "{}", row["label"]);
        assert_eq!(status, config.initial(), "{}", row["label"]);
    }
}
