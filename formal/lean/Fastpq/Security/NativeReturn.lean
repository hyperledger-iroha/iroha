import Fastpq.Security.NativeCalls
import Fastpq.Security.NoritoScope

/-! Normal return contracts for the captured ABI. Work and error mapping
each use an 80-byte Result. The closure's 112-byte result occupies a
different stack region and survives the observer call. -/

-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_committed(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::struct VerificationWork {
-- Rust: crates/fastpq_prover/src/backend/air/q77.rs::fn observe_verification(
-- Rust: crates/fastpq_prover/src/backend/compact_public_api.rs::fn verify_frame_committed(
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::fn decode_limits_with_allocation(

namespace Fastpq.Security.Native.Abi
open Word
set_option maxRecDepth 16384
set_option maxHeartbeats 12000000

theorem allocation :
    observe limits 5 =
      some ([(.minimum,[arg 1,num 8388608]),
        (.newLimits,[num 1283,arg 0,num 6182,produced .minimum 0,num 16])],
        outputs .newLimits 5) := by rfl

def schemaWord (frame allocation : Nat) : Word → Nat
  | .num n => n
  | .arg 0 => frame
  | .produced .minimum 0 => min allocation 8388608
  | _ => 0

theorem schema (n a : Nat) :
    let u := NoritoScope.schema n a
    (observe limits 5).bind (fun z =>
      z.1.lookup .newLimits |>.map (List.map (schemaWord n a))) =
      some [u.sequence,u.field,u.elements,u.bytes,u.depth] := by
  rw [allocation]
  rfl

theorem defaults :
    observe exact 14 = some ([(.payload,[num 500084,num 8388608]),
      (.copy,[arg 8,sp 4032,num 48])],
      [num 65536,num 22413312,num 923,arg 0,produced .payload 0,num 29751,
       num 500084,num 6,num 77,num 2,num 23,num 16,num 301,num 8388608]) := by rfl

theorem segmentLimits :
    observe segment 14 = some ([(.exact,[field 0 8]),(.copy,[sp 3904,sp 3952,num 48]),
      (.copy,[arg 8,sp 3904,num 48])],
      outputs .exact 6 ++ [field 0 16,field 0 24,field 0 32,field 0 40,
        field 0 48,field 0 56,field 0 64,arg 1]) := by rfl

inductive Relation where
  | transfer | effect

def entry : Relation → Image
  | .transfer => entryAxt
  | .effect => entryEffect

def commit : Relation → Image
  | .transfer => commitAxt
  | .effect => commitEffect

theorem facade (r : Relation) :
    observe (entry r) 14 = some ([
      (.copy,[sp 3992,arg 4,num 72]),
      (.segment,((List.range 9).map (fun i => field 4 (8*i))) ++ [arg 0]),
      (.committed,[arg 1,arg 2,arg 3] ++ outputs .segment 14)],outputs .committed 14) := by
  cases r <;> rfl

theorem observer (r : Relation) :
    observe (commit r) 14 = some ([
      (.body,[arg 0,arg 1,arg 2,arg 3]),
      (.borrow,outputs .body 14),
      (.work,outputs .borrow 2),
      (.erase,outputs .work 10),
      (.observe,arg 0 :: outputs .erase 10),
      (.copy,[arg 8,sp 3744,num 112])],outputs .body 14) := by
  cases r <;> rfl

/-- Substitute the committed result for the call symbol in the outer
wrapper. This checks every returned word, including padding positions. -/
def returned (r : Relation) (body : Nat → Nat) : Option (List Nat) := do
  let (_,entryOut) ← observe (entry r) 14
  let (_,commitOut) ← observe (commit r) 14
  entryOut.mapM fun w => do
    let .produced .committed i := w | none
    let .produced .body j ← commitOut[i]? | none
    return body j

theorem returned_eq (r : Relation) (body : Nat → Nat) :
    returned r body = some ((List.range 14).map body) := by
  rw [returned,facade,observer]
  rfl

end Fastpq.Security.Native.Abi
