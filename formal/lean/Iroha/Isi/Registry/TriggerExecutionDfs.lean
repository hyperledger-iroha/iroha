import Iroha.Isi.Registry.TriggerExecutionScan

/-! The child interface starts at the scoped invocation in execute_trigger_event. It receives
the stored owner, loaded executable, firing event and checked expectation. Its implementation
owns profile selection, callback journal, synchronous depth reservation, dispatch, metering
and nested child effects. The interface permits ledger effects exclusively via Core.Prog.
A transaction's data firing counter never decreases during a child invocation. -/
namespace Iroha.Isi.Registry.TriggerExecution
open TriggerRegistration (Loaded Row)
inductive Source where
  | manual (id : Nat) (authority : AccountId) (args : String)
  | data (event : Event)

structure Invocation where
  id : Nat
  authority : AccountId
  executable : Loaded
  source : Source
  stepIndex : UInt32
  consent : Option DeferredCapture.Expectation

structure Runtime where
  child : Invocation → Prog State Unit
  firings_monotone : ∀ i w w', (child i).run w = .ok ((),w') → w.fam.firings ≤ w'.fam.firings

def invoke (rt : Runtime) (id : Nat) (r : Row) (src : Source) (index : UInt32) : Prog State Unit := do
  let w ← view
  let s := {w.fam with markedC10 := w.fam.markedC10 || (w.fam.reg.c10 id).isSome}
  setFam s
  let scope ← expect (expectation s id r) .policy
  rt.child ⟨id,r.owner,r.executable,src,index,scope⟩

theorem invoke_ok (rt id r src i) (w w' : World State) :
    (invoke rt id r src i).run w = .ok ((),w') ↔
    let s := {w.fam with markedC10 := w.fam.markedC10 || (w.fam.reg.c10 id).isSome}
    ∃ scope, expectation s id r = some scope ∧
      (rt.child ⟨id,r.owner,r.executable,src,i,scope⟩).run {w with fam := s} = .ok ((),w') := by
  isi_ok [invoke]

def project (w t : World State) : World State := ⟨w.ledger,t.authz,t.fam⟩

def afterHit (done : World State) (hit : Match) : World State × List Scan :=
  let settled := settle done hit.id hit.generation
  let (fresh,pushed) := capture settled.fam (hit.depth+1)
  ({settled with fam := fresh},pushed)

/-- A chained callback may change its own ID. Preparing its descendant scan clears the
internal event buffer and leaves the replacement and its permissions intact. -/
theorem afterHit_replacement (done : World State) (hit : Match)
    (changed : generation done.fam hit.id ≠ hit.generation) :
    (afterHit done hit).1.fam.reg = done.fam.reg ∧ (afterHit done hit).1.authz = done.authz ∧
    (afterHit done hit).1.ledger = done.ledger := by
  simp [afterHit,replaced_settles_unchanged done hit.id hit.generation changed,capture]

/-- Events emitted by a child run before the interrupted scan resumes. The counter bound in
State is 256 firings for the whole transaction. Non-firing scans do not consume a recursion
step and are traversed structurally by next. -/
def visit (rt : Runtime) : Nat → UInt32 → List Scan → Prog State Unit
  | allowance,index,stack => .view fun w =>
    match next w.ledger w.authz stack w.fam with
    | .error e => .fail e
    | .ok (s,none) => setFam s
    | .ok (s,some (hit,remaining)) => match allowance with
      | 0 => .fail .policy
      | n+1 => do
        setFam s
        invoke rt hit.id hit.row (.data hit.event) index
        let done ← view
        let result := afterHit done hit
        setTables result.1
        visit rt n (UInt32.ofNat (min (2^32-1) (index.toNat+1))) (result.2 ++ remaining)

def cascade (rt : Runtime) : Prog State Unit := .view fun w =>
  let s := w.fam
  if (s.reg.rows .data).isEmpty && !(s.reg.candidates.toList.any (fun p => p.2 == .data)) then
    setFam {s with pending := []}
  else
    let (fresh,stack) := capture s 1
    do setFam fresh; visit rt (256 - s.firings) 1 stack

/-- Every child and every DFS frame has the permission and value effects supplied by the
child implementation, together with the family's registry and permission cleanup. -/
theorem invoke_within (rt id r src index) {c : Effects} (hf : c.fam = true)
    (child : ∀ i, (rt.child i).Within c) : (invoke rt id r src index).Within c := by
  unfold invoke
  apply Prog.Within.bind Prog.Within.view
  intro w
  apply Prog.Within.bind (Prog.Within.setFam hf _)
  intro _
  apply Prog.Within.bind (Prog.Within.expect _ _)
  exact fun _ => child _

theorem visit_within (rt : Runtime) {c : Effects} (hf : c.fam = true) (ha : c.authz = true)
    (children : ∀ i, (rt.child i).Within c) (n index stack) : (visit rt n index stack).Within c := by
  induction n generalizing index stack with
  | zero =>
    rw [visit]
    intro w
    dsimp only
    cases e : next w.ledger w.authz stack w.fam with
    | error err => trivial
    | ok p =>
      obtain ⟨s,found⟩ := p
      cases found with
      | none => exact ⟨hf,trivial⟩
      | some pair => trivial
  | succ n ih =>
    rw [visit]
    intro w
    dsimp only
    cases e : next w.ledger w.authz stack w.fam with
    | error err => trivial
    | ok p =>
      obtain ⟨s,found⟩ := p
      cases found with
      | none => exact ⟨hf,trivial⟩
      | some pair =>
        obtain ⟨hit,remaining⟩ := pair
        apply Prog.Within.bind (Prog.Within.setFam hf _)
        intro _
        apply Prog.Within.bind (invoke_within rt _ _ _ _ hf children)
        intro _
        apply Prog.Within.bind Prog.Within.view
        intro done
        apply Prog.Within.bind (setTables_within _ hf ha)
        intro _
        apply ih

theorem cascade_within (rt : Runtime) {c : Effects} (hf : c.fam = true) (ha : c.authz = true)
    (children : ∀ i, (rt.child i).Within c) : (cascade rt).Within c := by
  intro w
  dsimp only
  split
  · exact ⟨hf,trivial⟩
  · apply Prog.Within.bind (Prog.Within.setFam hf _)
    intro _
    apply visit_within rt hf ha children

end Iroha.Isi.Registry.TriggerExecution
