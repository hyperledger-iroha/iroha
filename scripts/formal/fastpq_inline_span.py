#!/usr/bin/env python3
"""Replay Norito's field-sequence storage and prefix charges with rustc.

The Rust probe extracts the ordinary Fields branch and its Vec reservation,
prefix parser and counter updates. One fixed scope supplies the limits.
A 32-byte fixture reader stands in for child decoders. Capacity bytes measure
Vec backing, excluding allocator overhead. Injected reservation failures
use a deterministic capacity overflow in the test callback.
Run with --compare to also compile the reviewed pre-change checkout.
"""
import argparse
from pathlib import Path
import re
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[2]
BASE = "1d22214963712a88dcaa2392dfcb058b86ac9f57"
CORE = "crates/norito/src/core.rs"
COLLECTION = "crates/norito/src/core/collection.rs"


def item(source, name):
    """Extract one complete, rustfmt-indented definition without rewriting it."""
    hits = list(re.finditer(r"^( *)" + re.escape(name), source, re.M))
    if len(hits) != 1:
        raise ValueError(f"{name} matched {len(hits)} definitions")
    hit = hits[0]
    end = source.index("\n", hit.start())
    if not source[hit.start():end].endswith(";"):
        end = source.index("\n" + hit[1] + "}", end) + len(hit[1]) + 2
    result = source[hit.start():end]
    if source[:hit.start()].endswith("#[derive(Clone, Copy)]\n"):
        result = "#[derive(Clone, Copy)]\n" + result
    return result


def source_at(path, base):
    if base:
        return subprocess.check_output(["git", "show", f"{BASE}:{path}"], cwd=ROOT, text=True)
    return (ROOT / path).read_text(encoding="utf-8")


def rust_source(base=False):
    core, vec = (source_at(path, base) for path in (CORE, COLLECTION))
    charged = "fn read_charged_field_len(" in core
    definitions = [
        "pub mod header_flags {", "const DENSE_LAYOUT_BIT:", "const DENSE_LAYOUT_CODE:",
        "const MAX_VARINT_BYTES:", "pub const fn is_dense_layout_code(",
        "pub const fn supported_header_flags(", "pub const fn default_encode_flags(",
        "pub fn validate_header_flags(", "pub fn validate_layout_code(",
        "pub(crate) fn require_context_layout(", "pub fn compact_len_enabled_for_flags(",
        "pub fn len_prefix_len_with_flags(", "pub(crate) const fn varint_encoded_len(",
        "pub(crate) fn decode_varint_from_slice(", "fn decode_varint(",
        "fn limit_to_u64(", "fn uncharged_refusal(", "pub(crate) fn len_u64_to_usize(",
        "pub(crate) fn enforce_decode_sequence_length(", "fn reserve_allocation_in(",
        "pub(crate) fn reserve_decode_sequence_storage<", "pub fn reserve_decode_allocation(",
        "fn reserve_decode_allocation_u64(", "pub fn read_seq_len_slice(",
        "fn read_raw_seq_len_slice(", "pub fn read_len_from_slice_with_flags(",
        "pub struct SequenceSpan {", "impl SequenceSpan {", "pub struct SequencePlan {",
        "struct SequenceHeader<'a> {", "enum SequenceSource {", "enum SequenceEncoding {",
        "fn read_sequence_source(", "fn decode_sequence_values<", "fn visit_sequence_plan<",
    ]
    if not charged:
        definitions += ["fn read_raw_len_from_slice_with_flags(",
                        "pub(crate) fn enforce_decode_field_length("]
    return "\n".join([
        SUPPORT, *(item(core, key) for key in definitions),
        "impl DecodeTls {", item(core, "fn read_prefix("),
        item(core, "fn read_charged_field_len(") if charged else "", "}",
        "impl<'a> SequenceHeader<'a> {",
        *(item(core, key) for key in ("fn checked(", "fn plan(", "fn visit(")), "}",
        item(vec, "pub(crate) trait DecodeCollection<"),
        item(vec, "impl<T> DecodeCollection<T> for Vec<T> {"),
        "mod original { use super::*;", item(core, "pub(crate) fn try_decode_vec_with_capacity<"),
        "pub(super) " + item(core, "fn charge_atomic_budget("),
        "pub(super) " + item(vec, "fn reserve_capacity<"),
        "}", CHECK,
    ])


