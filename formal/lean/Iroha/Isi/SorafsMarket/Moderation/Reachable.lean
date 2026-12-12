import Iroha.Isi.SorafsMarket.Moderation.Solvency

/-! # SoraFS moderation: reachable states, one settlement per bond, catalog entries -/

namespace Iroha.Isi.SorafsMarket.Moderation

theorem Solvent.frame {w w' : World State} (hi : Solvent w) (hl : w'.ledger = w.ledger)
    (hc : w'.fam.challenges = w.fam.challenges) : Solvent w' := by
  intro k
  unfold State.liability
  rw [hl, hc]
  exact hi k

inductive Step : World State → World State → Prop where
  | setPolicy {w w'} (b a p) (h : (SetPolicy.exec b a p).run w = .ok ((), w')) : Step w w'
  | submit {w w'} (b a i) (h : (Submit.exec b a i).run w = .ok ((), w')) : Step w w'
  | register {w w'} (b a r) (h : (Register.exec b a r).run w = .ok ((), w')) : Step w w'
  | sortition {w w'} (x a c) (h : (Sortition.exec x a c).run w = .ok ((), w')) : Step w w'
  | accept {w w'} (b a c) (h : (Accept.exec b a c).run w = .ok ((), w')) : Step w w'
  | activate {w w'} (b a c) (h : (Activate.exec b a c).run w = .ok ((), w')) : Step w w'
  | commit {w w'} (b a c) (h : (SubmitCommit.exec b a c).run w = .ok ((), w')) : Step w w'
  | raise {w w'} (K b a r) (hk : Safe K w.fam) (h : (Raise.exec K b a r).run w = .ok ((), w')) :
      Step w w'
  | resolve {w w'} (K b a r) (hk : Safe K w.fam)
      (h : (Resolve.exec K b a r).run w = .ok ((), w')) : Step w w'
  | expire {w w'} (K b a e) (hk : Safe K w.fam) (h : (Expire.exec K b a e).run w = .ok ((), w')) :
      Step w w'
  | reveal {w w'} (b a c) (h : (SubmitReveal.exec b a c).run w = .ok ((), w')) : Step w w'
  | finalize {w w'} (K b a key) (hk : Safe K w.fam)
      (h : (Finalize.exec K b a key).run w = .ok ((), w')) : Step w w'
  /-- Any other transition (block start anchors, other families): challenges are written by this
  family only and every debit of escrow keeps the moderation liability
  (`ensure_moderation_bond_reserve_after_debit`). -/
  | outside {w w' : World State} (hc : w'.fam.challenges = w.fam.challenges)
      (hl : ∀ k, w.fam.liability k ≤ w'.ledger.amount k) : Step w w'

inductive Reach (init : World State) : World State → Prop where
  | init : Reach init init
  | step {w w'} : Reach init w → Step w w' → Reach init w'

theorem Step.solvent {w w' : World State} (hi : Solvent w) (h : Step w w') : Solvent w' := by
  cases h with
  | setPolicy b a p h =>
    obtain ⟨_, _, _, _, _, _, _, _, _, c, _, s, hs, rfl⟩ := (SetPolicy.ok_iff ..).1 h
    obtain ⟨n, h', rfl, _⟩ := emit_spec hs
    exact hi.frame rfl rfl
  | submit b a i h =>
    obtain ⟨_, _, _, _, _, p, _, _, n, _, q, _, s, hs, rfl⟩ := (Submit.ok_iff ..).1 h
    obtain ⟨c, c', e, h', _, _, _, rfl⟩ := finish_spec hs
    exact hi.frame rfl rfl
  | register b a r h =>
    obtain ⟨_, _, _, _, p, _, _, _, _, _, _, _, _, s, hs, rfl⟩ := (Register.ok_iff ..).1 h
    obtain ⟨c, c', e, h', _, _, _, rfl⟩ := finish_spec hs
    exact hi.frame rfl rfl
  | sortition x a c h =>
    obtain ⟨_, _, _, _, _, _, _, _, p, _, _, _, cs, _, _, k, _, _, s, hs, rfl⟩ :=
      (Sortition.ok_iff ..).1 h
    obtain ⟨c, c', e, h', _, _, _, rfl⟩ := finish_spec hs
    exact hi.frame rfl rfl
  | accept b a c h =>
    obtain ⟨_, _, _, p, _, _, _, s, hs, rfl⟩ := (Accept.ok_iff ..).1 h
    obtain ⟨c, c', e, h', _, _, _, rfl⟩ := finish_spec hs
    exact hi.frame rfl rfl
  | activate b a c h =>
    obtain ⟨_, _, _, _, p, _, _, _, sel, _, _, _, s, hs, rfl⟩ := (Activate.ok_iff ..).1 h
    unfold Activate.next at hs
    simp only at hs
    split at hs
    · obtain ⟨c, c', e, h', _, _, _, rfl⟩ := finish_spec hs
      exact hi.frame rfl rfl
    · simp only [Option.bind_eq_bind, Option.bind_eq_some_iff] at hs
      obtain ⟨_, _, _, _, hs⟩ := hs
      obtain ⟨c, c', e, h', _, _, _, rfl⟩ := finish_spec hs
      exact hi.frame rfl rfl
  | commit b a c h =>
    obtain ⟨_, _, _, _, k, _, _, _, _, _, s, hs, rfl⟩ := (SubmitCommit.ok_iff ..).1 h
    obtain ⟨c, c', e, h', _, _, _, rfl⟩ := finish_spec hs
    exact hi.frame rfl rfl
  | raise K b a r hk h => exact hi.raise hk h
  | resolve K b a r hk h => exact hi.resolve hk h
  | expire K b a e hk h => exact hi.expire hk h
  | reveal b a c h =>
    obtain ⟨_, _, _, _, _, k, _, _, m, _, _, _, _, _, s, hs, rfl⟩ := (SubmitReveal.ok_iff ..).1 h
    obtain ⟨c, c', e, h', _, _, _, rfl⟩ := finish_spec hs
    exact hi.frame rfl rfl
  | finalize K b a key hk h => exact hi.finalize hk h
  | outside hc hl =>
    intro k
    unfold State.liability
    rw [hc]
    exact hl k

/-- Escrow covers every unsettled bond in every reachable state. -/
theorem reachable_solvent {init w : World State} (h0 : init.fam.challenges = [])
    (h : Reach init w) : Solvent w := by
  induction h with
  | init => intro k; unfold State.liability; rw [h0]; exact Nat.zero_le _
  | step _ hs ih => exact hs.solvent ih

/-! ## A bond is settled exactly once -/

/-- After a decision the stored challenge is closed with that decision. -/
theorem Resolve.closed {K b a r w w'} (h : (Resolve.exec K b a r).run w = .ok ((), w')) :
    ∃ c sl, w.fam.challenges.get (r.key, r.id) = some c ∧ c.bond.settled = none ∧
      sl ≤ c.bond.amount ∧
      w'.fam.challenges.get (r.key, r.id) = some (c.close r.decision a b.nowMs sl) := by
  obtain ⟨_, _, _, _, _, _, p, _, k, _, _, c, hc, _, n, _, m, _, l, hl, sl, hsl, s, hs, rfl⟩ :=
    (Resolve.ok_iff ..).1 h
  obtain ⟨x, x', e, h', _, _, _, rfl⟩ := finish_spec hs
  obtain ⟨h1, sl', h2, h3, _⟩ := hl
  rw [hsl] at h2; cases h2
  exact ⟨c, sl, challenge_get hc, Option.isNone_iff_eq_none.1 h1, h3,
    Table.get_put_same _ _ _⟩

/-- A decided challenge cannot be resolved again, by anyone, in any block. -/
theorem Resolve.once {w : World State} {key id c x} (hc : w.fam.challenges.get (key, id) = some c)
    (hd : c.decision = some x) (K b a r) (hr : r.key = key ∧ r.id = id) (w' : World State) :
    (Resolve.exec K b a r).run w ≠ .ok ((), w') := by
  intro h
  obtain ⟨_, _, _, _, _, _, p, _, k, _, _, c', hc', hn, _⟩ := (Resolve.ok_iff ..).1 h
  have := challenge_get hc'
  rw [hr.1, hr.2, hc] at this
  cases this
  rw [hd] at hn; cases hn

/-- A decided challenge cannot be settled by expiry: it is refused or changes nothing. -/
theorem Expire.once {w w' : World State} {key id c x}
    (hc : w.fam.challenges.get (key, id) = some c) (hd : c.decision = some x) (K b a e)
    (hr : e.key = key ∧ e.id = id) (h : (Expire.exec K b a e).run w = .ok ((), w')) : w' = w := by
  obtain ⟨_, _, _, _, k, _, c', hc', hdone⟩ := (Expire.ok_iff ..).1 h
  have := challenge_get hc'
  rw [hr.1, hr.2, hc] at this
  cases this
  unfold Expire.Done at hdone
  rw [hd] at hdone
  obtain ⟨d, y⟩ := x
  cases d <;> simp at hdone
  exact hdone

/-- Expiry is permissionless: an already expired challenge accepts a replay by any account. -/
theorem Expire.permissionless {w : World State} {key id k c y} (hi1 : w.fam.op.idOk key.1 = true)
    (hi2 : w.fam.op.idOk key.2 = true) (hi3 : w.fam.op.idOk id = true)
    (hk : w.fam.case key = some k) (hc : w.fam.challenge w.ledger key id = some c)
    (hd : c.decision = some (.expired, y)) (K : Kernel) (b : Block) (hb : (b.nowMs != 0) = true)
    (a : AccountId) : (Expire.exec K b a ⟨key, id⟩).run w = .ok ((), w) := by
  refine (Expire.ok_iff ..).2 ⟨hi1, hi2, hi3, hb, k, hk, c, hc, ?_⟩
  unfold Expire.Done
  rw [hd]

isi "iroha.instruction.v1::sorafs::RaiseSorafsModerationChallenge" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sorafs_moderation.rs::impl Execute for RaiseSorafsModerationChallenge",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_moderation.rs::fn lock_moderation_challenge_bond(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_moderation.rs::fn read_challenge_with_owner(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_moderation.rs::fn unsettled_moderation_bond_liability_with_owner(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::pub(in crate::smartcontracts::isi) fn execute_verified_moderation_challenge_bond_movement("]
  model := Raise.exec
  characterization := [Raise.ok_iff]
  effects := [Raise.within]
  authority := [Raise.authority]
  conservation := [Raise.conserves]
  invariant := [Raise.once, Solvent.raise]

isi "iroha.instruction.v1::sorafs::ResolveSorafsModerationChallenge" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sorafs_moderation.rs::impl Execute for ResolveSorafsModerationChallenge",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_moderation.rs::fn settle_moderation_challenge_bond(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_moderation.rs::pub(in crate::smartcontracts::isi) fn moderation_challenge_rejected_slash_amount(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_moderation.rs::fn ensure_moderation_bond_custody_fully_backed("]
  model := Resolve.exec
  characterization := [Resolve.ok_iff]
  effects := [Resolve.within]
  authority := [Resolve.authority]
  conservation := [Resolve.conserves]
  invariant := [Resolve.closed, Resolve.once, Solvent.resolve]

isi "iroha.instruction.v1::sorafs::ExpireSorafsModerationChallenge" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sorafs_moderation.rs::impl Execute for ExpireSorafsModerationChallenge",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_moderation.rs::fn expire_pending_moderation_challenge("]
  model := Expire.exec
  characterization := [Expire.ok_iff]
  effects := [Expire.within]
  authority := [Expire.permissionless]
  conservation := [Expire.conserves]
  invariant := [Expire.discipline, Expire.once, Solvent.expire]

end Iroha.Isi.SorafsMarket.Moderation
