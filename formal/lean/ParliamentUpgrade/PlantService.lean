import Std.Tactic
import ParliamentUpgrade.G3RustProgram

/-! G03. Entry into service for a plant order and the sealed intake counts.

For a certified plant award, working has remaining draws. Commissioning has
none and still has principal open. Only the latter can leave construction.
The order, original officers, clock, signer and prior evidence keys are authenticated
inputs. The original inspector retains the full window. The appeal reviewer can
certify independently only after the review height derived from all deadlines.
No finding of physical absence is assumed. Natural numbers represent exact
identities and successful bounded arithmetic.
The workout branch assumes the original workout authority and its failure evidence
have passed their separate checks. Repayment here models stage and principal only.
The projection does not establish physical commissioning, settlement or runtime
correspondence. Clearing assumes one row per distinct application in the sealed map
and a single filing flag per row, including orders that later lapsed. -/

-- Rust: crates/iroha_core/src/smartcontracts/isi/producer_finance.rs::fn completion(
-- Rust: crates/iroha_core/src/smartcontracts/isi/producer_finance/loan.rs::fn require_payer(
-- Rust: crates/iroha_core/src/smartcontracts/isi/producer_finance/loan.rs::pub(super) struct Loan
-- Rust: crates/iroha_core/src/smartcontracts/isi/producer_finance/loan.rs::fn fresh_certificate(
-- Rust: crates/iroha_core/src/smartcontracts/isi/producer_finance/loan.rs::fn draws_resolved(
-- Rust: crates/iroha_core/src/smartcontracts/isi/producer_finance/loan.rs::pub(super) fn validate(
-- Rust: crates/iroha_core/src/smartcontracts/isi/producer_finance/loan.rs::pub(super) fn step(
-- Rust: crates/iroha_core/src/smartcontracts/isi/producer_finance/loan.rs::fn expire(
-- Rust: crates/iroha_core/src/smartcontracts/isi/producer_finance/book.rs::pub(super) fn requires_commissioning(
-- Rust: crates/iroha_core/src/smartcontracts/isi/producer_finance/book.rs::pub(super) fn check_award(
-- Rust: crates/iroha_core/src/smartcontracts/isi/producer_finance/book.rs::pub(super) fn clearing_outcomes(
-- Rust: crates/iroha_core/src/smartcontracts/isi/producer_finance/origin.rs::pub(super) fn seal(
-- Rust: crates/iroha_data_model/src/governance/economics/reads/mandate.rs::pub fn unfiled_at_expiry(
-- Rust: crates/iroha_data_model/src/governance/economics/guidance/settlement.rs::pub fn contains_evidence(
-- Rust: crates/iroha_data_model/src/governance/economics/order.rs::pub fn review_at(

-- Rust: crates/iroha_core/src/smartcontracts/isi/producer_finance/loan.rs::pub(super) fn pending_fee(
-- Rust: crates/iroha_data_model/src/governance/economics/guidance/settlement.rs::pub fn consents_only(

namespace ParliamentUpgrade.PlantService
open G3Rust

inductive Stage where
  | working | commissioning | current | workout
  deriving DecidableEq

structure Plant where
  mandate : Nat
  order : Nat
  revision : Nat
  inspector : Nat
  appeal : Nat
  title : Nat
  deadlines : List Nat
  due : Nat
  undrawn : Nat
  outstanding : Nat
  stage : Stage
  priorEvidence : List Nat
  commissioning : Option Nat

structure Certificate where
  mandate : Nat
  order : Nat
  prior : Nat
  signer : Nat
  evidence : Nat

abbrev waiting (s : Plant) : Prop :=
  s.stage = .commissioning ∧ s.commissioning = none ∧ s.undrawn = 0 ∧ 0 < s.outstanding

/-- Only the original mandate's appeal reviewer gains standing. The shared
upper bound for both signers is checked separately in `enter`. -/
def mayCertify (s : Plant) (height signer : Nat) : Bool :=
  signer == s.inspector || (signer == s.appeal &&
    (rustEconomicReviewAt s.deadlines s.due).any (fun cutoff => cutoff < height))

abbrev authentic (s : Plant) (height : Nat) (c : Certificate) : Prop :=
  mayCertify s height c.signer = true ∧ c.mandate = s.mandate ∧ c.order = s.order ∧
  c.prior = s.revision ∧ c.evidence ≠ 0 ∧ c.evidence ≠ s.title ∧ c.evidence ∉ s.priorEvidence

/-- The height returned by the translated commitment calculation belongs to
the inspector's exclusive window. The inspector keeps standing after it. -/
theorem original_authority (s : Plant) {cutoff : Nat}
    (computed : rustEconomicReviewAt s.deadlines s.due = some cutoff) :
    (∀ h ≤ cutoff, ∀ signer, mayCertify s h signer = true ↔ signer = s.inspector) ∧
    (∀ h, cutoff < h → ∀ signer, mayCertify s h signer = true ↔
      signer = s.inspector ∨ signer = s.appeal) := by
  constructor
  · intro h early signer
    simp [mayCertify, computed, Nat.not_lt.mpr early]
  · intro h late signer
    simp [mayCertify, computed, late]

-- Deadline order need not match release order. Include the shortest permitted
-- calendar, odd and even slack, and an invalid or empty schedule.
example :
    rustEconomicReviewAt [53, 41] 55 = some 54 ∧
    rustEconomicReviewAt [50, 49] 55 = some 53 ∧
    rustEconomicReviewAt [46, 49] 55 = some 52 ∧
    rustEconomicReviewAt [56] 55 = none ∧
    rustEconomicReviewAt [] 55 = none := by decide +kernel

def commissioned (s : Plant) (c : Certificate) : Plant :=
  { s with stage := .current, commissioning := some c.evidence, revision := s.revision + 1 }

def workout (s : Plant) : Plant :=
  { s with stage := .workout, revision := s.revision + 1 }

/-- A certificate requests ordinary service. The other request opens a workout. -/
def enter (s : Plant) (height : Nat) : Option Certificate → Option Plant
  | some c =>
    if waiting s ∧ authentic s height c ∧ height ≤ s.due then some (commissioned s c) else none
  | none => if waiting s ∧ s.due < height then some (workout s) else none

/-- The signer is already one of the two contractual payers. Returning overdue
principal does not require a workout instruction or confer write-off authority. -/
def mayRepay (s : Plant) (height amount : Nat) : Prop :=
  (s.stage = .current ∨ s.stage = .workout ∨
    ((s.stage = .working ∨ s.stage = .commissioning) ∧ s.due < height)) ∧
    0 < amount ∧ amount ≤ s.outstanding

theorem construction_cannot_repay_through_due (s : Plant)
    (active : s.stage = .working ∨ s.stage = .commissioning)
    (height amount : Nat) (onTime : height ≤ s.due) :
    ¬ mayRepay s height amount := by
  rcases active with h | h <;> simp [mayRepay, h, Nat.not_lt.mpr onTime]

theorem voluntary_cure_after_due (s : Plant)
    (active : s.stage = .working ∨ s.stage = .commissioning)
    (height amount : Nat) (late : s.due < height) :
    mayRepay s height amount ↔ 0 < amount ∧ amount ≤ s.outstanding := by
  simp [mayRepay, active, late]

/-- Every transition into ordinary service retains the original maturity and
records fresh evidence from an eligible signer against exactly the previous revision. -/
theorem current_requires_certificate {s t : Plant} {height : Nat} {request : Option Certificate}
    (ok : enter s height request = some t) (current : t.stage = .current) :
    ∃ c, request = some c ∧ waiting s ∧ authentic s height c ∧ height ≤ s.due ∧
      t.commissioning = some c.evidence ∧ t.due = s.due ∧ t.revision = s.revision + 1 := by
  cases request with
  | none =>
    simp only [enter] at ok
    split at ok
    · injection ok with eq
      subst t
      simp [workout] at current
    · cases ok
  | some c =>
    simp only [enter] at ok
    split at ok
    · rename_i accepted
      injection ok with eq
      subst t
      exact ⟨c, rfl, accepted.1, accepted.2.1, accepted.2.2, rfl, rfl, rfl⟩
    · cases ok

theorem due_is_inclusive {s : Plant} {c : Certificate} (ready : waiting s)
    (valid : authentic s s.due c) :
    enter s s.due (some c) = some (commissioned s c) ∧
    ∀ h ≤ s.due, enter s h none = none := by
  constructor
  · simp [enter, ready, valid]
  · intro h onTime
    simp [enter, Nat.not_lt.mpr onTime]

/-- A failed plant can still return its principal in workout. A late certificate
cannot start ordinary service or move the contractual deadline. -/
theorem overdue_workout {s : Plant} {h : Nat} (ready : waiting s) (late : s.due < h) :
    (∀ c, enter s h (some c) = none) ∧ enter s h none = some (workout s) ∧
    (workout s).due = s.due ∧ (workout s).commissioning = none ∧
    mayRepay (workout s) h s.outstanding := by
  refine ⟨?_, ?_, rfl, ready.2.1, ?_⟩
  · intro c
    simp [enter, Nat.not_le.mpr late]
  · simp [enter, ready, late]
  · simp [mayRepay, workout, ready.2.2.2]

/-- One allocation amount and one filing flag per application. Partial awards
count as positive, regardless of their size. -/
abbrev Rows := List (Nat × Bool)

def zeroFill (rows : Rows) := (rows.filter (fun r => r.1 == 0)).length
def positive (rows : Rows) := (rows.filter (fun r => decide (0 < r.1))).length
def filed (rows : Rows) := (rows.filter Prod.snd).length

theorem clearing_partition (rows : Rows)
    (valid : ∀ r ∈ rows, r.2 = true → 0 < r.1) :
    zeroFill rows + positive rows = rows.length ∧ filed rows ≤ positive rows := by
  induction rows with
  | nil => exact ⟨rfl, Nat.le_refl _⟩
  | cons row rows ih =>
    have head := valid row (List.mem_cons_self ..)
    have tail := ih (fun r hr => valid r (List.mem_cons_of_mem _ hr))
    rcases row with ⟨n, b⟩
    cases n <;> cases b <;> simp [zeroFill, positive, filed, List.filter] at head tail ⊢ <;> omega

def unused (height expires : Nat) : Option Rows → Option Nat
  | none => none
  | some rows =>
    if expires ≤ height ∧ filed rows ≤ positive rows then some (positive rows - filed rows)
    else none

theorem unused_at_expiry (rows : Rows) (height expires : Nat)
    (valid : ∀ r ∈ rows, r.2 = true → 0 < r.1) :
    (height < expires → unused height expires (some rows) = none) ∧
    (expires ≤ height → ∃ n, unused height expires (some rows) = some n ∧
      filed rows + n = positive rows ∧ zeroFill rows + filed rows + n = rows.length) := by
  obtain ⟨total, bound⟩ := clearing_partition rows valid
  constructor
  · intro early
    simp [unused, Nat.not_le.mpr early]
  · intro expired
    refine ⟨positive rows - filed rows, ?_, by omega, by omega⟩
    simp [unused, expired, bound]

/-- The translated seal writer counts the positive values of the map.
The filing projection is one flag per key in the same iteration order. -/
theorem projected_counts (rows : Rows) (height expiry : Nat)
    (valid : ∀ r ∈ rows, r.2 = true → 0 < r.1)
    (bounded : rows.length ≤ Iroha.Isi.Runtime.u64Max) :
    rustEconomicCounts height expiry (some (rows.map Prod.fst)) =
      some (⟨height, expiry, positive rows⟩, zeroFill rows) := by
  have mapCount : ((rows.map Prod.fst).filter (fun n => decide (0 < n))).length =
      positive rows := by
    clear valid bounded
    induction rows with
    | nil => rfl
    | cons r rows ih =>
      rcases r with ⟨n, flag⟩
      cases n <;> simp [positive, List.filter] at ih ⊢ <;> grind
  have total := (clearing_partition rows valid).1
  have pos : positive rows ≤ Iroha.Isi.Runtime.u64Max := by omega
  have zero : rows.length - positive rows = zeroFill rows := by omega
  have small : rows.length ≤ Iroha.Isi.Runtime.u64Max + positive rows := by omega
  simp [rustEconomicCounts, mapCount, guard, pos, zero, small]

/-- Filing is a transition of one positive, previously unfiled key.
It preserves both award counts. The actual map key lookup and single-use
of the order ID are checked by Core and by chronological replay. -/
theorem file_once (left right : Rows) (fill : Nat) (award : 0 < fill)
    (leftValid : ∀ r ∈ left, r.2 = true → 0 < r.1)
    (rightValid : ∀ r ∈ right, r.2 = true → 0 < r.1) :
    let before := left ++ (fill, false) :: right
    let after := left ++ (fill, true) :: right
    filed after = filed before + 1 ∧ positive after = positive before ∧
      zeroFill after = zeroFill before ∧ filed after ≤ positive after := by
  have l := (clearing_partition left leftValid).2
  have r := (clearing_partition right rightValid).2
  cases fill with
  | zero => omega
  | succ n =>
    simp [filed, positive, zeroFill, List.filter_append, List.filter] at l r ⊢
    omega

end ParliamentUpgrade.PlantService
