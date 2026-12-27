import Fastpq.Security.NativeImage

/-! Symbolic AArch64 ABI execution for the two monomorphizations of the
q77 wrappers and the limit constructors. Stack offsets are relative to
an aligned entry SP at 4096. Input and output buffers are disjoint, live
and aligned. Each memory cell denotes eight bytes. Calls return normally,
preserve the frame outside their output and clobber caller-save registers.
An opaque call produces fresh symbolic words. The checks below track
exactly which words the caller consumes, copies and returns. -/

-- Rust: crates/fastpq_prover/src/backend/air/q77.rs::pub const fn exact(statement_bytes: usize)
-- Rust: crates/fastpq_prover/src/backend/air/q77.rs::pub const fn for_segment(segment: VerifyLimits,
-- Rust: crates/fastpq_prover/src/backend/compact_public_api.rs::fn verify_frame_committed(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_committed(
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::fn decode_limits_with_allocation(

namespace Fastpq.Security.Native
namespace Abi
set_option maxRecDepth 12000
set_option maxHeartbeats 8000000

inductive Word where
  | num (v : Nat)
  | sp (offset : Nat)
  | arg (reg : Nat)
  | field (reg offset : Nat)
  | produced (op : Call) (slot : Nat)
  | unknown
  deriving DecidableEq, Repr

open Word
abbrev Bank := Nat → Word
abbrev Event := Call × List Word

structure State where
  r : Bank := fun i => if i == 31 then sp 4096 else arg i
  stack : Bank := fun _ => unknown
  output : Bank := fun _ => unknown
  log : List Event := []

def set (m : Bank) (i : Nat) (v : Word) : Bank := fun j => if j == i then v else m j
def put (s : State) (i : Nat) (v : Word) := { s with r := set s.r i v }

def load (s : State) (base : Word) (delta : Nat) : Word :=
  match base with
  | .sp a => s.stack (a+delta)
  | .arg 8 => s.output delta
  | .arg i => field i delta
  | _ => unknown

def store (s : State) (base : Word) (delta : Nat) (v : Word) : Option State :=
  match base with
  | .sp a => some {s with stack := set s.stack (a+delta) v}
  | .arg 8 => some {s with output := set s.output delta v}
  | _ => none

def words (s : State) (base : Word) (n : Nat) :=
  (List.range n).map fun i => load s base (8*i)

def storeMany (s : State) (base : Word) (xs : List Word) : Option State := do
  let write (m : Bank) (a : Nat) := fun j =>
    if a ≤ j && (j-a)%8 == 0 && (j-a)/8 < xs.length then xs[(j-a)/8]?.getD unknown else m j
  match base with
  | .sp a => return {s with stack := write s.stack a}
  | .arg 8 => return {s with output := write s.output 0}
  | _ => none

def outputs (tag : Call) (n : Nat) := (List.range n).map (produced tag)

def called (s : State) (tag : Call) (args : List Word) : State :=
  {s with r := fun i => if i ≤ 18 || i == 30 then unknown else s.r i
          log := (tag,args) :: s.log}

def out (s : State) (tag : Call) (args : List Word) (n : Nat) :=
  storeMany (called s tag args) (s.r 8) (outputs tag n)

def invoke (s : State) (tag : Call) : Option State := do
  let a := s.r 0
  let b := s.r 1
  match tag with
  | .copy =>
    let .num size := s.r 2 | none
    guard (size % 8 == 0 && size ≤ 112)
    let chunk := words s b (size / 8)
    storeMany (called s tag [a,b,num size]) a chunk
  | .body => out s tag (words s a 4) 14
  | .borrow =>
    let r := called s tag (words s a 14)
    return put (put r 0 (produced tag 0)) 1 (produced tag 1)
  | .work => out s tag [a,b] 10
  | .erase => out s tag (words s a 10) 10
  | .observe => return called s tag (a :: words s b 10)
  | .committed => out s tag ([a,b,s.r 2] ++ words s (s.r 3) 14) 14
  | .segment => out s tag (words s a 9 ++ [b]) 14
  | .exact => out s tag [a] 14
  | .newLimits => out s tag [a,b,s.r 2,s.r 3,s.r 4] 5
  | .minimum | .payload => return put (called s tag [a,b]) 0 (produced tag 0)
  | _ => none

/-- Only positive control offsets occur on the normal path. Reject
unknown instruction forms instead of treating them as no-ops. -/
def step (p : Image) (pc w : Nat) (s : State) : Option (Nat × State) := do
  let d := w%32
  let b := s.r (w/32%32)
  let v := s.r d
  let j := w/1024%32
  let imm := w/1024%4096
  let next := pc+1
  if w == 0x94000000 then return (next,← invoke s (← p.calls.lookup pc))
  if w/2^25 == 0xa then return (pc+w%2^25,s)
  if w/2^24 == 0xb5 then
    let .num val := v | none
    guard (w/2^23%2 == 0)
    return (if val == 0 then next else pc+w/32%2^19,s)
  if w/2^22 == 0x91000000/2^22 || w/2^22 == 0xd1000000/2^22 then
    let .sp pos := b | none
    guard (w/2^24 == 0x91 || imm ≤ pos)
    return (next,put s d (sp (if w/2^24 == 0x91 then pos+imm else pos-imm)))
  if w/2^22 == 0xf9400000/2^22 then return (next,put s d (load s b (8*imm)))
  if w/2^22 == 0xf9000000/2^22 then return (next,← store s b (8*imm) v)
  if w/2^21 == 0xa9000000/2^21 then
    let off := 8*(w/2^15%64)
    let r ← store s b off v
    return (next,← store r b (off+8) (s.r j))
  if w/2^21 == 0xa9400000/2^21 then
    let off := 8*(w/2^15%64)
    return (next,put (put s d (load s b off)) j (load s b (off+8)))
  if w/2^21 == 0xaa000000/2^21 && w%65536/32 == 31 then
    return (next,put s d (s.r (w/65536%32)))
  if w/2^22 == 0x52800000/2^22 then
    return (next,put s d (num ((w/32%65536) * 65536^(w/2^21%2))))
  if w/2^21 == 0x72a00000/2^21 then
    let .num old := v | none
    return (next,put s d (num (old%65536 + 65536*(w/32%65536))))
  if w == 0x9bca7d28 || w == 0x9baa7d29 then
    let .num x := s.r 9 | none
    let .num y := s.r 10 | none
    let z := if w == 0x9bca7d28 then x*y/2^64 else (x%2^32)*(y%2^32)
    return (next,put s d (num z))
  none

def run (p : Image) : Nat → Nat → State → Option State
  | 0,_,_ => none
  | n+1,pc,s => do
    let w ← p.words[pc]?
    if w == 0xd65f03c0 then
      guard (s.r 31 == sp 4096 && [27,28,29,30].all (fun i => s.r i == arg i))
      return s
    let (j,t) ← step p pc w s
    run p n j t

def observe (p : Image) (n : Nat) : Option (List Event × List Word) := do
  let r ← run p p.words.length 0 {}
  return (r.log.reverse, words r (arg 8) n)

end Abi
end Fastpq.Security.Native
