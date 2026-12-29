import Kotodama.NativeGas

/-!
# Subscription staging and exact debit

The unselected Oracle profile executes SUBSCRIPTION_BILL and
SUBSCRIPTION_RECORD_USAGE through the Core host. Start after the SCALL
debit and descriptor checks. The host supplies the callback, period,
payment eligibility and renewal decisions. Lengths count the final UTF-8
bytes of canonical JSON in state and invoice metadata. The model assumes
the current native prices, append-only staging, a clean measurement marker,
faithful error classification and no independent gas movements.

Ordinary queue theorems assume successful output retention. A sticky
output failure restores the pre-call queue and prevents export.
A local refusal has no completed charge. This projection covers the
instruction sequence. It assumes faithful counter restoration and excludes
panic unwind, selected definition behavior, authorization, CPU cost and
ledger settlement.
-/

namespace Kotodama.SubscriptionBudget
open Kotodama.NativeGas

inductive Instruction
  | pay
  | writeState (bytes : Nat)
  | writeInvoice (bytes : Nat)
  | unregister
  | register
  deriving Repr, DecidableEq

def meter : Instruction → Nat
  | .pay => 180
  | .writeState b | .writeInvoice b => 64 + b
  | .unregister => 150
  | .register => 200 + 50

abbrev Len := Fin 1048577

inductive Action
  | skip
  | cancel (state : Len)
  | bill (canPay nonzero : Bool) (state invoice : Len) (renew : Bool)
  | usage (state : Len)

def queue : Action → List Instruction
  | .skip => [.unregister]
  | .cancel s => [.writeState s.val, .unregister]
  | .usage s => [.writeState s.val]
  | .bill canPay nonzero s i renew =>
    (if canPay && nonzero then [.pay] else []) ++
      [.writeState s.val, .writeInvoice i.val, .unregister] ++
        (if renew then [.register] else [])

def cost : Action → Nat
  | .skip => 150
  | .cancel s => 214 + s.val
  | .usage s => 64 + s.val
  | .bill paid nz s i renew =>
    278 + s.val + i.val + (if paid then if nz then 180 else 0 else 0) +
      (if renew then 250 else 0)

def accumulated (start : Nat) (items : List Instruction) :=
  items.foldl (fun gas i => min ceiling (gas + meter i)) start

theorem saturated (start : Nat) (items : List Instruction) (valid : start ≤ ceiling) :
    accumulated start items = min ceiling (start + (items.map meter).sum) := by
  induction items generalizing start with
  | nil => simp [accumulated, Nat.min_eq_right valid]
  | cons x xs ih =>
    change accumulated (min ceiling (start + meter x)) xs = _
    rw [ih _ (Nat.min_le_left _ _)]
    simp only [List.map_cons, List.sum_cons]
    omega

theorem price (a : Action) : ((queue a).map meter).sum = cost a := by
  cases a with
  | skip => decide
  | usage s => simp [queue, cost, meter]
  | cancel s => simp [queue, cost, meter]; omega
  | bill p n s i r =>
    cases p <;> cases n <;> cases r <;> simp [queue, cost, meter] <;> omega

theorem limit (a : Action) : cost a ≤ 2097860 := by
  cases a with
  | skip => decide
  | usage s | cancel s => simp [cost]; omega
  | bill p n s i r => cases p <;> cases n <;> cases r <;> simp [cost] <;> omega

theorem measured (a : Action) : accumulated 0 (queue a) = cost a := by
  rw [saturated _ _ (Nat.zero_le _), price, Nat.zero_add]
  exact Nat.min_eq_right (Nat.le_trans (limit a) (by decide))

theorem charged_once (p n r : Bool) (s i : Len) :
    (queue (.bill p n s i r)).count .pay = if p ∧ n then 1 else 0 := by
  cases p <;> cases n <;> cases r <;> simp [queue] <;> rfl

theorem ordered (p n r : Bool) (s i : Len) :
    (queue (.bill p n s i r)).filter (fun x => x != .pay) =
      [.writeState s.val, .writeInvoice i.val, .unregister] ++
        if r then [.register] else [] := by
  cases p <;> cases n <;> cases r <;> rfl

