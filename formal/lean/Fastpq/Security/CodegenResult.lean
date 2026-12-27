import Fastpq.Security.CodegenTrace
import Fastpq.Security.VerifierReport

/-! Interpret the emitted call arguments and data movement at the Rust
boundary. Words denote unsigned values. The Result discriminant is at
offset zero. The success payload contains four little-endian root words
followed by nine work counters. No error variant or padding is decoded. -/

-- Rust: crates/fastpq_prover/src/proof.rs::pub struct VerifyLimits {
-- Rust: crates/fastpq_prover/src/backend/compact_public_api.rs::fn verify_frame_committed(
-- Rust: crates/fastpq_prover/src/backend/air/q77.rs::pub const fn for_segment(segment: VerifyLimits,
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_committed(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::struct VerificationWork {
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::struct VerifiedDeepProof {

namespace Fastpq.Security.Codegen
open Native Native.Abi Native.Abi.Word
open VerifierReport (Work)

structure Segment where
  transitions : Nat
  batch : Nat
  proof : Nat
  layers : Nat
  queries : Nat
  chunks : Nat
  path : Nat
  arity : Nat
  row : Nat
  allocation : Nat

/-- The transition limit belongs to bundle admission. The other nine
limits enter the closure, including the allocation ceiling from self. -/
def policy (l : Segment) : VerifierPolicy.Limits :=
  ⟨l.proof,l.batch,l.layers,l.queries,l.chunks,l.path,l.arity,l.row,
    65536,65536*342,923,500084+8388608,VerifierPolicy.work,l.allocation⟩

def readArgument (l : Segment) : Word → Option Nat
  | .num n => some n
  | .arg 0 => some l.allocation
  | .field 4 k => do
    guard (k%8 == 0)
    [l.transitions,l.batch,l.proof,l.layers,l.queries,l.chunks,l.path,l.arity,l.row][k/8]?
  | _ => none

def decodeInputs (l : Segment) (args : List Word) : Option VerifierPolicy.Limits := do
  let .arg 1 :: .arg 2 :: .arg 3 :: fields := args | none
  let [rows,cells,checks,batch,charge,units,proof,layers,queries,chunks,path,arity,row,alloc] ←
    fields.mapM (readArgument l) | none
  return ⟨proof,batch,layers,queries,chunks,path,arity,row,rows,cells,checks,charge,units,alloc⟩

theorem limits_exact (l : Segment) : decodeInputs l inputs = some (policy l) := by rfl

def radix : Nat := 2^64

def limbs (x : Nat) :=
  [x%radix,x/radix%radix,x/radix/radix%radix,x/radix/radix/radix%radix]

def counters (w : Work) :=
  [w.bytes,w.evaluations,w.leaves,w.parents,w.hashCalls,w.messages,w.tapeBytes,w.folds,w.terminal]

abbrev Outcome (E : Type) := Except E (Nat × Work)

variable {E σ : Type}

/-- Error payloads are arbitrary. The mapping covers uninitialized
positions symbolically without interpreting them as Rust values. -/
def pack (raw : E → Fin 13 → Nat) : Outcome E → List Nat
  | .ok (root,w) => 0 :: (limbs root ++ counters w)
  | .error e => 1 :: List.ofFn (raw e)

def unpack : List Nat → Option (Nat × Work)
  | [0,a,b,c,d,len,evals,leaves,parents,h,m,g,folds,last] =>
    some (a + radix*(b + radix*(c + radix*d)),⟨len,evals,leaves,parents,h,m,g,folds,last⟩)
  | _ => none

theorem recover (raw : E → Fin 13 → Nat) (root : Nat) (w : Work) (width : root < 256^32) :
    unpack (pack raw (.ok (root,w))) = some (root,w) := by
  have high : root/radix/radix/radix < radix := by
    simp only [radix] at *
    omega
  change some (root%radix + radix*(root/radix%radix +
    radix*(root/radix/radix%radix + radix*(root/radix/radix/radix%radix))),w) = _
  rw [Nat.mod_eq_of_lt high,Nat.mod_add_div,Nat.mod_add_div,Nat.mod_add_div]

def resolve (slots : List Nat) : Word → Option Nat
  | .num n => some n
  | .produced .body i => slots[i]?
  | _ => none

def event (slots : List Nat) (args : List Word) : Option VerifierReport.Event := do
  let .arg 1 :: rest := args | none
  match ← rest.mapM (resolve slots) with
  | [1] => return .rejected
  | [0,len,evals,leaves,parents,h,m,g,folds,last] =>
    return .completed ⟨len,evals,leaves,parents,h,m,g,folds,last⟩
  | _ => none

/-- A symbolic execution has two paths. Use their common call prefix to
evaluate the closure once. Select the return path with its actual tag.
Check the same prefix again before using that path's observer and result. -/
def execute (p : Program) (l : Segment) (body : VerifierPolicy.Limits → Outcome E)
    (raw : E → Fin 13 → Nat) (f : VerifierReport.Event → σ) : Option (List Nat × σ) := do
  let ⟨(.body,args)::_,_⟩ ← trace p false | none
  let limit ← decodeInputs l args
  let value := body limit
  let slots := pack raw value
  let ⟨[(.body,again),(.observe,report)],result⟩ ← trace p value.toOption.isNone | none
  guard (args == again)
  let observed ← event slots report
  let returned ← result.mapM (resolve slots)
  return (returned,f observed)

def report : Outcome E → VerifierReport.Event
  | .ok (_,w) => .completed w
  | .error _ => .rejected

set_option maxRecDepth 8192 in
set_option maxHeartbeats 2000000 in
theorem call_return (r : Abi.Relation) (l : Segment) (body : VerifierPolicy.Limits → Outcome E)
    (raw : E → Fin 13 → Nat) (f : VerifierReport.Event → σ) :
    execute (image r) l body raw f =
      some (pack raw (body (policy l)),f (report (body (policy l)))) := by
  unfold execute
  simp only [lowered,bind,Option.bind_some,limits_exact]
  cases body (policy l) with
  | error e => rfl
  | ok a => cases a; rfl

end Fastpq.Security.Codegen