SUPPORT = r"""
//! Isolated field-sequence probe. Budget adapters model a single active scope.
#![allow(dead_code, private_interfaces)]
use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicU64, Ordering};
#[derive(Debug, PartialEq)]
enum Error {
    LengthMismatch, AllocationFailed { bytes:u64 }, Child, Ceiling,
    TotalAllocationExceeded { attempted:u64, limit:u64 },
    TotalElementsExceeded { attempted:u64, limit:u64 },
    DecodeFlagsMismatch { header_flags:u8, active_flags:u8 }, UnsupportedFeature(&'static str),
}
enum SequenceShape { Vector, Elements }
#[derive(Default)]
struct DecodeTls {
    flags: Cell<u8>, ceiling: Cell<u64>, deny: Cell<usize>, budget: Budget,
    events: RefCell<Vec<(char,u64)>>,
}
thread_local! { static DECODE: DecodeTls = DecodeTls::default(); }
impl DecodeTls {
    fn effective_flags(&self) -> Option<u8> { Some(self.flags.get()) }
    fn record_access(&self, _: *const u8, n: usize) { self.log('p', n as u64) }
    fn log(&self, k:char, v:u64) { self.events.borrow_mut().push((k,v)) }
    fn check_field_length(&self, len:u64) -> Result<(),Error> {
        if len <= self.ceiling.get() { Ok(()) } else { Err(Error::Ceiling) }
    }
}
fn check_decode_field_length(len:u64) -> Result<(),Error> {
    DECODE.with(|t| t.check_field_length(len))
}
fn effective_layout_flags() -> u8 { DECODE.with(|t| t.flags.get()) }
mod budget_scope {
    use super::*;
    #[derive(Clone,Copy)]
    pub struct BudgetLayers<'a>(pub &'a DecodeTls);
    impl BudgetLayers<'_> {
        pub fn is_empty(self) -> bool { false }
        pub fn sequence_ceiling(self) -> u64 { u64::MAX }
    }
    pub fn with_active<R>(f:impl FnOnce(BudgetLayers)->R) -> R { DECODE.with(|t| f(BudgetLayers(t))) }
    pub fn with_active_in<R>(t:&DecodeTls, f:impl FnOnce(BudgetLayers)->R) -> R { f(BudgetLayers(t)) }
}
#[derive(Default)]
struct Counters { total_allocated_bytes:AtomicU64, total_elements:AtomicU64 }
#[derive(Default)]
struct Limits(Cell<usize>);
impl Limits {
    fn max_total_allocated_bytes(&self) -> usize { self.0.get() }
    fn max_total_elements(&self) -> usize { usize::MAX }
}
#[derive(Default)]
struct Budget { counters:Counters, limits:Limits }
fn refuse_decode_sequence_length(_:u64) -> Result<(),Error> { unreachable!() }
mod decode_attempt {
    use super::{*, budget_scope::BudgetLayers};
    pub fn layers_in_order(layers:BudgetLayers<'_>) -> [(usize,&DecodeTls);1] { [(0,layers.0)] }
    pub fn walk_refusal(_:BudgetLayers, _:usize, _:&Counters, err:Error,
                        _:impl Fn(&DecodeTls)->Option<Error>) -> Error { err }
}
fn charge_atomic_budget(counter:&AtomicU64, n:u64, cap:u64) -> Result<u64,u64> {
    DECODE.with(|t| {
        if std::ptr::eq(counter,&t.budget.counters.total_allocated_bytes) { t.log('c',n); }
    });
    original::charge_atomic_budget(counter,n,cap)
}
fn reserve_capacity<C:Default>(n:usize, bytes:usize,
    reserve:fn(&mut C,usize)->Result<(),std::collections::TryReserveError>) -> Result<C,Error> {
    let deny = bytes!=0 && DECODE.with(|t|t.deny.get()==bytes);
    original::reserve_capacity(n,bytes,if deny {
        |_,_| Vec::<u8>::new().try_reserve(usize::MAX)
    } else { reserve })
}
fn try_decode_vec_with_capacity<T>(n:usize) -> Result<Vec<T>,Error> {
    let out = original::try_decode_vec_with_capacity::<T>(n)?;
    let stride = size_of::<T>();
    DECODE.with(|t| t.log(if stride == 16 {'s'} else {'v'}, (out.capacity()*stride) as u64));
    Ok(out)
}
fn note_payload_access(_: &[u8], n:usize) { DECODE.with(|t| t.log('u',n as u64)) }
fn record_slice_access(_: &[u8], n:usize) { DECODE.with(|t| t.log('r',n as u64)) }
trait DeserializePayload<'a>: Sized {
    fn __norito_from_byte_elements(_:Vec<u8>) -> Result<Vec<Self>,()> { unreachable!() }
    fn read(bytes:&[u8]) -> Result<Self, Error>;
}
trait SerializePayload {}
impl SerializePayload for [u8;32] {}
impl DeserializePayload<'_> for [u8;32] {
    fn read(bytes:&[u8]) -> Result<Self,Error> { bytes.try_into().map_err(|_|Error::Child) }
}
fn decode_canonical_value<T:for<'a> DeserializePayload<'a>>(b:&[u8]) -> Result<T,Error> { T::read(b) }
fn debug_trace_enabled() -> bool { false }
fn trace_sequence_decode(_: &'static str, _:usize) { unreachable!() }
mod byte_sequence {
    use super::*;
    pub fn decode_raw_byte_sequence(_: &[u8]) -> Result<(Vec<u8>, usize),Error> { unreachable!() }
    pub fn decode_byte_element_sequence(_: &SequenceHeader) -> Result<Option<(Vec<u8>,usize)>,Error> {
        unreachable!()
    }
}
"""

