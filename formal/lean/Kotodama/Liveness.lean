import Kotodama.Soundness

/-!
# Conditional completion of a Kotodama progress rule

One active instance, one fixed code selection and one integer rank. The progress argument
is independent of the scheduler. The scheduler must separately justify retries, inclusion,
resources and final publication. A charged failure leaves this rank unchanged even when
it changes an external fee balance.
-/
namespace Kotodama.Liveness

/-- Observations between consecutive versions of the contract's durable state. -/
inductive Outcome where
  | idle | refused | chargedFailure | rolledBack | otherCommit | driverCommit
  deriving DecidableEq

/-- `ready` means the parameterless driver returns successfully in the source semantics.
`resources` includes current authority, funding, applicable scope, gas, memory, host
conditions and downstream effect availability for that attempt. -/
structure Trace where
  rank : Nat → Int
  outcome : Nat → Outcome
  ready : Nat → Prop
  submitted : Nat → Prop
  included : Nat → Prop
  resources : Nat → Prop

/-- The ordinary source proof covers committed calls. Atomicity supplies the stutters. -/
def Step (r : Trace) (t : Nat) : Prop :=
  match r.outcome t with
  | .driverCommit => r.rank (t+1) ≤ r.rank t ∧ (0 < r.rank t → r.rank (t+1) < r.rank t)
  | .otherCommit => r.rank (t+1) ≤ r.rank t
  | _ => r.rank (t+1) = r.rank t

/-- Local premises generated for a progress rule. -/
structure Local (r : Trace) : Prop where
  bound : ∀ t, 0 ≤ r.rank t
  returns : ∀ t, 0 < r.rank t → r.ready t
  step : ∀ t, Step r t

/-- Every suffix beginning at or beyond `s` has a witness. -/
def Recurs (s : Nat) (p : Nat → Prop) : Prop := ∀ n ≥ s, ∃ k ≥ n, p k

/-- Fairness is needed only on a suffix with outstanding work. No consensus theorem
alone guarantees that a payer stays funded, a required authorization survives, or a
particular application call is ever submitted or selected. -/
structure Fair (r : Trace) : Prop where
  retry : ∀ s, (∀ n ≥ s, 0 < r.rank n) → Recurs s r.submitted
  select : ∀ s, Recurs s r.submitted → Recurs s r.included
  service : ∀ s, Recurs s r.included → Recurs s (fun k => r.included k ∧ r.resources k)
  publish : ∀ k, r.included k → r.resources k → r.ready k → r.outcome k = .driverCommit

variable {r : Trace}

theorem nonincrease (h : Local r) (t : Nat) : r.rank (t+1) ≤ r.rank t := by
  have step := h.step t
  unfold Step at step
  split at step <;> omega

theorem later (h : Local r) {m n : Nat} (le : m ≤ n) : r.rank n ≤ r.rank m := by
  induction le with
  | refl => exact Int.le_refl _
  | @step k _ ih => exact Int.le_trans (nonincrease h k) ih

theorem decrease (h : Local r) {t : Nat} (active : 0 < r.rank t)
    (done : r.outcome t = .driverCommit) : r.rank (t+1) < r.rank t := by
  have step := h.step t
  rw [Step, done] at step
  exact step.2 active

/-- Count only committed drivers that began with positive work. -/
def spent (r : Trace) : Nat → Nat
  | 0 => 0
  | t+1 => spent r t + if r.outcome t = .driverCommit ∧ 0 < r.rank t then 1 else 0

/-- This bound does not need fairness. No number of retries or competing commits
can increase the remaining successful-call budget. -/
theorem budget (h : Local r) (n : Nat) : r.rank n + (spent r n : Int) ≤ r.rank 0 := by
  induction n with
  | zero => simp [spent]
  | succ n ih =>
    rw [spent]
    split
    · rename_i step
      have := decrease h step.2 step.1
      omega
    · have := nonincrease h n
      omega

/-- Completion is permanent and uses at most the initial rank in productive commits. -/
theorem eventually_zero (h : Local r) (fair : Fair r) :
    ∃ n, (spent r n : Int) ≤ r.rank 0 ∧ ∀ t ≥ n, r.rank t = 0 := by
  suffices reaches : ∃ n, r.rank n = 0 by
    obtain ⟨n, done⟩ := reaches
    refine ⟨n, ?_, ?_⟩
    · have := budget h n
      omega
    · intro t le
      have := later h le
      have := h.bound t
      omega
  apply Classical.byContradiction
  intro never
  have positive (n : Nat) (_ : n ≥ 0) : 0 < r.rank n := by
    have := h.bound n
    have different : r.rank n ≠ 0 := fun eq => never ⟨n, eq⟩
    omega
  have service := fair.service 0 (fair.select 0 (fair.retry 0 positive))
  have drops (k : Nat) : ∃ n, r.rank n + (k : Int) ≤ r.rank 0 := by
    induction k with
    | zero => exact ⟨0, by simp⟩
    | succ k ih =>
      obtain ⟨n, bound⟩ := ih
      obtain ⟨m, le, included, available⟩ := service n (Nat.zero_le _)
      have active := positive m (Nat.zero_le _)
      have committed := fair.publish m included available (h.returns m active)
      have := decrease h active committed
      have := later h le
      exact ⟨m+1, by omega⟩
  obtain ⟨n, impossible⟩ := drops ((r.rank 0).toNat + 1)
  have := h.bound n
  omega

