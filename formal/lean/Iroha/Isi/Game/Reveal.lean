import Iroha.Isi.Game.Forced

/-! `RevealGameInputsV1`, `advance_batch` and `AdvanceGameDeadlineV1`. -/

namespace Iroha.Isi.Game
variable {A : Type}

/-- Active slots whose controls were not revealed. -/
def missing (s : Session) : List Nat :=
  s.active.filter fun i => ((s.reveals[i]?).getD none).isNone

def markDnf (s : Session) : List Participant :=
  s.players.mapIdx fun i p => if (missing s).contains i then { p with dnf := some s.nextTick } else p

/-- The authority-shrink anchor list after a batch that removed somebody. -/
def anchored (s : Session) : Option (List Anchor) :=
  if (missing s).isEmpty then some s.anchors
  else match s.checkpoint with
    | none => some s.anchors
    | some c =>
      let a : Anchor := ⟨c.body.tick, c.body.transcript⟩
      if s.anchors.getLast? = some a then some s.anchors
      else if s.anchors.length < maxPlayers then some (s.anchors ++ [a]) else none

def batchOf (s : Session) : Batch :=
  ⟨s.epoch, s.nextTick, s.reveals.map (·.getD []), missing s⟩

/-- The newest resolved batch is visible to the race adapter with the prior simulation image. -/
def batchRecorded (s : Session) (anchors : List Anchor) : Session :=
  { s with
    players := markDnf s
    anchors := anchors
    batches := s.batches ++ [batchOf s]
    nextTick := s.nextTick + s.manifest.batchTicks
    epoch := s.epoch + 1
    pending := none
    commitments := s.commitments.map fun _ => none
    reveals := s.reveals.map fun _ => none }

/-- Stock may end before the tick cap while every slot still has authority. -/
def batchResult (c : Crypto) (t : Session) : Option (Bytes × Bool) :=
  if t.profile = c.stockProfile then c.advanceStockState t
  else some (t.simulation,
    decide (t.manifest.maxTicks ≤ t.nextTick ∨ t.active.length < t.manifest.minPlayers))

def batchDone (t : Session) (result : Bytes × Bool) (d : Deadline) : Session :=
  { t with simulation := result.1, deadline := d, phase := if result.2 then .proof else .commit }

/-- `advance_batch`; `none` is a rejection. -/
def advanceBatch (ctx : Ctx A) (s : Session) (expired : Bool) : Option Session :=
  if (missing s).isEmpty ∨ expired = true then
    if (missing s).all (fun i => decide (i ≤ 255)) = true ∧
        s.nextTick + s.manifest.batchTicks ≤ u32Max ∧ s.epoch + 1 ≤ u64Max then
      (anchored s).bind fun an =>
        let t := batchRecorded s an
        (batchResult ctx.crypto t).bind fun result =>
          ctx.inputWindow.map fun d => batchDone t result d
    else none
  else none

/-- Both the new image and the next phase come from the same successful Stock step. -/
theorem advanceBatch_stock {ctx : Ctx A} {s t : Session} {expired : Bool}
    (hp : s.profile = ctx.crypto.stockProfile) (h : advanceBatch ctx s expired = some t) :
    ∃ an over, anchored s = some an ∧
      ctx.crypto.advanceStockState (batchRecorded s an) = some (t.simulation, over) ∧
      t.phase = (if over then .proof else .commit) := by
  unfold advanceBatch at h
  split at h
  · split at h
    · simp only [Option.bind_eq_some_iff, Option.map_eq_some_iff] at h
      obtain ⟨an, ha, ⟨image, over⟩, hr, d, _, rfl⟩ := h
      have hprofile : (batchRecorded s an).profile = ctx.crypto.stockProfile := hp
      rw [batchResult, if_pos hprofile] at hr
      exact ⟨an, over, ha, hr, rfl⟩
    · cases h
  · cases h

/-! ## Reveal -/

structure InputReveal where
  session : Nat
  epoch : Nat
  start : Nat
  slot : Nat
  payload : Bytes
  salt : Nat
  deriving DecidableEq

