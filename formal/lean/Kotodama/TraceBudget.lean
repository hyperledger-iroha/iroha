import Kotodama.Dispatch
import Kotodama.DirectBudget

/-!
# Finite gas traces under the direct invocation ceiling

Combine the reserved dispatch rules with the direct transaction fee projection.
Take an actual finite trace. Successful events feed their post-refund balance
into the next event. Traps and local failures terminate the trace. The proof
uses the caller's budget even for a host that reserves all remaining gas.
It does not make such an entry eligible for an input-independent gas claim.

Non-SCALL inputs are individual atomic gas debits with their observed trap flags.
They include any allocation, argument and postlude work outside reserved dispatch.
The 5-unit SCALL debit precedes the reserved dispatcher, with refusal at any earlier
local gate represented by a stop. Oracle responses may depend on the balance.
Nested calls are contained in a callback charge, never also counted as a flat debit.
Inherit Dispatch and DirectBudget assumptions. Effects and business rollback are
about the row's publication bit only. No input-independent tariff, Rust refinement,
existence of callbacks, bounded time, storage bound or finality follows.
-/
namespace Kotodama.TraceBudget
open Kotodama.NativeGas Kotodama.DirectBudget
open Kotodama.Dispatch (Logger Reply run completed)

structure Inputs where
  secret : Bool
  logState : Logger
  recorder : Bool
  prepare : Option Reply
  body : Option Reply
  output : Bool

def invoke (cap v : Nat) (x : Inputs) : Kotodama.Dispatch.Record :=
  run cap v x.secret x.logState x.recorder x.prepare x.body x.output

inductive Event where
  | debit (amount : Nat) (trap : Bool)
  | scall (callback : Nat → Inputs)
  | abandon

def step (cap v : Nat) : Event → Option Result
  | .abandon => none
  | .debit n trap =>
    if v < n then some ⟨v, .trap⟩
    else some ⟨v - n, if trap then .trap else .success⟩
  | .scall f =>
    if v < 5 then some ⟨v, .trap⟩
    else completed (invoke cap (v - 5) (f (v - 5)))

/-- Only success permits a further debit, including any postlude. -/
def trace (cap : Nat) : List Event → Nat → Option Result
  | [], v => some ⟨v, .success⟩
  | e :: es, v =>
    match step cap v e with
    | none => none
    | some r => if r.outcome = .success then trace cap es r.balance else some r

theorem dispatch_bound (cap v : Nat) (x : Inputs) :
    (invoke cap v x).reserve = 0 ∧ (invoke cap v x).remaining ≤ v := by
  exact Kotodama.Dispatch.run_safe ..

theorem completed_balance {cap v : Nat} {x : Inputs} {r : Result}
    (ok : completed (invoke cap v x) = some r) :
    r.balance ≤ v ∧ r.outcome ≠ .quoteExceeded := by
  have h := (dispatch_bound cap v x).2
  generalize invoke cap v x = row at h ok
  unfold completed at ok
  cases reason : row.reason <;> simp [reason] at ok <;> subst r <;> exact ⟨h, by simp⟩

theorem step_bound {cap v : Nat} {e : Event} {r : Result}
    (ok : step cap v e = some r) :
    r.balance ≤ v ∧ r.outcome ≠ .quoteExceeded := by
  cases e with
  | abandon => contradiction
  | debit n trap =>
    cases trap <;> by_cases short : v < n <;> simp [step, short] at ok <;>
      subst r <;> simp
  | scall f =>
    simp only [step] at ok
    split at ok
    · cases ok
      exact ⟨Nat.le_refl _, by simp⟩
    · have h := completed_balance ok
      exact ⟨Nat.le_trans h.1 (Nat.sub_le ..), h.2⟩

theorem trace_bound {cap v : Nat} {es : List Event} {r : Result}
    (ok : trace cap es v = some r) :
    r.balance ≤ v ∧ r.outcome ≠ .quoteExceeded := by
  induction es generalizing v with
  | nil =>
    cases ok
    exact ⟨Nat.le_refl _, by simp⟩
  | cons e es ih =>
    simp only [trace] at ok
    cases eq : step cap v e with
    | none => simp [eq] at ok
    | some x =>
      have first := step_bound eq
      rw [eq] at ok
      by_cases good : x.outcome = .success
      · simp [good] at ok
        have later := ih ok
        exact ⟨Nat.le_trans later.1 first.1, later.2⟩
      · simp [good] at ok
        exact ok ▸ first

