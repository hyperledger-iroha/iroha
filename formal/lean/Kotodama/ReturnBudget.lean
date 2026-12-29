import Kotodama.CoreReturn
import Kotodama.SubscriptionReturn

/-!
# Ordered normal returns with reserve-all preparation

The fifteen direct Core rows and two subscription operations use the
measured charges in CoreReturn and SubscriptionReturn. Assume the selected
ABI V1 or runtime lifecycle route, the stated branch and canonical byte
lengths, retained effects, successful host checks and truthful measurements.
Each element is one SCALL with no intervening caller charges. Assume healthy
isolation, public inputs and outputs, no recorder refusal, no outstanding
reserve and no other gas movements. The sequence starts before its first
opcode. An empty sequence is free.

`need` is the least gas for these particular model transitions, conditional
on the supplied successful body replies. It does not imply that another
initial balance would cause the same branch or that the real host would
succeed. The return quote bounds net debits. The physical reservation can
exceed the quote. No statement guarantees allocation, dispatch permissions,
freedom from panics, transaction success or ledger settlement.
-/
namespace Kotodama.ReturnBudget
open Kotodama.NativeGas (ceiling)
open Kotodama.Dispatch (completed bill charged_return)

inductive Item where
  | direct (s : CoreReturn.Step)
  | subscription (a : SubscriptionBudget.Action)

def net : Item → Nat
  | .direct s => CoreReturn.amount s.op s.work
  | .subscription a => SubscriptionBudget.accumulated 0 (SubscriptionBudget.queue a)

def minimum : Item → Nat
  | .direct s => CoreReturn.floor s.op
  | .subscription _ => NativeGas.minimum .subscription

def limit : Item → Nat
  | .direct s => CoreReturn.limit s.op
  | .subscription a => SubscriptionReturn.price (SubscriptionReturn.operation a)

theorem bounded (x : Item) : max (minimum x) (net x) ≤ limit x := by
  cases x with
  | direct s =>
    have h := CoreReturn.bounded s.op s.work s.ok
    simp only [minimum, limit, net]
    omega
  | subscription a =>
    have h := SubscriptionReturn.covered a
    have f : 4096 ≤ SubscriptionReturn.price (SubscriptionReturn.operation a) := by
      cases SubscriptionReturn.operation a <;> decide
    simp only [minimum, NativeGas.minimum, limit, net]
    omega

theorem one (x : Item) {cap v : Nat} (inside : v ≤ cap) (machine : cap ≤ ceiling)
    (funded : max (minimum x) (net x) ≤ v) (logging : Bool) :
    minimum x ≤ v ∧
    completed (bill cap v v logging false (.ok (net x))) =
      some ⟨v - net x, .success⟩ ∧
    v + 5 - (v - net x) ≤ 5 + limit x := by
  have enough : net x ≤ v := by omega
  have bound := bounded x
  rw [charged_return false logging inside machine (Nat.le_refl _) enough]
  exact ⟨by omega, rfl, by omega⟩

/-- Only the debit projection of one fully reserved SCALL is a local
price premise for FlowBudget.returned_net. -/
theorem projected (x : Item) {v : Nat} (fits : net x ≤ v) :
    FlowBudget.Fits
      (FlowBudget.measure
        (FlowBudget.debits
          (.one ⟨5 + v, 5 + net x, true⟩ (Nat.add_le_add_left fits 5))))
      (5 + limit x) := by
  have h := bounded x
  exact ⟨Nat.le_refl _, Nat.add_le_add_left (by omega) 5⟩

/-- At entry to a step, enough gas must remain for the descriptor floor
and for the body's net debit followed by the rest of the trace. -/
def need : List Item → Nat
  | [] => 0
  | x :: xs => 5 + max (minimum x) (net x + need xs)

def spend : List Item → Nat
  | [] => 0
  | x :: xs => 5 + net x + spend xs

def quote : List Item → Nat
  | [] => 0
  | x :: xs => 5 + limit x + quote xs

inductive Admits : List Item → Nat → Nat → Prop where
  | done (v : Nat) : Admits [] v v
  | step {x : Item} {xs : List Item} {v out : Nat}
      (funded : 5 + max (minimum x) (net x) ≤ v)
      (rest : Admits xs (v - 5 - net x) out) :
      Admits (x :: xs) v out

