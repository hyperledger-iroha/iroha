import Iroha.Isi.Game.Play

/-! Forced play: `ChallengeGameSessionV1`, `CommitGameInputsV1`, `RevealGameInputsV1` and
`AdvanceGameDeadlineV1`, with `advance_batch`. -/

namespace Iroha.Isi.Game
variable {A : Type}

/-! ## Challenge -/

def challengeGuards (ctx : Ctx A) (s : Session) (epoch slot : Nat) (g : Sig) : Guards :=
  [ (s.phase == .playing && epoch == s.epoch, .policy),
    ((s.players[slot]?).isSome, .notFound),
    ((s.players[slot]?).any (fun p => p.dnf.isNone), .policy),
    ((s.players[slot]?).any (fun p =>
      ctx.crypto.signed s.profile p.key g (ctx.crypto.challengeHash s.network s.id s.epoch slot)),
      .verification),
    (ctx.mayRelay s, .policy) ]

def challenged (s : Session) (d : Nat) : Session := { s with phase := .selecting, deadline := d }

def challenge (ctx : Ctx A) (id epoch slot : Nat) (g : Sig) : Prog (State A) Unit := do
  let s ← load id
  checkAll (challengeGuards ctx s epoch slot g)
  let d ← expect (ctx.deadline 30) .arithmetic
  save ctx (challenged s d)