theorem append (cap v : Nat) (xs ys : List Event) :
    trace cap (xs ++ ys) v =
    match trace cap xs v with
    | none => none
    | some r => if r.outcome = .success then trace cap ys r.balance else some r := by
  induction xs generalizing v with
  | nil => simp [trace]
  | cons e es ih =>
    simp only [List.cons_append, trace]
    cases step cap v e with
    | none => rfl
    | some x =>
      by_cases good : x.outcome = .success <;> simp [good, ih]

theorem local_stop (cap v : Nat) (xs ys : List Event) (h : trace cap xs v = none) :
    trace cap (xs ++ ys) v = none := by rw [append, h]

theorem trap_stop (cap v rest : Nat) (xs ys : List Event)
    (h : trace cap xs v = some ⟨rest, .trap⟩) :
    trace cap (xs ++ ys) v = some ⟨rest, .trap⟩ := by simp [append, h]

/-- Project the whole invocation. A local refusal cannot fund an error row. -/
def publish (rate : Tariff) (recordGas effective : Nat) (events : List Event)
    (abandoned fits : Bool) (tail : Tail) : Option DirectBudget.Row :=
  (trace effective events effective).bind fun r =>
    project rate effective recordGas r abandoned fits tail

theorem no_local_row (rate : Tariff) (recordGas effective : Nat) (events : List Event)
    (abandoned fits : Bool) (tail : Tail)
    (stop : trace effective events effective = none ∨ abandoned = true) :
    publish rate recordGas effective events abandoned fits tail = none := by
  rcases stop with h|rfl
  · simp [publish, h]
  · unfold publish
    cases trace effective events effective <;> simp [project]

theorem business_iff (rate : Tariff) (recordGas effective : Nat) (events : List Event)
    (abandoned fits : Bool) (tail : Tail) :
    (∃ row, publish rate recordGas effective events abandoned fits tail = some row ∧
      row.business = true) ↔
    abandoned = false ∧ fits = true ∧
      ∃ rest, trace effective events effective = some ⟨rest, .success⟩ := by
  unfold publish
  cases trace effective events effective with
  | none => simp
  | some r =>
    rcases r with ⟨v, o⟩
    cases o <;> cases abandoned <;> cases fits <;>
      simp [project, applied, Kotodama.DirectBudget.rejected]
    all_goals repeat' split
    all_goals simp_all

theorem accounts (rate : Tariff) (recordGas effective : Nat) (vm : Result)
    (abandoned fits : Bool) (tail : Tail) (row : DirectBudget.Row)
    (p : project rate effective recordGas vm abandoned fits tail = some row) :
    row.blockIncrement ≤ effective + recordGas ∧
    ((row.receiptGas = none ∧ row.burn = 0) ∨
      (row.receiptGas = some (effective - vm.balance + recordGas) ∧
       row.blockIncrement = effective - vm.balance + recordGas ∧
       row.burn = amount rate (effective - vm.balance + recordGas) ∧ 0 < row.burn)) := by
  rcases vm with ⟨v, o⟩
  cases abandoned <;> cases o <;> cases tail <;>
    simp [project, applied, Kotodama.DirectBudget.rejected] at p
  all_goals
    repeat' split at p
    all_goals try contradiction
    all_goals try simp only [Option.some.injEq] at p
    all_goals subst row
    all_goals simp
    all_goals omega

/-- A paid row uses the retained block work as its receipt basis. Reconcile
the fee against the signed ceiling even if the block limits usable work. -/
theorem receipt_bound (rate : Tariff) (signed blockWork recordGas : Nat)
    (events : List Event) (abandoned fits : Bool) (tail : Tail) (row : DirectBudget.Row)
    (p : publish rate recordGas (min signed blockWork) events abandoned fits tail =
        some row) :
    row.blockIncrement ≤ min signed blockWork + recordGas ∧
    ((row.receiptGas = none ∧ row.burn = 0) ∨
      ∃ vm, trace (min signed blockWork) events (min signed blockWork) = some vm ∧
        vm.balance ≤ min signed blockWork ∧
        vm.outcome ≠ .quoteExceeded ∧
        row.receiptGas = some row.blockIncrement ∧ 0 < row.burn ∧
        row.burn + rate.gasRate * (signed - min signed blockWork + vm.balance) =
          amount rate (signed + recordGas)) := by
  unfold publish at p
  cases h : trace (min signed blockWork) events (min signed blockWork) with
  | none => simp [h] at p
  | some vm =>
    rw [h] at p
    have safe := trace_bound h
    have basis := accounts rate recordGas (min signed blockWork) vm abandoned fits tail row p
    refine ⟨basis.1, ?_⟩
    rcases basis.2 with empty | ⟨receipt, gas, value, pos⟩
    · exact .inl empty
    · refine .inr ⟨vm, rfl, safe.1, safe.2, by rw [receipt, gas], pos, ?_⟩
      rw [value]
      exact ceiling_refund rate recordGas safe.1
