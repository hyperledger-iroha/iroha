import Iroha.Isi.SorafsMarket.Moderation.Journal

/-! # SoraFS moderation: sealed commitments and reveals -/

namespace Iroha.Isi.SorafsMarket.Moderation

/-- A decoded ballot payload together with its own structural validation. -/
structure CommitArgs where
  ctx : Ctx
  round : Nat
  juror : AccountId
  digest : Nat
  valid : Bool

def CommitArgs.key (c : CommitArgs) : Key := (c.ctx.caseId, c.round)

def CommitArgs.record (c : CommitArgs) (b : Block) : Commit :=
  ⟨c.ctx, c.round, c.juror, c.digest, b.nowMs⟩

def CommitArgs.open_ (c : CommitArgs) (b : Block) (a : AccountId) (k : Case) : Bool :=
  k.status == .open_ && k.spec.jurors.contains a && c.ctx == k.spec.ctx &&
  decide (b.nowMs ≤ k.spec.commitBy)

def CommitArgs.state (c : CommitArgs) (b : Block) (a : AccountId) (s : State) (k : Case) : State :=
  { s with
    commits := s.commits.put (c.key, a) (c.record b)
    cases := s.cases.put c.key { k with commits := k.commits + 1 } }

def SubmitCommit.exec (b : Block) (a : AccountId) (c : CommitArgs) : Prog State Unit := do
  require c.valid .malformed
  require (c.digest != 0) .malformed
  require (c.juror == a) .unauthorized
  require (b.nowMs != 0) .policy
  let w ← view
  let k ← expect (w.fam.case c.key) .notFound
  require (c.open_ b a k) .policy
  expectNone (w.fam.commits.get (c.key, a)) .alreadyExists
  require (k.commits + 1 ≤ u32Max && k.commits + 1 ≤ k.spec.jurors.length) .arithmetic
  let s ← expect ((c.state b a w.fam k).finish b
    (fun x => (inc x.commits).map (fun n => { x with commits := n })) .commit c.key a) .policy
  setFam s

theorem SubmitCommit.ok_iff (b a c w w') : (SubmitCommit.exec b a c).run w = .ok ((), w') ↔
    c.valid = true ∧ (c.digest != 0) = true ∧ c.juror = a ∧ (b.nowMs != 0) = true ∧
    ∃ k, w.fam.case c.key = some k ∧ c.open_ b a k = true ∧ w.fam.commits.get (c.key, a) = none ∧
    k.commits + 1 ≤ u32Max ∧ k.commits + 1 ≤ k.spec.jurors.length ∧
    ∃ s, (c.state b a w.fam k).finish b
      (fun x => (inc x.commits).map (fun n => { x with commits := n })) .commit c.key a = some s ∧
      w' = { w with fam := s } := by
  isi_ok [SubmitCommit.exec]

theorem SubmitCommit.within (b a c) : (SubmitCommit.exec b a c).Within Effects.tables := by
  unfold SubmitCommit.exec; effects

