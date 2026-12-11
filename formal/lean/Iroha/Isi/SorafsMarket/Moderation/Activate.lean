import Iroha.Isi.SorafsMarket.Moderation.Journal

/-! # SoraFS moderation: case activation with deterministic failover -/

namespace Iroha.Isi.SorafsMarket.Moderation

structure Activate where
  key : Key
  digest : Nat

/-- Fill the panel: an absent primary takes the next waitlisted juror. `exhausted` reports the
replacements made before the waitlist ran out. -/
def failover (accepted : List AccountId) : List AccountId → List AccountId →
    (List AccountId × List (AccountId × AccountId) × Bool)
  | [], _ => ([], [], true)
  | p :: ps, ws =>
    if accepted.contains p then
      let r := failover accepted ps ws
      (p :: r.1, r.2.1, r.2.2)
    else match ws with
      | [] => ([], [], false)
      | v :: vs =>
        let r := failover accepted ps vs
        (v :: r.1, (p, v) :: r.2.1, r.2.2)

def Activate.ready (_c : Activate) (b : Block) (p : Appeal) : Bool :=
  p.status == .awaiting && decide (p.intake.acceptBy < b.nowMs) &&
  decide (b.nowMs < p.intake.commitBy)

def spec (o : Opaque) (p : Appeal) (js : List AccountId) : Spec :=
  let i := p.intake
  ⟨⟨i.caseId, i.evidence, i.config, o.roster js i.quorum, i.policyRef, i.uri⟩, i.round, js, i.quorum,
    i.commitBy, i.challengeBy, i.resolveBy, i.revealBy, i.policyDigest⟩

def newCase (b : Block) (a : AccountId) (o : Opaque) (p : Appeal) (js : List AccountId) : Case :=
  ⟨spec o p js, p.policy, .open_, b.nowMs, a, 0, 0, 0, [], 0, 0, 0⟩

/-- The state after activation or after the waitlist was exhausted. -/
def Activate.next (c : Activate) (b : Block) (a : AccountId) (s : State) (p : Appeal)
    (sel : Selection) : Option State :=
  let r := failover p.accepted sel.jurors sel.wait
  if !r.2.2 then
    State.finish b { s with
      appeals := s.appeals.put c.key { p with status := .exhausted, replaced := r.2.1 } }
      (fun x => (inc x.failed).map (fun n => { x with failed := n })) .activationFailed c.key a
  else do
    chk (decide r.1.Nodup && r.1.length == p.intake.panel)
    chk ((spec s.op p r.1).valid s.op)
    State.finish b { s with
      cases := s.cases.put c.key (newCase b a s.op p r.1)
      appeals := s.appeals.put c.key
        { p with status := .open_, replaced := r.2.1, opened := some b.nowMs } }
      (fun x => do
        let n ← inc x.open_
        let f ← addMax u64Max x.failovers r.2.1.length
        some { x with open_ := n, failovers := f }) .activated c.key a

def Activate.exec (b : Block) (a : AccountId) (c : Activate) : Prog State Unit := do
  let w ← view
  require (mayManage b w.authz a) .unauthorized
  require (w.fam.op.idOk c.key.1 && w.fam.op.idOk c.key.2) .malformed
  require (b.nowMs != 0) .policy
  let p ← expect (w.fam.appeal c.key) .notFound
  require (c.ready b p) .policy
  require (w.fam.pinned p.snap) .policy
  let sel ← expect p.selection .malformed
  require (c.digest == sel.digest) .policy
  expectNone (w.fam.cases.get c.key) .malformed
  let s ← expect (c.next b a w.fam p sel) .policy
  setFam s

