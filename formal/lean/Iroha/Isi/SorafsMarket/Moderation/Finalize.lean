import Iroha.Isi.SorafsMarket.Moderation.Expire

/-! # SoraFS moderation: case finalization -/

namespace Iroha.Isi.SorafsMarket.Moderation

/-- Expire every challenge of the case that is still undecided, in index order. -/
def sweep (K : Kernel) (b : Block) (a : AccountId) (key : Key) : List Nat → Case → Prog State Case
  | [], k => pure k
  | i :: t, k => do
    let w ← view
    let c ← expect (w.fam.challenge w.ledger key i) .malformed
    if c.decision.isSome then sweep K b a key t k
    else do
      let r ← expireOne K b a k c
      modifyFam (fun s => { s with challenges := s.challenges.put (key, i) r.2 })
      sweep K b a key t r.1

theorem sweep_within {K b a key} : ∀ {ids k}, (sweep K b a key ids k).Within Effects.transfers
  | [], k => Prog.Within.pure _
  | i :: t, k => by
    unfold sweep
    effects [expireOne_within, sweep_within]

/-- Votes of revealed ballots and the no-show record of every other juror, in roster order. -/
def tally (s : State) (now : Nat) (key : Key) (k : Case) : List AccountId →
    Option (Counts × List NoShow)
  | [] => some ({}, [])
  | j :: t => do
    let r ← tally s now key k t
    match s.reveals.get (key, j) with
    | some _ => (s.reveal key j).map (fun x => (r.1.add x.choice, r.2))
    | none => match s.commits.get (key, j) with
      | some _ => (s.commit key j).map (fun _ =>
          (r.1, ⟨key, j, true, k.policy.hidePenalty, k.spec.policyDigest, now⟩ :: r.2))
      | none => some (r.1, ⟨key, j, false, k.policy.missPenalty, k.spec.policyDigest, now⟩ :: r.2)

/-- A challenged case is not tallied. -/
def tallyOf (s : State) (now : Nat) (key : Key) (k : Case) : Option (Counts × List NoShow) :=
  if k.accepted != 0 then some ({}, []) else tally s now key k k.spec.jurors

def outcomeKind (k : Case) (c : Counts) : Outcome :=
  if k.accepted != 0 then .challenged
  else if c.total < k.spec.quorum then .quorum
  else match c.winner with
    | some w => .decided w
    | none => .contested

def outcome (b : Block) (a : AccountId) (key : Key) (k : Case) (t : Counts × List NoShow) :
    OutcomeRec :=
  ⟨key, outcomeKind k t.1, t.1, t.1.total, k.spec.quorum, t.2.length, b.nowMs, a⟩

def putNoShows (t : Table (Key × AccountId) NoShow) : List NoShow → Table (Key × AccountId) NoShow
  | [] => t
  | n :: l => putNoShows (t.put (n.key, n.juror) n) l

def Finalize.state (b : Block) (a : AccountId) (key : Key) (s : State) (p : Appeal) (k : Case)
    (t : Counts × List NoShow) : State :=
  { s with
    outcomes := s.outcomes.put key (outcome b a key k t)
    cases := s.cases.put key { k with status := .finalized }
    appeals := s.appeals.put key { p with status := .finalized, closed := some b.nowMs }
    noShows := putNoShows s.noShows t.2 }

def Finalize.count (n : Nat) (c : Counters) : Option Counters := do
  let o ← subNat c.open_ 1
  let f ← inc c.finalized
  let u ← inc c.outcomes
  let z ← addMax u64Max c.noShows n
  some { c with open_ := o, finalized := f, outcomes := u, noShows := z }

/-- Everything after the sweep. -/
def Finalize.close (b : Block) (a : AccountId) (key : Key) (p : Appeal) (k : Case) :
    Prog State Unit := do
  require (k.pending == 0) .malformed
  let w ← view
  let t ← expect (tallyOf w.fam b.nowMs key k) .malformed
  require (t.1.total == k.reveals) .malformed
  require (t.2.all (fun n => (w.fam.noShows.get (n.key, n.juror)).isNone)) .malformed
  let s ← expect ((Finalize.state b a key w.fam p k t).finish b (Finalize.count t.2.length)
    .finalized key a) .policy
  setFam s