theorem exact_threshold (xs : List Item) (v out : Nat) :
    Admits xs v out ↔ need xs ≤ v ∧ out + spend xs = v := by
  induction xs generalizing v with
  | nil =>
    constructor
    · intro h
      cases h
      simp [need, spend]
    · intro h
      simp [spend] at h
      rw [← h.2]
      exact .done out
  | cons x xs ih =>
    constructor
    · intro h
      cases h with
      | step funded rest =>
        have tail := (ih _).mp rest
        simp only [need, spend]
        omega
    · intro h
      simp only [need, spend] at h
      exact .step (by omega) ((ih _).mpr (by omega))

theorem price_bounds_need (xs : List Item) :
    spend xs ≤ need xs ∧ need xs ≤ quote xs := by
  induction xs with
  | nil => exact ⟨Nat.le_refl _, Nat.le_refl _⟩
  | cons x xs ih =>
    have h := bounded x
    simp only [need, spend, quote]
    omega

theorem sufficient (xs : List Item) (v : Nat) (funded : quote xs ≤ v) :
    Admits xs v (v - spend xs) := by
  have h := price_bounds_need xs
  exact (exact_threshold xs v _).mpr (by omega)

/-- A skipped bill unregisters a trigger. Funding only the net charge is insufficient. -/
theorem skip_boundary :
    let x := Item.subscription .skip
    spend [x] = 155 ∧ need [x] = 4101 ∧
    (¬ ∃ out, Admits [x] 4100 out) ∧ Admits [x] 4101 3946 := by
  simp only [exact_threshold]
  exact ⟨by decide, by decide, fun ⟨_, h, _⟩ => (by decide : ¬ need [.subscription .skip] ≤ 4100) h, by decide⟩


/-- Below the minimum, preparation returns an unmetered trap. Otherwise
it quotes the whole post-opcode balance. -/
def prepare (x : Item) (v : Nat) : Dispatch.Reply :=
  if v < minimum x then .trap none else .ok v

def invoke (x : Item) (cap v : Nat) (logging : Bool) (reply : Dispatch.Reply) :
    Dispatch.Record :=
  Dispatch.run cap v false (if logging then .active else .off) false
    (some (prepare x v)) (some reply) false

/-- The short preparation leaves the post-SCALL balance intact and never
calls the body. A body trap without a measurement can instead consume it all. -/
theorem refused (x : Item) (cap v : Nat) (logging : Bool) (reply : Dispatch.Reply)
    (short : v < minimum x) :
    invoke x cap v logging reply = Dispatch.refused v .trap := by
  unfold invoke prepare
  rw [if_pos short]
  cases logging <;> rfl

theorem reserved (x : Item) (cap v : Nat) (logging : Bool) (reply : Dispatch.Reply)
    (enough : minimum x ≤ v) :
    invoke x cap v logging reply = bill cap v v logging false reply := by
  unfold invoke prepare
  rw [if_neg (Nat.not_lt.mpr enough)]
  cases logging <;> simp [Dispatch.run, Dispatch.prepared, Dispatch.debit,
    Dispatch.execute, Dispatch.recorded] <;> rfl

/-- The supplied success reply can complete only within the reserved gas.
A real underfunded body can return a trap instead. -/
theorem success_iff (x : Item) (cap v out : Nat) (logging : Bool)
    (inside : v ≤ cap) (machine : cap ≤ ceiling) :
    completed (invoke x cap v logging (.ok (net x))) = some ⟨out, .success⟩ ↔
      max (minimum x) (net x) ≤ v ∧ out = v - net x := by
  by_cases floor : v < minimum x
  · rw [refused _ _ _ _ _ floor]
    simp [completed, Dispatch.refused]
    omega
  · rw [reserved _ _ _ _ _ (by omega)]
    by_cases cost : v < net x
    · rw [(CoreReturn.callback_overrun (cap := cap) cost logging).1]
      simp
      omega
    · rw [(one x inside machine (by omega) logging).2.1]
      simp
      omega

/-- Each successful reply supplies the actual refunded balance for the
next opcode. A failure in preparation cannot produce a successor state. -/
def Completes (cap : Nat) (logging : Bool) : List Item → Nat → Nat → Prop
  | [], v, out => v = out
  | x :: xs, v, out =>
    5 ≤ v ∧
    ∃ rest, completed (invoke x cap (v - 5) logging (.ok (net x))) =
      some ⟨rest, .success⟩ ∧ Completes cap logging xs rest out

