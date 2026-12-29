//! Replay compact signature bytes through the two owning Rust readers.
use std::io::{self, BufRead};

use iroha_crypto::Signature;
use iroha_data_model::transaction::TransactionSignature;
use norito::core::{
    DecodeFlagsGuard, DecodeFromSlice, DecodeLimits, header_flags, with_decode_limits,
};

fn display(data: Option<&[u8]>) -> String {
    match data {
        Some(bytes) => bytes
            .iter()
            .map(u8::to_string)
            .collect::<Vec<_>>()
            .join(","),
        None => "-".to_owned(),
    }
}

fn main() {
    let _flags = DecodeFlagsGuard::enter(header_flags::COMPACT_LEN);
    let limits = DecodeLimits::new(usize::MAX, 1 << 24, usize::MAX, usize::MAX, usize::MAX);
    for row in io::stdin().lock().lines() {
        let row = row.expect("read signature vector");
        let mut parts = row.split_ascii_whitespace();
        let label = parts.next().expect("vector label");
        let kind = parts.next().expect("reader");
        let raw: Vec<u8> = parts.map(|s| s.parse().expect("vector byte")).collect();
        let result = with_decode_limits(limits, || match kind {
            "I" => Signature::decode_from_slice(&raw).map(|(s, n)| (s.payload().to_vec(), n)),
            "T" => TransactionSignature::decode_from_slice(&raw)
                .map(|(s, n)| (s.payload().payload().to_vec(), n)),
            _ => panic!("unknown reader {kind}"),
        });
        let decoded = result.ok().map(|(bytes, used)| {
            assert_eq!(used, raw.len(), "partial consumption in {label}");
            bytes
        });
        // The 64-byte restriction belongs to the covered Ed25519 profile.
        let owner = decoded.as_deref();
        let observed = owner.filter(|s| kind == "I" || s.len() == 64);
        println!("{label} {kind} {} {}", display(owner), display(observed));
    }
}