def stage (prior : List Instruction) (available : Nat) (a : Option Action) :=
  match a with
  | none => prior
  | some call =>
    if available < accumulated 0 (queue call) then prior else prior ++ queue call

theorem rollback (prior : List Instruction) (available : Nat) (a : Action) :
    stage prior available none = prior ∧
    stage prior available (some a) =
      if cost a ≤ available then prior ++ queue a else prior := by
  simp [stage, measured]
  split <;> split <;> first | rfl | omega

def result (cap available : Nat) (a : Action) : Result :=
  let charge := accumulated 0 (queue a)
  if available < charge then settle cap available available available false
  else settle cap available available charge true

theorem exact_debit (a : Action) {cap available : Nat} (valid : cap ≤ ceiling)
    (funded : available ≤ cap) :
    result cap available a =
      ⟨available - cost a, if available < cost a then .trap else .success⟩ := by
  by_cases short : available < cost a
  · simp only [result, measured, if_pos short]
    rw [unmetered_trap funded valid (Nat.le_refl available),
        Nat.sub_eq_zero_of_le (Nat.le_of_lt short), Nat.sub_self]
  · simp only [result, measured, if_neg short]
    exact refund funded valid (Nat.le_refl _) (Nat.le_of_not_lt short) true

/-- All output measurements succeed. The Boolean is only the later decision
to publish the new effects. Returning the prior queue projects preservation
of the pre-call history, without claiming the rejected internal queue was
rewound by the VM or committed by the ledger. -/
def dispatch (prior : List Instruction) (cap available : Nat) (accepted : Bool) (a : Action) :=
  match reserve .subscription available with
  | none => (none, prior)
  | some amount =>
    let out := result cap amount a
    (some out, if accepted then stage prior amount (some a) else prior)

theorem admission (prior : List Instruction) (a : Action) (accepted : Bool)
    {cap available : Nat} (valid : cap ≤ ceiling) (funded : available ≤ cap) :
    dispatch prior cap available accepted a =
      if available < 4096 then (none, prior)
      else (some ⟨available - cost a, if available < cost a then .trap else .success⟩,
            if accepted && decide (cost a ≤ available) then prior ++ queue a else prior) := by
  by_cases below : available < 4096
  · simp [dispatch, reserve, minimum, below]
  · simp only [dispatch, reserve, minimum, if_neg below, exact_debit a valid funded,
      (rollback prior available a).2]
    cases accepted <;> simp

/-- Preparation and execution must each be funded. Acceptance here
means the VM returned successfully, regardless of later publication. -/
theorem funding_iff (prior : List Instruction) (a : Action) (accepted : Bool)
    {cap available : Nat} (valid : cap ≤ ceiling) (funded : available ≤ cap) :
    ((dispatch prior cap available accepted a).1.map Result.outcome = some .success ↔
      max 4096 (cost a) ≤ available) := by
  rw [admission prior a accepted valid funded]
  by_cases low : available < 4096
  · simp [low]; omega
  · by_cases short : available < cost a
    · simp [low, short]; omega
    · simp [low, short]; omega

/-- Core captures the queue length before the subscription handler runs.
On refusal it truncates the same buffer, keeping exactly the original entries. -/
def restore {α : Type} (prior pending : List α) : List α :=
  (prior ++ pending).take prior.length

theorem restore_exact {α : Type} (prior pending : List α) :
    restore prior pending = prior := by
  exact List.take_left

/-- Inspect the staged queue before lifting any newly prepared effect
into the invocation. Local resource refusals return no completed result.
A completed unmetered error retains the whole reservation. -/
def failed (prior pending : List Instruction) (cap available : Nat)
    (localRefusal : Bool) : Option Result × List Instruction :=
  let restored := restore prior pending
  if localRefusal then (none, restored)
  else (some (settle cap available available available false), restored)

theorem partial_rollback (prior pending : List Instruction) {cap available : Nat}
    (valid : cap ≤ ceiling) (funded : available ≤ cap) :
    failed prior pending cap available true = (none, prior) ∧
    failed prior pending cap available false = (some ⟨0, .trap⟩, prior) := by
  simp [failed, restore_exact, unmetered_trap funded valid (Nat.le_refl available)]

