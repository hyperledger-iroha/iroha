//! Probe the three compound children of one compact transfer in isolation.
//! A separate invocation observes the complete signed-record decoder.
use std::{env, fs, path::PathBuf};

use iroha_data_model::transaction::{Executable, FeePaymentIntent, SignedTransaction};
use iroha_model_base::metadata::Metadata;
use norito::core::{
    DecodeBudgetContext, DecodeFlagsGuard, DecodeFromSlice, DecodeLimits,
    active_decode_limits_remaining, decode_field_canonical, header_flags, inspect_len_from_slice,
};

type Limits = [usize; 5];

fn bodies(mut raw: &[u8]) -> Vec<&[u8]> {
    let mut out = Vec::new();
    while !raw.is_empty() {
        let (n, used) = inspect_len_from_slice(raw).expect("field length");
        let (body, tail) = raw[used..].split_at(n);
        out.push(body);
        raw = tail;
    }
    out
}

fn observe(limits: Limits, body: impl FnOnce() -> bool) -> (bool, usize, usize) {
    let _flags = DecodeFlagsGuard::enter(header_flags::COMPACT_LEN);
    let [seq, field, elements, bytes, depth] = limits;
    let owner = DecodeBudgetContext::new(DecodeLimits::new(seq, field, elements, bytes, depth));
    owner.with(|| {
        let accepted = owner.with(body);
        let remaining = active_decode_limits_remaining().expect("outer owner");
        let paid = bytes - remaining.max_total_allocated_bytes();
        assert_eq!(paid as u64, owner.consumed_allocated_bytes());
        assert_eq!(remaining.max_nesting_depth(), depth);
        (accepted, elements - remaining.max_total_elements(), paid)
    })
}

// On this branch each sequence count costs one allocated byte per element.
// The account borrows its backing. The signature's grant has no second debit.
fn count(raw: &[u8]) -> usize {
    usize::from_le_bytes(raw[..8].try_into().expect("fixed count"))
}

fn children(limits: Limits, record: &[u8]) {
    let _flags = DecodeFlagsGuard::enter(header_flags::COMPACT_LEN);
    let outer = bodies(record);
    let fields = bodies(outer[1]);
    assert_eq!((outer.len(), fields.len()), (4, 9));
    let signature = bodies(outer[0]);
    assert_eq!(signature.len(), 1);
    let elements = count(signature[0]) + count(fields[1]);
    let bytes = outer[0].len() + outer[1].len() + elements;
    let [seq, field, max_elements, max_bytes, depth] = limits;
    print!(" {seq} {field} {max_elements} {max_bytes} {depth}");
    let mut left = limits;
    left[2] = max_elements.saturating_sub(elements);
    left[3] = max_bytes.saturating_sub(bytes);
    // Each probe has a new owner. Advance by framed body widths and measured
    // child deltas only. After an earlier refusal, later probes are unused.
    for (i, body) in fields.iter().enumerate().take(8) {
        left[3] = left[3].saturating_sub(body.len());
        let (ok, used, paid) = match i {
            3 => observe(left, || {
                Executable::decode_from_slice(body).is_ok_and(|(_, n)| n == body.len())
            }),
            6 => observe(left, || {
                decode_field_canonical::<FeePaymentIntent>(body).is_ok_and(|(_, n)| n == body.len())
            }),
            7 => observe(left, || {
                decode_field_canonical::<Metadata>(body).is_ok_and(|(_, n)| n == body.len())
            }),
            _ => continue,
        };
        print!(" {} {} {} {used} {paid}", left[2], left[3], u8::from(ok));
        left[2] -= used;
        left[3] -= paid;
    }
    println!();
}

fn main() {
    let mut args = env::args().skip(1);
    let mode = args.next().expect("children or whole");
    let dir = PathBuf::from(args.next().expect("fixture directory"));
    let raw = fs::read(dir.join("tx.bin")).expect("read tx.bin");
    assert_eq!((raw.len(), raw[0]), (607, 1));
    let record = &raw[1..];
    let rows = fs::read_to_string(dir.join("caps.txt")).expect("read caps.txt");
    for line in rows.lines() {
        let mut row = line.split_ascii_whitespace();
        let name = row.next().expect("case name");
        let limits = std::array::from_fn(|_| row.next().expect("cap").parse().expect("limit"));
        assert!(row.next().is_none());
        print!("{name}");
        match mode.as_str() {
            "children" => children(limits, record),
            "whole" => {
                let (ok, elements, bytes) = observe(limits, || {
                    SignedTransaction::decode_from_slice(record)
                        .is_ok_and(|(_, n)| n == record.len())
                });
                println!(" {} {elements} {bytes}", u8::from(ok));
            }
            _ => panic!("expected children or whole"),
        }
    }
}
