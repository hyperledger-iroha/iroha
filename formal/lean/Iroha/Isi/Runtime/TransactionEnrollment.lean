import Iroha.Isi.Runtime.ObligationTypes
import Iroha.Core.Witness

/-! Original-controller enrollment and revocation of governed ML-DSA-87 transaction keys.
The direct signed source includes the exact requested generation and key digest. -/

namespace Iroha.Isi.Runtime.TransactionEnrollment

structure Request where
  member : AccountId
  expected : Nat
  digest : Option Nat
  deriving DecidableEq

structure State where
  /-- The ordinary route is open, or restricted to completion of a live key. -/
  openRoute : Bool
  completionRoute : Bool
  /-- The incoming and prospective ordinary crypto policies admit this member for revocation. -/
  canRevoke : AccountId → Bool
  source : Option Request
  rows : AccountId → Option (Nat × Option Nat)

def generation (s : State) (member : AccountId) : Nat := ((s.rows member).map Prod.fst).getD 0

def digest (s : State) (member : AccountId) : Option Nat := (s.rows member).bind Prod.snd

/-- The retained row has a reachable width and its first and last generations have the required kind. -/
def validPrior (s : State) (member : AccountId) : Bool :=
  match s.rows member with
  | none => true
  | some (n, d) => decide (0 < n ∧ n ≤ 2 ^ 64 - 1) &&
      (d.isSome || decide (n ≠ 1)) && (d.isNone || decide (n < 2 ^ 64 - 1))

/-- Reserve the last representable generation for closing the original member's key. -/
def roomForSuccessor (r : Request) : Bool :=
  decide (r.expected < 2 ^ 64 - 1) &&
    (r.digest.isNone || decide (r.expected + 1 < 2 ^ 64 - 1))

def admissible (s : State) (r : Request) : Bool :=
  ((s.openRoute || (s.completionRoute && r.digest.isNone)) && validPrior s r.member &&
    (r.digest.isNone || s.canRevoke r.member)) &&
  decide (s.source = some r) && decide (r.expected = generation s r.member) &&
  roomForSuccessor r && decide (digest s r.member ≠ r.digest)

def next (s : State) (r : Request) : State :=
  { s with source := none, rows := put s.rows r.member (some (r.expected + 1, r.digest)) }

def enroll (r : Request) : Prog State Unit :=
  update (fun w => [(w.ledger.account r.member, .notFound), (admissible w.fam r, .policy)])
    (fun w => next w.fam r)

theorem enroll_ok (r) (w w' : World State) :
    (enroll r).run w = .ok ((), w') ↔ w.ledger.account r.member = true ∧
      admissible w.fam r = true ∧ w' = { w with fam := next w.fam r } := by
  rw [enroll, update_ok]
  simp [and_assoc]

theorem enroll_within (r) : (enroll r).Within Effects.tables := update_within _ _

theorem original_controller {r} {w w' : World State} (h : (enroll r).run w = .ok ((), w')) :
    w.fam.source = some r ∧ w.ledger.account r.member = true := by
  obtain ⟨account, valid, _⟩ := (enroll_ok ..).1 h
  simp [admissible, Bool.and_eq_true] at valid
  exact ⟨valid.1.1.1.2, account⟩

theorem advances {r} {w w' : World State} (h : (enroll r).run w = .ok ((), w')) :
    w'.fam.rows r.member = some (generation w.fam r.member + 1, r.digest) ∧ w'.fam.source = none := by
  obtain ⟨_, valid, rfl⟩ := (enroll_ok ..).1 h
  simp [admissible, Bool.and_eq_true] at valid
  simp [next, put_self, valid.1.1.2]

theorem live_key_keeps_revocation {r} {w w' : World State}
    (h : (enroll r).run w = .ok ((), w')) (active : r.digest.isSome = true) :
    w.fam.canRevoke r.member = true := by
  obtain ⟨_, valid, _⟩ := (enroll_ok ..).1 h
  cases hd : r.digest with
  | none => simp [hd] at active
  | some d =>
    simp [admissible, hd, Bool.and_eq_true] at valid
    exact valid.1.1.1.1.2

theorem terminal_generation_revokes {r} {w w' : World State}
    (h : (enroll r).run w = .ok ((), w')) (last : r.expected + 1 = 2 ^ 64 - 1) :
    r.digest = none := by
  obtain ⟨_, valid, _⟩ := (enroll_ok ..).1 h
  simp [admissible, Bool.and_eq_true] at valid
  have room : roomForSuccessor r = true := valid.1.2
  cases hd : r.digest with
  | none => rfl
  | some d => simp [roomForSuccessor, hd, last] at room

theorem other_member {r} {w w' : World State} (h : (enroll r).run w = .ok ((), w'))
    {other : AccountId} (hne : other ≠ r.member) : w'.fam.rows other = w.fam.rows other := by
  obtain ⟨_, _, rfl⟩ := (enroll_ok ..).1 h
  exact put_ne hne

isi "iroha.transaction.mldsa87.key.set.v1" where
  rust := ["crates/iroha_core/src/runtime/mldsa87_transaction.rs::impl Execute for SetMlDsa87TransactionKeyV1 {",
    "crates/iroha_core/src/runtime/mldsa87_transaction.rs::pub(crate) fn capture_enrollment(",
    "crates/iroha_data_model/src/transaction/mldsa87_enrollment.rs::pub fn successor(",
    "crates/iroha_data_model/src/transaction/mldsa87_enrollment.rs::pub fn is_valid(",
    "crates/iroha_core/src/runtime/mldsa87_transaction_key_state.rs::pub(crate) fn original_algorithm_allowed("]
  model := enroll
  characterization := [enroll_ok]
  effects := [enroll_within]
  authority := [original_controller]
  invariant := [advances, live_key_keeps_revocation, terminal_generation_revokes, other_member]

def first : Request := ⟨⟨1⟩, 0, some 37⟩
def initial : World State :=
  ⟨⟨fun _ => none, fun _ => none, fun _ => 0, fun a => a == ⟨1⟩⟩,
   ⟨fun _ => [], fun _ => [], fun _ => none⟩,
   ⟨true, false, fun _ => true, some first, fun _ => none⟩⟩
theorem first_succeeds : (enroll first).succeeds initial = true := by decide +kernel
witness "iroha.transaction.mldsa87.key.set.v1" := first_succeeds

end Iroha.Isi.Runtime.TransactionEnrollment