theorem maximum_funds (prior : List Instruction) (a : Action) {cap available : Nat}
    (valid : cap ≤ ceiling) (funded : available ≤ cap) (enough : 2097860 ≤ available) :
    dispatch prior cap available true a =
      (some ⟨available - cost a, .success⟩, prior ++ queue a) := by
  have ok := Nat.le_trans (limit a) enough
  have floor : ¬ available < 4096 := by omega
  rw [admission prior a true valid funded]
  simp [floor, Nat.not_lt.mpr ok, ok]

/-- A sticky error prevents export even if the action built a prefix and
could afford the full charge. Normal-return local measurement refusals
have no completed gas verdict. These cases are distinct from a later rejection
of a successfully measured action by the outer transaction. -/
inductive Sticky
  | items | bytes | invalid | localFailure
  deriving Repr, DecidableEq

def deferred : Sticky → Bool
  | .localFailure => true
  | .items | .bytes | .invalid => false

structure Observation where
  completed : Option Result
  internal : List Instruction
  exported : Option (List Instruction)

/-- The position of the first failed output reservation is an input.
Core checks the sticky failure before the action result and gas preflight.
The stage guard rolls back every added entry, including those already
retained before the first failure. The failure itself survives. -/
def blocked (prior : List Instruction) (cap available : Nat) (why : Sticky)
    (a : Action) (first : Fin (queue a).length) : Observation :=
  let prefixItems := (queue a).take first.val
  let internal := restore prior prefixItems
  let completed :=
    if deferred why then none
    else some (settle cap available available available false)
  ⟨completed, internal, none⟩

theorem no_export (prior : List Instruction) {cap available : Nat}
    (valid : cap ≤ ceiling) (funded : available ≤ cap)
    (why : Sticky) (a : Action) (first : Fin (queue a).length) :
    let obs := blocked prior cap available why a first
    obs.exported = none ∧
    obs.completed = (if deferred why then none else some ⟨0, .trap⟩) ∧
    obs.internal = prior := by
  simp [blocked, restore_exact, unmetered_trap funded valid (Nat.le_refl available)]

theorem prefix_short (prior : List Instruction) (cap available : Nat)
    (why : Sticky) (a : Action) (first : Fin (queue a).length) :
    (blocked prior cap available why a first).internal.length <
        prior.length + (queue a).length := by
  have h := first.isLt
  simp only [blocked, restore_exact]
  omega

theorem floor_refusal {available : Nat} (below : available < 4096) :
    reserve .subscription available = none ∧ (prepareError available none).balance = available := by
  simp [reserve, minimum, below, prepareError]

theorem checked :
    deferred .items = false ∧ deferred .bytes = false ∧ deferred .invalid = false ∧
    deferred .localFailure = true ∧
    (dispatch [] 4095 4095 true .skip).1 = none ∧
    ((dispatch [] 4096 4096 true .skip).1.map Result.balance) = some 3946 := by
  decide

example : let obs := blocked [.pay] 4096 4096 .items (.cancel 40) ⟨1, by decide⟩
          obs.internal = [.pay] ∧ obs.exported = none ∧
          (obs.completed.map Result.balance) = some 0 := by decide
example : (blocked [] 4096 4096 .bytes (.cancel 5000) ⟨1, by decide⟩).internal = [] := by decide
example : let obs := blocked [.pay] 4096 4096 .localFailure (.cancel 40) ⟨1, by decide⟩
          obs.internal = [.pay] ∧ obs.completed = none ∧ obs.exported = none := by decide

example : cost (.bill true true 1048576 1048576 true) = 2097860 := by decide
example : cost (.bill true false 1048576 1048576 true) = 2097680 := by decide
example : cost (.bill false true 1048576 1048576 false) = 2097430 := by decide
example : cost (.usage 1048576) = 1048640 := by decide
example : cost (.cancel 1048576) = 1048790 := by decide
example : (result 4096 4096 (.usage 4033)).balance = 0 ∧
    (result 4096 4096 (.usage 4033)).outcome = .trap := by decide
example : (result 4096 4096 (.usage 4032)).balance = 0 ∧
    (result 4096 4096 (.usage 4032)).outcome = .success := by decide

end Kotodama.SubscriptionBudget