/-- With a stronger service guarantee, every positive state gets a driver commitment or
already reaches zero within a window of `w` observations. No wall-clock bound is assumed. -/
def ServiceWindow (r : Trace) (w : Nat) : Prop :=
  ∀ n, 0 < r.rank n → ∃ k, n ≤ k ∧ k < n+w ∧
    (r.rank k = 0 ∨ (r.included k ∧ r.resources k ∧ r.outcome k = .driverCommit))

theorem within_windows (h : Local r) {w : Nat} (window : ServiceWindow r w) (n : Nat) :
    r.rank (n + (r.rank n).toNat * w) = 0 := by
  suffices bound : ∀ b t : Nat, r.rank t ≤ (b : Int) → r.rank (t + b*w) = 0 from
    bound _ _ (by omega)
  intro b
  induction b with
  | zero =>
    intro t upper
    have := h.bound t
    simp only [Nat.zero_mul, Nat.add_zero]
    omega
  | succ b ih =>
    intro t upper
    rw [Nat.succ_mul, Nat.add_comm (b*w), ← Nat.add_assoc]
    apply ih
    by_cases active : 0 < r.rank t
    · obtain ⟨k, lo, hi, serviced⟩ := window t active
      have := later h lo
      have := later h (show k+1 ≤ t+w by omega)
      by_cases empty : r.rank k = 0
      · have := nonincrease h k
        omega
      · have := h.bound k
        have := decrease h (show 0 < r.rank k by omega) (serviced.resolve_left empty).2.2
        omega
    · have := later h (show t ≤ t+w by omega)
      omega

/-- Explicit source-to-obligation correspondence. A particular interpretation must
satisfy every hypothesis and identify the meaning of the generated goal. The lowering
and the mapping from the selected host's durable state are trusted at this boundary. -/
def InstanceOf (book : List (Obligation × Certificate)) (claim : Prop) : Prop :=
  ∃ o c, (o,c) ∈ book ∧ ∃ M ρ,
    (∀ a ∈ o.assumptions, (sem M o.nodes.get a).prop ρ) ∧
    ((sem M o.nodes.get o.goal).prop ρ ↔ claim)

def Checked (book : List (Obligation × Certificate)) : Prop :=
  ∀ o c, (o,c) ∈ book → check o c = true

theorem verified {book : List (Obligation × Certificate)} (checked : Checked book)
    {claim : Prop} (site : InstanceOf book claim) : claim := by
  obtain ⟨o, c, member, M, ρ, valid, means⟩ := site
  exact means.mp (check_sound o c (checked o c member) M ρ valid)

/-- Committed transitions need program evidence. A failed call instead needs the host's
atomic rollback guarantee. A driver that may fail in a pending state cannot use this rule. -/
structure Refinement (book : List (Obligation × Certificate)) (r : Trace) : Prop where
  bound : ∀ t, InstanceOf book (0 ≤ r.rank t)
  returns : ∀ t, 0 < r.rank t → InstanceOf book (r.ready t)
  commit : ∀ t, r.outcome t = .driverCommit ∨ r.outcome t = .otherCommit →
    InstanceOf book (Step r t)
  rollback : ∀ t, r.outcome t ≠ .driverCommit → r.outcome t ≠ .otherCommit →
    r.rank (t+1) = r.rank t

theorem checked_completion {book : List (Obligation × Certificate)} (checked : Checked book)
    (refines : Refinement book r) (fair : Fair r) :
    ∃ n, (spent r n : Int) ≤ r.rank 0 ∧ ∀ t ≥ n, r.rank t = 0 := by
  apply eventually_zero _ fair
  refine ⟨fun t => verified checked (refines.bound t),
          fun t positive => verified checked (refines.returns t positive), ?_⟩
  intro t
  by_cases committed : r.outcome t = .driverCommit ∨ r.outcome t = .otherCommit
  · exact verified checked (refines.commit t committed)
  · have hd : r.outcome t ≠ .driverCommit := fun e => committed (.inl e)
    have ho : r.outcome t ≠ .otherCommit := fun e => committed (.inr e)
    have rollback := refines.rollback t hd ho
    unfold Step
    cases e : r.outcome t <;> simp_all

/-- Repeated authorized submission and inclusion alone cannot replace settlement. -/
def unfunded : Trace where
  rank := fun _ => 1
  outcome := fun _ => .chargedFailure
  ready := fun _ => True
  submitted := fun _ => True
  included := fun _ => True
  resources := fun _ => False

theorem failed_settlement_can_stall :
    Local unfunded ∧ Recurs 0 unfunded.included ∧ ¬ Fair unfunded ∧
    ¬ ∃ n, ∀ t ≥ n, unfunded.rank t = 0 := by
  have included : Recurs 0 unfunded.included := fun n _ => ⟨n, Nat.le_refl n, trivial⟩
  refine ⟨⟨fun _ => by simp [unfunded], fun _ _ => trivial, fun _ => rfl⟩, included, ?_, ?_⟩
  · intro fair
    obtain ⟨_, _, _, impossible⟩ := fair.service 0 included 0 (Nat.zero_le _)
    exact impossible
  · rintro ⟨n, reaches⟩
    exact absurd (reaches n (Nat.le_refl _)) (by simp [unfunded])

end Kotodama.Liveness
