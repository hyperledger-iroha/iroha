import Std

/-! Public complete-effect arithmetic after typed key checks, common-scale normalization,
representability checks and exact unsigned addition/subtraction. The unit domain here is ℕ;
correct interpretation of the 19 checked Rust limbs at that scale is a refinement premise. -/
-- Rust: crates/fastpq_prover/src/gadgets/public_transfer_statement/execution_effect.rs::fn check_effect_arithmetic(
-- Rust: crates/fastpq_prover/src/gadgets/public_transfer_statement/execution_effect/funded_preparation.rs::fn build_rows(
-- Rust: crates/fastpq_prover/src/gadgets/public_transfer_statement/execution_effect/funded_preparation.rs::fn chronology(

namespace Fastpq.Effects

structure Port where
  before : Nat
  afterValue : Nat
  deriving DecidableEq

inductive Kind where | transfer | mint | burn | retire
  deriving DecidableEq

structure Effect where
  /-- Identity includes both the definition and its incarnation. -/
  asset : Nat
  kind : Kind
  amount : Nat
  first : Port
  second : Port

def Valid (e : Effect) : Prop :=
  match e.kind with
  | .transfer => e.first.before = e.first.afterValue + e.amount ∧
                 e.second.afterValue = e.second.before + e.amount
  | .mint => 0 < e.amount ∧ e.first.afterValue = e.first.before + e.amount ∧
             e.second.afterValue = e.second.before + e.amount ∧
             e.first.before ≤ e.second.before ∧ e.first.afterValue ≤ e.second.afterValue
  | .burn => e.first.before = e.first.afterValue + e.amount ∧
             e.second.before = e.second.afterValue + e.amount ∧
             e.first.before ≤ e.second.before ∧ e.first.afterValue ≤ e.second.afterValue
  | .retire => e.first.before = 0 ∧ e.first.afterValue = 0 ∧
               e.second.before = 1 ∧ e.second.afterValue = 0

def change (p : Port) : Int := (p.afterValue : Int) - p.before

/-- Sum of changes to balance ports, including both sequential legs of a self-transfer. -/
def balanceChange (e : Effect) : Int :=
  match e.kind with
  | .transfer => change e.first + change e.second
  | .mint | .burn => change e.first
  | .retire => 0

/-- A retirement's first port is a zero supply update and its second is a presence bit. -/
def supplyChange (e : Effect) : Int :=
  match e.kind with
  | .transfer => 0
  | .mint | .burn => change e.second
  | .retire => change e.first

theorem balance_change_eq_supply_change {e : Effect} (valid : Valid e) :
    balanceChange e = supplyChange e := by
  cases k : e.kind <;> simp [Valid, balanceChange, supplyChange, change, k] at * <;> omega

/-- Count only occurrences for one exact asset incarnation, retaining all repeated ports. -/
def sumFor (asset : Nat) (measure : Effect → Int) : List Effect → Int
  | [] => 0
  | e :: es => (if e.asset = asset then measure e else 0) + sumFor asset measure es

theorem batch_conserves (asset : Nat) (effects : List Effect) (valid : ∀ e ∈ effects, Valid e) :
    sumFor asset balanceChange effects = sumFor asset supplyChange effects := by
  induction effects with
  | nil => rfl
  | cons e es ih =>
    simp only [sumFor, balance_change_eq_supply_change (valid e (by simp)),
      ih (fun x hx => valid x (List.mem_cons_of_mem _ hx))]

/-- Replay one key's ports in original leg order. Once the first pre-value is established,
the next update of this key must begin exactly at its last observed post-value. -/
def replay (key : Nat) (current : Nat) : List (Nat × Port) → Option Nat
  | [] => some current
  | (k, p) :: rest =>
    if k ≠ key then replay key current rest
    else if p.before = current then replay key p.afterValue rest else none

def net (key : Nat) : List (Nat × Port) → Int
  | [] => 0
  | (k, p) :: rest => (if k = key then change p else 0) + net key rest

/-- After successful chronology, summing this key's observed deltas is equivalent to a
single change from its original pre-value to its last post-value, across arbitrary interleaving. -/
theorem replay_telescopes {key first last : Nat} {rows : List (Nat × Port)}
    (ok : replay key first rows = some last) :
    net key rows = (last : Int) - first := by
  induction rows generalizing first with
  | nil =>
    simp [replay] at ok
    simp [net, ok]
  | cons row rest ih =>
    obtain ⟨k, p⟩ := row
    by_cases hk : k = key
    · by_cases hv : p.before = first
      · simp [replay, hk, hv] at ok
        simp [net, hk, ih ok, change, hv]
        omega
      · simp [replay, hk, hv] at ok
    · simp [replay, hk] at ok
      simpa [net, hk] using ih ok

theorem self_transfer_restores {key amount : Nat} {sender receiver : Port}
    (debit : sender.before = sender.afterValue + amount)
    (credit : receiver.afterValue = receiver.before + amount)
    (continuity : receiver.before = sender.afterValue) :
    replay key sender.before [(key, sender), (key, receiver)] = some sender.before := by
  have h : receiver.afterValue = sender.before := by omega
  simp [replay, continuity, h]

end Fastpq.Effects
