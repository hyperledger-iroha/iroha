import Iroha.Isi.Governance.SignedBallot

/-! Registered ballot instructions: one position per account and referendum, and conviction that
only grows. -/

namespace Iroha.Isi.Governance.Public
variable {P : Type}

theorem action_cast {p : Policy} {s : State P} {a b d} (h : actionOk .cast p s a b d = true) :
    s.locks.get (b.rid, a) = none := by
  unfold actionOk at h
  cases hg : s.locks.get (b.rid, a) with
  | none => rfl
  | some k => rw [hg] at h; cases h

theorem action_update {p : Policy} {s : State P} {a b d}
    (h : actionOk .update p s a b d = true) : ∃ k, s.locks.get (b.rid, a) = some k ∧
      k.owner = a ∧ k.direction = d ∧ k.slashed = 0 ∧ k.amount ≤ b.amount ∧
      k.duration ≤ b.duration ∧ k.expiry ≤ s.height + b.duration ∧
      (k.amount < b.amount ∨ k.expiry < s.height + b.duration) := by
  unfold actionOk at h
  cases hg : s.locks.get (b.rid, a) with
  | none => rw [hg] at h; cases h
  | some k =>
    rw [hg] at h
    simp only [Bool.and_eq_true, beq_iff_eq, decide_eq_true_eq, extends', Bool.not_eq_true',
      Bool.and_eq_false_iff, beq_eq_false_iff_ne, ne_eq] at h
    obtain ⟨⟨⟨⟨⟨_, ho⟩, hd⟩, hs⟩, _⟩, ⟨h₁, h₂, h₃⟩, hne⟩ := h
    refine ⟨k, rfl, ho, hd, hs, h₁, h₂, h₃, ?_⟩
    omega

theorem voted_lock (act : Action) (a : AccountId) (b : Ballot) (f : Referendum) (p : Policy)
    (s : State P) : (voted act a b f p s).locks.get (b.rid, a) = some (position act a b s p) := by
  simp [voted, Table.get_set]

namespace CastPlainBallot

def exec (K : Kernel P) (n : Names) (a : AccountId) (b : Ballot) : Prog (State P) Unit :=
  vote K n .permission .cast a b

theorem ok_iff (K : Kernel P) (n : Names) (a : AccountId) (b : Ballot) (w w' : World (State P)) :
    (exec K n a b).run w = .ok ((), w') ↔
      (∀ g ∈ checks n .permission .cast a b w, g.1 = true) ∧ Voted K .cast a b w w' := vote_ok ..

theorem within (K : Kernel P) (n : Names) (a : AccountId) (b : Ballot) :
    (exec K n a b).Within Effects.transfers := vote_within K n _ _ a b

theorem authority {K : Kernel P} {n a b w w'} (h : (exec K n a b).run w = .ok ((), w')) :
    b.owner = a ∧ w.authz.holds a (canSubmitBallot b.rid) = true ∧ citizenOk w.fam a = true :=
  vote_authority h

theorem conserved {K : Kernel P} {n a b w w'} (h : (exec K n a b).run w = .ok ((), w')) :
    w'.ledger.supply = w.ledger.supply := vote_conserved h

theorem window {K : Kernel P} {n a b w w'} (h : (exec K n a b).run w = .ok ((), w')) :
    ∃ f k, w.fam.referenda b.rid = some f ∧ w'.fam.locks.get (b.rid, a) = some k ∧
      f.hStart ≤ w.fam.height ∧ w.fam.height ≤ f.hEnd ∧ f.status ≠ .closed ∧ f.hEnd ≤ k.expiry ∧
      k.amount = b.amount := vote_window h

/-- A ballot is cast only where the account holds no position, so nobody votes twice. -/
theorem first {K : Kernel P} {n a b w w'} (h : (exec K n a b).run w = .ok ((), w')) :
    w.fam.locks.get (b.rid, a) = none ∧
      ∃ k, w'.fam.locks.get (b.rid, a) = some k ∧ k.direction = b.direction := by
  obtain ⟨f, p, hf, hp, hk, pol, l, rfl⟩ := vote_policy h
  refine ⟨action_cast (hk _ (show (actionOk .cast p w.fam a b (direction .cast w.fam a b),
    Err.alreadyExists) ∈ _ by simp [policyChecks])), _, voted_lock .., rfl⟩

/-- While a position is stored every further cast in that referendum fails, whatever it says. -/
theorem no_double_vote {K : Kernel P} {n a b w k} (hk : w.fam.locks.get (b.rid, a) = some k) :
    ∀ w', (exec K n a b).run w ≠ .ok ((), w') := by
  intro w' h
  rw [(first h).1] at hk; cases hk