/-- Active logs, no capture or privacy faults. This instantiates reserve-available
only after all other descriptor and policy checks have passed. -/
def reserveAll (minimum : Nat) (reply : Option Reply) (v : Nat) : Inputs :=
  ⟨false, .active, false, some (if v < minimum then .trap none else .ok v), reply, false⟩

theorem below_minimum {cap v minimum : Nat} (entry : 5 ≤ v) (short : v - 5 < minimum)
    (body : Option Reply) :
    step cap v (.scall (reserveAll minimum body)) = some ⟨v - 5, .trap⟩ := by
  simp [step, Nat.not_lt.mpr entry, invoke, reserveAll, short]
  rfl

theorem full_metered {cap v minimum a : Nat} (inside : v ≤ cap) (valid : cap ≤ ceiling)
    (entry : 5 + minimum ≤ v) (fits : a ≤ v - 5) :
    step cap v (.scall (reserveAll minimum (some (.trap (some a))))) =
      some ⟨v - 5 - a, .trap⟩ := by
  have e : ¬v < 5 := by omega
  have f : ¬v - 5 < minimum := by omega
  simp only [step, e, ↓reduceIte, invoke, reserveAll, f]
  rw [Kotodama.Dispatch.clean_dispatch _ _ _ _ (.inr rfl),
      Kotodama.Dispatch.quote_debited _ _ _ (Nat.le_refl _),
      (Kotodama.Dispatch.records _ _).1,
      Kotodama.Dispatch.charged_trap _ _ (by omega) valid (Nat.le_refl _) fits]
  rfl

theorem full_unmetered {cap v minimum : Nat} (inside : v ≤ cap) (valid : cap ≤ ceiling)
    (entry : 5 + minimum ≤ v) :
    step cap v (.scall (reserveAll minimum (some (.trap none)))) =
      some ⟨0, .trap⟩ := by
  have e : ¬v < 5 := by omega
  have f : ¬v - 5 < minimum := by omega
  simp only [step, e, ↓reduceIte, invoke, reserveAll, f]
  rw [Kotodama.Dispatch.clean_dispatch _ _ _ _ (.inr rfl),
      Kotodama.Dispatch.quote_debited _ _ _ (Nat.le_refl _),
      (Kotodama.Dispatch.records _ _).1,
      Kotodama.Dispatch.unmetered _ _ (by omega) valid (Nat.le_refl _),
      Nat.sub_self]
  rfl

theorem all_or_zero {cap v minimum : Nat} (inside : v ≤ cap) (valid : cap ≤ ceiling)
    (entry : 5 + minimum ≤ v) (positive : 5 < v) (suffix : List Event) :
    trace cap (.scall (reserveAll minimum (some (.trap none))) :: suffix) v =
      some ⟨0, .trap⟩ ∧
    trace cap (.scall (reserveAll minimum (some (.trap (some 0)))) :: suffix) v =
      some ⟨v - 5, .trap⟩ ∧ 0 < v - 5 := by
  simp [trace, full_unmetered inside valid entry,
    full_metered inside valid entry (Nat.zero_le _)]
  omega

theorem whole_budget {cap minimum v : Nat} (valid : cap ≤ ceiling) (entry : 5 + minimum ≤ v)
    (xs ys : List Event) (ok : trace cap xs cap = some ⟨v, .success⟩) :
    trace cap (xs ++ .scall (reserveAll minimum (some (.trap none))) :: ys) cap =
      some ⟨0, .trap⟩ := by
  have inside : v ≤ cap := (trace_bound ok).1
  simp [append, ok, trace, full_unmetered inside valid entry]

