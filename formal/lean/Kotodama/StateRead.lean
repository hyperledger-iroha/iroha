import Kotodama.StateRead.AccessLog

/-!
# Observable effects of a state read

This models the error check in IVM, the child return gate in contract_calls.rs,
and the decisions of two separate consumers. The dynamic prepass uses a global
conflict set on error. A deployed run rejects before artifact extraction and
accounts for rejected VM work. Its normal host leaves access logging disabled.
Reaching the next checks never implies that artifact application succeeds.

Assume an admitted instruction, no PC or cycle wrapping, successful custody
and journal restoration, and no local deferral. Normal completion assumes the
remaining execution and return validation succeed. A recoverable Result error
is a completed call. A VM trap cannot publish a child result.
-/
namespace Kotodama.StateRead
open Kotodama.NativeGas

inductive Mode where
  | root | rootErr | child | childErr | view
  deriving DecidableEq, Repr

def nested : Mode → Bool
  | .child | .childErr | .view => true
  | _ => false

inductive Journal where
  | live | reset | restored | keepReads
  deriving DecidableEq, Repr

def unwind (ok : Bool) : Mode → Journal
  | .root => .live
  | .rootErr => if ok then .reset else .live
  | .child => if ok then .live else .restored
  | .childErr | .view => if ok then .keepReads else .restored

def sticky (post : Bool) (journal : Journal) : Bool :=
  if journal == .restored then false else post

/-- One instruction. A tentative local write can survive diagnostic inspection.
A trap clears the call stack and captured root tables. -/
structure Step where
  pc : Nat
  cycles : Nat
  trapped : Bool
  tablesKept : Bool
  localWrite : Option Publication
  deriving DecidableEq, Repr

def execute (ok : Bool) (write : Option Publication) (pc cycles : Nat) : Step :=
  if ok then ⟨pc + 4, cycles + 1, false, true, write⟩
  else ⟨pc, cycles, true, false, write⟩

/-- Work fields are increments on the deployed rejection branch only, in VM gas
units. Fee settlement and successful execution accounting are outside this model.
Fallback and drain fields describe the independent dynamic access prepass. -/
structure Decision where
  journal : Journal
  issue : Bool
  gatePass : Bool
  parentPublication : Bool
  inheritedFault : Bool
  finishCalled : Bool
  reachArtifacts : Bool
  rejected : Bool
  rejectedWork : Nat
  rejectedFeeWork : Nat
  fallback : Bool
  drainForAccess : Bool
  deriving DecidableEq, Repr

def decision (mode : Mode) (ok quota trigger : Bool) (spent : Nat) : Decision :=
  let journal := unwind ok mode
  let issue := sticky quota journal
  let gate := !issue
  let allowed := ok && gate
  ⟨journal, issue, gate, nested mode && ok, nested mode && !ok, ok, allowed, !allowed,
   if allowed then 0 else spent, if allowed || trigger then 0 else spent, !allowed, allowed⟩

theorem stopped (write : Option Publication) (pc cycles : Nat) :
    execute false write pc cycles = ⟨pc, cycles, true, false, write⟩ := by rfl

theorem completed (write : Option Publication) (pc cycles : Nat) :
    execute true write pc cycles = ⟨pc + 4, cycles + 1, false, true, write⟩ := by rfl

theorem trap_route (mode : Mode) (quota trigger : Bool) (spent : Nat) :
    let d := decision mode false quota trigger spent
    d.parentPublication = false ∧ d.finishCalled = false ∧ d.reachArtifacts = false ∧
    d.rejected = true ∧ d.rejectedWork = spent ∧ d.fallback = true ∧ d.drainForAccess = false := by
  simp [decision]

theorem rejected_fee (mode : Mode) (quota : Bool) (spent : Nat) :
    (decision mode false quota false spent).rejectedFeeWork = spent ∧
      (decision mode false quota true spent).rejectedFeeWork = 0 := by
  simp [decision]

theorem quota_root (mode : Mode) (root : nested mode = false) (trigger : Bool) (spent : Nat) :
    let d := decision mode false true trigger spent
    d.issue = true ∧ d.gatePass = false ∧ d.journal = .live := by
  cases mode <;> simp_all [nested, decision, sticky, unwind]

/-- A successful budget recheck after child rollback is insufficient.
The separate error from the VM must still reach the root. -/
theorem quota_child (mode : Mode) (child : nested mode = true) (trigger : Bool) (spent : Nat) :
    let d := decision mode false true trigger spent
    d.issue = false ∧ d.gatePass = true ∧ d.journal = .restored ∧
    d.inheritedFault = true ∧ d.reachArtifacts = false := by
  cases mode <;> simp_all [nested, decision, sticky, unwind]

theorem root_result_error (trigger : Bool) (spent : Nat) :
    let d := decision .rootErr true false trigger spent
    d.finishCalled = true ∧ d.journal = .reset ∧ d.reachArtifacts = true := by
  simp [decision, sticky, unwind]

theorem child_result_error_or_view (mode : Mode) (h : mode = .childErr ∨ mode = .view)
    (trigger : Bool) (spent : Nat) :
    let d := decision mode true false trigger spent
    d.parentPublication = true ∧ d.journal = .keepReads ∧ d.reachArtifacts = true := by
  rcases h with rfl|rfl <;> simp [decision, nested, sticky, unwind]

theorem normal_child (trigger : Bool) (spent : Nat) :
    let d := decision .child true false trigger spent
    d.parentPublication = true ∧ d.journal = .live ∧ d.reachArtifacts = true := by
  simp [decision, nested, sticky, unwind]

/-- Rollback of a write queue, independent of retained read dependencies. -/
def observedHistory (journal : Journal) (prior current : List α) : List α :=
  match journal with
  | .reset => []
  | .live => current
  | .restored | .keepReads => prior

theorem no_child_suffix (mode : Mode) (h : nested mode = true)
    (prior suffix : List α) :
    observedHistory (unwind false mode) prior (prior ++ suffix) = prior := by
  cases mode <;> simp_all [nested, observedHistory, unwind]

/-- Completed child views and recoverable errors preserve read dependencies
while restoring the parent's write queue, even for a nonempty child suffix. -/
theorem preserving_reads_drops_child_writes (mode : Mode) (h : mode = .childErr ∨ mode = .view)
    (prior suffix : List α) :
    observedHistory (unwind true mode) prior (prior ++ suffix) = prior := by
  rcases h with rfl|rfl <;> rfl

/-- A clean parent budget after rollback does not authorize artifact extraction. -/
theorem budget_only_would_be_wrong :
    let d := decision .child false true false 83
    d.gatePass = true ∧ d.reachArtifacts = false ∧ d.rejectedFeeWork = 83 := by decide

/-- An actual late logger refusal keeps the whole post-opcode reservation.
The local register attempt cannot become a parent result or reach application.
The caller supplies attempted work for the enclosing invocation. -/
theorem refused_after_write {q lim a : Nat} {write : Publication} {u c d : Usage}
    (inside : q ≤ lim) (machine : lim ≤ ceiling) (failure : (retain u c d).issue ≠ none)
    (mode : Mode) (trigger : Bool) (spent : Nat) :
    let body := Reply.ok a write
    let obs := finish lim q (retention true body u c d).issue.isSome body
    let route := decision mode (decide (obs.vm.outcome = .success))
      (decide (obs.failure = some .budget)) trigger spent
    obs.vm.balance = 0 ∧ obs.wrote = some write ∧ route.parentPublication = false ∧
      route.reachArtifacts = false ∧ route.fallback = true := by
  simp [log_refusal_after_write inside machine failure, decision]

end Kotodama.StateRead
