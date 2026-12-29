import FastpqBundleCall

/-! Run the retained arm64 bundle caller on words fetched from a process.
The iterator supplies X0/X1, Vec::deref supplies its slice, and the
successful batch/Try continuation supplies the relation in its spill
slot. Both calls preserve live spills across their omitted bodies. -/

-- Rust: crates/fastpq_prover/src/backend/compact_bundle.rs::fn verify_axt_transfer_bundle_with
-- Rust: crates/fastpq_prover/src/backend/compact_bundle/execution_effect.rs::fn verify(
namespace Fastpq.Security.BundleTrace
open BundleCall (Block Input Arguments Scan window path closing line init returned copied)
open BodyArguments (clobber entrySP put)
open Native.Abi (Relation)
set_option maxRecDepth 32768
set_option maxHeartbeats 6000000

abbrev Reader := Block → Option (List Nat)

/-- Instruction addresses are relative to the image. BL destinations
and the two B destinations are in the same coordinate system. -/
def run (x : Input UInt64) (s : Scan UInt64) (b : Block) (code : List Nat) (lo n : Nat) :=
  ((code.drop lo).take n).zipIdx.foldlM
    (fun a (w,i) => line x a ((window b).base+4*(lo+i)) w) s

structure Prefix where
  code : List Nat
  scan : Scan UInt64
  frame : UInt64

/-- Trace the spills and reloads of the two registers returned by
Enumerate::next. X8 at SUBS is the tested frame. -/
def start (reader : Reader) (x : Input UInt64) (r : Relation) : Option Prefix := do
  let p := path r
  let prologue ← reader p.prologue
  let (t,[]) ← run x (init x p,[]) p.prologue prologue 0 prologue.length | none
  let next ← reader p.next
  let (u,cs) ← run x (clobber t,[]) p.next next 0 2
  let (v,ds) ← run x (returned u x.ordinal x.frame,cs) p.next next 2 8
  let .val frame := v.reg 8 | none
  return ⟨next,(v,ds),frame⟩

/-- SUBS X8,X8,#0 sets Z on a null pointer. CSET X8,NE puts its
complement in bit zero. TBNZ W8,#0 skips the unconditional B that
exits the loop. Check both destinations in word offsets. -/
def branch (s : Prefix) : Option Bool := do
  let [subs,cset,tbnz,exit] := (s.code.drop 10).take 4 | none
  guard (subs = 0xf1000108 ∧ cset = 0x9a9f07e8 ∧ tbnz = 0x37000048)
  guard (12 + tbnz/32%2^14 = 14 ∧ exit/2^26 = 5 ∧
    Link.branch (4*13) exit = 4*s.code.length)
  return if s.frame = 0 then false else true

/-- Continue from the taken TBNZ, including the branch to the Try
continuation and the jump from the slice spills to the closing block. -/
def resume (reader : Reader) (x : Input UInt64) (r : Relation) (s : Prefix) :
    Option (Arguments UInt64) := do
  let p := path r
  let (w,es) ← run x (put s.scan.1 8 (.num 1),s.scan.2) p.next s.code 14 (s.code.length-15)
  let b ← s.code.getLast?
  let nextPC := (window p.next).base + 4*(s.code.length-1)
  let gap := match r with | .transfer => 30 | .effect => 32
  guard (b/2^26 = 5 ∧ Link.branch nextPC b + 4*gap = (window p.segment).base)
  let c ← reader p.segment
  let (y,fs) ← run x (clobber w,es) p.segment c 0 (c.length-3)
  let (z,gs) ← run x (returned y x.bytes x.length,fs) p.segment c (c.length-3) 2
  let j ← c.getLast?
  let pc := (window p.segment).base + 4*(c.length-1)
  guard (j/2^26 = 5 ∧ Link.branch pc j = (window (closing r)).base)
  let d ← reader (closing r)
  let (_,hs) ← run x (z,gs) (closing r) d 0 d.length
  let [i,a,m,n,v,l,f] := hs.reverse | none
  guard (i.dest = 0x3bd558 ∧ v.dest = 0x3bd0c0 ∧ i.sp = entrySP ∧
    a.sp = entrySP ∧ v.sp = entrySP)
  let .sp iter := i.x0 | none
  return ⟨iter,.val s.frame,a.dest,a.x1,v.x0,[← copied m,← copied n,← copied l],f⟩

/-- The argument projection on the taken path. -/
def args (reader : Reader) (x : Input UInt64) (r : Relation) := do
  let s ← start reader x r
  let _ ← branch s
  resume reader x r s

/-- Exhaustion returns before any segment or closing block is read. -/
def dispatch (reader : Reader) (x : Input UInt64) (r : Relation) := do
  let s ← start reader x r
  if ← branch s then resume reader x r s else none

variable {reader : Reader} (h : ∀ b, reader b = some (window b).live)
include h

theorem expected (x : Input UInt64) (r : Relation) :
    args reader x r = some (BundleCall.expected x r) := by
  rw [show reader = (fun b => some (window b).live) from funext h]
  cases r <;> (conv => lhs; reduce) <;> rfl

theorem tested (x : Input UInt64) (r : Relation) :
    (start reader x r).bind branch = some (if x.frame = 0 then false else true) := by
  simp only [start,h,bind,Option.bind_some]
  cases r <;> rfl

theorem dispatch_eq (x : Input UInt64) (r : Relation) :
    dispatch reader x r = if x.frame = 0 then none else some (BundleCall.expected x r) := by
  have test := tested h x r
  have pass := expected h x r
  cases hs : start reader x r with
  | none => rw [hs] at test; contradiction
  | some s =>
    rw [hs,Option.bind_some] at test
    simp only [dispatch,args,hs,test,bind,Option.bind_some] at pass ⊢
    split <;> simp_all

end Fastpq.Security.BundleTrace
