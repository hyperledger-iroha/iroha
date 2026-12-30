import Iroha.Isi.SorafsMarket.Moderation.Journal

/-! # SoraFS moderation: juror registration, sortition and assignment acceptance -/

namespace Iroha.Isi.SorafsMarket.Moderation

/-- A decoded PoP membership proof. -/
structure Proof where
  payloadDigest : Nat
  nullifier : Nat
  cls : Class
  expires : Nat

structure Register where
  key : Key
  proof : Proof
  /-- `verify_pop_membership_proof_v1` against the pinned publications, the intake-bound challenge,
  the account-bound presentation and the block epoch. -/
  verifies : Snap → Nat → Nat → AccountId → Nat → Bool

def Register.record (r : Register) (b : Block) (a : AccountId) (p : Appeal) : Elig :=
  ⟨r.key, a, r.proof.cls, r.proof.payloadDigest, r.proof.nullifier, p.snapDigest, r.proof.expires,
    b.nowMs⟩

/-- Phase, pool and conflict conditions. -/
def Register.open_ (b : Block) (a : AccountId) (p : Appeal) : Bool :=
  p.status == .registering && decide (b.nowMs ≤ p.intake.registerBy) &&
  decide (p.eligible.length < p.policy.maxPool) && !p.intake.exclusions.contains a

/-- The credential outlives the reveal deadline. -/
def Register.lasts (r : Register) (p : Appeal) : Bool :=
  (ceilEpoch p.intake.revealBy).any (fun d => decide (d < r.proof.expires))

def Register.state (r : Register) (b : Block) (a : AccountId) (s : State) (p : Appeal) : State :=
  { s with
    elig := s.elig.put (r.key, a) (r.record b a p)
    nullifiers := s.nullifiers.put r.proof.nullifier (r.record b a p)
    appeals := s.appeals.put r.key { p with eligible := insertSorted a p.eligible } }

def Register.exec (b : Block) (a : AccountId) (r : Register) : Prog State Unit := do
  let w ← view
  require (w.fam.op.idOk r.key.1 && w.fam.op.idOk r.key.2) .malformed
  require (w.ledger.account a) .notFound
  require (b.nowMs != 0) .policy
  let p ← expect (w.fam.appeal r.key) .notFound
  require (Register.open_ b a p) .policy
  expectNone (w.fam.elig.get (r.key, a)) .alreadyExists
  require (w.fam.pinned p.snap) .policy
  expectNone (w.fam.nullifiers.get r.proof.nullifier) .alreadyExists
  require (r.verifies p.snap p.digest p.snapDigest a b.now) .verification
  require (r.proof.cls != .observer) .policy
  require (r.lasts p) .policy
  let s ← expect ((r.state b a w.fam p).finish b
    (fun c => (inc c.proofs).map (fun n => { c with proofs := n })) .eligible r.key a) .policy
  setFam s

theorem Register.ok_iff (b a r w w') : (Register.exec b a r).run w = .ok ((), w') ↔
    w.fam.op.idOk r.key.1 = true ∧ w.fam.op.idOk r.key.2 = true ∧ w.ledger.account a = true ∧
    (b.nowMs != 0) = true ∧
    ∃ p, w.fam.appeal r.key = some p ∧ Register.open_ b a p = true ∧
    w.fam.elig.get (r.key, a) = none ∧ w.fam.pinned p.snap = true ∧
    w.fam.nullifiers.get r.proof.nullifier = none ∧
    r.verifies p.snap p.digest p.snapDigest a b.now = true ∧
    (r.proof.cls != .observer) = true ∧ r.lasts p = true ∧
    ∃ s, (r.state b a w.fam p).finish b
      (fun c => (inc c.proofs).map (fun n => { c with proofs := n })) .eligible r.key a = some s ∧
      w' = { w with fam := s } := by
  isi_ok [Register.exec]

theorem Register.within (b a r) : (Register.exec b a r).Within Effects.tables := by
  unfold Register.exec; effects