theorem Finalize.close_ok {b a key p k} {w w' : World State} {u : Unit} :
    (Finalize.close b a key p k).run w = .ok (u, w') ↔
      k.pending = 0 ∧ ∃ t, tallyOf w.fam b.nowMs key k = some t ∧ t.1.total = k.reveals ∧
      t.2.all (fun n => (w.fam.noShows.get (n.key, n.juror)).isNone) = true ∧
      ∃ s, (Finalize.state b a key w.fam p k t).finish b (Finalize.count t.2.length)
        .finalized key a = some s ∧ w' = { w with fam := s } := by
  isi_ok [Finalize.close]

theorem Finalize.close_within {b a key p k} :
    (Finalize.close b a key p k).Within Effects.transfers := by
  unfold Finalize.close; effects

/-- Undecided challenges are expired only when the pending counter is not zero. -/
def Finalize.sweepIf (K : Kernel) (b : Block) (a : AccountId) (key : Key) (k : Case) :
    Prog State Case := if k.pending = 0 then pure k else sweep K b a key k.ids k

theorem Finalize.sweepIf_within {K b a key k} :
    (Finalize.sweepIf K b a key k).Within Effects.transfers := by
  unfold Finalize.sweepIf; effects [sweep_within]

def Finalize.exec (K : Kernel) (b : Block) (a : AccountId) (key : Key) : Prog State Unit := do
  let w ← view
  require (mayManage b w.authz a) .unauthorized
  require (w.fam.op.idOk key.1 && w.fam.op.idOk key.2) .malformed
  require (b.nowMs != 0) .policy
  let p ← expect (w.fam.appeal key) .notFound
  require (p.status == .open_) .policy
  let k ← expect (w.fam.case key) .notFound
  require (k.status != .finalized && (w.fam.outcomes.get key).isNone) .policy
  require (k.spec.revealBy < b.nowMs) .policy
  let k' ← Finalize.sweepIf K b a key k
  Finalize.close b a key p k'

theorem Finalize.ok_iff (K b a key w w') : (Finalize.exec K b a key).run w = .ok ((), w') ↔
    mayManage b w.authz a = true ∧ w.fam.op.idOk key.1 = true ∧ w.fam.op.idOk key.2 = true ∧
    (b.nowMs != 0) = true ∧
    ∃ p, w.fam.appeal key = some p ∧ p.status = .open_ ∧
    ∃ k, w.fam.case key = some k ∧ (k.status != .finalized) = true ∧
    (w.fam.outcomes.get key).isNone = true ∧ k.spec.revealBy < b.nowMs ∧
    ∃ k' m, (Finalize.sweepIf K b a key k).run w = .ok (k', m) ∧
      k'.pending = 0 ∧ ∃ t, tallyOf m.fam b.nowMs key k' = some t ∧ t.1.total = k'.reveals ∧
      t.2.all (fun n => (m.fam.noShows.get (n.key, n.juror)).isNone) = true ∧
      ∃ s, (Finalize.state b a key m.fam p k' t).finish b (Finalize.count t.2.length)
        .finalized key a = some s ∧ w' = { m with fam := s } := by
  isi_ok [Finalize.exec, Finalize.close_ok]

theorem Finalize.within (K b a key) : (Finalize.exec K b a key).Within Effects.transfers := by
  unfold Finalize.exec; effects [Finalize.sweepIf_within, Finalize.close_within]

theorem Finalize.conserves {K b a key w w'} (h : (Finalize.exec K b a key).run w = .ok ((), w')) :
    w'.ledger.supply = w.ledger.supply := (Finalize.within K b a key).supply_eq rfl rfl rfl h

theorem Finalize.authority {K b a key w w'} (h : (Finalize.exec K b a key).run w = .ok ((), w')) :
    b.height = 1 ∨ w.authz.holds a manages = true := by
  simpa [mayManage] using ((Finalize.ok_iff ..).1 h).1

