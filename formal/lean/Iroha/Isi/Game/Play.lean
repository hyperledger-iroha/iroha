import Iroha.Isi.Game.JoinSession

/-! `StartGameSessionV1`, `CommitGameCheckpointV1` and `CommitStockCheckpointV1`. Any eligible
account can relay these operations. The retained input keys authorize the gameplay evidence. -/

namespace Iroha.Isi.Game
variable {A : Type}

/-! ## Start -/

def startGuards (ctx : Ctx A) (s : Session) : Guards :=
  [ (s.phase == .lobby && decide (s.manifest.minPlayers ≤ s.players.length) &&
      !(decide (s.players.length < s.manifest.maxPlayers) && decide (ctx.height ≤ s.deadline.height)),
      .policy),
    (ctx.crypto.admitted s, .policy),
    (decide (s.players.length ≤ 255), .arithmetic),
    (ctx.mayRelay s, .policy) ]

def startImage (c : Crypto) (s : Session) : Option Bytes :=
  if s.profile = c.stockProfile then c.initialStockState s.manifest s.players.length
  else some s.simulation

def started (ctx : Ctx A) (s : Session) (root : Nat) (image : Bytes) (deadline : Deadline) :
    Session :=
  { s with
    rosterHash := ctx.crypto.rosterHash s.network s.id s.admission
    checkpoint := some ⟨⟨s.id, s.epoch, 0, ctx.crypto.initialTranscript s.network, root, false⟩, [], []⟩
    simulation := image
    phase := .playing
    deadline := deadline
    commitments := s.players.map fun _ => none
    reveals := s.players.map fun _ => none }

def start (ctx : Ctx A) (id : Nat) : Prog (State A) Unit := do
  let s ← load id
  checkAll (startGuards ctx s)
  let root ← expect (ctx.crypto.initialRoot s.network s.manifest s.players.length) .policy
  let image ← expect (startImage ctx.crypto s) .verification
  let d ← expect (ctx.deadline 300) .arithmetic
  save ctx (started ctx s root image d)

