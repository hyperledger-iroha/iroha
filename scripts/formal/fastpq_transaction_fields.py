#!/usr/bin/env python3
"""Compare signed.rs and FastpqTransactionFields on the same wire fixtures.

Place FastpqTransactionFields.olean and its dependencies on LEAN_PATH and
the matching lean on PATH. The isolated Rust program needs rustc only.
The probe keeps the production record walkers, framing, layout guards and
access accounting. It substitutes one active budget, typed fixture children,
and an observable attachment callback. It checks calls and propagation, not
the child codecs, real descriptor validation or transaction authentication.
"""
from pathlib import Path
import subprocess
import tempfile

from fastpq_inline_span import CORE, ROOT, item

SIGNED = "crates/iroha_data_model/src/transaction/signed.rs"
LEAN = ROOT / "formal/lean/tools/FastpqTransactionFieldsReplay.lean"
PAYLOAD = tuple(range(5, 14))
ENVELOPE = (1, 2, 3, 4)


def fixtures():
    """Yield labelled decimal input rows. Role numbers agree with Replay.code."""
    for flags in (2, 0, 130):
        def frame(body):
            n = len(body)
            if flags == 0:
                return n.to_bytes(8, "little") + body
            return (bytes([n]) if n < 128 else bytes([128 + n % 128, n // 128])) + body

        for signed in (0, 1):
            def wire(change=0, replace=None):
                def field(role, body):
                    return replace if role == change else frame(body)

                def leaf(role):
                    return field(role, bytes([3 * role]) * (1 + role % 3))

                inner = b"".join(map(leaf, PAYLOAD))
                if not signed:
                    return inner
                return leaf(1) + field(2, inner) + leaf(3) + leaf(4)

            data = wire()

            def row(name, bs=data, target=0, mode=0, cap=65535, ceiling=65535):
                return f"{flags}/{signed}/{name}", (signed, flags, target, mode, cap, ceiling, *bs)

            yield row("exact")
            yield row("trailing", data + b"x")
            yield row("bind-failure", mode=4)
            yield row("trailing-before-bind", data + b"x", mode=4)
            yield row("long-field", wire(8, frame(bytes(range(128)))))
            for i in range(len(data)):
                yield row(f"cut-{i}", data[:i])
            for role in PAYLOAD + (ENVELOPE if signed else ()):
                yield row(f"empty-{role}", wire(role, frame(b"")))
                if flags:
                    yield row(f"nonminimal-{role}", wire(role, b"\x81\x00x"))
                    yield row(f"overflow-{role}", wire(role, b"\xff" * 10))
                if role != 2:
                    for mode in (1, 2, 3):
                        yield row(f"child-{role}-{mode}", target=role, mode=mode)
            if signed:
                yield row("nested-trailing", wire(2, frame(b"".join(
                    frame(bytes([n])) for n in PAYLOAD) + b"x")))
            for limit in (0, 1, 2, 3, 17, 18, 127):
                yield row(f"ceiling-{limit}", ceiling=limit)
            # Debit all bodies in order, including the recursive payload itself.
            bodies = [1 + n % 3 for n in PAYLOAD]
            nested = sum(len(frame(bytes(n))) for n in bodies)
            outer = nested + sum(1 + n % 3 for n in (1, 3, 4)) if signed else 0
            cost = sum(bodies) + outer
            for cap in range(cost + 1):
                yield row(f"cap-{cap}", cap=cap)
            for cap in (cost, cost + 1):
                yield row(f"live-{cap}", target=8, mode=5, cap=cap)
            before_child = sum(bodies[:4]) + (2 + nested if signed else 0)
            yield row("child-refusal", target=8, mode=5, cap=before_child)
            yield row("live-layout", target=9, mode=6)


def rust_source():
    signed = (ROOT / SIGNED).read_text(encoding="utf-8")
    core = (ROOT / CORE).read_text(encoding="utf-8")
    definitions = (
        "pub mod header_flags {", "const MAX_VARINT_BYTES:", "pub const fn default_encode_flags(",
        "pub fn compact_len_enabled_for_flags(", "pub(crate) fn decode_varint_from_slice(",
        "fn decode_varint(", "fn charge_atomic_budget(", "struct PayloadCtxState {",
        "struct DecodeFlags {", "struct PayloadFrame {", "struct FieldPayload<",
        "impl Drop for FieldPayload<", "pub struct SliceRecordDecoder<",
        "impl SliceRecordDecoder<", "pub fn with_slice_record_decoder<",
        "fn decode_field_with_slice_decoder<", "pub fn note_payload_access(",
        "fn record_slice_access(",
    )
    methods = ("effective_flags", "select_flags", "enter_payload", "leave_payload",
               "record_access", "read_prefix")
    walkers = ("struct TransactionFields<", "impl TransactionFields<",
               "impl<'a> norito::core::DecodeFromSlice<'a> for model::TransactionPayload {",
               "impl<'a> norito::core::DecodeFromSlice<'a> for model::SignedTransaction {")
    return "\n".join([
        SUPPORT, *(item(core, x) for x in definitions),
        "impl PayloadCtxState {", item(core, "fn absorb_nested_access(&mut self"), "}",
        "impl DecodeTls {", *(item(core, f"fn {x}(") for x in methods), "}",
        "impl Charged for DecodeTls {", item(core, "fn read_charged_field_len("), "}",
        "mod original { use super::*; pub(super) " + item(core, "fn take_prefixed_slice("), "}",
        *(item(signed, x) for x in walkers), DRIVER,
    ])


SUPPORT = r"""
//! Test doubles for the generic children and one active counter owner.
#![allow(dead_code, private_interfaces)]
use std::cell::{Cell,RefCell};
use std::sync::atomic::{AtomicU64,Ordering};
use std::io::BufRead;
#[derive(Copy,Clone,Debug)]
#[repr(usize)]
pub enum Error { LengthMismatch=1, Ceiling=2, Allocation=3, Child=4, Attachment=5 }
pub mod norito {
    pub mod core {
        pub use crate::{Error, SliceRecordDecoder, DecodeFromSlice, DeserializePayload,
            DeserializePayload as NoritoDeserialize, SerializePayload, decode_field_canonical,
            note_payload_access, with_slice_record_decoder};
    }
}
struct DecodeTls {
    flags: Cell<DecodeFlags>, payload: Cell<Option<PayloadCtxState>>,
    spent: AtomicU64, probe: RefCell<Probe>,
}
#[derive(Default)]
struct Probe {
    signed: bool, base:usize, flags:u8, target:usize, mode:usize, cap:u64, ceiling:u64,
    offset:usize, nested:bool, finishes:Vec<usize>, events:Vec<[usize;7]>,
}
thread_local! {
    static DECODE: DecodeTls = DecodeTls {
        flags: Cell::new(DecodeFlags{flags:0,active:false}), payload:Cell::new(None),
        spent:AtomicU64::new(0), probe:RefCell::new(Probe::default()),
    };
}
fn sanitize_layout_code(f:u8)->u8 { if f==130 {130} else {f & 2} }
fn debug_trace_enabled()->bool { false }
trait Charged {
    fn read_charged_field_len(&self,b:&[u8],flags:u8)->Result<(usize,usize),Error>;
}
impl DecodeTls {
    fn read_charged_field_len(&self,b:&[u8],flags:u8)->Result<(usize,usize),Error> {
        let start=b.as_ptr().addr()-self.probe.borrow().base;
        self.log(0,start,b.len(),flags as usize);
        Charged::read_charged_field_len(self,b,flags)
    }
    fn selected(&self)->usize {
        let f=self.flags.get();
        if f.active {f.flags as usize} else {255}
    }
    fn high(&self)->usize { self.payload.get().unwrap().max_access }
    fn paid(&self)->usize { self.spent.load(Ordering::Relaxed) as usize }
    fn log(&self,tag:usize,ptr:usize,len:usize,v:usize) {
        self.probe.borrow_mut().events.push([tag,ptr,len,self.selected(),self.high(),self.paid(),v]);
    }
    fn check_field_length(&self,n:u64)->Result<(),Error> {
        if n>self.probe.borrow().ceiling {Err(Error::Ceiling)} else {Ok(())}
    }
}
mod budget_scope {
    use super::*;
    pub fn with_active_in<R>(t:&DecodeTls,f:impl FnOnce(&DecodeTls)->R)->R { f(t) }
}
fn reserve_allocation_in(t:&DecodeTls,n:u64)->Result<(),Error> {
    charge_atomic_budget(&t.spent,n,t.probe.borrow().cap).map(|_|()).map_err(|_|Error::Allocation)
}
// Observe the outer cursor only after a complete field has been sliced.
fn take_prefixed_slice(bytes:&[u8],off:usize,read:impl FnOnce(&[u8])->Result<(usize,usize),Error>)
    -> Result<(&[u8],usize),Error> {
    DECODE.with(|t| {
        let base=bytes.as_ptr().addr()-t.probe.borrow().base;
        if base!=0 { t.probe.borrow_mut().nested=true; }
        let out=original::take_prefixed_slice(bytes,off,read)?;
        if base==0 { t.probe.borrow_mut().offset=out.1; }
        Ok(out)
    })
}
fn record_payload_access(ptr:*const u8,len:usize) {
    DECODE.with(|t| {
        let mut p=t.probe.borrow_mut();
        assert_eq!(t.selected(),if p.signed {p.flags as usize} else {255});
        let current=t.payload.get().unwrap();
        assert_eq!((ptr,len),(current.base,current.len));
        p.finishes.push(ptr.addr());
        t.record_access(ptr,len);
    })
}
pub trait DeserializePayload<'a>: Sized {
    const TAG:usize;
    fn try_deserialize(_:std::marker::PhantomData<Self>)->Result<Self,Error> { unreachable!() }
    fn make(_:usize)->Self { unreachable!() }
}
pub trait SerializePayload {}
pub trait DecodeFromSlice<'a>: Sized {
    fn decode_from_slice(b:&'a [u8])->Result<(Self,usize),Error>;
}
// Every fixture slice type has a nonzero archived size.
fn archived_payload_size<T>()->usize { 1 }
struct PayloadCtxGuard;
impl PayloadCtxGuard { fn enter(_: &[u8])->Self { unreachable!() } }
fn empty_archived_marker<T>()->std::marker::PhantomData<T> { unreachable!() }
fn guarded_try_deserialize<T>(_:impl FnOnce()->Result<T,Error>)->Result<T,Error> { unreachable!() }
struct Leaf<const N:usize>(usize);
impl<const N:usize> DeserializePayload<'_> for Leaf<N> {
    const TAG:usize=N;
    fn make(v:usize)->Self { Self(v) }
}
impl<const N:usize> SerializePayload for Leaf<N> {}
fn child<T:for<'a> DeserializePayload<'a>>(b:&[u8],codec:bool)->Result<(T,usize),Error> {
    DECODE.with(|t| {
        let n=T::TAG;
        assert_eq!(codec,matches!(n,1|5|11|12));
        let p=t.probe.borrow();
        let (base,mode)=(p.base,if p.target==n {p.mode} else {0});
        drop(p);
        let v=b.first().copied().unwrap_or(0) as usize;
        t.log(n,b.as_ptr().addr()-base,b.len(),v);
        if matches!(n,1|8) || mode==6 {
            t.select_flags(if t.effective_flags()==Some(0) {2} else {0});
        }
        if mode==5 { reserve_allocation_in(t,1).map_err(|_|Error::Child)?; }
        if mode==1 { return Err(Error::Child); }
        let used=match mode {2=>b.len().saturating_sub(1),3=>b.len()+1,_=>b.len()};
        Ok((T::make(v),used))
    })
}
impl<'a,const N:usize> DecodeFromSlice<'a> for Leaf<N> {
    fn decode_from_slice(b:&'a [u8])->Result<(Self,usize),Error> {child(b,false)}
}
pub fn decode_field_canonical<T:for<'a> DeserializePayload<'a>+SerializePayload>(b:&[u8])
    ->Result<(T,usize),Error> {child(b,true)}
#[derive(Default)]
struct EntrypointHashMemo;
mod model {
    use super::*;
    pub struct TransactionPayload {
        pub domain:Leaf<5>, pub authority:Leaf<6>, pub creation_time_ms:Leaf<7>,
        pub instructions:Leaf<8>, pub time_to_live_ms:Leaf<9>, pub nonce:Leaf<10>,
        pub fee_payment:Leaf<11>, pub metadata:Leaf<12>, pub attachments:Leaf<13>,
    }
    pub struct SignedTransaction {
        pub signature:Leaf<1>, pub payload:TransactionPayload, pub multisig_signatures:Leaf<3>,
        pub authority_witness:Leaf<4>, pub entrypoint_hash:EntrypointHashMemo,
    }
}
impl DeserializePayload<'_> for model::TransactionPayload { const TAG:usize=2; }
mod transaction {
    pub mod signed_attachments {
        pub struct SignedAttachmentErrorV1;
        impl SignedAttachmentErrorV1 {
            pub fn into_norito_error(self)->crate::Error {crate::Error::Attachment}
        }
    }
}
use transaction::signed_attachments::SignedAttachmentErrorV1;
impl model::TransactionPayload {
    fn validate_signed_attachments_v1(&self)->Result<(),SignedAttachmentErrorV1> {
        let values=[self.domain.0,self.authority.0,self.creation_time_ms.0,self.instructions.0,
            self.time_to_live_ms.0,self.nonce.0,self.fee_payment.0,self.metadata.0,self.attachments.0];
        DECODE.with(|t| {
            assert!(values.iter().all(|&x|x<64));
            let v=values.iter().fold(0,|acc,x|acc*64+x);
            t.log(14,0,0,v);
            let mut p=t.probe.borrow_mut();
            let current=t.payload.get().unwrap();
            assert_eq!(p.finishes.last(),Some(&current.base.addr()));
            assert_eq!(current.max_access,current.len);
            if p.mode==4 { return Err(SignedAttachmentErrorV1); }
            p.nested=false;
            Ok(())
        })
    }
}
"""

DRIVER = r"""
fn main() {
    assert_eq!(usize::BITS,64);
    for line in std::io::stdin().lock().lines() {
        let row:Vec<usize>=line.unwrap().split_whitespace().map(|x|x.parse().unwrap()).collect();
        let b:Vec<u8>=row[6..].iter().map(|&x|x.try_into().unwrap()).collect();
        let signed=row[0]==1;
        let flags=row[1] as u8;
        DECODE.with(|t| {
            *t.probe.borrow_mut()=Probe{signed,base:b.as_ptr().addr(),flags,target:row[2],
                mode:row[3],cap:row[4] as u64,ceiling:row[5] as u64,..Probe::default()};
            t.spent.store(0,Ordering::Relaxed);
            t.flags.set(DecodeFlags{flags:0,active:false});
            t.payload.set(Some(PayloadCtxState{base:b.as_ptr(),len:b.len(),flags,flags_active:true,
                schema:None,max_access:0}));
            let result=if signed {
                model::SignedTransaction::decode_from_slice(&b).map(|x|x.1)
            } else { model::TransactionPayload::decode_from_slice(&b).map(|x|x.1) };
            let p=t.probe.borrow();
            let binds=p.events.iter().filter(|e|e[0]==14).count();
            assert_eq!(p.finishes.len(),binds+usize::from(signed && result.is_ok()));
            // The envelope's Lean child interface hides the inner diagnostic.
            let outcome=match result {
                Ok(n)=>{assert_eq!(n,b.len());0},
                Err(_) if p.nested=>Error::Child as usize,
                Err(e)=>e as usize,
            };
            let header=[outcome,p.offset,t.selected(),t.high(),t.paid()];
            println!("{}",header.iter().chain(p.events.iter().flatten())
                .map(usize::to_string).collect::<Vec<_>>().join(" "));
            t.payload.set(None);
        });
    }
}
"""


def run_rust(data):
    with tempfile.TemporaryDirectory(prefix="fastpq-fields-") as folder:
        path = Path(folder) / "fields.rs"
        path.write_text(rust_source(), encoding="utf-8")
        binary = path.with_suffix("")
        subprocess.run(["rustc", "--edition=2024", path, "-o", binary], check=True)
        return subprocess.check_output([binary], input=data, text=True).splitlines()


def compare(cases, rust, lean):
    if not len(cases) == len(rust) == len(lean) or not cases:
        raise ValueError("missing transaction field traces")
    for (name, _), left, right in zip(cases, rust, lean, strict=True):
        words = left.split()
        if left != right or len(words) < 12 or len(words) % 7 != 5 or not all(
            word.isdecimal() for word in words
        ):
            raise ValueError(f"{name} record trace mismatch\nRust {left}\nLean {right}")


def main():
    cases = list(fixtures())
    data = "".join(" ".join(map(str, row)) + "\n" for _, row in cases)
    rust = run_rust(data)
    lean = subprocess.check_output(["lean", "-j1", "--run", LEAN], input=data, text=True).splitlines()
    compare(cases, rust, lean)
    print(f"{len(cases)} Rust and Lean transaction field traces agree")


if __name__ == "__main__":
    main()
