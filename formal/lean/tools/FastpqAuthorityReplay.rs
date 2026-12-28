//! Decode the signed payment and its two authority fields with the production codec.

use std::io::{self, BufRead};

use iroha_crypto::Algorithm;
use iroha_data_model::{
    account::{AccountId, AuthorityWitness, AuthorityWitnessRef},
    transaction::SignedTransaction,
};
use iroha_version::codec::DecodeVersioned;
use norito::core::{
    DecodeBudgetContext, DecodeFlagsGuard, DecodeFromSlice, DecodeLimits,
    active_decode_limits_remaining, header_flags,
};

fn transaction(raw: &[u8]) -> Vec<u8> {
    let tx = SignedTransaction::decode_all_versioned(raw).expect("canonical signed payment");
    tx.verify_signature().expect("fixture signature");
    let bound = tx.bound_authority_witness().expect("bound witness");
    let AuthorityWitnessRef::Single {
        algorithm: Algorithm::Ed25519,
        key,
    } = bound.view()
    else {
        panic!("expected a single Ed25519 key")
    };
    let mut output = tx.authority().id_bytes().as_bytes().to_vec();
    output.extend_from_slice(key);
    output
}

fn decode(kind: &str, raw: &[u8]) -> Option<Vec<u8>> {
    match kind {
        "A" => {
            let (account, used) = AccountId::decode_from_slice(raw).ok()?;
            (used == raw.len()).then(|| account.id_bytes().as_bytes().to_vec())
        }
        "W" => {
            let (witness, used) = AuthorityWitness::decode_from_slice(raw).ok()?;
            let AuthorityWitness::Single {
                algorithm: Algorithm::Ed25519,
                key,
            } = witness
            else {
                return None;
            };
            // The selected payment branch requires a complete 32-byte key.
            (used == raw.len() && key.len() == 32).then_some(key)
        }
        _ => panic!("unexpected authority reader"),
    }
}

fn display(value: &[u8]) -> String {
    value
        .iter()
        .map(u8::to_string)
        .collect::<Vec<_>>()
        .join(",")
}

fn main() {
    let _flags = DecodeFlagsGuard::enter(header_flags::COMPACT_LEN);
    for row in io::stdin().lock().lines() {
        let row = row.expect("authority vector");
        let mut cols = row.split_ascii_whitespace();
        let label = cols.next().expect("label");
        let kind = cols.next().expect("reader");
        let [seq, field, elements, bytes, depth] = std::array::from_fn(|_| {
            cols.next()
                .expect("budget")
                .parse::<usize>()
                .expect("limit")
        });
        let raw: Vec<u8> = cols.map(|s| s.parse().expect("wire byte")).collect();
        if kind == "T" {
            println!("{label} T - - {}", display(&transaction(&raw)));
            continue;
        }
        let limits = DecodeLimits::new(seq, field, elements, bytes, depth);
        let context = DecodeBudgetContext::new(limits);
        // Installing the same owner twice must not debit it twice.
        let (value, remaining) = context.with(|| {
            let value = context.with(|| decode(kind, &raw));
            (
                value,
                active_decode_limits_remaining().expect("active scope"),
            )
        });
        let count = elements - remaining.max_total_elements();
        let paid = bytes - remaining.max_total_allocated_bytes();
        assert_eq!(paid as u64, context.consumed_allocated_bytes());
        assert_eq!(depth, remaining.max_nesting_depth());
        let output = value.as_deref().map(display).unwrap_or_else(|| "-".into());
        println!("{label} {kind} {count} {paid} {output}");
    }
}
