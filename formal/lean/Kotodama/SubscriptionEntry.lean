import Kotodama.NativeGas

/-!
Conditional on an already failed output measurement or output limit, model the
first Core dispatch guard. Assume admitted Oracle reserved dispatch, successful
privacy and register-log setup and restoration, zero initial reserve and no
other gas movements. The available gas is after the subscription SCALL debit.
Preparation can run, but the action cannot. A local error consumes the internal
reserve without completing. Export means certified execution artifacts only. This model cannot show reachability of injected failures,
unwinding safety, authority, admission, fees, state publication or consensus.
-/

namespace Kotodama.SubscriptionEntry
open Kotodama.NativeGas

inductive Fault
  | incomplete | localDecode | invalid | items | bytes
  deriving DecidableEq, Repr

inductive Prior
  | measured (failure : Fault) (budget : Option Fault)
  | budget (failure : Fault)
  deriving DecidableEq, Repr

/-- Only measurement faults in the first position and budget faults in the
second describe host inputs. The structural law allows arbitrary tags. -/
def guard : Prior → Fault
  | .measured first _ => first
  | .budget why => why

def localOnly : Fault → Bool
  | .incomplete | .localDecode => true
  | _ => false

/-- Internal gas balance is independent of whether a block can record a result. -/
structure Observation (α : Type) where
  error : Option Fault
  remaining : Nat
  reserved : Nat
  completed : Option Result
  retained : α
  /-- Certified output excludes diagnostic inspection of the retained queue. -/
  exported : Option α
  deriving Repr

def run {α : Type} (prior : α) (problem : Prior) (cap v : Nat) : Observation α :=
  match reserve .subscription v with
  | none =>
    let failed := prepareError v none
    ⟨none, failed.balance, 0, some failed, prior, none⟩
  | some q =>
    let why := guard problem
    let post := settle cap v q q false
    ⟨some why, post.balance, 0, if localOnly why then none else some post, prior, none⟩

variable {α : Type} (prior : α) (problem : Prior) {cap v : Nat}

theorem prepare_first (small : v < 4096) :
    run prior problem cap v = ⟨none, v, 0, some ⟨v, .trap⟩, prior, none⟩ := by
  simp [run, reserve, minimum, small, prepareError]

theorem after_debit (enough : 4096 ≤ v) (funded : v ≤ cap) (valid : cap ≤ ceiling) :
    run prior problem cap v =
      ⟨some (guard problem), 0, 0, if localOnly (guard problem) then none else some ⟨0, .trap⟩, prior, none⟩ := by
  simp [run, reserve, minimum, Nat.not_lt.mpr enough, unmetered_trap funded valid (Nat.le_refl v)]

theorem closed :
    let o := run prior problem cap v
    o.retained = prior ∧ o.exported = none ∧ o.reserved = 0 := by
  unfold run
  cases reserve .subscription v <;> simp

theorem priority (why : Fault) (budget : Option Fault) :
    run prior (.measured why budget) cap v = run prior (.measured why none) cap v := by
  unfold run
  cases reserve .subscription v <;> rfl

theorem incomplete (budget : Option Fault) (enough : 4096 ≤ v) (funded : v ≤ cap) (valid : cap ≤ ceiling) :
    run prior (.measured .incomplete budget) cap v =
      ⟨some .incomplete, 0, 0, none, prior, none⟩ := by
  rw [after_debit prior _ enough funded valid]
  rfl

theorem local_iff (enough : 4096 ≤ v) (funded : v ≤ cap) (valid : cap ≤ ceiling) :
    (run prior problem cap v).completed = none ↔
      guard problem = .incomplete ∨ guard problem = .localDecode := by
  rw [after_debit prior problem enough funded valid]
  cases guard problem <;> simp [localOnly]

theorem completed_trap (enough : 4096 ≤ v) (funded : v ≤ cap) (valid : cap ≤ ceiling) :
    (run prior problem cap v).completed = some ⟨0, .trap⟩ ↔
      guard problem = .items ∨ guard problem = .bytes ∨ guard problem = .invalid := by
  rw [after_debit prior problem enough funded valid]
  cases guard problem <;> simp [localOnly]

/-- Preserve the exact fault independently of the dispatch implementation. -/
theorem fault_identity (enough : 4096 ≤ v) (funded : v ≤ cap) (valid : cap ≤ ceiling) :
    (run prior problem cap v).error = some (match problem with
      | .measured why _ => why
      | .budget resource => resource) := by
  rw [after_debit prior problem enough funded valid]
  cases problem <;> rfl

theorem checked :
    (run [1] (.measured .incomplete (some .items)) 4096 4096).completed = none ∧
    (run [1] (.measured .invalid (some .bytes)) 4096 4096).error = some .invalid ∧
    (run [1] (.budget .items) 4095 4095).remaining = 4095 ∧
    (run [1] (.budget .bytes) 4096 4096).error = some .bytes ∧
    (run [1] (.measured .localDecode (some .items)) 4096 4096).completed = none ∧
    (run [1] (.budget .bytes) 4096 4096).completed = some ⟨0, .trap⟩ := by
  decide

end Kotodama.SubscriptionEntry
