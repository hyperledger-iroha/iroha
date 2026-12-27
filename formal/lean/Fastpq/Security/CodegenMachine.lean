import Fastpq.Security.CodegenImage
import Fastpq.Security.NativeCharge
import Fastpq.Security.NativeReturn

/-! Run the q77 normal path through nested AArch64 calls. The callee
inherits the caller's registers and stack. A return checks the saved link
register and stack pointer. The input arguments denote an allocation
ceiling, relation, byte pointer, byte length and segment limits in x0..x4.
The verification closure and registered observer are the two external
semantic operations. Memcpy has the aligned-word semantics in Native.Abi. -/

-- Rust: crates/fastpq_prover/src/backend/compact_public_api.rs::fn verify_frame_committed(
-- Rust: crates/fastpq_prover/src/backend/air/q77.rs::pub const fn exact(statement_bytes: usize)
-- Rust: crates/fastpq_prover/src/backend/air/q77.rs::pub const fn for_segment(segment: VerifyLimits,
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_committed(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::impl VerifiedDeepProof {
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::struct VerificationWork {

namespace Fastpq.Security.Codegen
open Native Native.Abi Native.Abi.Word

inductive Owner where
  | frame | committed | segment | defaults | borrow | mapWork | erase
  | invokeWork | readWork | discard
  deriving DecidableEq, Repr

def image (r : Abi.Relation) : Owner → Image
  | .frame => Abi.entry r
  | .committed => Abi.commit r
  | .segment => Native.segment
  | .defaults => Native.exact
  | .borrow => borrow
  | .mapWork => mapWork
  | .erase => match r with | .transfer => eraseAxt | .effect => eraseEffect
  | .invokeWork => invokeWork
  | .readWork => readWork
  | .discard => match r with | .transfer => unitAxt | .effect => unitEffect

def target : Owner → Call → Option Owner
  | .frame, .segment => some .segment
  | .frame, .committed => some .committed
  | .segment, .exact => some .defaults
  | .committed, .borrow => some .borrow
  | .committed, .work => some .mapWork
  | .committed, .erase => some .erase
  | .mapWork, .work => some .invokeWork
  | .invokeWork, .work => some .readWork
  | .erase, .erase => some .discard
  | _,_ => none

/-- Word zero carries the Result discriminant. The other words are
opaque slots of the closure's return, including unobserved padding. -/
def bodyWords (err : Bool) : List Word :=
  num err.toNat :: (List.range 13).map (fun i => produced .body (i+1))

/-- Resume tokens occupy the saved x30. They represent locations
within the image, independently of the linker's choice of addresses. -/
def link (o : Owner) (pc : Nat) : Word :=
  produced .resume (256*o.ctorIdx+pc)

structure Return where
  owner : Owner
  pc : Nat
  sp : Word

abbrev Program := Owner → Image

/-- The closure captures a reference to the public policy. Read its
fourteen words at the call, before that stack area may be reused. -/
def externalCall (err : Bool) (s : State) : Call → Option State
  | .copy => Abi.invoke s .copy
  | .body => do
    let addr := s.r 0
    let args := words s addr 3 ++ words s (load s addr 24) 14
    storeMany (called s .body args) (s.r 8) (bodyWords err)
  | .observe => do
    let .num tag := load s (s.r 1) 0 | none
    guard (tag < 2)
    -- Only the discriminant is initialized in the error case.
    return called s .observe (s.r 0 :: words s (s.r 1) (if tag == 0 then 10 else 1))
  | .payload => do
    let .num n := s.r 0 | none
    let .num a := s.r 1 | none
    let value ← Native.invoke n a
    return put (called s .payload [num n,num a]) 0 (num value)
  | _ => none

/-- In the Result routines, TBNZ tests bit zero. STR with Rt=31
stores the zero register even when the base register is SP. -/
def localStep (p : Image) (pc w : Nat) (s : State) : Option (Nat × State) := do
  if w/2^18 == 0x37000000/2^18 then
    let .num tag := s.r (w%32) | none
    return (if tag%2 == 1 then pc + w/32%2^14 else pc+1,s)
  if w/2^22 == 0xf9000000/2^22 && w%32 == 31 then
    return (pc+1,← store s (s.r (w/32%32)) (8*(w/1024%4096)) (num 0))
  Abi.step p pc w s

def run (p : Program) (err : Bool) :
    Nat → Owner → Nat → List Return → State → Option State
  | 0,_,_,_,_ => none
  | n+1,o,pc,rs,s => do
    let w ← (p o).words[pc]?
    if w == 0xd65f03c0 then
      match rs with
      | [] =>
        guard (s.r 31 == sp 4096 && [27,28,29,30].all (fun i => s.r i == arg i))
        return s
      | r::rest =>
        guard (s.r 30 == link r.owner r.pc && s.r 31 == r.sp)
        return ← run p err n r.owner r.pc rest s
    if w == 0x94000000 then
      let tag ← (p o).calls.lookup pc
      if let some callee := target o tag then
        let r := { owner := o, pc := pc+1, sp := s.r 31 : Return }
        return ← run p err n callee 0 (r::rs) (put s 30 (link o (pc+1)))
      return ← run p err n o (pc+1) rs (← externalCall err s tag)
    let (j,t) ← localStep (p o) pc w s
    run p err n o j rs t

structure Trace where
  events : List Event
  result : List Word
  deriving Repr

def visible (e : Event) : Bool :=
  e.1 == .body || e.1 == .observe

def trace (p : Program) (err : Bool) : Option Trace := do
  let t ← run p err 320 .frame 0 [] {}
  return ⟨t.log.reverse.filter visible, words t (arg 8) 14⟩

end Fastpq.Security.Codegen
