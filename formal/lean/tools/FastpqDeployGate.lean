import FastpqDeployLayers

/-! Normal artifact returns in FASTPQ deploy unit 07. Every edge is
checked against the graph used by the scope restoration theorem. The
trace records the origin of the first eight bytes of the 472-byte return
slot %36. Seven blocks write all ones. One block copies %17 in full.
The other writes of error details start at or beyond offset eight.

A test at an invoke means the callee returned normally. Unwinding
cleanup, including abort, does not produce a normal result. The scope
of the proof is this function's graph. TODO: derive the call observations
and instruction semantics from the linked runtime. -/

-- Rust: crates/fastpq_prover/src/backend/compact_artifact/execution_effect.rs::pub(in crate::backend) fn verify(
-- Rust: crates/fastpq_prover/src/backend/compact_bundle/execution_effect.rs::pub(in crate::backend) fn verify(
namespace Fastpq.Security.DeployGate
open DeployLayers (Edge edges)
open DeployResult (Image ones)
set_option maxRecDepth 8192
set_option maxHeartbeats 2800000

def source : List Nat := [64,76,82,88,94,100,105,110,116,118,124,129,136]

/-- The successful predecessor chain up to the full copy. The list
is checked against *every* edge, including failure and exception exits. -/
def checks : List Nat :=
  [5,50,56] ++ source ++
  [141,152,155,159,165,168,166,184,191,228,236,241,246,255,256,268,278,296,299,306]

def spine := checks ++ [312]
def failures : List Nat := [60,309,315,319,335,339,345]
def joined : List Nat := [313,318,332,344,351,355]

inductive Origin where
  | fresh | error | copied
  deriving DecidableEq, Repr

def update (pc : Nat) (tag : Origin) : Origin :=
  if pc = 312 then .copied else if pc ∈ failures then .error else tag

def required (pc : Nat) : List Nat := spine.takeWhile (· != pc)

/-- A destination on the successful chain can only be reached through
its immediate predecessor. Each join has an initialized tag on entry. -/
def valid (e : Edge) : Bool :=
  decide ((e.dst ∈ spine → e.src ∈ checks ∧ e.unwind = false ∧
    required e.dst = required e.src ++ [e.src]) ∧
    (e.dst ∈ joined → e.src ∈ joined ∨ e.src = 312 ∨ e.src ∈ failures))

theorem graph : edges.all valid = true := by decide

/-- The two arms of each decisive branch are complementary. The
normal successor of each decisive invoke also lies on the chain. -/
def permitted (pass : Nat → Bool) (e : Edge) : Prop :=
  e.src ∈ checks → (e.dst ∈ spine ↔ pass e.src = true)

inductive Run (pass : Nat → Bool) : Nat → Origin → Prop where
  | start : Run pass 5 .fresh
  | step {e : Edge} {o : Origin} :
      Run pass e.src o → e ∈ edges → permitted pass e →
      Run pass e.dst (update e.src o)

def Passed (pass : Nat → Bool) (ps : List Nat) := ∀ i ∈ ps, pass i = true

theorem invariant {pass pc o} (path : Run pass pc o) :
    (pc ∈ spine → Passed pass (required pc)) ∧
    (pc ∈ joined → o ≠ .fresh) ∧ (o = .copied → Passed pass checks) := by
  induction path with
  | start =>
    refine ⟨?_,?_,?_⟩
    · intro _
      change Passed pass []
      simp [Passed]
    · intro h
      exact False.elim ((by decide : 5 ∉ joined) h)
    · intro h
      contradiction
  | @step e o _ edge test ih =>
    have h := List.all_eq_true.mp graph e edge
    obtain ⟨enter,exit⟩ := of_decide_eq_true h
    refine ⟨?_,?_,?_⟩
    · intro on
      obtain ⟨src,_,eq⟩ := enter on
      have prev := ih.1 (List.mem_append_left _ src)
      rw [eq]
      intro j member
      rcases List.mem_append.mp member with mem | mem
      · exact prev j mem
      · rw [List.mem_singleton.mp mem]
        exact (test src).mp on
    · intro done
      rcases exit done with old | root | fail
      · have init := ih.2.1 old
        unfold update
        split
        · decide
        split
        · decide
        exact init
      · simp [update,root]
      · simp only [update,fail,ite_true]
        split <;> decide
    · intro copy
      by_cases atCopy : e.src = 312
      · have prev := ih.1 (by rw [atCopy]; decide)
        rw [atCopy, show required 312 = checks from rfl] at prev
        exact prev
      · by_cases bad : e.src ∈ failures
        · simp [update,atCopy,bad] at copy
        · exact ih.2.2 (by simpa [update,atCopy,bad] using copy)

theorem written {pass o} (path : Run pass 355 o) : o = .error ∨ o = .copied := by
  have init := (invariant path).2.1 (by decide)
  cases o <;> simp_all

/-- The incoming error payload may have any bytes beyond its first
word here. The stronger error-specific projections preserve those too. -/
def Represents (o : Origin) (inner result : Image) : Prop :=
  match o with
  | .fresh => False
  | .error => ones result 0 8
  | .copied => ∀ i : Fin 472, result i.val = inner i.val

theorem accepted (inner result old : Image) {pass o}
    (path : Run pass 355 o) (data : Represents o inner result)
    (ok : ¬ ones ((DeployResult.run old result).2 0) 0 8) :
    Passed pass checks ∧ ∀ i : Fin 472, (DeployResult.run old result).2 0 i.val = inner i.val := by
  have good : ¬ ones result 0 8 := fun h => ok ((DeployResult.preserved old result).1.mpr h)
  rcases written path with rfl | rfl
  · exact False.elim (good data)
  · refine ⟨(invariant path).2.2 rfl,fun i => ?_⟩
    rw [(DeployResult.whole old result good).2]
    simp [i.isLt]
    exact data i

/-- A constructive converse. Verify the normal edges once as a list.
There is no path-length hypothesis on the safety theorem above. -/
def chain : Nat → List Nat → Bool
  | _, [] => true
  | pc, dst :: more =>
    decide (Edge.mk pc dst false ∈ edges ∧ pc ∈ checks ∧ dst ∈ spine ∧
      update pc .fresh = .fresh) && chain dst more

theorem forward {pass} (all : Passed pass checks) (pc : Nat) (more : List Nat)
    (atPC : Run pass pc .fresh) (steps : chain pc more = true) :
    Run pass (more.getLast?.getD pc) .fresh := by
  induction more generalizing pc with
  | nil => exact atPC
  | cons dst tail ih =>
    obtain ⟨h,rest⟩ := Bool.and_eq_true _ _ |>.mp steps
    obtain ⟨edge,before,after,tag⟩ := of_decide_eq_true h
    have next : Run pass dst (update pc .fresh) :=
      .step (e := ⟨pc,dst,false⟩) atPC edge (fun _ => iff_of_true after (all pc before))
    rw [tag] at next
    have last := ih dst next rest
    cases tail <;> exact last

theorem reaches {pass} (passed : Passed pass checks) : Run pass 355 .copied := by
  have atCopy : Run pass 312 .fresh :=
    forward passed 5 spine.tail .start (by decide)
  have one : Run pass 313 .copied :=
    .step (e := ⟨312,313,false⟩) atCopy (by decide) (fun h => False.elim ((by decide : 312 ∉ checks) h))
  have two : Run pass 344 .copied :=
    .step (e := ⟨313,344,false⟩) one (by decide) (fun h => False.elim ((by decide : 313 ∉ checks) h))
  have three : Run pass 351 .copied :=
    .step (e := ⟨344,351,false⟩) two (by decide) (fun h => False.elim ((by decide : 344 ∉ checks) h))
  exact .step (e := ⟨351,355,false⟩) three (by decide) (fun h => False.elim ((by decide : 351 ∉ checks) h))

theorem exactCopy (pass : Nat → Bool) : Run pass 355 .copied ↔ Passed pass checks :=
  ⟨fun path => (invariant path).2.2 rfl,reaches⟩

#print axioms graph
#print axioms invariant
#print axioms written
#print axioms accepted
#print axioms forward
#print axioms reaches
#print axioms exactCopy
end Fastpq.Security.DeployGate
