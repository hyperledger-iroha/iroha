import Fastpq.Security.LedgerExecution

/-! Ordinary user debits in the Rust numeric asset handler. Account,
role and definition identifiers are equality atoms. The source has
already been resolved to its canonical balance scope. Direct lookup
failure and absent role records contribute no permissions. The source
guard passes `credit = false`. Thus `custody` is taken from the policy
before the block and `privateFees` is the enabled sponsorship predicate.
The genesis and protected-credit branches are outside this debit rule. -/

-- Rust: crates/iroha_core/src/smartcontracts/isi/asset.rs::fn ensure_not_private_fee_custody(
-- Rust: crates/iroha_core/src/smartcontracts/isi/asset.rs::fn ensure_user_numeric_asset_source_authority(
-- Rust: crates/iroha_core/src/smartcontracts/isi/asset.rs::fn authority_policy(
-- Rust: crates/fastpq_prover/src/backend/compact_transfer_air.rs::fn bound_statement(
-- Rust: crates/fastpq_prover/src/backend/compact_transfer_air.rs::fn evaluate_at<F: PolynomialField>(

namespace Fastpq.Security.TransferPolicy
open SmtFixedRows FieldRealization FixedAirInputs

structure Asset where
  account : Nat
  definition : Nat
  scope : Option UInt64
  deriving DecidableEq

inductive Permission where
  | asset (key : Asset)
  | definition (id : Nat)
  | other (tag : Nat)
  deriving DecidableEq

structure World where
  privateFees : Bool
  custody : Option (Nat × Nat)
  direct : Nat → Option (List Permission)
  roles : Nat → List Nat
  grants : Nat → Option (List Permission)

def free (w : World) (k : Asset) : Bool :=
  w.custody.any (fun p => decide (k.account ≠ p.1) || decide (k.definition ≠ p.2)) ||
    !w.privateFees

def matchesKey (k : Asset) (p : Permission) : Bool :=
  decide (p = .asset k) || decide (p = .definition k.definition)

def held (k : Asset) (grants : Option (List Permission)) : Bool :=
  grants.any (fun ps => ps.any (matchesKey k))

def check (w : World) (actor : Nat) (k : Asset) : Bool :=
  if !free w k then false
  else if k.account = actor then true
  else held k (w.direct actor) || (w.roles actor).any (fun r => held k (w.grants r))

def Contains (ps : Option (List Permission)) (k : Asset) : Prop :=
  ∃ grants, ps = some grants ∧
    (Permission.asset k ∈ grants ∨ Permission.definition k.definition ∈ grants)

def Allowed (w : World) (actor : Nat) (k : Asset) : Prop :=
  (w.privateFees = false ∨
    ∃ p, w.custody = some p ∧ (k.account ≠ p.1 ∨ k.definition ≠ p.2)) ∧
  (k.account = actor ∨ Contains (w.direct actor) k ∨
    ∃ r ∈ w.roles actor, Contains (w.grants r) k)

theorem held_iff (k : Asset) (ps : Option (List Permission)) :
    held k ps = true ↔ Contains ps k := by
  cases ps with
  | none => simp [held,Contains]
  | some grants =>
    simp only [held,Option.any,List.any_eq_true,matchesKey,Bool.or_eq_true,decide_eq_true_eq]
    simp only [Contains,Option.some.injEq,exists_eq_left']
    constructor
    · rintro ⟨p,h,rfl|rfl⟩
      · exact .inl h
      · exact .inr h
    · rintro (h|h)
      · exact ⟨_,h,.inl rfl⟩
      · exact ⟨_,h,.inr rfl⟩

theorem free_iff (w : World) (k : Asset) :
    free w k = true ↔ w.privateFees = false ∨
      ∃ p, w.custody = some p ∧ (k.account ≠ p.1 ∨ k.definition ≠ p.2) := by
  cases h : w.custody <;> simp [free,h,or_comm]

theorem check_iff (w : World) (actor : Nat) (k : Asset) :
    check w actor k = true ↔ Allowed w actor k := by
  unfold Allowed
  rw [← free_iff]
  cases h : free w k <;> by_cases ha : k.account = actor <;>
    simp [check,h,ha,held_iff,List.any_eq_true]

theorem private_custody (w : World) (actor : Nat) (k : Asset)
    (onDuty : w.privateFees = true)
    (reserved : w.custody = none ∨ w.custody = some (k.account,k.definition)) :
    check w actor k = false := by
  rcases reserved with h|h <;> simp [check,free,h,onDuty]

def vacant : World := ⟨false,none,fun _ => none,fun _ => [],fun _ => none⟩

theorem owner (k : Asset) : check vacant k.account k = true := by
  simp [check,free,vacant]

theorem outsider (k : Asset) : check vacant (k.account+1) k = false := by
  simp [check,free,vacant,held]

/-- For one fixed public statement and witness, the two authority
decisions can differ even in a single permission table. No existence of
a particular hash preimage or satisfiable instance is postulated. -/
theorem separate {v : Verifier.Profile Base Extension} {p : AirEvaluator.Program n}
    {sheet : ConcreteAir.Sheet} {s : Statement} (k : Asset)
    (air : ConcreteAir.Pointwise v p sheet s) :
    ConcreteAir.Pointwise v p sheet s ∧ Allowed vacant k.account k ∧
      ¬ Allowed vacant (k.account+1) k := by
  rw [← check_iff,← check_iff,owner,outsider]
  exact ⟨air,rfl,by decide⟩

theorem independent (v : Verifier.Profile Base Extension) (p : AirEvaluator.Program n)
    (sheet : ConcreteAir.Sheet) (s : Statement) (k : Asset) :
    (∀ w actor, ConcreteAir.Pointwise v p sheet s → Allowed w actor k) ↔
      ¬ ConcreteAir.Pointwise v p sheet s := by
  constructor
  · intro all air
    exact (separate k air).2.2 (all _ _ air)
  · exact fun h _ _ air => False.elim (h air)

end Fastpq.Security.TransferPolicy