theorem replay (xs : List Item) (v out cap : Nat) (logging : Bool)
    (inside : v ≤ cap) (machine : cap ≤ ceiling) :
    Completes cap logging xs v out ↔ Admits xs v out := by
  induction xs generalizing v with
  | nil =>
    rw [exact_threshold]
    simp only [Completes, need, spend]
    omega
  | cons x xs ih =>
    simp only [Completes]
    constructor
    · rintro ⟨op, rest, paid, tail⟩
      obtain ⟨fits, rfl⟩ := (success_iff x cap (v - 5) rest logging (by omega) machine).mp paid
      exact .step (by omega) ((ih _ (by omega)).mp tail)
    · intro h
      cases h with
      | step funded rest =>
        exact ⟨by omega, v - 5 - net x,
          (success_iff x cap (v - 5) _ logging (by omega) machine).mpr ⟨by omega, rfl⟩,
          (ih _ (by omega)).mpr rest⟩

theorem completes_iff (xs : List Item) (v out cap : Nat) (logging : Bool)
    (inside : v ≤ cap) (machine : cap ≤ ceiling) :
    Completes cap logging xs v out ↔ need xs ≤ v ∧ out + spend xs = v :=
  (replay xs v out cap logging inside machine).trans (exact_threshold xs v out)

theorem budgeted (xs : List Item) (v cap : Nat) (logging : Bool)
    (inside : v ≤ cap) (machine : cap ≤ ceiling) (funded : quote xs ≤ v) :
    Completes cap logging xs v (v - spend xs) ∧
    ∀ out, Completes cap logging xs v out → out + spend xs = v := by
  constructor
  · exact (replay _ _ _ _ _ inside machine).mpr (sufficient xs v funded)
  · intro out h
    exact ((exact_threshold _ _ _).mp ((replay _ _ _ _ _ inside machine).mp h)).2

/-- Two skipped subscriptions reuse the first refund. Both calls debit
155 units, but the last still needs 4,096 after its SCALL. -/
theorem reuse_refund :
    let x := Item.subscription .skip
    spend [x, x] = 310 ∧ need [x, x] = 4256 ∧
    (¬ ∃ out, Admits [x, x] 4255 out) ∧ Admits [x, x] 4256 3946 := by
  simp only [exact_threshold]
  exact ⟨by decide, by decide, fun ⟨_, h, _⟩ =>
    (by decide : ¬ need [.subscription .skip, .subscription .skip] ≤ 4255) h, by decide⟩

/-- Without a subscription floor, each operation already spends its
minimum. The mixed trace therefore recovers the direct-only result. -/
theorem direct (xs : List CoreReturn.Step) :
    need (xs.map .direct) = CoreReturn.actual xs ∧
    spend (xs.map .direct) = CoreReturn.actual xs ∧
    quote (xs.map .direct) = CoreReturn.budget xs := by
  induction xs with
  | nil => exact ⟨rfl, rfl, rfl⟩
  | cons s xs ih =>
    have h := (CoreReturn.bounded _ _ s.ok).1
    simp only [List.map, need, spend, quote, minimum, net, limit, CoreReturn.actual,
      CoreReturn.budget]
    omega

/-- A skipped bill followed by a zero-depth request still needs only
4,101 units. Reversing the same pair changes the threshold but not the debit. -/
theorem checked :
    let x := Item.subscription .skip
    let y := Item.direct ⟨.depth, ⟨0, 0⟩, trivial⟩
    need [x, y] = 4101 ∧ need [y, x] = 4122 ∧
    spend [x, y] = 176 ∧ spend [y, x] = 176 ∧
    completed (invoke x 4101 4095 true (.ok 150)) = some ⟨4095, .trap⟩ ∧
    completed (invoke x 4101 4096 false (.trap none)) = some ⟨0, .trap⟩ ∧
    completed (invoke x 4101 4096 true (.ok 150)) = some ⟨3946, .success⟩ ∧
    completed (invoke (.subscription (.usage 4032)) 4101 4096 true (.ok 4096)) =
      some ⟨0, .success⟩ ∧
    minimum (.subscription (.usage 0)) = 4096 ∧ limit x = 2097860 ∧
    limit (.subscription (.usage 0)) = 1048640 ∧
    need [x, x] = 4256 ∧ spend [x, x] = 310 := by
  decide

end Kotodama.ReturnBudget