/-- The shape shared by the handlers that check, pick a deadline and save. -/
theorem simple_ok {ctx : Ctx A} {id : Nat} {gs : Session → Guards} {dl : Session → Option Nat}
    {next : Session → Nat → Session} {e : Err} {w w' : World (State A)} {u : Unit} :
    (do let s ← load id
        checkAll (gs s)
        let d ← expect (dl s) e
        save ctx (next s d) : Prog (State A) Unit).run w = .ok (u, w') ↔
      ∃ s d, w.fam.sessions id = some s ∧ Passed (gs s) ∧ dl s = some d ∧
        Savable ctx w.fam (next s d) ∧
        w' = { w with fam := stored w.fam (sealed ctx (next s d)) } := by
  simp only [bind_ok_iff, load_ok, checkAll_ok, expect_ok_iff, save_ok]
  constructor
  · rintro ⟨s, _, ⟨hs, rfl⟩, _, _, ⟨hg, rfl⟩, d, _, ⟨hd, rfl⟩, hv, rfl⟩
    exact ⟨s, d, hs, hg, hd, hv, rfl⟩
  · rintro ⟨s, d, hs, hg, hd, hv, rfl⟩
    exact ⟨s, w, ⟨hs, rfl⟩, (), w, ⟨hg, rfl⟩, d, w, ⟨hd, rfl⟩, hv, rfl⟩

theorem simple_within {ctx : Ctx A} {id : Nat} {gs : Session → Guards} {dl : Session → Option Nat}
    {next : Session → Nat → Session} {e : Err} :
    (do let s ← load id
        checkAll (gs s)
        let d ← expect (dl s) e
        save ctx (next s d) : Prog (State A) Unit).Within Effects.tables :=
  .bind (load_within id) fun _ => .bind (checkAll_within _) fun _ =>
    .bind (.expect _ _) fun _ => save_within rfl ctx _

theorem challenge_ok {ctx : Ctx A} {id epoch slot : Nat} {g : Sig} {w w' : World (State A)}
    {u : Unit} :
    (challenge ctx id epoch slot g).run w = .ok (u, w') ↔
      ∃ s d, w.fam.sessions id = some s ∧ Passed (challengeGuards ctx s epoch slot g) ∧
        ctx.deadline 30 = some d ∧ Savable ctx w.fam (challenged s d) ∧
        w' = { w with fam := stored w.fam (sealed ctx (challenged s d)) } :=
  simple_ok (dl := fun _ => ctx.deadline 30)

theorem challenge_within (ctx : Ctx A) (id epoch slot : Nat) (g : Sig) :
    (challenge ctx id epoch slot g).Within Effects.tables :=
  simple_within (dl := fun _ => ctx.deadline 30)

/-- Only a participant that still holds gameplay authority can challenge, in the current epoch. -/
theorem challenge_authority {ctx : Ctx A} {id epoch slot : Nat} {g : Sig} {w w' : World (State A)}
    (h : (challenge ctx id epoch slot g).run w = .ok ((), w')) :
    ∃ s p, w.fam.sessions id = some s ∧ s.players[slot]? = some p ∧ p.dnf = none ∧
      epoch = s.epoch ∧ s.phase = .playing ∧
      ctx.crypto.signed s.profile p.key g (ctx.crypto.challengeHash s.network s.id s.epoch slot) = true := by
  obtain ⟨s, d, hs, hg, _⟩ := challenge_ok.1 h
  simp only [challengeGuards, passed_cons, Bool.and_eq_true, beq_iff_eq] at hg
  obtain ⟨⟨h1, h2⟩, h3, h4, h5, _⟩ := hg
  obtain ⟨p, hp⟩ := Option.isSome_iff_exists.1 h3
  simp only [hp, Option.any_some, Option.isNone_iff_eq_none] at h4 h5
  exact ⟨s, p, hs, hp, h4, h2, h1, h5⟩

isi "iroha.instruction.v1::game::ChallengeGameSessionV1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/game.rs::impl Execute for ChallengeGameSessionV1"]
  model := challenge
  characterization := [challenge_ok]
  effects := [challenge_within]
  authority := [challenge_authority]

/-! ## Input commitments -/

structure InputCommit where
  session : Nat
  epoch : Nat
  start : Nat
  slot : Nat
  commitment : Nat
  sig : Sig
  deriving DecidableEq

def commitGuards (ctx : Ctx A) (s : Session) (a : InputCommit) : Guards :=
  [ (s.phase == .commit && decide (ctx.height ≤ s.deadline) && a.epoch == s.epoch &&
      a.start == s.nextTick, .policy),
    ((s.players[a.slot]?).isSome, .notFound),
    ((s.players[a.slot]?).any (fun p => p.dnf.isNone), .policy),
    ((s.players[a.slot]?).any (fun p => ctx.crypto.signed s.profile p.key a.sig
      (ctx.crypto.inputHash s.network a.session a.epoch a.start a.slot a.commitment)),
      .verification),
    (((s.commitments[a.slot]?).getD none).all (· == a.commitment), .policy),
    (ctx.mayRelay s, .policy) ]

def withCommitment (s : Session) (a : InputCommit) : Session :=
  { s with commitments := s.commitments.set a.slot (some a.commitment) }

/-- Every slot that still holds authority satisfies `q`. -/
def allActive (s : Session) (q : Nat → Bool) : Bool := s.active.all q

def allCommitted (s : Session) : Bool :=
  allActive s fun i => ((s.commitments[i]?).getD none).isSome

def committed (s : Session) (a : InputCommit) (d : Nat) : Session :=
  let t := withCommitment s a
  if allCommitted t then { t with phase := .reveal, deadline := d } else t

def commitDeadline (ctx : Ctx A) (s : Session) (a : InputCommit) : Option Nat :=
  if allCommitted (withCommitment s a) then ctx.deadline 15 else some s.deadline

def commitInputs (ctx : Ctx A) (a : InputCommit) : Prog (State A) Unit := do
  let s ← load a.session
  checkAll (commitGuards ctx s a)
  let d ← expect (commitDeadline ctx s a) .arithmetic
  save ctx (committed s a d)

theorem commitInputs_ok {ctx : Ctx A} {a : InputCommit} {w w' : World (State A)} {u : Unit} :
    (commitInputs ctx a).run w = .ok (u, w') ↔
      ∃ s d, w.fam.sessions a.session = some s ∧ Passed (commitGuards ctx s a) ∧
        commitDeadline ctx s a = some d ∧ Savable ctx w.fam (committed s a d) ∧
        w' = { w with fam := stored w.fam (sealed ctx (committed s a d)) } :=
  simple_ok (gs := fun s => commitGuards ctx s a) (dl := fun s => commitDeadline ctx s a)
    (next := fun s d => committed s a d)

theorem commitInputs_within (ctx : Ctx A) (a : InputCommit) :
    (commitInputs ctx a).Within Effects.tables :=
  simple_within (gs := fun s => commitGuards ctx s a) (dl := fun s => commitDeadline ctx s a)
    (next := fun s d => committed s a d)

/-- The slot's own gameplay key signed this exact commitment, within the window. -/
theorem commitInputs_authority {ctx : Ctx A} {a : InputCommit} {w w' : World (State A)}
    (h : (commitInputs ctx a).run w = .ok ((), w')) :
    ∃ s p, w.fam.sessions a.session = some s ∧ s.players[a.slot]? = some p ∧ p.dnf = none ∧
      s.phase = .commit ∧ ctx.height ≤ s.deadline ∧ a.epoch = s.epoch ∧ a.start = s.nextTick ∧
      ctx.crypto.signed s.profile p.key a.sig
        (ctx.crypto.inputHash s.network a.session a.epoch a.start a.slot a.commitment) = true := by
  obtain ⟨s, d, hs, hg, _⟩ := commitInputs_ok.1 h
  simp only [commitGuards, passed_cons, Bool.and_eq_true, beq_iff_eq, decide_eq_true_eq] at hg
  obtain ⟨⟨⟨⟨h1, h2⟩, h3⟩, h4⟩, h5, h6, h7, _⟩ := hg
  obtain ⟨p, hp⟩ := Option.isSome_iff_exists.1 h5
  simp only [hp, Option.any_some, Option.isNone_iff_eq_none] at h6 h7
  exact ⟨s, p, hs, hp, h6, h1, h2, h3, h4, h7⟩

/-- A retained commitment cannot be replaced. -/
theorem commitInputs_binding {ctx : Ctx A} {a : InputCommit} {w w' : World (State A)}
    (h : (commitInputs ctx a).run w = .ok ((), w')) :
    ∃ s, w.fam.sessions a.session = some s ∧
      ∀ c, s.commitments[a.slot]? = some (some c) → a.commitment = c := by
  obtain ⟨s, d, hs, hg, _⟩ := commitInputs_ok.1 h
  refine ⟨s, hs, fun c hc => ?_⟩
  simp only [commitGuards, passed_cons, hc, Option.getD_some, Option.all_some, beq_iff_eq] at hg
  exact hg.2.2.2.2.1.symm

isi "iroha.instruction.v1::game::CommitGameInputsV1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/game.rs::impl Execute for CommitGameInputsV1"]
  model := commitInputs
  characterization := [commitInputs_ok]
  effects := [commitInputs_within]
  authority := [commitInputs_authority]
  invariant := [commitInputs_binding]

end Iroha.Isi.Game
