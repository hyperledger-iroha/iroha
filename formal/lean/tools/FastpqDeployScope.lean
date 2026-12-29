import FastpqDeployScopeIR
import FastpqDeployRelease
import FastpqDeployContext
import FastpqDeployLayers
import FastpqDeployPool

/-! From the ordinary verifier's funding check to the Norito decode scope
and back. The context constructor has returned, its 72-byte stack object
is live and disjoint, and the layer call has read-only access to that
object. A successful result and a Rust error both use the normal exit.
An unwind carries the original landing-pad pair, never a verifier result.

TODO: derive the argument validity and atomic observations from the allocator
and thread semantics. Prove the inlined artifact computation in unit 07 and
the final compiler, linker, loader and exception runtime correspondence. -/

-- Rust: crates/norito/src/core.rs::pub fn with_decode_limits_scope
-- Rust: crates/norito/src/core.rs::impl DecodeBudgetContext
-- Rust: crates/fastpq_prover/src/backend/compact_artifact/execution_effect.rs::pub(in crate::backend) fn verify(
namespace Fastpq.Security.DeployScope
open DeployResult (Image)
open DeployRelease (Event)
open DeployContext (read64 construct)
set_option maxHeartbeats 1200000
set_option maxRecDepth 8192

abbrev ExceptionPair := Nat × UInt32
inductive Exit where
  | returned (bytes : Image)
  | raised (exception : ExceptionPair)
  | abort
  | invalid

structure Trace where
  blocks : List Nat
  events : List Event
  outcome : Exit

def prepend (pc : Nat) (events : List Event) (rest : Trace) : Trace :=
  ⟨pc :: rest.blocks, events ++ rest.events, rest.outcome⟩

/-- The old counts are observations at separate atomic operations. A failure
in the charged owner's destructor is observable only on the shared branch.
The Arc slow path is nounwind in the defining unit. -/
structure Frame where
  ctx : Nat
  word : Nat → Nat
  strong : Nat
  weak : Nat
  chargedPanic : Option ExceptionPair

def op (pc : Nat) := program.lookup pc

/-- Interpret the suffix after the first invoke. The field offset is SSA
register %11. No return value is read on a resume edge. Insufficient fuel
and unknown labels are explicit invalid executions. -/
def follow (f : Frame) (exit : Exit) : Nat → Nat → Nat → Trace
  | 0, _, _ => ⟨[], [], .invalid⟩
  | fuel+1, pc, field =>
    let next := follow f exit fuel
    match op pc with
    | some (.owner offset tag arc shared) =>
      prepend pc [.word f.ctx (f.word 0)]
        (next (if f.word 0 = tag then arc else shared) offset)
    | some (.release amount last slow done) =>
      let p := f.word field
      let count := (f.strong + (2^64 - amount)) % 2^64
      prepend pc [.pointer (f.ctx + field) p, .release p f.strong count]
        (next (if f.strong = last then slow else done) field)
    | some (.acquire done) =>
      prepend pc (.acquire :: DeployRelease.slow (f.ctx + field) (f.word field) f.weak)
        (next done field)
    | some (.charged done) =>
      prepend pc [.shared (f.ctx + field)] (match f.chargedPanic with
        | some fault => ⟨[], [], .raised fault⟩
        | none => next done field)
    | some (.drop resumeAt panicAt) =>
      let events := DeployRelease.cleanup f.ctx (f.word 0) (f.word 8) f.strong f.weak
      let target := if f.word 0 = 0 ∨ f.chargedPanic = none then resumeAt else panicAt
      prepend pc events (next target field)
    | some .finish => ⟨[pc], [], match exit with
      | .returned image => .returned image
      | _ => .invalid⟩
    | some .resume => ⟨[pc], [], match exit with
      | .raised fault => .raised fault
      | _ => .invalid⟩
    | some .abort => ⟨[pc], [], .abort⟩
    | _ => ⟨[pc], [], .invalid⟩

/-- The first invoke borrows the context at offset zero and forwards %0
and %2 directly. The two varying arguments are the layer count and depth. -/
def run (f : Frame) (layers : Nat → Nat → Exit) : Trace :=
  match op 3 with
  | some (.enter offset count normal unwind) =>
    let x := layers count (f.word offset)
    prepend 3 [] (match x with
      | .returned _ => follow f x 4 normal 0
      | .raised _ => follow f x 4 unwind 0
      | _ => ⟨[], [], x⟩)
  | _ => ⟨[], [], .invalid⟩

def normalBlocks (strong : Nat) :=
  if strong = 1 then [3,9,13,17,19] else [3,9,13,19]

theorem returns (f : Frame) (layers : Nat → Nat → Exit) (bytes : Image)
    (arc : f.word 0 = 0) (h : layers 1 (f.word 64) = .returned bytes) :
    run f layers =
      ⟨normalBlocks f.strong, DeployRelease.normal f.ctx 0 (f.word 8) f.strong f.weak,
        .returned bytes⟩ := by
  by_cases last : f.strong = 1 <;>
    simp [run, show op 3 = some (.enter 64 1 9 7) by rfl, h, follow,
      show op 9 = some (.owner 8 0 13 18) by rfl, arc,
      show op 13 = some (.release 1 1 17 19) by rfl, last,
      show op 17 = some (.acquire 19) by rfl,
      show op 19 = some .finish by rfl, prepend, normalBlocks,
      DeployRelease.normal, DeployRelease.dec]

theorem resumes (f : Frame) (layers : Nat → Nat → Exit) (fault : ExceptionPair)
    (arc : f.word 0 = 0) (h : layers 1 (f.word 64) = .raised fault) :
    run f layers =
      ⟨[3,7,22], DeployRelease.normal f.ctx 0 (f.word 8) f.strong f.weak, .raised fault⟩ := by
  simp only [run, show op 3 = some (.enter 64 1 9 7) by rfl, h, follow,
    show op 7 = some (.drop 22 20) by rfl, arc, true_or, ite_true,
    show op 22 = some .resume by rfl, DeployRelease.owned_same, prepend,
    List.append_nil, List.nil_append]

theorem doublePanic (f : Frame) (layers : Nat → Nat → Exit) (first second : ExceptionPair)
    (charged : f.word 0 ≠ 0) (h : layers 1 (f.word 64) = .raised first)
    (panic : f.chargedPanic = some second) :
    (run f layers).blocks = [3,7,20] ∧ (run f layers).outcome = .abort := by
  simp [run, show op 3 = some (.enter 64 1 9 7) by rfl, h, follow,
    show op 7 = some (.drop 22 20) by rfl, charged, panic,
    show op 20 = some .abort by rfl, prepend]

theorem halted (f : Frame) (layers : Nat → Nat → Exit) (h : layers 1 (f.word 64) = .abort) :
    run f layers = ⟨[3], [], .abort⟩ := by
  simp only [run, show op 3 = some (.enter 64 1 9 7) by rfl, h]
  rfl

#print axioms returns
#print axioms resumes
#print axioms doublePanic
#print axioms halted
end Fastpq.Security.DeployScope