theorem start_ok {ctx : Ctx A} {id : Nat} {w w' : World (State A)} {u : Unit} :
    (start ctx id).run w = .ok (u, w') ↔
      ∃ s root image d, w.fam.sessions id = some s ∧ Passed (startGuards ctx s) ∧
        ctx.crypto.initialRoot s.network s.manifest s.players.length = some root ∧
        startImage ctx.crypto s = some image ∧
        ctx.deadline 300 = some d ∧ Savable ctx w.fam (started ctx s root image d) ∧
        w' = { w with fam := stored w.fam (sealed ctx (started ctx s root image d)) } := by
  unfold start
  simp only [bind_ok_iff, load_ok, checkAll_ok, expect_ok_iff, save_ok]
  constructor
  · rintro ⟨s, _, ⟨hs, rfl⟩, _, _, ⟨hg, rfl⟩, r, _, ⟨hr, rfl⟩,
      image, _, ⟨hi, rfl⟩, d, _, ⟨hd, rfl⟩, hv, rfl⟩
    exact ⟨s, r, image, d, hs, hg, hr, hi, hd, hv, rfl⟩
  · rintro ⟨s, r, image, d, hs, hg, hr, hi, hd, hv, rfl⟩
    exact ⟨s, w, ⟨hs, rfl⟩, (), w, ⟨hg, rfl⟩, r, w, ⟨hr, rfl⟩,
      image, w, ⟨hi, rfl⟩, d, w, ⟨hd, rfl⟩, hv, rfl⟩

theorem start_within (ctx : Ctx A) (id : Nat) : (start ctx id).Within Effects.tables := by
  unfold start
  exact .bind (load_within id) fun _ => .bind (checkAll_within _) fun _ =>
    .bind (.expect _ _) fun _ => .bind (.expect _ _) fun _ =>
      .bind (.expect _ _) fun _ => save_within rfl ctx _

/-- A full lobby may start before its deadline, a partial one only after it. -/
theorem start_bounds {ctx : Ctx A} {id : Nat} {w w' : World (State A)}
    (h : (start ctx id).run w = .ok ((), w')) :
    ∃ s, w.fam.sessions id = some s ∧ s.phase = .lobby ∧
      s.manifest.minPlayers ≤ s.players.length ∧
      (s.manifest.maxPlayers ≤ s.players.length ∨ s.deadline.height < ctx.height) := by
  obtain ⟨s, r, image, d, hs, hg, _⟩ := start_ok.1 h
  simp only [startGuards, passed_cons, Bool.and_eq_true, beq_iff_eq, decide_eq_true_eq,
    Bool.not_eq_true', Bool.and_eq_false_iff, decide_eq_false_iff_not, Nat.not_lt, Nat.not_le] at hg
  exact ⟨s, hs, hg.1.1.1, hg.1.1.2, hg.1.2⟩

theorem start_permissionless (ctx : Ctx A) (id : Nat) (w : World (State A)) {s : Session}
    {r : Nat} {image : Bytes} {d : Deadline} (hs : w.fam.sessions id = some s)
    (hg : Passed (startGuards ctx s))
    (hr : ctx.crypto.initialRoot s.network s.manifest s.players.length = some r)
    (hi : startImage ctx.crypto s = some image)
    (hd : ctx.deadline 300 = some d) (hv : Savable ctx w.fam (started ctx s r image d)) :
    ∃ w', (start ctx id).run w = .ok ((), w') :=
  ⟨_, start_ok.2 ⟨s, r, image, d, hs, hg, hr, hi, hd, hv, rfl⟩⟩

isi "iroha.instruction.v1::game::StartGameSessionV1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/game.rs::impl Execute for StartGameSessionV1",
    "crates/iroha_core_privacy/src/execution_proofs/stock.rs::pub fn initial_stock_state_v1"]
  model := start
  characterization := [start_ok]
  effects := [start_within]
  authority := [start_permissionless]
  invariant := [start_bounds]

/-! ## Checkpoints -/

/-- The installed certificate contains only the checkpoint body and original signatures. -/
structure GameCheckpointArgs where
  id : Nat
  body : Checkpoint
  sigs : List SlotSig
  frontier : Option Frontier
  deriving DecidableEq

/-- The new wire carries an explicit replay prefix inside the certificate. -/
structure StockCheckpointArgs where
  id : Nat
  checkpoint : SignedCheckpoint
  frontier : Option Frontier
  deriving DecidableEq

/-- Checkpoint and settlement wires select the route. The committed root selects the release. -/
inductive SessionRoute where
  | game
  | stock
  deriving DecidableEq

def SessionRoute.accepts (route : SessionRoute) (ctx : Ctx A) (s : Session) : Bool :=
  match route with
  | .game => decide (s.profile ≠ ctx.crypto.stockProfile)
  | .stock => ctx.policy.stock != .dormant && decide (s.profile = ctx.crypto.stockProfile)

/-- Shared transition input after decoding exactly one wire. -/
structure CheckpointArgs extends StockCheckpointArgs where
  route : SessionRoute
  deriving DecidableEq

def GameCheckpointArgs.dispatch (a : GameCheckpointArgs) : CheckpointArgs :=
  ⟨⟨a.id, ⟨a.body, a.sigs, []⟩, a.frontier⟩, .game⟩

def StockCheckpointArgs.dispatch (a : StockCheckpointArgs) : CheckpointArgs :=
  ⟨a, .stock⟩

/-- The session waits for a commitment or an opening of forced controls. -/
def Session.forced (s : Session) : Bool := s.phase == .commit || s.phase == .reveal

/-- Resumption certifies exactly the newly completed forced batch, in a new epoch. -/
def resumes (s : Session) (tick : Nat) : Bool :=
  tick == s.nextTick &&
  (s.batches.getLast?).any (fun b => decide (b.start + s.manifest.batchTicks ≤ u32Max) &&
    b.start + s.manifest.batchTicks == tick && b.epoch + 1 == s.epoch) &&
  s.checkpoint.all (fun old => decide (old.body.tick < tick)) &&
  s.commitments.all (·.isNone)

def checkpointMessage (c : Crypto) (s : Session) (signed : SignedCheckpoint) : Nat :=
  if s.profile = c.stockProfile then
    c.stockCheckpointHash s.network s.manifest s.admission signed.body signed.replay
  else c.checkpointHash s.network signed.body

def checkpointReplay (c : Crypto) (s : Session) (signed : SignedCheckpoint) : Bool :=
  if s.profile = c.stockProfile then
    s.pending.all (fun old => decide (old.start < signed.body.tick)) &&
    !signed.replay.isEmpty && decide (signed.replay.length ≤ 524288)
  else signed.replay.isEmpty

/-- The transaction supplies the prefix. Only its successful replay supplies the stored image. -/
def checkpointImage (c : Crypto) (s : Session) (signed : SignedCheckpoint) : Option Bytes :=
  if s.profile = c.stockProfile then c.acceptStockCheckpoint s signed.body signed.replay
  else some []

def checkpointValid (ctx : Ctx A) (s : Session) (c : SignedCheckpoint) : Bool :=
  c.body.session == s.id && c.body.epoch == s.epoch &&
  decide (s.nextTick ≤ c.body.tick ∧ c.body.tick ≤ s.manifest.maxTicks) &&
  (c.body.terminal || c.body.tick % s.manifest.batchTicks == 0) &&
  s.checkpoint.all (fun old => old.body.tick != c.body.tick || old.body == c.body) &&
  ctx.crypto.joint s.profile s.players c.sigs (checkpointMessage ctx.crypto s c)

def frontierValid (ctx : Ctx A) (s : Session) (c : Checkpoint) (x : Frontier) : Bool :=
  x.session == s.id && x.epoch == s.epoch && x.start == c.tick && x.parent == c.transcript &&
  x.commitments.length == s.players.length && !c.terminal &&
  ctx.crypto.joint s.profile s.players x.sigs
    (ctx.crypto.frontierHash s.network x.session x.epoch x.start x.parent x.commitments)

def checkpointGuards (ctx : Ctx A) (s : Session) (a : CheckpointArgs) : Guards :=
  [ (s.phase == .playing || (s.phase == .selecting && !ctx.passed s.deadline) ||
      s.phase == .commit || s.phase == .reveal, .policy),
    (!s.forced || decide (s.nextTick < a.checkpoint.body.tick) ||
      (s.phase == .commit && resumes s a.checkpoint.body.tick), .policy),
    (!(decide (s.profile = ctx.crypto.stockProfile) && !s.forced &&
      a.checkpoint.body.tick == s.nextTick && a.frontier.isNone), .policy),
    (checkpointValid ctx s a.checkpoint, .verification),
    (a.frontier.all (frontierValid ctx s a.checkpoint.body), .verification),
    (s.pending.all (fun old => a.checkpoint.body.tick != old.start || a.frontier == some old),
      .policy),
    (ctx.mayRelay s, .policy),
    (checkpointReplay ctx.crypto s a.checkpoint, .verification),
    (a.route.accepts ctx s, .policy) ]

def checkpointDeadline (ctx : Ctx A) (s : Session) : Option Deadline :=
  if s.forced then ctx.deadline 300 else some s.deadline

/-- The successor: forced play resumes without its unresolved controls, and a terminal certificate of
a playing session is sealed for proof. A challenge window stays fixed even when a terminal
certificate arrives. -/
def checkpointed (s : Session) (a : CheckpointArgs) (image : Bytes) (d : Deadline) : Session :=
  let phase := if s.forced then .playing else s.phase
  { s with
    nextTick := a.checkpoint.body.tick
    checkpoint := some a.checkpoint
    simulation := image
    pending := a.frontier
    commitments := if s.forced then s.commitments.map (fun _ => none) else s.commitments
    reveals := if s.forced then s.reveals.map (fun _ => none) else s.reveals
    deadline := d
    phase := if phase = .playing ∧ a.checkpoint.body.terminal = true then .proof else phase }

def commitCheckpoint (ctx : Ctx A) (a : CheckpointArgs) : Prog (State A) Unit := do
  let s ← load a.id
  checkAll (checkpointGuards ctx s a)
  let image ← expect (checkpointImage ctx.crypto s a.checkpoint) .verification
  let d ← expect (checkpointDeadline ctx s) .arithmetic
  save ctx (checkpointed s a image d)

theorem commitCheckpoint_ok {ctx : Ctx A} {a : CheckpointArgs} {w w' : World (State A)} {u : Unit} :
    (commitCheckpoint ctx a).run w = .ok (u, w') ↔
      ∃ s image d, w.fam.sessions a.id = some s ∧ Passed (checkpointGuards ctx s a) ∧
        checkpointImage ctx.crypto s a.checkpoint = some image ∧
        checkpointDeadline ctx s = some d ∧ Savable ctx w.fam (checkpointed s a image d) ∧
        w' = { w with fam := stored w.fam (sealed ctx (checkpointed s a image d)) } := by
  unfold commitCheckpoint
  simp only [bind_ok_iff, load_ok, checkAll_ok, expect_ok_iff, save_ok]
  constructor
  · rintro ⟨s, _, ⟨hs, rfl⟩, _, _, ⟨hg, rfl⟩, image, _, ⟨hi, rfl⟩,
      d, _, ⟨hd, rfl⟩, hv, rfl⟩
    exact ⟨s, image, d, hs, hg, hi, hd, hv, rfl⟩
  · rintro ⟨s, image, d, hs, hg, hi, hd, hv, rfl⟩
    exact ⟨s, w, ⟨hs, rfl⟩, (), w, ⟨hg, rfl⟩, image, w, ⟨hi, rfl⟩,
      d, w, ⟨hd, rfl⟩, hv, rfl⟩

theorem commitCheckpoint_within (ctx : Ctx A) (a : CheckpointArgs) :
    (commitCheckpoint ctx a).Within Effects.tables := by
  unfold commitCheckpoint
  exact .bind (load_within a.id) fun _ => .bind (checkAll_within _) fun _ =>
    .bind (.expect _ _) fun _ => .bind (.expect _ _) fun _ => save_within rfl ctx _

/-- A checkpoint is signed by every original participant and never moves the history backwards. -/
theorem commitCheckpoint_authority {ctx : Ctx A} {a : CheckpointArgs} {w w' : World (State A)}
    (h : (commitCheckpoint ctx a).run w = .ok ((), w')) :
    ∃ s, w.fam.sessions a.id = some s ∧ a.checkpoint.body.epoch = s.epoch ∧
      s.nextTick ≤ a.checkpoint.body.tick ∧
      ctx.crypto.joint s.profile s.players a.checkpoint.sigs
        (checkpointMessage ctx.crypto s a.checkpoint) = true := by
  obtain ⟨s, image, d, hs, hg, _⟩ := commitCheckpoint_ok.1 h
  simp only [checkpointGuards, passed_cons, checkpointValid, Bool.and_eq_true, beq_iff_eq,
    decide_eq_true_eq] at hg
  obtain ⟨_, _, _, ⟨⟨⟨⟨⟨_, h2⟩, h3⟩, _⟩, _⟩, h6⟩, _⟩ := hg
  exact ⟨s, hs, h2, h3.1, h6⟩

/-- Certified pending controls can neither be discarded nor replaced. -/
theorem commitCheckpoint_pending {ctx : Ctx A} {a : CheckpointArgs} {w w' : World (State A)}
    (h : (commitCheckpoint ctx a).run w = .ok ((), w')) :
    ∃ s, w.fam.sessions a.id = some s ∧
      ∀ old, s.pending = some old → a.checkpoint.body.tick = old.start → a.frontier = some old := by
  obtain ⟨s, image, d, hs, hg, _⟩ := commitCheckpoint_ok.1 h
  refine ⟨s, hs, fun old ho ht => ?_⟩
  simp only [checkpointGuards, passed_cons, ho, Option.all_some, Bool.or_eq_true, bne_iff_ne,
    beq_iff_eq] at hg
  exact hg.2.2.2.2.2.1.resolve_left (fun hne => hne ht)

/-- A Stock certificate replaces a pending frontier only from a later tick, and carries its replay. -/
theorem commitCheckpoint_stock {ctx : Ctx A} {a : CheckpointArgs} {w w' : World (State A)}
    (h : (commitCheckpoint ctx a).run w = .ok ((), w')) {s : Session}
    (hs : w.fam.sessions a.id = some s) (hp : s.profile = ctx.crypto.stockProfile) :
    (∀ old, s.pending = some old → old.start < a.checkpoint.body.tick) ∧
      a.checkpoint.replay.isEmpty = false ∧
      a.checkpoint.replay.length ≤ 524288 ∧
      ∃ image, ctx.crypto.acceptStockCheckpoint s a.checkpoint.body a.checkpoint.replay = some image ∧
        (w'.fam.sessions s.id).map (·.simulation) = some image := by
  obtain ⟨t, image, d, ht, hg, hi, _, _, rfl⟩ := commitCheckpoint_ok.1 h
  have he := Option.some.inj (ht.symm.trans hs)
  subst t
  simp only [checkpointGuards, passed_cons] at hg
  have hr := hg.2.2.2.2.2.2.2.1
  rw [checkpointReplay, if_pos hp] at hr
  simp only [Bool.and_eq_true, decide_eq_true_eq, Bool.not_eq_true'] at hr
  obtain ⟨⟨h1, h2⟩, h3⟩ := hr
  rw [checkpointImage, if_pos hp] at hi
  refine ⟨fun old ho => ?_, h2, h3, image, hi, ?_⟩
  · simpa [ho] using h1
  · simp [stored, sealed, checkpointed]

theorem commitCheckpoint_route {ctx : Ctx A} {a : CheckpointArgs} {w w' : World (State A)}
    (h : (commitCheckpoint ctx a).run w = .ok ((), w')) {s : Session}
    (hs : w.fam.sessions a.id = some s) : a.route.accepts ctx s = true := by
  obtain ⟨t, image, d, ht, hg, _⟩ := commitCheckpoint_ok.1 h
  have he := Option.some.inj (ht.symm.trans hs)
  subst t
  simp only [checkpointGuards, passed_cons] at hg
  exact hg.2.2.2.2.2.2.2.2.1

def commitGameCheckpoint (ctx : Ctx A) (a : GameCheckpointArgs) : Prog (State A) Unit :=
  commitCheckpoint ctx a.dispatch

theorem commitGameCheckpoint_ok {ctx : Ctx A} {a : GameCheckpointArgs}
    {w w' : World (State A)} {u : Unit} :
    (commitGameCheckpoint ctx a).run w = .ok (u, w') ↔
      ∃ s image d, w.fam.sessions a.id = some s ∧ Passed (checkpointGuards ctx s a.dispatch) ∧
        checkpointImage ctx.crypto s a.dispatch.checkpoint = some image ∧
        checkpointDeadline ctx s = some d ∧ Savable ctx w.fam (checkpointed s a.dispatch image d) ∧
        w' = { w with fam := stored w.fam (sealed ctx (checkpointed s a.dispatch image d)) } :=
  commitCheckpoint_ok (ctx := ctx) (a := a.dispatch)

theorem commitGameCheckpoint_within (ctx : Ctx A) (a : GameCheckpointArgs) :
    (commitGameCheckpoint ctx a).Within Effects.tables :=
  commitCheckpoint_within ctx a.dispatch

theorem commitGameCheckpoint_authority {ctx : Ctx A} {a : GameCheckpointArgs}
    {w w' : World (State A)} (h : (commitGameCheckpoint ctx a).run w = .ok ((), w')) :
    ∃ s, w.fam.sessions a.id = some s ∧ s.profile ≠ ctx.crypto.stockProfile ∧
      a.body.epoch = s.epoch ∧ s.nextTick ≤ a.body.tick ∧
      ctx.crypto.joint s.profile s.players a.sigs (ctx.crypto.checkpointHash s.network a.body) = true := by
  obtain ⟨s, hs, he, ht, hj⟩ := commitCheckpoint_authority (ctx := ctx) (a := a.dispatch) h
  have hp : s.profile ≠ ctx.crypto.stockProfile := by
    simpa [GameCheckpointArgs.dispatch, SessionRoute.accepts] using
      commitCheckpoint_route (ctx := ctx) (a := a.dispatch) h hs
  refine ⟨s, hs, hp, he, ht, ?_⟩
  simpa [GameCheckpointArgs.dispatch, checkpointMessage, hp] using hj

theorem commitGameCheckpoint_pending {ctx : Ctx A} {a : GameCheckpointArgs}
    {w w' : World (State A)} (h : (commitGameCheckpoint ctx a).run w = .ok ((), w')) :
    ∃ s, w.fam.sessions a.id = some s ∧
      ∀ old, s.pending = some old → a.body.tick = old.start → a.frontier = some old :=
  commitCheckpoint_pending (ctx := ctx) (a := a.dispatch) h

isi "iroha.instruction.v1::game::CommitGameCheckpointV1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/game.rs::impl Execute for CommitGameCheckpointV1",
    "crates/iroha_data_model/src/game.rs::impl From<SignedGameCheckpointV1> for SignedStockCheckpointV1",
    "crates/iroha_core/src/smartcontracts/isi/game.rs::fn commit_checkpoint",
    "crates/iroha_core/src/smartcontracts/isi/game.rs::fn validate_checkpoint",
    "crates/iroha_core/src/smartcontracts/isi/game.rs::fn validate_frontier",
    "crates/iroha_core/src/smartcontracts/isi/game.rs::fn verify_joint",
    "crates/iroha_core/src/smartcontracts/isi/game.rs::fn verify_signature"]
  model := commitGameCheckpoint
  characterization := [commitGameCheckpoint_ok]
  effects := [commitGameCheckpoint_within]
  authority := [commitGameCheckpoint_authority]
  invariant := [commitGameCheckpoint_pending]

/-- A selected replay relation still permits existing sessions to finish through closure. -/
def commitStockCheckpoint (ctx : Ctx A) (a : StockCheckpointArgs) : Prog (State A) Unit :=
  commitCheckpoint ctx a.dispatch

theorem commitStockCheckpoint_ok {ctx : Ctx A} {a : StockCheckpointArgs}
    {w w' : World (State A)} {u : Unit} :
    (commitStockCheckpoint ctx a).run w = .ok (u, w') ↔
      ∃ s image d, w.fam.sessions a.id = some s ∧
        Passed (checkpointGuards ctx s a.dispatch) ∧
        checkpointImage ctx.crypto s a.checkpoint = some image ∧
        checkpointDeadline ctx s = some d ∧
        Savable ctx w.fam (checkpointed s a.dispatch image d) ∧
        w' = { w with fam := stored w.fam (sealed ctx (checkpointed s a.dispatch image d)) } :=
  commitCheckpoint_ok (ctx := ctx) (a := a.dispatch)

theorem commitStockCheckpoint_within (ctx : Ctx A) (a : StockCheckpointArgs) :
    (commitStockCheckpoint ctx a).Within Effects.tables :=
  commitCheckpoint_within ctx a.dispatch

theorem commitStockCheckpoint_authority {ctx : Ctx A} {a : StockCheckpointArgs}
    {w w' : World (State A)} (h : (commitStockCheckpoint ctx a).run w = .ok ((), w')) :
    ∃ s, w.fam.sessions a.id = some s ∧ a.checkpoint.body.epoch = s.epoch ∧
      s.nextTick ≤ a.checkpoint.body.tick ∧
      ctx.crypto.joint s.profile s.players a.checkpoint.sigs
        (checkpointMessage ctx.crypto s a.checkpoint) = true :=
  commitCheckpoint_authority (ctx := ctx) (a := a.dispatch) h

theorem commitStockCheckpoint_selected {ctx : Ctx A} {a : StockCheckpointArgs}
    {w w' : World (State A)} (h : (commitStockCheckpoint ctx a).run w = .ok ((), w'))
    {s : Session} (hs : w.fam.sessions a.id = some s) :
    ctx.policy.stock ≠ .dormant ∧ s.profile = ctx.crypto.stockProfile ∧
      (∀ old, s.pending = some old → old.start < a.checkpoint.body.tick) ∧
      a.checkpoint.replay.isEmpty = false ∧ a.checkpoint.replay.length ≤ 524288 ∧
      ∃ image, ctx.crypto.acceptStockCheckpoint s a.checkpoint.body a.checkpoint.replay = some image ∧
        (w'.fam.sessions s.id).map (·.simulation) = some image := by
  have hp : ctx.policy.stock ≠ .dormant ∧ s.profile = ctx.crypto.stockProfile := by
    simpa [StockCheckpointArgs.dispatch, SessionRoute.accepts, Bool.and_eq_true, bne_iff_ne] using
      commitCheckpoint_route (ctx := ctx) (a := a.dispatch) h hs
  exact ⟨hp.1, hp.2, commitCheckpoint_stock (ctx := ctx) (a := a.dispatch) h hs hp.2⟩

/-- The saved checkpoint contains exactly the image accepted by the prefix check. -/
theorem commitStockCheckpoint_retains {ctx : Ctx A} {a : StockCheckpointArgs}
    {w w' : World (State A)} (h : (commitStockCheckpoint ctx a).run w = .ok ((), w')) :
    ∃ s t, w.fam.sessions a.id = some s ∧ w'.fam.sessions s.id = some t ∧
      ctx.crypto.acceptStockCheckpoint s a.checkpoint.body a.checkpoint.replay = some t.simulation := by
  obtain ⟨s, _, _, hs, _⟩ := commitStockCheckpoint_ok.1 h
  obtain ⟨_, _, _, _, _, image, ha, saved⟩ := commitStockCheckpoint_selected h hs
  cases ht : w'.fam.sessions s.id with
  | none => simp [ht] at saved
  | some t =>
    have he : t.simulation = image := by simpa [ht] using saved
    exact ⟨s, t, hs, ht, by rw [he]; exact ha⟩

/-- The protective checkpoint path only advances an existing, live Stock session. -/
theorem commitStockCheckpoint_protective {ctx : Ctx A} {a : StockCheckpointArgs}
    {w w' : World (State A)} (h : (commitStockCheckpoint ctx a).run w = .ok ((), w')) :
    ∃ s, w.fam.sessions a.id = some s ∧ s.profile = ctx.crypto.stockProfile ∧
      (((s.phase = .playing ∨ (s.phase = .selecting ∧ ctx.passed s.deadline = false)) ∨
        s.phase = .commit) ∨ s.phase = .reveal) := by
  obtain ⟨s, image, d, hs, hg, _⟩ := commitStockCheckpoint_ok.1 h
  have hp := (commitStockCheckpoint_selected h hs).2.1
  simp only [checkpointGuards, passed_cons, Bool.or_eq_true, Bool.and_eq_true, beq_iff_eq,
    Bool.not_eq_true'] at hg
  exact ⟨s, hs, hp, hg.1⟩

isi "iroha.instruction.v1::game::CommitStockCheckpointV1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/game.rs::impl Execute for CommitStockCheckpointV1",
    "crates/iroha_core/src/runtime/obligations.rs::pub fn step(",
    "crates/iroha_core/src/runtime/obligations.rs::fn stock_race_step(",
    "crates/iroha_core/src/smartcontracts/isi/game.rs::fn commit_checkpoint",
    "crates/iroha_core/src/smartcontracts/isi/game.rs::pub(super) fn get(st",
    "crates/iroha_core/src/smartcontracts/isi/game.rs::fn replay_selected",
    "crates/iroha_core/src/runtime/stock_replay.rs::pub fn selected(",
    "crates/iroha_core/src/smartcontracts/isi/game.rs::fn validate_checkpoint",
    "crates/iroha_core/src/smartcontracts/isi/game.rs::fn validate_frontier",
    "crates/iroha_core/src/smartcontracts/isi/game.rs::fn verify_joint",
    "crates/iroha_core/src/smartcontracts/isi/game.rs::fn verify_signature",
    "crates/iroha_data_model/src/game/stock.rs::pub fn stock_checkpoint_message_v1",
    "crates/iroha_core_privacy/src/execution_proofs/stock.rs::fn replay_checkpoint(",
    "crates/iroha_core_privacy/src/execution_proofs/stock.rs::pub fn accept_stock_checkpoint_v1",
    "crates/iroha_core_privacy/src/execution_proofs/stock.rs::pub fn validate_stock_checkpoint_v1"]
  model := commitStockCheckpoint
  characterization := [commitStockCheckpoint_ok]
  effects := [commitStockCheckpoint_within]
  authority := [commitStockCheckpoint_authority]
  invariant := [commitStockCheckpoint_selected, commitStockCheckpoint_protective,
    commitStockCheckpoint_retains]

end Iroha.Isi.Game
