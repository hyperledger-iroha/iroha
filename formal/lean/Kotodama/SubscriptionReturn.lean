import Kotodama.SubscriptionBudget
import Kotodama.FlowBudget

/-!
# C10 subscription prices on normal return

For ABI V1 and runtime lifecycle, Core reserves the remaining gas after
SCALL. Only the successful queue shapes and meter from SubscriptionBudget
are shared here. The Oracle error model does not establish C10 behavior.

Assume the correct syscall and branch, faithful native prices, successful
queue retention, measured output and no other balance changes. Both lengths
are final canonical UTF-8 bytes of successfully constructed Json values,
independently bounded by 1,048,576. The selected `Json::new` can panic.
This proves neither successful construction nor a bound on traps, peak
reservation, ledger fees or settlement.
-/
namespace Kotodama.SubscriptionReturn
open Kotodama.SubscriptionBudget
open Kotodama.NativeGas (ceiling reserve settle refund reserve_exact)

inductive Operation where
  | billing
  | usage
  deriving DecidableEq

def operation : Action → Operation
  | .usage _ => .usage
  | .skip | .cancel _ | .bill .. => .billing

/-- The prepared price uses one maximum document per metadata write. -/
def writePrice : Nat := 64 + 1 * 1048576

def price : Operation → Nat
  | .usage => writePrice
  | .billing => (writePrice + writePrice) + (180 + (150 + (200 + 50)))

/-- Usage has exactly one state write. Billing can skip, cancel, or bill
with at most one payment and at most one renewal. -/
theorem shape (a : Action) :
    1 ≤ (queue a).length ∧
    (queue a).length ≤ (if operation a = .usage then 1 else 5) := by
  cases a with
  | bill p n s i r =>
    cases p <;> cases n <;> cases r <;> simp [queue, operation]
  | _ => simp [queue, operation]

theorem covered (a : Action) :
    accumulated 0 (queue a) ≤ price (operation a) := by
  rw [measured]
  cases a with
  | skip => decide
  | usage s | cancel s => simp [cost, operation, price, writePrice]; omega
  | bill p n s i r =>
    cases p <;> cases n <;> cases r <;> simp [cost, operation, price, writePrice] <;> omega

/-- The physical reservation can exceed the price. Only the debit
projection supplies the local price premise in FlowBudget.returned_net. -/
theorem projected (a : Action) {reserved actual : Nat}
    (readback : actual = accumulated 0 (queue a)) (fits : actual ≤ reserved) :
    FlowBudget.Fits
      (FlowBudget.measure (FlowBudget.debits (.one ⟨reserved, actual, true⟩ fits)))
      (price (operation a)) := by
  exact ⟨Nat.le_refl actual, readback ▸ covered a⟩

/-- Successful dispatch refunds all but the measured queue.
Preparation alone does not suffice. -/
theorem returned (a : Action) {cap available reserved actual : Nat}
    (valid : cap ≤ ceiling) (funded : available ≤ cap)
    (prepared : reserve .subscription available = some reserved)
    (readback : actual = accumulated 0 (queue a))
    (success : (settle cap available reserved actual true).outcome = .success) :
    4096 ≤ available ∧ reserved = available ∧
    (settle cap available reserved actual true).balance + cost a = available ∧
    actual ≤ price (operation a) := by
  obtain ⟨floor, same⟩ := (reserve_exact .subscription).1.mp prepared
  subst reserved
  have enough : actual ≤ available := by
    apply Nat.le_of_not_gt
    intro short
    simp [settle, short] at success
  rw [refund funded valid (Nat.le_refl _) enough true]
  have exactCost := readback.trans (measured a)
  exact ⟨floor, rfl, by dsimp; omega, (projected a readback enough).2⟩

/-- Caller work includes SCALL, frame costs and other instructions.
Admission of their sum is a separate premise from host preparation. -/
theorem approved (a : Action) {actual other overhead bound : Nat}
    (readback : actual = accumulated 0 (queue a))
    (rest : other ≤ overhead)
    (approval : overhead + price (operation a) ≤ bound) :
    other + actual ≤ bound := by
  have high := covered a
  omega

/-- Check both capacities and abstract maximum witnesses. The two sample
roots assume 20 frame and 21 instruction gas. An unmetered failure can
consume more than the successful price. -/
theorem checked :
    price .billing = 2097860 ∧ price .usage = 1048640 ∧
    cost (.bill true true 1048576 1048576 true) = price .billing ∧
    cost (.usage 1048576) = price .usage ∧
    20 + 21 + price .billing = 2097901 ∧ 20 + 21 + price .usage = 1048681 ∧
    2097901 ≤ ceiling ∧
    reserve .subscription 2097861 = some 2097861 ∧
    (settle 2097861 2097861 2097861 2097861 false).balance = 0 ∧
    price .billing < 2097861 := by
  decide

end Kotodama.SubscriptionReturn
