import Iroha.Isi.Governance.Locks

/-! Registered lock instructions: slash at most what is locked, restitute at most what was
slashed and recorded. -/

namespace Iroha.Isi.Governance.Public
variable {P : Type}

namespace SlashGovernanceLock

def checks (n : Names) (a : AccountId) (r : RefId) (q : Nat) (w : World (State P)) :
    List (Bool × Err) :=
  [(n.selectorValid r, .malformed), (w.authz.holds a (canSlash r), .unauthorized),
   (q != 0, .malformed)]

def exec (K : Kernel P) (n : Names) (a : AccountId) (r : RefId) (o : AccountId) (q reason : Nat) :
    Prog (State P) Unit := do
  let w ← view
  checkAll (checks n a r q w)
  Slash.apply K n r o q reason

theorem ok_iff (K : Kernel P) (n : Names) (a : AccountId) (r : RefId) (o : AccountId)
    (q reason : Nat) (w w' : World (State P)) :
    (exec K n a r o q reason).run w = .ok ((), w') ↔
      (∀ g ∈ checks n a r q w, g.1 = true) ∧
      ∃ k, w.fam.locks.get (r, o) = some k ∧ (∀ g ∈ Slash.lockChecks n r o q w k, g.1 = true) ∧
      ∃ pol l, Paid K w.authz .governanceSlash o k.custody.escrow k.custody.receiver q w.fam.pol
          w.ledger pol l ∧
        w' = ⟨l, w.authz, Slash.slashed r o q reason k { w.fam with pol := pol }⟩ := by
  unfold exec
  simp only [bind_ok_iff, view_ok_iff, checkAll_ok, Slash.apply_ok]
  constructor
  · rintro ⟨_, _, ⟨rfl, rfl⟩, _, _, ⟨hc, rfl⟩, h⟩; exact ⟨hc, h⟩
  · rintro ⟨hc, h⟩; exact ⟨_, _, ⟨rfl, rfl⟩, (), _, ⟨hc, rfl⟩, h⟩

theorem within (K : Kernel P) (n : Names) (a : AccountId) (r : RefId) (o : AccountId)
    (q reason : Nat) : (exec K n a r o q reason).Within Effects.transfers := by
  unfold exec
  effects [checkAll_within, Slash.apply_within K n r o q reason]

theorem authority {K : Kernel P} {n a r o q reason w w'}
    (h : (exec K n a r o q reason).run w = .ok ((), w')) :
    w.authz.holds a (canSlash r) = true :=
  ((ok_iff ..).1 h).1 (w.authz.holds a (canSlash r), .unauthorized) (by simp [checks])

/-- The slash is at most the locked amount and moves exactly that amount between the lock's two
counters. -/
theorem bounded {K : Kernel P} {n a r o q reason w w'}
    (h : (exec K n a r o q reason).run w = .ok ((), w')) :
    ∃ k k', w.fam.locks.get (r, o) = some k ∧ w'.fam.locks.get (r, o) = some k' ∧ 0 < q ∧
      q ≤ k.amount ∧ k'.amount + q = k.amount ∧ k'.slashed = k.slashed + q ∧
      k'.amount + k'.slashed = k.amount + k.slashed ∧ k'.direction = k.direction ∧
      k'.custody = k.custody ∧ k'.owner = k.owner ∧ k'.expiry = k.expiry := by
  obtain ⟨hc, k, hk, hl, pol, l, _, rfl⟩ := (ok_iff ..).1 h
  have hq := hc (q != 0, .malformed) (by simp [checks])
  have hb := of_decide_eq_true (hl (decide (q ≤ k.amount), .policy) (by simp [Slash.lockChecks]))
  have hq : q ≠ 0 := by simpa using hq
  refine ⟨k, { k with amount := k.amount - q, slashed := k.slashed + q }, hk, ?_,
    Nat.pos_of_ne_zero hq, hb, by simp only []; omega, rfl, by simp only []; omega, rfl, rfl, rfl,
    rfl⟩
  simp [Slash.slashed, Table.get_set]

theorem conserved {K : Kernel P} {n a r o q reason w w'}
    (h : (exec K n a r o q reason).run w = .ok ((), w')) : w'.ledger.supply = w.ledger.supply :=
  (within K n a r o q reason).supply_eq rfl rfl rfl h

isi "iroha.instruction.v1::governance::SlashGovernanceLock" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for gov::SlashGovernanceLock", "crates/iroha_core/src/smartcontracts/isi/world.rs::fn governance_slash_absolute(", "crates/iroha_core/src/smartcontracts/isi/world.rs::fn apply_governance_slash(", "crates/iroha_core/src/smartcontracts/isi/world.rs::fn validate_plain_custody_quantity(", "crates/iroha_core/src/smartcontracts/isi/world.rs::fn retained_governance_lock_custody(", "crates/iroha_core/src/smartcontracts/isi/world.rs::fn typed_proposal_for_standalone_referendum(", "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn prepare_verified_governance_numeric_movement("]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [authority]
  conservation := [conserved, bounded]
  invariant := [bounded]

end SlashGovernanceLock

namespace RestituteGovernanceLock

def checks (n : Names) (a : AccountId) (r : RefId) (q : Nat) (w : World (State P)) :
    List (Bool × Err) :=
  [(n.selectorValid r, .malformed), (w.authz.holds a (canRestitute r), .unauthorized),
   (q != 0, .malformed)]

def exec (K : Kernel P) (n : Names) (a : AccountId) (r : RefId) (o : AccountId) (q reason : Nat) :
    Prog (State P) Unit := do
  let w ← view
  checkAll (checks n a r q w)
  Restitute.apply K n r o q reason

theorem ok_iff (K : Kernel P) (n : Names) (a : AccountId) (r : RefId) (o : AccountId)
    (q reason : Nat) (w w' : World (State P)) :
    (exec K n a r o q reason).run w = .ok ((), w') ↔
      (∀ g ∈ checks n a r q w, g.1 = true) ∧
      ∃ k, w.fam.locks.get (r, o) = some k ∧
      (∀ g ∈ Restitute.lockChecks n r o q w k, g.1 = true) ∧
      ∃ pol l, Paid K w.authz .governanceRestitution o k.custody.receiver k.custody.escrow q
          w.fam.pol w.ledger pol l ∧
        w' = ⟨l, w.authz, Restitute.restored r o q reason k { w.fam with pol := pol }⟩ := by
  unfold exec
  simp only [bind_ok_iff, view_ok_iff, checkAll_ok, Restitute.apply_ok]
  constructor
  · rintro ⟨_, _, ⟨rfl, rfl⟩, _, _, ⟨hc, rfl⟩, h⟩; exact ⟨hc, h⟩
  · rintro ⟨hc, h⟩; exact ⟨_, _, ⟨rfl, rfl⟩, (), _, ⟨hc, rfl⟩, h⟩

theorem within (K : Kernel P) (n : Names) (a : AccountId) (r : RefId) (o : AccountId)
    (q reason : Nat) : (exec K n a r o q reason).Within Effects.transfers := by
  unfold exec
  effects [checkAll_within, Restitute.apply_within K n r o q reason]

theorem authority {K : Kernel P} {n a r o q reason w w'}
    (h : (exec K n a r o q reason).run w = .ok ((), w')) :
    w.authz.holds a (canRestitute r) = true :=
  ((ok_iff ..).1 h).1 (w.authz.holds a (canRestitute r), .unauthorized) (by simp [checks])

/-- A restitution is at most the slashed amount of the lock, and the recorded restitutions never
exceed the recorded slashes. -/
theorem bounded {K : Kernel P} {n a r o q reason w w'}
    (h : (exec K n a r o q reason).run w = .ok ((), w')) :
    ∃ k k' e e', w.fam.locks.get (r, o) = some k ∧ w'.fam.locks.get (r, o) = some k' ∧
      w.fam.slashes (r, o) = some e ∧ w'.fam.slashes (r, o) = some e' ∧
      q ≤ k.slashed ∧ k'.slashed + q = k.slashed ∧ k'.amount = k.amount + q ∧
      k'.amount + k'.slashed = k.amount + k.slashed ∧
      e'.total = e.total ∧ e'.restituted = e.restituted + q ∧ e'.restituted ≤ e'.total := by
  obtain ⟨hc, k, hk, hl, pol, l, _, rfl⟩ := (ok_iff ..).1 h
  have hb := of_decide_eq_true (hl (decide (q ≤ k.slashed), .policy)
    (by simp [Restitute.lockChecks]))
  have hs := hl ((w.fam.slashes (r, o)).isSome, .notFound) (by simp [Restitute.lockChecks])
  have ha := hl ((w.fam.slashes (r, o)).all (Restitute.available · q), .policy)
    (by simp [Restitute.lockChecks])
  obtain ⟨e, he⟩ := Option.isSome_iff_exists.1 hs
  simp only [he, Option.all_some, Restitute.available, Option.any_eq_true, decide_eq_true_eq] at ha
  obtain ⟨v, hv, hqv⟩ := ha
  obtain ⟨hle, _, rfl⟩ := checkedSub_eq_some.1 hv
  refine ⟨k, { k with amount := k.amount + q, slashed := k.slashed - q }, e,
    ⟨e.total, e.restituted + q, reason, w.fam.height⟩, hk, ?_, he, ?_, hb, by simp only []; omega,
    rfl, by simp only []; omega, rfl, rfl, by simp only []; omega⟩
  · simp [Restitute.restored, Table.get_set]
  · simp [Restitute.restored, he]

theorem conserved {K : Kernel P} {n a r o q reason w w'}
    (h : (exec K n a r o q reason).run w = .ok ((), w')) : w'.ledger.supply = w.ledger.supply :=
  (within K n a r o q reason).supply_eq rfl rfl rfl h

isi "iroha.instruction.v1::governance::RestituteGovernanceLock" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for gov::RestituteGovernanceLock", "crates/iroha_core/src/smartcontracts/isi/world.rs::fn governance_restitute_lock(", "crates/iroha_core/src/smartcontracts/isi/world.rs::fn validate_plain_custody_quantity(", "crates/iroha_core/src/smartcontracts/isi/world.rs::fn retained_governance_lock_custody(", "crates/iroha_core/src/smartcontracts/isi/world.rs::fn ensure_plain_tally_replacement_capacity_v1(", "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn prepare_verified_governance_numeric_movement("]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [authority]
  conservation := [conserved, bounded]
  invariant := [bounded]

end RestituteGovernanceLock
end Iroha.Isi.Governance.Public
