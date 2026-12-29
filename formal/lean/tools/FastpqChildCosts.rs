//! Observe the ordinary compact reader's return and live budget on each input.
//! A single invocation covers both isolated children and complete signed bodies.
//! The optional traced build prints Norito operations between the stderr markers.
use std::io::{self, BufRead};

use iroha_data_model::transaction::{Executable, FeePaymentIntent, SignedTransaction};
use iroha_model_base::metadata::Metadata;
use norito::core::{
    DecodeBudgetContext, DecodeFlagsGuard, DecodeFromSlice, DecodeLimits,
    active_decode_limits_remaining, decode_field_canonical, header_flags,
};

fn read(kind: &str, body: &[u8]) -> bool {
    let exact = |n: usize| n == body.len();
    match kind {
        "I" => Executable::decode_from_slice(body).is_ok_and(|(_, n)| exact(n)),
        "F" => decode_field_canonical::<FeePaymentIntent>(body).is_ok_and(|(_, n)| exact(n)),
        "M" => decode_field_canonical::<Metadata>(body).is_ok_and(|(_, n)| exact(n)),
        "T" => SignedTransaction::decode_from_slice(body).is_ok_and(|(_, n)| exact(n)),
        _ => panic!("unknown reader"),
    }
}

fn main() {
    let _flags = DecodeFlagsGuard::enter(header_flags::COMPACT_LEN);
    let mut body = Vec::new();
    for line in io::stdin().lock().lines() {
        let line = line.expect("input line");
        let mut fields = line.split_ascii_whitespace();
        let label = fields.next().expect("label");
        let kind = fields.next().expect("reader");
        let [seq, field, elements, bytes, depth] =
            std::array::from_fn(|_| fields.next().expect("cap").parse::<usize>().expect("limit"));
        let raw = fields.next().expect("body");
        if raw != "-" {
            body = raw.split(',').map(|b| b.parse().expect("byte")).collect();
        }
        assert!(fields.next().is_none() && !body.is_empty());
        let owner = DecodeBudgetContext::new(DecodeLimits::new(seq, field, elements, bytes, depth));
        eprintln!("@begin {label}");
        let (ok, left) = owner.with(|| {
            let ok = owner.with(|| read(kind, &body));
            (ok, active_decode_limits_remaining().expect("owner"))
        });
        eprintln!("@end {label}");
        let used = elements - left.max_total_elements();
        let paid = bytes - left.max_total_allocated_bytes();
        assert_eq!(paid as u64, owner.consumed_allocated_bytes());
        assert_eq!(left.max_nesting_depth(), depth);
        println!("{label} {} {used} {paid}", u8::from(ok));
    }
}