/-- What the sweep leaves alone: everything but the challenge table and the ledger. -/
theorem sweep_frame {K b a key} : ∀ {ids k k'} {w w' : World State},
    (sweep K b a key ids k).run w = .ok (k', w') →
    w'.fam = { w.fam with challenges := w'.fam.challenges } ∧ w'.authz = w.authz ∧
    k'.spec = k.spec ∧ k'.accepted = k.accepted ∧ k'.reveals = k.reveals ∧ k'.policy = k.policy
  | [], k, k', w, w', h => by
    simp only [sweep, pure_ok_iff] at h
    obtain ⟨rfl, rfl⟩ := h
    exact ⟨rfl, rfl, rfl, rfl, rfl, rfl⟩
  | i :: t, k, k', w, w', h => by
    simp only [sweep, bind_ok_iff, view_ok_iff, expect_ok_iff] at h
    obtain ⟨_, _, ⟨rfl, rfl⟩, c, _, ⟨hc, rfl⟩, h⟩ := h
    by_cases hd : c.decision.isSome = true
    · rw [if_pos hd] at h
      exact sweep_frame h
    · rw [if_neg hd] at h
      simp only [bind_ok_iff, expireOne_ok, modifyFam_ok_iff] at h
      obtain ⟨r, _, ⟨_, _, n, _, m, _, l, _, rfl, rfl⟩, _, _, rfl, h⟩ := h
      obtain ⟨h1, h2, h3, h4, h5, h6⟩ := sweep_frame h
      exact ⟨by rw [h1], h2, h3, h4, h5, h6⟩

/-- A case finalizes once, only after its reveal deadline, with no pending challenge left; a
decision needs the quorum of reveals and an accepted challenge suppresses the tally. -/
theorem Finalize.discipline {K b a key w w'} (h : (Finalize.exec K b a key).run w = .ok ((), w')) :
    w.fam.outcomes.get key = none ∧
    ∃ k o, w.fam.case key = some k ∧ k.spec.revealBy < b.nowMs ∧
      w'.fam.outcomes.get key = some o ∧ o.total = o.counts.total ∧ o.total = k.reveals ∧
      (∀ c, o.kind = .decided c → k.spec.quorum ≤ o.total ∧ o.counts.winner = some c) ∧
      (k.accepted ≠ 0 → o.kind = .challenged) := by
  obtain ⟨_, _, _, _, p, _, _, k, hk, _, hn, hr, k', m, hs, _, t, ht, htot, _, s, hf, rfl⟩ :=
    (Finalize.ok_iff ..).1 h
  have hfr : m.fam = { w.fam with challenges := m.fam.challenges } ∧ m.authz = w.authz ∧
      k'.spec = k.spec ∧ k'.accepted = k.accepted ∧ k'.reveals = k.reveals ∧
      k'.policy = k.policy := by
    unfold Finalize.sweepIf at hs
    split at hs
    · simp only [pure_ok_iff] at hs
      obtain ⟨rfl, rfl⟩ := hs
      exact ⟨rfl, rfl, rfl, rfl, rfl, rfl⟩
    · exact sweep_frame hs
  obtain ⟨_, _, e1, e2, e3, _⟩ := hfr
  obtain ⟨x, x', e, h', _, _, _, rfl⟩ := finish_spec hf
  refine ⟨Option.isNone_iff_eq_none.1 hn, k, outcome b a key k' t, hk, hr,
    by simp [Finalize.state], rfl, by rw [← e3]; exact htot, fun c hc => ?_, fun ha => ?_⟩
  · simp only [outcome, outcomeKind] at hc ⊢
    split at hc
    · cases hc
    · split at hc
      · cases hc
      · rename_i hq
        cases hw : t.1.winner with
        | none => rw [hw] at hc; cases hc
        | some x => rw [hw] at hc; cases hc; exact ⟨by rw [← e1]; omega, rfl⟩
  · simp only [outcome, outcomeKind, e2]
    simp [ha]

isi "iroha.instruction.v1::sorafs::FinalizeSorafsModerationCase" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sorafs_moderation.rs::impl Execute for FinalizeSorafsModerationCase",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_moderation.rs::fn increment_choice(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_moderation.rs::fn read_no_show_with_current(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_moderation.rs::fn read_reveal_with_current("]
  model := Finalize.exec
  characterization := [Finalize.ok_iff]
  effects := [Finalize.within]
  authority := [Finalize.authority]
  conservation := [Finalize.conserves]
  invariant := [Finalize.discipline]

end Iroha.Isi.SorafsMarket.Moderation