/-- An arbitrary finite successful prefix may leave exactly enough to enter
the dispatch. If its reply is the supplied unmetered trap, no amount strictly
below the effective ceiling suffices, even without executing the suffix. -/
theorem lower_bound {cap minimum v claimed : Nat} (valid : cap ≤ ceiling)
    (entry : 5 + minimum ≤ v) (low : claimed < cap) (xs ys : List Event)
    (ok : trace cap xs cap = some ⟨v, .success⟩) :
    ∃ result, trace cap (xs ++ .scall (reserveAll minimum (some (.trap none))) :: ys) cap =
      some result ∧ result.outcome = .trap ∧ claimed < cap - result.balance := by
  exact ⟨⟨0, .trap⟩, whole_budget valid entry xs ys ok, rfl, low⟩

theorem paid_failure (rate : Tariff) (recordGas cap minimum v : Nat)
    (valid : cap ≤ ceiling) (entry : 5 + minimum ≤ v) (xs ys : List Event)
    (ok : trace cap xs cap = some ⟨v, .success⟩)
    (positive : 0 < amount rate (cap + recordGas)) (fits : Bool) :
    publish rate recordGas cap
      (xs ++ .scall (reserveAll minimum (some (.trap none))) :: ys) false fits .funded =
        some ⟨false, cap + recordGas, some (cap + recordGas),
          amount rate (cap + recordGas), true⟩ := by
  unfold publish
  rw [whole_budget valid entry xs ys ok]
  exact funded_rejection rate cap recordGas positive

/-- Regression tariff. Include a flat charge, byte costs and work costs. -/
private def price : Tariff := ⟨3, 5, 7, 11⟩
private def tryCall (m : Nat) (r : Option Kotodama.Dispatch.Reply) :=
  Event.scall (reserveAll m r)
private def call : Event := tryCall 4 (some (.ok 3))
private def stuck : Event := tryCall 4 (some (.trap none))
private def measured : Event := tryCall 4 (some (.trap (some 0)))
private def fee (xs : List Event) (tail : Tail := .funded) (fits := true) (stop := false) :=
  Kotodama.TraceBudget.publish price 2 26 xs stop fits tail

/-- Boundary calls, empty and explicit trap charges, refund reuse, local
refusals, failed publication and funded and unfunded transactions. -/
theorem checked :
    trace 26 [.debit 7 false, call] 26 = some ⟨11, .success⟩ ∧
    trace 26 [.debit 27 false, .abandon] 26 = some ⟨26, .trap⟩ ∧
    trace 26 [.debit 26 false] 26 = some ⟨0, .success⟩ ∧
    trace 26 [.debit 7 true, .abandon] 26 = some ⟨19, .trap⟩ ∧
    trace 26 [call] 4 = some ⟨4, .trap⟩ ∧
    trace 26 [call] 5 = some ⟨0, .trap⟩ ∧
    trace 26 [call] 8 = some ⟨3, .trap⟩ ∧
    trace 26 [call] 9 = some ⟨1, .success⟩ ∧
    trace 26 [stuck, .abandon] 26 = some ⟨0, .trap⟩ ∧
    trace 26 [measured, .abandon] 26 = some ⟨21, .trap⟩ ∧
    trace 26 [tryCall 1 (some (.trap (some 17)))] 26 = some ⟨4, .trap⟩ ∧
    trace 26 [tryCall 1 (some (.ok 22))] 26 = none ∧
    trace 26 [tryCall 1 (some (.deferHost 6))] 26 = none ∧
    trace 26 [tryCall 1 none] 26 = none ∧
    trace 26 [call, .debit 6 false, call, call] 26 = some ⟨4, .trap⟩ ∧
    fee [call, call] = some ⟨true, 18, some 18, 236, true⟩ ∧
    fee [call, stuck] = some ⟨false, 28, some 28, 346, true⟩ ∧
    fee [measured] = some ⟨false, 7, some 7, 115, true⟩ ∧
    fee [call, measured] .uncharged = some ⟨false, 15, none, 0, false⟩ ∧
    fee [.debit 27 false] .uncharged = some ⟨false, 0, none, 0, false⟩ ∧
    fee [call] .funded false = some ⟨false, 10, none, 0, false⟩ ∧
    fee [call] .funded true true = none ∧
    fee [call, .abandon, call] = none ∧
    fee [stuck] .deferred = none ∧
    fee [call, measured] .funded false = some ⟨false, 15, some 15, 203, true⟩ ∧
    trace ceiling [stuck] ceiling = some ⟨0, .trap⟩ ∧
    trace ceiling [measured] ceiling = some ⟨ceiling - 5, .trap⟩ := by
  decide

end Kotodama.TraceBudget