def revealGuards (ctx : Ctx A) (s : Session) (a : InputReveal) : Guards :=
  [ (s.phase == .reveal && !ctx.passed s.deadline && a.epoch == s.epoch &&
      a.start == s.nextTick && decide (a.payload.length ≤ s.manifest.maxInput), .policy),
    (ctx.crypto.validInput s.manifest a.payload, .malformed),
    ((s.players[a.slot]?).any (fun p => p.dnf.isNone) &&
      (s.commitments[a.slot]?).getD none == some (ctx.crypto.commitment s.network a.session a.epoch
        a.start a.slot a.payload a.salt), .verification),
    (((s.reveals[a.slot]?).getD none).isNone, .policy),
    (ctx.mayRelay s, .policy) ]

def withReveal (s : Session) (a : InputReveal) : Session :=
  { s with reveals := s.reveals.set a.slot (some a.payload) }

def revealed (ctx : Ctx A) (s : Session) (a : InputReveal) : Option Session :=
  let t := withReveal s a
  if (missing t).isEmpty then advanceBatch ctx t false else some t

def reveal (ctx : Ctx A) (a : InputReveal) : Prog (State A) Unit := do
  let s ← load a.session
  checkAll (revealGuards ctx s a)
  let t ← expect (revealed ctx s a) .policy
  save ctx t