/-- A signed ballot consumes the one entrypoint its transaction opened for exactly this
instruction. -/
theorem one_shot {K : Kernel P} {n a b w w'} (h : (exec K n a b).run w = .ok ((), w'))
    (hs : w.fam.signed = true) :
    w.fam.entry = some (b.tag, false) ∧ w'.fam.entry = some (b.tag, true) := by
  obtain ⟨hc, _⟩ := (ok_iff ..).1 h
  have he := hc (entryOk w.fam b.tag, .unauthorized) (by simp [checks])
  simp only [entryOk, hs, Bool.not_true, Bool.false_or, Bool.and_eq_true, beq_iff_eq] at he
  obtain ⟨f, p, _, _, _, pol, l, rfl⟩ := vote_policy h
  exact ⟨he.2, by simp [voted, hs, he.2]⟩

/-- A transaction that signs this ballot does not stop its block. The tail knows the ballot before it
runs, and an accepted one leaves every lock under its owner, so the next ballot is known too. -/
theorem signed {K : Kernel P} {n a b w w'} (ho : Owned w.fam)
    (h : (exec K n a b).run w = .ok ((), w')) :
    tail w.fam a (some (.cast b)) ≠ .fault ∧ Owned w'.fam :=
  ⟨tail_known ho a rfl, vote_owned ho h⟩

isi "iroha.instruction.v1::governance::CastPlainBallot" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for gov::CastPlainBallot", "crates/iroha_core/src/smartcontracts/isi/world.rs::pub(in crate::smartcontracts::isi) fn cast_plain_ballot(", "crates/iroha_core/src/smartcontracts/isi/world.rs::fn execute_plain_ballot_position(", "crates/iroha_core/src/smartcontracts/isi/world.rs::fn ensure_plain_ballot_preconditions(", "crates/iroha_core/src/smartcontracts/isi/world.rs::fn ensure_plain_ballot_action_preconditions(", "crates/iroha_core/src/smartcontracts/isi/world.rs::fn ensure_plain_referendum_open(", "crates/iroha_core/src/smartcontracts/isi/world.rs::fn apply_plain_ballot_lock(", "crates/iroha_core/src/state.rs::pub fn of_plain_ballots(", "crates/iroha_core/src/smartcontracts/isi/world.rs::fn lock_voting_bond(", "crates/iroha_core/src/smartcontracts/isi/world.rs::pub(crate) fn plain_governance_tally_v1(", "crates/iroha_core/src/smartcontracts/isi/world.rs::fn ensure_plain_tally_replacement_capacity_v1(", "crates/iroha_data_model/src/governance/conviction.rs::pub fn conviction_weight_from_units_v1(",
    "crates/iroha_core/src/state.rs::pub(crate) fn governance_ballot_selector(", "crates/iroha_core/src/state.rs::pub(crate) fn standalone_governance_ballot_instruction_v1(", "crates/iroha_core/src/executor_fastpq_rejection_tail.rs::fn check(", "crates/iroha_core/src/state/fastpq_governance_source.rs::pub(super) fn validate_retained<'a>("]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [authority]
  conservation := [conserved]
  invariant := [first, no_double_vote, window, one_shot, signed]

end CastPlainBallot

namespace UpdatePlainConviction

def exec (K : Kernel P) (n : Names) (a : AccountId) (b : Ballot) : Prog (State P) Unit :=
  vote K n .permission .update a b

theorem ok_iff (K : Kernel P) (n : Names) (a : AccountId) (b : Ballot) (w w' : World (State P)) :
    (exec K n a b).run w = .ok ((), w') ↔
      (∀ g ∈ checks n .permission .update a b w, g.1 = true) ∧ Voted K .update a b w w' := vote_ok ..

theorem within (K : Kernel P) (n : Names) (a : AccountId) (b : Ballot) :
    (exec K n a b).Within Effects.transfers := vote_within K n _ _ a b

theorem authority {K : Kernel P} {n a b w w'} (h : (exec K n a b).run w = .ok ((), w')) :
    b.owner = a ∧ w.authz.holds a (canSubmitBallot b.rid) = true ∧ citizenOk w.fam a = true :=
  vote_authority h

theorem conserved {K : Kernel P} {n a b w w'} (h : (exec K n a b).run w = .ok ((), w')) :
    w'.ledger.supply = w.ledger.supply := vote_conserved h

theorem window {K : Kernel P} {n a b w w'} (h : (exec K n a b).run w = .ok ((), w')) :
    ∃ f k, w.fam.referenda b.rid = some f ∧ w'.fam.locks.get (b.rid, a) = some k ∧
      f.hStart ≤ w.fam.height ∧ w.fam.height ≤ f.hEnd ∧ f.status ≠ .closed ∧ f.hEnd ≤ k.expiry ∧
      k.amount = b.amount := vote_window h

/-- An update keeps the choice and the slash record, and never reduces amount or expiry. -/
theorem grows {K : Kernel P} {n a b w w'} (h : (exec K n a b).run w = .ok ((), w')) :
    ∃ k k', w.fam.locks.get (b.rid, a) = some k ∧ w'.fam.locks.get (b.rid, a) = some k' ∧
      k'.direction = k.direction ∧ k'.owner = k.owner ∧ k.slashed = 0 ∧ k'.slashed = 0 ∧
      k.amount ≤ k'.amount ∧ k.duration ≤ k'.duration ∧ k.expiry ≤ k'.expiry ∧
      (k.amount < k'.amount ∨ k.expiry < k'.expiry) := by
  obtain ⟨f, p, hf, hp, hk, pol, l, rfl⟩ := vote_policy h
  have ha := hk _ (show (b.owner == a, Err.unauthorized) ∈ _ by simp [policyChecks])
  obtain ⟨k, hg, ho, hd, hs, h₁, h₂, h₃, h₄⟩ := action_update (hk _ (show (actionOk .update p w.fam
    a b (direction .update w.fam a b), Err.alreadyExists) ∈ _ by simp [policyChecks]))
  have hb : b.owner = a := by simpa using ha
  have hx : (position .update a b { w.fam with pol := pol } p) =
      { owner := b.owner, amount := b.amount, slashed := k.slashed,
        expiry := max k.expiry (w.fam.height + b.duration), direction := k.direction,
        duration := b.duration, custody := ⟨true, p.asset, p.bondEscrow, p.slashReceiver⟩ } := by
    simp only [position, direction, hg, Option.map_some, Option.getD_some]
  refine ⟨k, _, hg, (voted_lock ..).trans (congrArg some hx), rfl, hb.trans ho.symm, hs, hs, h₁,
    h₂, Nat.le_max_left _ _, h₄.imp id (fun h => ?_)⟩
  exact Nat.lt_of_lt_of_le h (Nat.le_max_right _ _)

/-- A transaction that signs this ballot does not stop its block. The tail knows the ballot before it
runs, and an accepted one leaves every lock under its owner, so the next ballot is known too. -/
theorem signed {K : Kernel P} {n a b w w'} (ho : Owned w.fam)
    (h : (exec K n a b).run w = .ok ((), w')) :
    tail w.fam a (some (.update b)) ≠ .fault ∧ Owned w'.fam :=
  ⟨tail_known ho a rfl, vote_owned ho h⟩

isi "iroha.instruction.v1::governance::UpdatePlainConviction" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for gov::UpdatePlainConviction", "crates/iroha_core/src/smartcontracts/isi/world.rs::pub(in crate::smartcontracts::isi) fn update_plain_conviction(", "crates/iroha_core/src/smartcontracts/isi/world.rs::fn execute_plain_ballot_position(", "crates/iroha_core/src/smartcontracts/isi/world.rs::fn ensure_plain_ballot_action_preconditions(", "crates/iroha_core/src/smartcontracts/isi/world.rs::fn apply_plain_ballot_lock(", "crates/iroha_core/src/state.rs::pub fn of_plain_ballots(", "crates/iroha_core/src/smartcontracts/isi/world.rs::fn lock_voting_bond(", "crates/iroha_data_model/src/governance/conviction.rs::pub fn validate_conviction_update_v1(",
    "crates/iroha_core/src/state.rs::pub(crate) fn governance_ballot_selector(", "crates/iroha_core/src/state.rs::pub(crate) fn standalone_governance_ballot_instruction_v1(", "crates/iroha_core/src/executor_fastpq_rejection_tail.rs::fn check(", "crates/iroha_core/src/state/fastpq_governance_source.rs::pub(super) fn validate_retained<'a>("]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [authority]
  conservation := [conserved]
  invariant := [grows, window, signed]

end UpdatePlainConviction

namespace RegisterCitizen
isi "iroha.instruction.v1::governance::RegisterCitizen" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for gov::RegisterCitizen", "crates/iroha_core/src/smartcontracts/isi/world.rs::fn ensure_parliament_citizen_registry_capacity_with_limit_v1(", "crates/iroha_core/src/smartcontracts/isi/asset.rs::pub(crate) fn execute_citizenship_bond_transfer("]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [authority]
  conservation := [conserved]
  invariant := [monotone, capped]
end RegisterCitizen

namespace UnregisterCitizen
isi "iroha.instruction.v1::governance::UnregisterCitizen" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for gov::UnregisterCitizen",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn ensure_citizenship_bond_releasable(",
    "crates/iroha_core/src/smartcontracts/isi/citizen_referendum.rs::pub fn open_referendum_of<'world>(",
    "crates/iroha_core/src/state/parliament_anonymous_tables.rs::pub(crate) fn retains_citizenship_bond(",
    "crates/iroha_core/src/governance/parliament_anonymous/election.rs::pub(crate) fn retains_citizenship_bond(",
    "crates/iroha_core/src/governance/parliament_anonymous/election.rs::pub(crate) fn retains_bond_for_requests_through(",
    "crates/iroha_core/src/governance/parliament_anonymous/election.rs::fn any_bond_source(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn prepare_verified_governance_numeric_movement("]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [authority]
  conservation := [conserved]
  invariant := [releasable, no_replay]
end UnregisterCitizen

end Iroha.Isi.Governance.Public