theorem Activate.ok_iff (b a c w w') : (Activate.exec b a c).run w = .ok ((), w') ↔
    mayManage b w.authz a = true ∧ w.fam.op.idOk c.key.1 = true ∧ w.fam.op.idOk c.key.2 = true ∧
    (b.nowMs != 0) = true ∧
    ∃ p, w.fam.appeal c.key = some p ∧ c.ready b p = true ∧ w.fam.pinned p.snap = true ∧
    ∃ sel, p.selection = some sel ∧ c.digest = sel.digest ∧ w.fam.cases.get c.key = none ∧
    ∃ s, c.next b a w.fam p sel = some s ∧ w' = { w with fam := s } := by
  isi_ok [Activate.exec]

theorem Activate.within (b a c) : (Activate.exec b a c).Within Effects.tables := by
  unfold Activate.exec; effects

theorem Activate.authority {b a c w w'} (h : (Activate.exec b a c).run w = .ok ((), w')) :
    b.height = 1 ∨ w.authz.holds a manages = true := by
  have := ((Activate.ok_iff ..).1 h).1
  simpa [mayManage] using this

/-- A case opens once, after acceptance closed and before the commit deadline. -/
theorem Activate.window {b a c w w'} (h : (Activate.exec b a c).run w = .ok ((), w')) :
    ∃ p, w.fam.appeal c.key = some p ∧ p.status = .awaiting ∧ p.intake.acceptBy < b.nowMs ∧
      b.nowMs < p.intake.commitBy ∧ w.fam.cases.get c.key = none := by
  obtain ⟨_, _, _, _, p, hp, hr, _, sel, _, _, hn, _⟩ := (Activate.ok_iff ..).1 h
  simp only [Activate.ready, Bool.and_eq_true, beq_iff_eq, decide_eq_true_eq] at hr
  exact ⟨p, hp, hr.1.1, hr.1.2, hr.2, hn⟩

/-- **Finding.** An appeal still awaiting acceptance at the commit deadline can never be activated,
failed or finalized. -/
theorem Activate.late_counterexample {b a c w} {p} (hp : w.fam.appeal c.key = some p)
    (hl : p.intake.commitBy ≤ b.nowMs) (w' : World State) :
    (Activate.exec b a c).run w ≠ .ok ((), w') := by
  intro h
  obtain ⟨q, hq, _, _, hc, _⟩ := Activate.window h
  rw [hp] at hq; cases hq
  omega

/-- Every seat of a filled panel is an accepted primary or a waitlisted replacement. -/
theorem failover_sound (acc : List AccountId) : ∀ (ps ws : List AccountId) {j : AccountId},
    j ∈ (failover acc ps ws).1 → (j ∈ ps ∧ acc.contains j = true) ∨ j ∈ ws
  | [], ws, j, h => by simp [failover] at h
  | p :: ps, ws, j, h => by
    unfold failover at h
    by_cases hp : acc.contains p = true
    · rw [if_pos hp] at h
      rcases List.mem_cons.1 h with rfl | h
      · exact Or.inl ⟨List.mem_cons_self, hp⟩
      · rcases failover_sound acc ps ws h with ⟨h1, h2⟩ | h1
        · exact Or.inl ⟨List.mem_cons_of_mem _ h1, h2⟩
        · exact Or.inr h1
    · rw [if_neg hp] at h
      cases ws with
      | nil => simp at h
      | cons v vs =>
        rcases List.mem_cons.1 h with rfl | h
        · exact Or.inr List.mem_cons_self
        · rcases failover_sound acc ps vs h with ⟨h1, h2⟩ | h1
          · exact Or.inl ⟨List.mem_cons_of_mem _ h1, h2⟩
          · exact Or.inr (List.mem_cons_of_mem _ h1)

isi "iroha.instruction.v1::sorafs::ActivateSorafsModerationCase" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sorafs_moderation.rs::impl Execute for ActivateSorafsModerationCase",
    "crates/iroha_data_model/src/sorafs/moderation_ledger.rs::impl ModerationCaseSpecV1 {"]
  model := Activate.exec
  characterization := [Activate.ok_iff]
  effects := [Activate.within]
  authority := [Activate.authority]
  invariant := [Activate.window]
  property := [Activate.late_counterexample]

end Iroha.Isi.SorafsMarket.Moderation
