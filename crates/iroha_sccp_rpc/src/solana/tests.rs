//! Decoding of JSON-RPC answers. `tests/transport/solana.rs` covers the requests.

use super::*;

fn json(text: &str) -> Value {
    norito::json::parse_value(text).expect("JSON")
}

fn text(key: u8) -> String {
    base58::encode(&[key; 32])
}

#[test]
fn a_transaction_lists_outer_and_inner_instructions_with_loaded_accounts() {
    let answer = format!(
        r#"{{"slot":7,"blockTime":null,"version":0,
            "transaction":{{"signatures":["s"],"message":{{
                "accountKeys":["{}","{}"],"recentBlockhash":"{}",
                "instructions":[{{"programIdIndex":1,"accounts":[0,2],"data":"B","stackHeight":1}}]}}}},
            "meta":{{"err":null,"loadedAddresses":{{"writable":["{}"],"readonly":["{}"]}},
                "innerInstructions":[{{"index":0,"instructions":[
                    {{"programIdIndex":3,"accounts":[],"data":""}}]}}]}}}}"#,
        text(1),
        text(2),
        text(9),
        text(3),
        text(4),
    );
    assert_eq!(
        decode_transaction(&json(&answer)).expect("transaction"),
        SolanaTransaction {
            slot: 7,
            instructions: Some(vec![
                SolanaInstruction {
                    program: [2; 32],
                    accounts: vec![[1; 32], [3; 32]],
                    data: vec![10],
                },
                SolanaInstruction {
                    program: [4; 32],
                    accounts: Vec::new(),
                    data: Vec::new(),
                },
            ]),
        }
    );
    // Version 1 has the same form, a later one may have any.
    let next = answer.replace(r#""version":0"#, r#""version":1"#);
    assert_eq!(
        decode_transaction(&json(&next)).expect("version 1"),
        decode_transaction(&json(&answer)).expect("version 0")
    );
    assert_eq!(
        decode_transaction(&json(r#"{"slot":7,"version":2,"transaction":[]}"#)).expect("later"),
        SolanaTransaction {
            slot: 7,
            instructions: None,
        }
    );
    let unknown = answer.replace(r#""accounts":[0,2]"#, r#""accounts":[0,4]"#);
    assert!(decode_transaction(&json(&unknown)).is_err(), "account 4");
    let digits = answer.replace(r#""data":"B""#, r#""data":"0""#);
    assert!(decode_transaction(&json(&digits)).is_err(), "base58 data");
    let no_meta = answer.replace(r#""meta""#, r#""other""#);
    assert!(decode_transaction(&json(&no_meta)).is_err(), "no meta");
}

#[test]
fn signatures_tell_which_transactions_failed() {
    let answer = json(
        r#"[{"signature":"b","slot":9,"err":{"InstructionError":[0,"Custom"]},"memo":null},
            {"signature":"a","slot":8,"err":null}]"#,
    );
    let page = decode_signatures(&answer, 2).expect("page");
    assert_eq!(
        page,
        [("b", 9, true), ("a", 8, false)].map(|(signature, slot, failed)| SolanaSignature {
            signature: signature.to_owned(),
            slot,
            failed,
        })
    );
    assert!(decode_signatures(&answer, 1).is_err(), "over the limit");
    assert!(decode_signatures(&json("{}"), 2).is_err());
    assert!(decode_signatures(&json(r#"[{"slot":8,"err":null}]"#), 2).is_err());
}

#[test]
fn accounts_keep_their_order_and_gaps() {
    let answer = format!(
        r#"{{"context":{{"slot":1}},"value":[null,
            {{"owner":"{}","data":["AQID","base64"],"lamports":1,"space":3}}]}}"#,
        text(5)
    );
    assert_eq!(
        decode_accounts(&json(&answer)).expect("accounts"),
        [
            None,
            Some(SolanaAccount {
                owner: [5; 32],
                data: vec![1, 2, 3],
            })
        ]
    );
    assert!(decode_accounts(&json(&answer.replace("AQID", "AQI"))).is_err());
    assert!(decode_accounts(&json(&answer.replace("value", "values"))).is_err());
}

#[test]
fn commitments_have_their_rpc_names() {
    for (commitment, name) in [
        (Commitment::Confirmed, "confirmed"),
        (Commitment::Finalized, "finalized"),
    ] {
        assert_eq!(
            config(commitment, [("limit", Value::from(2_u64))]),
            json(&format!(r#"{{"commitment":"{name}","limit":2}}"#))
        );
    }
}