/-- Any registered account with a fresh verifying proof registers itself, and only itself. -/
theorem Register.authority {b a r w w'} (h : (Register.exec b a r).run w = .ok ((), w')) :
    ∃ p, w.fam.appeal r.key = some p ∧
      r.verifies p.snap p.digest p.snapDigest a b.now = true ∧
      p.intake.exclusions.contains a = false := by
  obtain ⟨_, _, _, _, p, hp, ho, _, _, _, hv, _⟩ := (Register.ok_iff ..).1 h
  simp only [Register.open_, Bool.and_eq_true, Bool.not_eq_true'] at ho
  exact ⟨p, hp, hv, ho.2⟩

/-- A person nullifier is consumed once, and a juror registers once per case round. -/
theorem Register.once {b a r w w'} (h : (Register.exec b a r).run w = .ok ((), w')) :
    w.fam.nullifiers.get r.proof.nullifier = none ∧ w.fam.elig.get (r.key, a) = none ∧
    (w'.fam.nullifiers.get r.proof.nullifier).isSome = true ∧
    (w'.fam.elig.get (r.key, a)).isSome = true := by
  obtain ⟨_, _, _, _, p, _, _, h1, _, h2, _, _, _, s, hs, rfl⟩ := (Register.ok_iff ..).1 h
  obtain ⟨c, c', e, h', _, _, _, rfl⟩ := finish_spec hs
  exact ⟨h2, h1, by simp [Register.state], by simp [Register.state]⟩

/-! ## Assignment acceptance -/

structure Accept where
  key : Key
  digest : Nat

def Accept.open_ (c : Accept) (b : Block) (a : AccountId) (p : Appeal) : Bool :=
  p.status == .awaiting && decide (b.nowMs ≤ p.intake.acceptBy) &&
  p.selection.any (fun s => c.digest == s.digest && s.jurors.contains a) &&
  !p.accepted.contains a

def Accept.state (c : Accept) (a : AccountId) (s : State) (p : Appeal) : State :=
  { s with appeals := s.appeals.put c.key { p with accepted := insertSorted a p.accepted } }

def Accept.exec (b : Block) (a : AccountId) (c : Accept) : Prog State Unit := do
  let w ← view
  require (w.fam.op.idOk c.key.1 && w.fam.op.idOk c.key.2) .malformed
  require (b.nowMs != 0) .policy
  let p ← expect (w.fam.appeal c.key) .notFound
  require (w.fam.pinned p.snap) .policy
  require (c.open_ b a p) .policy
  let s ← expect ((c.state a w.fam p).finish b
    (fun x => (inc x.accepts).map (fun n => { x with accepts := n })) .accepted c.key a) .policy
  setFam s

theorem Accept.ok_iff (b a c w w') : (Accept.exec b a c).run w = .ok ((), w') ↔
    w.fam.op.idOk c.key.1 = true ∧ w.fam.op.idOk c.key.2 = true ∧ (b.nowMs != 0) = true ∧
    ∃ p, w.fam.appeal c.key = some p ∧ w.fam.pinned p.snap = true ∧ c.open_ b a p = true ∧
    ∃ s, (c.state a w.fam p).finish b
      (fun x => (inc x.accepts).map (fun n => { x with accepts := n })) .accepted c.key a = some s ∧
      w' = { w with fam := s } := by
  isi_ok [Accept.exec]

theorem Accept.within (b a c) : (Accept.exec b a c).Within Effects.tables := by
  unfold Accept.exec; effects

/-- Only a selected primary juror accepts, inside the window, once. -/
theorem Accept.authority {b a c w w'} (h : (Accept.exec b a c).run w = .ok ((), w')) :
    ∃ p s, w.fam.appeal c.key = some p ∧ p.selection = some s ∧ s.jurors.contains a = true ∧
      b.nowMs ≤ p.intake.acceptBy ∧ p.accepted.contains a = false := by
  obtain ⟨_, _, _, p, hp, _, ho, _⟩ := (Accept.ok_iff ..).1 h
  simp only [Accept.open_, Bool.and_eq_true, Bool.not_eq_true', decide_eq_true_eq] at ho
  obtain ⟨⟨⟨_, h1⟩, h2⟩, h3⟩ := ho
  cases hs : p.selection with
  | none => rw [hs] at h2; simp at h2
  | some s =>
    rw [hs] at h2
    simp only [Option.any_some, Bool.and_eq_true] at h2
    exact ⟨p, s, hp, hs, h2.2, h1, h3⟩

isi "iroha.instruction.v1::sorafs::RegisterSorafsModerationJurorEligibility" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sorafs_moderation.rs::impl Execute for RegisterSorafsModerationJurorEligibility",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_moderation.rs::fn read_appeal_with_current(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_moderation.rs::fn read_eligibility_with_current(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_moderation.rs::fn read_nullifier_with_current(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_moderation.rs::fn require_pinned_pop_snapshot(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_moderation.rs::fn ceil_unix_ms_to_epoch("]
  model := Register.exec
  characterization := [Register.ok_iff]
  effects := [Register.within]
  authority := [Register.authority]
  invariant := [Register.once]

isi "iroha.instruction.v1::sorafs::AcceptSorafsModerationJurorAssignment" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sorafs_moderation.rs::impl Execute for AcceptSorafsModerationJurorAssignment"]
  model := Accept.exec
  characterization := [Accept.ok_iff]
  effects := [Accept.within]
  authority := [Accept.authority]

end Iroha.Isi.SorafsMarket.Moderation