/-- Handlers that check, compute an optional successor and save it. -/
theorem step_ok {ctx : Ctx A} {id : Nat} {gs : Session → Guards} {next : Session → Option Session}
    {e : Err} {w w' : World (State A)} {u : Unit} :
    (do let s ← load id
        checkAll (gs s)
        let t ← expect (next s) e
        save ctx t : Prog (State A) Unit).run w = .ok (u, w') ↔
      ∃ s t, w.fam.sessions id = some s ∧ Passed (gs s) ∧ next s = some t ∧
        Savable ctx w.fam t ∧ w' = { w with fam := stored w.fam (sealed ctx t) } := by
  simp only [bind_ok_iff, load_ok, checkAll_ok, expect_ok_iff, save_ok]
  constructor
  · rintro ⟨s, _, ⟨hs, rfl⟩, _, _, ⟨hg, rfl⟩, d, _, ⟨hd, rfl⟩, hv, rfl⟩
    exact ⟨s, d, hs, hg, hd, hv, rfl⟩
  · rintro ⟨s, d, hs, hg, hd, hv, rfl⟩
    exact ⟨s, w, ⟨hs, rfl⟩, (), w, ⟨hg, rfl⟩, d, w, ⟨hd, rfl⟩, hv, rfl⟩

theorem step_within {ctx : Ctx A} {id : Nat} {gs : Session → Guards}
    {next : Session → Option Session} {e : Err} :
    (do let s ← load id
        checkAll (gs s)
        let t ← expect (next s) e
        save ctx t : Prog (State A) Unit).Within Effects.tables :=
  .bind (load_within id) fun _ => .bind (checkAll_within _) fun _ =>
    .bind (.expect _ _) fun _ => save_within rfl ctx _

theorem reveal_ok {ctx : Ctx A} {a : InputReveal} {w w' : World (State A)} {u : Unit} :
    (reveal ctx a).run w = .ok (u, w') ↔
      ∃ s t, w.fam.sessions a.session = some s ∧ Passed (revealGuards ctx s a) ∧
        revealed ctx s a = some t ∧ Savable ctx w.fam t ∧
        w' = { w with fam := stored w.fam (sealed ctx t) } :=
  step_ok (gs := fun s => revealGuards ctx s a) (next := fun s => revealed ctx s a)

theorem reveal_within (ctx : Ctx A) (a : InputReveal) : (reveal ctx a).Within Effects.tables :=
  step_within (gs := fun s => revealGuards ctx s a) (next := fun s => revealed ctx s a)

/-- Commit/reveal binding: an accepted reveal opens the retained commitment of an active slot,
before the deadline, and an earlier accepted reveal can be neither changed nor repeated. -/
theorem reveal_binding {ctx : Ctx A} {a : InputReveal} {w w' : World (State A)}
    (h : (reveal ctx a).run w = .ok ((), w')) :
    ∃ s, w.fam.sessions a.session = some s ∧ s.phase = .reveal ∧ ctx.passed s.deadline = false ∧
      a.epoch = s.epoch ∧ a.start = s.nextTick ∧
      (s.commitments[a.slot]?).getD none = some (ctx.crypto.commitment s.network a.session a.epoch
        a.start a.slot a.payload a.salt) ∧
      (s.reveals[a.slot]?).getD none = none := by
  obtain ⟨s, t, hs, hg, _⟩ := reveal_ok.1 h
  simp only [revealGuards, passed_cons, Bool.and_eq_true, beq_iff_eq, Bool.not_eq_true'] at hg
  obtain ⟨⟨⟨⟨⟨h1, h2⟩, h3⟩, h4⟩, _⟩, _, ⟨_, h5⟩, h6, _⟩ := hg
  exact ⟨s, hs, h1, h2, h3, h4, h5, Option.isNone_iff_eq_none.1 h6⟩

/-- Any eligible account may relay a matching opening. -/
theorem reveal_permissionless (ctx : Ctx A) (a : InputReveal) (w : World (State A)) {s t : Session}
    (hs : w.fam.sessions a.session = some s) (hg : Passed (revealGuards ctx s a))
    (ht : revealed ctx s a = some t) (hv : Savable ctx w.fam t) :
    ∃ w', (reveal ctx a).run w = .ok ((), w') :=
  ⟨_, reveal_ok.2 ⟨s, t, hs, hg, ht, hv, rfl⟩⟩

isi "iroha.instruction.v1::game::RevealGameInputsV1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/game.rs::impl Execute for RevealGameInputsV1",
    "crates/iroha_core/src/smartcontracts/isi/game.rs::fn advance_batch",
    "crates/iroha_core_privacy/src/execution_proofs/stock.rs::pub fn advance_stock_state_v1",
    "crates/iroha_core_privacy/src/execution_proofs/stock.rs::fn retained_state(",
    "crates/iroha_core_privacy/src/execution_proofs/stock.rs::fn terminal(",
    "crates/iroha_core_privacy/src/execution_proofs/stock.rs::fn drive_batch("]
  model := reveal
  characterization := [reveal_ok]
  effects := [reveal_within]
  authority := [reveal_permissionless]
  invariant := [reveal_binding]

/-! ## Deadlines -/

def deadlineGuards (ctx : Ctx A) (s : Session) : Guards :=
  [(ctx.passed s.deadline, .policy), (ctx.mayRelay s, .policy)]

def frontierCommitments (ctx : Ctx A) (s : Session) (x : Frontier) : List (Option Nat) :=
  (x.commitments.zip s.players).map fun (h, p) =>
    if s.profile = ctx.crypto.stockProfile ∧ p.dnf.isSome then none else some h

def afterDeadline (ctx : Ctx A) (s : Session) : Option Session :=
  match s.phase with
  | .playing => ctx.checkpointWindow.map fun d => { s with phase := .selecting, deadline := d }
  | .selecting =>
    if s.checkpoint.any (·.body.terminal) then some { s with phase := .proof }
    else match s.pending with
      | some x => ctx.inputWindow.map fun d =>
        { s with commitments := frontierCommitments ctx s x, phase := .reveal, deadline := d }
      | none => ctx.inputWindow.map fun d => { s with phase := .commit, deadline := d }
  | .commit => ctx.inputWindow.map fun d => { s with phase := .reveal, deadline := d }
  | .reveal => advanceBatch ctx s true
  | _ => none

def advanceDeadline (ctx : Ctx A) (id : Nat) : Prog (State A) Unit := do
  let s ← load id
  checkAll (deadlineGuards ctx s)
  let t ← expect (afterDeadline ctx s) .policy
  save ctx t

theorem advanceDeadline_ok {ctx : Ctx A} {id : Nat} {w w' : World (State A)} {u : Unit} :
    (advanceDeadline ctx id).run w = .ok (u, w') ↔
      ∃ s t, w.fam.sessions id = some s ∧ Passed (deadlineGuards ctx s) ∧
        afterDeadline ctx s = some t ∧ Savable ctx w.fam t ∧
        w' = { w with fam := stored w.fam (sealed ctx t) } :=
  step_ok (gs := fun s => deadlineGuards ctx s) (next := fun s => afterDeadline ctx s)

theorem advanceDeadline_within (ctx : Ctx A) (id : Nat) :
    (advanceDeadline ctx id).Within Effects.tables :=
  step_within (gs := fun s => deadlineGuards ctx s) (next := fun s => afterDeadline ctx s)

/-- No phase is cut short: the retained height and any minimum time have strictly passed. -/
theorem advanceDeadline_expired {ctx : Ctx A} {id : Nat} {w w' : World (State A)}
    (h : (advanceDeadline ctx id).run w = .ok ((), w')) :
    ∃ s, w.fam.sessions id = some s ∧ s.deadline.height < ctx.height ∧
      (s.deadline.time = 0 ∨ s.deadline.time < ctx.time) := by
  obtain ⟨s, t, hs, hg, _⟩ := advanceDeadline_ok.1 h
  simp only [deadlineGuards, passed_cons] at hg
  exact ⟨s, hs, Ctx.passed_iff.1 hg.1⟩

/-- Paid blocks cannot cut a forced step short. While the session keeps the window that the block
`opened` gave it, an advance needs more than 90 seconds of block time and more than 15 blocks. -/
theorem advanceDeadline_minimum {opened ctx : Ctx A} {id : Nat} {w w' : World (State A)}
    {s : Session} (selected : opened.policy.stock ≠ .dormant)
    (hw : opened.inputWindow = some s.deadline) (hs : w.fam.sessions id = some s)
    (h : (advanceDeadline ctx id).run w = .ok ((), w')) :
    opened.height + 15 < ctx.height ∧ opened.time + 90000 < ctx.time := by
  obtain ⟨r, _, hr, hg, _⟩ := advanceDeadline_ok.1 h
  rw [hs] at hr
  cases hr
  simp only [deadlineGuards, passed_cons] at hg
  exact Ctx.window_minimum selected (by decide) hw hg.1

/-- The same bound for checkpoint selection: more than 180 seconds and more than 30 blocks. -/
theorem advanceDeadline_selection_minimum {opened ctx : Ctx A} {id : Nat}
    {w w' : World (State A)} {s : Session} (selected : opened.policy.stock ≠ .dormant)
    (hw : opened.checkpointWindow = some s.deadline) (hs : w.fam.sessions id = some s)
    (h : (advanceDeadline ctx id).run w = .ok ((), w')) :
    opened.height + 30 < ctx.height ∧ opened.time + 180000 < ctx.time := by
  obtain ⟨r, _, hr, hg, _⟩ := advanceDeadline_ok.1 h
  rw [hs] at hr
  cases hr
  simp only [deadlineGuards, passed_cons] at hg
  exact Ctx.window_minimum selected (by decide) hw hg.1

theorem advanceDeadline_permissionless (ctx : Ctx A) (id : Nat) (w : World (State A))
    {s t : Session} (hs : w.fam.sessions id = some s) (hg : Passed (deadlineGuards ctx s))
    (ht : afterDeadline ctx s = some t) (hv : Savable ctx w.fam t) :
    ∃ w', (advanceDeadline ctx id).run w = .ok ((), w') :=
  ⟨_, advanceDeadline_ok.2 ⟨s, t, hs, hg, ht, hv, rfl⟩⟩

isi "iroha.instruction.v1::game::AdvanceGameDeadlineV1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/game.rs::impl Execute for AdvanceGameDeadlineV1",
    "crates/iroha_core/src/smartcontracts/isi/game.rs::fn frontier_commitments",
    "crates/iroha_core/src/smartcontracts/isi/game.rs::fn advance_batch",
    "crates/iroha_core_privacy/src/execution_proofs/stock.rs::pub fn advance_stock_state_v1",
    "crates/iroha_core_privacy/src/execution_proofs/stock.rs::fn retained_state(",
    "crates/iroha_core_privacy/src/execution_proofs/stock.rs::fn terminal(",
    "crates/iroha_core_privacy/src/execution_proofs/stock.rs::fn drive_batch(",
    "crates/iroha_core/src/smartcontracts/isi/game.rs::fn open_window",
    "crates/iroha_core/src/smartcontracts/isi/game.rs::fn input_window",
    "crates/iroha_core/src/smartcontracts/isi/game.rs::fn checkpoint_window",
    "crates/iroha_core/src/smartcontracts/isi/game.rs::fn deadline_passed",
    "crates/iroha_data_model/src/game.rs::pub const fn deadline_passed"]
  model := advanceDeadline
  characterization := [advanceDeadline_ok]
  effects := [advanceDeadline_within]
  authority := [advanceDeadline_permissionless]
  invariant := [advanceDeadline_expired, advanceDeadline_minimum,
    advanceDeadline_selection_minimum]

end Iroha.Isi.Game