/-- Only a seated juror commits, under its own name. -/
theorem SubmitCommit.authority {b a c w w'}
    (h : (SubmitCommit.exec b a c).run w = .ok ((), w')) :
    c.juror = a ∧ ∃ k, w.fam.case c.key = some k ∧ k.spec.jurors.contains a = true ∧
      b.nowMs ≤ k.spec.commitBy ∧ k.status = .open_ := by
  obtain ⟨_, _, hj, _, k, hk, ho, _⟩ := (SubmitCommit.ok_iff ..).1 h
  simp only [CommitArgs.open_, Bool.and_eq_true, beq_iff_eq, decide_eq_true_eq] at ho
  exact ⟨hj, k, hk, ho.1.1.2, ho.2, ho.1.1.1⟩

/-- No double commitment: the first commitment of a juror is final for the case round. -/
theorem SubmitCommit.once {b a c w w'} (h : (SubmitCommit.exec b a c).run w = .ok ((), w')) :
    w.fam.commits.get (c.key, a) = none ∧
      w'.fam.commits.get (c.key, a) = some (c.record b) := by
  obtain ⟨_, _, _, _, k, _, _, hn, _, _, s, hs, rfl⟩ := (SubmitCommit.ok_iff ..).1 h
  obtain ⟨x, x', e, h', _, _, _, rfl⟩ := finish_spec hs
  exact ⟨hn, by simp [CommitArgs.state]⟩

/-! ## Reveal -/

structure RevealArgs where
  ctx : Ctx
  round : Nat
  juror : AccountId
  choice : Choice
  nonce : List UInt8
  valid : Bool

def RevealArgs.key (c : RevealArgs) : Key := (c.ctx.caseId, c.round)

def RevealArgs.record (c : RevealArgs) (b : Block) : Reveal :=
  ⟨c.ctx, c.round, c.juror, c.choice, c.nonce, b.nowMs⟩

def RevealArgs.open_ (c : RevealArgs) (b : Block) (a : AccountId) (k : Case) : Bool :=
  k.status == .open_ && k.spec.jurors.contains a && c.ctx == k.spec.ctx &&
  decide (k.spec.resolveBy < b.nowMs) && decide (b.nowMs ≤ k.spec.revealBy) && k.accepted == 0

def RevealArgs.state (c : RevealArgs) (b : Block) (a : AccountId) (s : State) (k : Case) : State :=
  { s with
    reveals := s.reveals.put (c.key, a) (c.record b)
    cases := s.cases.put c.key { k with reveals := k.reveals + 1 } }

def SubmitReveal.exec (b : Block) (a : AccountId) (c : RevealArgs) : Prog State Unit := do
  require (c.valid && decide (16 ≤ c.nonce.length)) .malformed
  require (c.nonce.length ≤ 64) .malformed
  require (c.juror == a) .unauthorized
  require (b.nowMs != 0) .policy
  let w ← view
  let k ← expect (w.fam.case c.key) .notFound
  require (c.open_ b a k) .policy
  let m ← expect (w.fam.commit c.key a) .notFound
  expectNone (w.fam.reveals.get (c.key, a)) .alreadyExists
  require (m.opens w.fam.op (c.record b)) .verification
  require (k.reveals + 1 ≤ u32Max && k.reveals + 1 ≤ k.commits) .arithmetic
  let s ← expect ((c.state b a w.fam k).finish b
    (fun x => (inc x.reveals).map (fun n => { x with reveals := n })) .reveal c.key a) .policy
  setFam s

theorem SubmitReveal.ok_iff (b a c w w') : (SubmitReveal.exec b a c).run w = .ok ((), w') ↔
    c.valid = true ∧ 16 ≤ c.nonce.length ∧ c.nonce.length ≤ 64 ∧ c.juror = a ∧
    (b.nowMs != 0) = true ∧
    ∃ k, w.fam.case c.key = some k ∧ c.open_ b a k = true ∧
    ∃ m, w.fam.commit c.key a = some m ∧ w.fam.reveals.get (c.key, a) = none ∧
    m.opens w.fam.op (c.record b) = true ∧ k.reveals + 1 ≤ u32Max ∧ k.reveals + 1 ≤ k.commits ∧
    ∃ s, (c.state b a w.fam k).finish b
      (fun x => (inc x.reveals).map (fun n => { x with reveals := n })) .reveal c.key a = some s ∧
      w' = { w with fam := s } := by
  isi_ok [SubmitReveal.exec]

theorem SubmitReveal.within (b a c) : (SubmitReveal.exec b a c).Within Effects.tables := by
  unfold SubmitReveal.exec; effects

theorem SubmitReveal.authority {b a c w w'}
    (h : (SubmitReveal.exec b a c).run w = .ok ((), w')) :
    c.juror = a ∧ ∃ k, w.fam.case c.key = some k ∧ k.spec.jurors.contains a = true ∧
      k.spec.resolveBy < b.nowMs ∧ b.nowMs ≤ k.spec.revealBy ∧ k.accepted = 0 := by
  obtain ⟨_, _, _, hj, _, k, hk, ho, _⟩ := (SubmitReveal.ok_iff ..).1 h
  simp only [RevealArgs.open_, Bool.and_eq_true, beq_iff_eq, decide_eq_true_eq] at ho
  exact ⟨hj, k, hk, ho.1.1.1.1.2, ho.1.1.2, ho.1.2, ho.2⟩

/-- Commit-reveal binding: the revealed choice and nonce recompute the stored commitment, which was
made by the same juror for the same case before the commit deadline. -/
theorem SubmitReveal.binding {b a c w w'}
    (h : (SubmitReveal.exec b a c).run w = .ok ((), w')) :
    ∃ m, w.fam.commits.get (c.key, a) = some m ∧ m.juror = a ∧
      m.digest = w.fam.op.commitment c.ctx c.round a c.choice c.nonce := by
  obtain ⟨_, _, _, rfl, _, k, _, _, m, hm, _, ho, _⟩ := (SubmitReveal.ok_iff ..).1 h
  simp only [State.commit, Option.bind_eq_bind, Option.bind_eq_some_iff, Option.some.injEq] at hm
  obtain ⟨m', hg, _, _, _, _, rfl⟩ := hm
  simp only [Commit.opens, Bool.and_eq_true, beq_iff_eq] at ho
  exact ⟨m', hg, ho.1.2, ho.2⟩

/-- No double reveal, and a reveal never replaces the commitment. -/
theorem SubmitReveal.once {b a c w w'} (h : (SubmitReveal.exec b a c).run w = .ok ((), w')) :
    w.fam.reveals.get (c.key, a) = none ∧ w'.fam.reveals.get (c.key, a) = some (c.record b) ∧
    w'.fam.commits = w.fam.commits := by
  obtain ⟨_, _, _, _, _, k, _, _, m, _, hn, _, _, _, s, hs, rfl⟩ := (SubmitReveal.ok_iff ..).1 h
  obtain ⟨x, x', e, h', _, _, _, rfl⟩ := finish_spec hs
  exact ⟨hn, by simp [RevealArgs.state], rfl⟩

isi "iroha.instruction.v1::sorafs::SubmitSorafsModerationCommit" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sorafs_moderation.rs::impl Execute for SubmitSorafsModerationCommit",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_moderation.rs::fn read_case_with_owner(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_moderation.rs::fn ensure_case_open(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_moderation.rs::fn ensure_juror("]
  model := SubmitCommit.exec
  characterization := [SubmitCommit.ok_iff]
  effects := [SubmitCommit.within]
  authority := [SubmitCommit.authority]
  invariant := [SubmitCommit.once]

isi "iroha.instruction.v1::sorafs::SubmitSorafsModerationReveal" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sorafs_moderation.rs::impl Execute for SubmitSorafsModerationReveal",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_moderation.rs::fn read_commit_with_current(",
    "crates/iroha_data_model/src/sorafs/moderation.rs::impl SoraFsModerationBallotCommitV1 {"]
  model := SubmitReveal.exec
  characterization := [SubmitReveal.ok_iff]
  effects := [SubmitReveal.within]
  authority := [SubmitReveal.authority]
  invariant := [SubmitReveal.binding, SubmitReveal.once]

end Iroha.Isi.SorafsMarket.Moderation