CHECK = r"""
fn check(flags:u8, wire:&[u8], cap:u64, ceiling:u64, want:Result<usize, Error>, spent:u64,
         plan:Option<u64>, dest:Option<u64>) {
    DECODE.with(|t| {
        t.flags.set(flags); t.budget.limits.0.set(cap as usize); t.ceiling.set(ceiling);
        let counters=&t.budget.counters;
        counters.total_allocated_bytes.store(0,Ordering::Relaxed);
        counters.total_elements.store(0,Ordering::Relaxed);
        t.events.borrow_mut().clear();
        let result = decode_sequence_values::<[u8;32]>(wire,SequenceEncoding::Fields)
            .map(|(values,used)| {
                assert_eq!(values.len(), wire[0] as usize);
                for (i,v) in values.iter().enumerate() { assert_eq!(*v,[i as u8;32]); }
                used
            });
        let events = t.events.borrow();
        assert_eq!(result,want,"events {events:?}");
        assert_eq!(counters.total_allocated_bytes.load(Ordering::Relaxed),spent,"events {events:?}");
        assert_eq!(counters.total_elements.load(Ordering::Relaxed),
                   if wire.len()>=8 {u64::from(wire[0])} else {0});
        for (key, expected) in [('s',plan),('v',dest)] {
            let sizes:Vec<_> = events.iter().filter(|e|e.0==key).map(|e|e.1).collect();
            assert_eq!(sizes,expected.as_slice(),"events {events:?}");
        }
        // Keep both charges and backing in the trace. An inline singleton would
        // remove the span reservation and change which refusals are possible.
        println!("{result:?} {spent} {events:?}");
    })
}
fn main() {
    use Error::*;
    assert_eq!(size_of::<SequenceSpan>(),16);
    let one = Some(64);
    for f in [0,2] {
        let width = if f==0 {8} else {1};
        let prefix = |n:u8| (n as u64).to_le_bytes()[..width].to_vec();
        let wire = |n:u8| {
            let mut b=(n as u64).to_le_bytes().to_vec();
            for i in 0..n { b.extend(prefix(32)); b.extend([i;32]); }
            b
        };
        for n in [0u8,1,2,4,5,77] {
            let mut b=wire(n);
            let used=b.len(); b.push(123);
            let slots=if n==0 {0} else {u64::from(n.max(4))};
            let cost=81*u64::from(n);
            check(f,&b,cost,32,Ok(used),cost,Some(16*slots),Some(32*slots));
        }
        let b=wire(1);
        for limit in 0..81 {
            let (cost,attempt,plan)=match limit {
                0 => (0,1,None), 1..17 => (1,17,None),
                17..49 => (17,49,one), _ => (49,81,one)
            };
            check(f,&b,limit,32,Err(TotalAllocationExceeded{attempted:attempt,limit}),cost,plan,None);
        }
        for i in 0..b.len() {
            let (cost,plan)=if i<8 {(0,None)} else if i<8+width {(1,None)} else {(49,one)};
            check(f,&b[..i],81,32,Err(LengthMismatch),cost,plan,None);
        }
        check(f,&b,81,31,Err(Ceiling),17,one,None);
        let mut short=b.clone(); short[8]=31;
        check(f,&short,81,32,Err(Child),80,one,Some(128));
        let pair=wire(2);
        check(f,&pair[..pair.len()-1],162,32,Err(LengthMismatch),98,Some(64),None);
        check(f,&pair,97,32,Err(TotalAllocationExceeded{attempted:98,limit:97}),66,Some(64),None);
        check(f,&pair,161,32,Err(TotalAllocationExceeded{attempted:162,limit:161}),98,Some(64),None);
        DECODE.with(|t|t.deny.set(32));
        check(f,&pair,162,32,Err(AllocationFailed{bytes:32}),34,None,None);
        check(f,&b,81,32,Err(AllocationFailed{bytes:32}),81,one,None);
        DECODE.with(|t|t.deny.set(16));
        check(f,&b,81,32,Err(AllocationFailed{bytes:16}),17,None,None);
        DECODE.with(|t|t.deny.set(0));
    }
    for bad in [vec![0x80],vec![0x81,0],vec![0x80;10],vec![0xff;10]] {
        let mut b=1u64.to_le_bytes().to_vec(); b.extend(bad);
        check(2,&b,81,32,Err(LengthMismatch),17,one,None);
    }
    let mut long=1u64.to_le_bytes().to_vec(); long.extend([0x80,1]);
    check(2,&long,145,128,Err(LengthMismatch),145,one,None);
    long.extend([0;128]);
    check(2,&long,177,128,Err(Child),177,one,Some(128));
    eprintln!("singleton span charge 16 bytes, Vec backing 64 bytes");
}
"""


def replay(base=False):
    """Compile and run the probe, retaining one ordered event trace per case."""
    with tempfile.TemporaryDirectory(prefix="fastpq-span-") as folder:
        path = Path(folder) / "span.rs"
        path.write_text(rust_source(base), encoding="utf-8")
        binary = path.with_suffix("")
        subprocess.run(["rustc", "--edition=2024", "-O", path, "-o", binary], check=True)
        return subprocess.check_output([binary], text=True).splitlines()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--compare", action="store_true", help=f"compare with {BASE[:12]}")
    args = parser.parse_args()
    rows = replay()
    if args.compare and rows != replay(base=True):
        raise ValueError("ordered sequence traces differ")
    print(f"{len(rows)} Norito field-sequence checks passed"
          + (f" against {BASE[:12]}" if args.compare else ""))


if __name__ == "__main__":
    main()
