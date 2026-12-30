import Iroha.Isi.Game.Awards

/-! `SettleGameSessionV1`, `SettleStockSessionV1` and `ExpireGameSessionV1`. -/

namespace Iroha.Isi.Game
variable {A : Type}

def historyOf (s : Session) : History :=
  ⟨s.checkpoint.map (·.body), s.anchors, s.batches, s.players, s.epoch⟩

/-- The terminal certificate that a session without forced batches must prove. -/
def certificateMatches (s : Session) (p : Proof) (o : Outcome) : Bool :=
  !s.batches.isEmpty || s.checkpoint.any (fun c => c.body.terminal &&
    p.statement.transcript == c.body.transcript && o.tick == c.body.tick)

/-- `validate_statement`. -/
def statementGuards (ctx : Ctx A) (s : Session) (p : Proof) (o : Outcome) : Guards :=
  [ (ctx.crypto.admitted s, .policy),
    (s.rosterHash == ctx.crypto.rosterHash s.network s.id s.admission, .policy),
    (p.version == 1 && p.profile == s.profile && p.statement.network == s.network &&
      p.statement.session == s.id && p.statement.roster == s.rosterHash &&
      p.statement.manifest == s.manifestHash && p.statement.dispute == s.disputeRoot &&
      p.statement.outcome == ctx.crypto.outcomeHash s.network o &&
      decide (o.tick ≤ s.manifest.maxTicks) && decide (o.result.length ≤ 65536) &&
      o.winners.all (fun i => decide (i < s.players.length)) &&
      decide (o.winners.Pairwise (· < ·)), .verification),
    (certificateMatches s p o, .verification) ]

/-- The Stock envelope has a 52-byte SCP1 commitment. Version and profile are checked
in the common statement guards. The profile's size cap covers the entire encoding. -/
def stockEnvelope (c : Crypto) (p : Proof) : Bool :=
  p.payload.length == 52 && p.payload.take 4 == [83, 67, 80, 49] &&
    decide (c.stockEnvelopeBytes p ≤ 1024)

/-- Consensus charges for the declared race length and checks the retained race image.
The public replay adapter remains separate from the consensus path. -/
def verifiedHistory (c : Crypto) (s : Session) (p : Proof) (o : Outcome) : Bool :=
  if s.profile = c.stockProfile then
    decide (o.tick + s.manifest.batchTicks ≤ u32Max ∧
      s.nextTick ≤ o.tick + s.manifest.batchTicks ∧ s.phase = .proof ∧ s.pending = none ∧
      stockEnvelope c p = true ∧ c.stockFromState s = some (p, o))
  else c.verifyHistory p s.manifest o (historyOf s)

def settleGuards (ctx : Ctx A) (route : SessionRoute) (f : State A) (l : Ledger)
    (s : Session) (p : Proof) (o : Outcome) : Guards :=
  [(route.accepts ctx s, .policy), (ctx.mayRelay s, .policy),
    (s.phase == .proof || s.phase == .commit || s.phase == .reveal, .policy)] ++
  statementGuards ctx s p o ++
  [(verifiedHistory ctx.crypto s p o, .verification)] ++
  itemAwardGuards ctx l f.nft s o.winners

def settleRecipients (s : Session) (o : Outcome) : List Nat :=
  if o.winners.isEmpty then List.range s.players.length else o.winners

def settledSession (ctx : Ctx A) (t : Session) (p : Proof) (o : Outcome) : Session :=
  { itemsAwarded ctx t o.winners with
    verification := some (receiptId ctx p)
    terminalAt := some ctx.height
    phase := .settled
    result := some o }

def withReleases (f : State A) (s : Session) (winners : List Nat) : State A :=
  { f with nft := f.nft.releaseAll (itemReleases s winners) }

/-- Shared implementation after decoding one of the two governed settlement wires. -/
def settle (ctx : Ctx A) (route : SessionRoute) (id : Nat) (p : Proof) (o : Outcome) :
    Prog (State A) Unit := do
  let s ← load id
  let w ← view
  checkAll (settleGuards ctx route w.fam w.ledger s p o)
  setFam (withReceipt ctx w.fam p)
  let t ← payout ctx s (settleRecipients s o) o.winners.isEmpty
  modifyFam fun f => withReleases f s o.winners
  save ctx (settledSession ctx t p o)

def Settled (ctx : Ctx A) (route : SessionRoute) (id : Nat) (p : Proof) (o : Outcome)
    (w w' : World (State A)) : Prop :=
  ∃ s t m, w.fam.sessions id = some s ∧ Passed (settleGuards ctx route w.fam w.ledger s p o) ∧
    PaidOut ctx s (settleRecipients s o) o.winners.isEmpty
      { w with fam := withReceipt ctx w.fam p } t m ∧
    Savable ctx (withReleases m.fam s o.winners) (settledSession ctx t p o) ∧
    w' = { m with
      fam := stored (withReleases m.fam s o.winners) (sealed ctx (settledSession ctx t p o)) }

theorem settle_ok {ctx : Ctx A} {route : SessionRoute} {id : Nat} {p : Proof} {o : Outcome}
    {w w' : World (State A)} {u : Unit} :
    (settle ctx route id p o).run w = .ok (u, w') ↔ Settled ctx route id p o w w' := by
  unfold settle Settled
  constructor
  · intro r0
    obtain ⟨s, _, a1, r1⟩ := bind_ok_iff.1 r0
    obtain ⟨hs, rfl⟩ := load_ok.1 a1
    obtain ⟨_, _, a2, r2⟩ := bind_ok_iff.1 r1
    obtain ⟨rfl, rfl⟩ := view_ok_iff.1 a2
    obtain ⟨_, _, a3, r3⟩ := bind_ok_iff.1 r2
    obtain ⟨hg, rfl⟩ := checkAll_ok.1 a3
    obtain ⟨_, _, a4, r4⟩ := bind_ok_iff.1 r3
    obtain rfl := setFam_ok_iff.1 a4
    obtain ⟨t, m, a5, r5⟩ := bind_ok_iff.1 r4
    obtain ⟨_, _, a6, r6⟩ := bind_ok_iff.1 r5
    obtain rfl := modifyFam_ok_iff.1 a6
    obtain ⟨hv, rfl⟩ := save_ok.1 r6
    exact ⟨s, t, m, hs, hg, payout_ok.1 a5, hv, rfl⟩
  · rintro ⟨s, t, m, hs, hg, hp, hv, rfl⟩
    exact bind_ok_iff.2 ⟨s, w, load_ok.2 ⟨hs, rfl⟩, bind_ok_iff.2 ⟨w, w, view_ok_iff.2 ⟨rfl, rfl⟩,
      bind_ok_iff.2 ⟨(), w, checkAll_ok.2 ⟨hg, rfl⟩, bind_ok_iff.2 ⟨(), _, setFam_ok_iff.2 rfl,
        bind_ok_iff.2 ⟨t, m, payout_ok.2 hp, bind_ok_iff.2 ⟨(), _, modifyFam_ok_iff.2 rfl,
          save_ok.2 ⟨hv, rfl⟩⟩⟩⟩⟩⟩⟩

theorem settle_within (ctx : Ctx A) (route : SessionRoute) (id : Nat) (p : Proof) (o : Outcome) :
    (settle ctx route id p o).Within custodyEffects := by
  unfold settle
  exact .bind (load_within id) fun _ => .bind .view fun _ => .bind (checkAll_within _) fun _ =>
    .bind (.setFam rfl _) fun _ => .bind (payout_within ..) fun _ => .bind (.modifyFam rfl _)
      fun _ => save_within rfl ctx _

/-- The session is live and the proof statement is bound to the selected history. -/
def BoundStatement (ctx : Ctx A) (s : Session) (p : Proof) (o : Outcome) : Prop :=
  (s.phase = .proof ∨ s.phase = .commit ∨ s.phase = .reveal) ∧
    p.statement.session = s.id ∧ p.statement.network = s.network ∧
    p.statement.dispute = s.disputeRoot ∧ p.statement.roster = s.rosterHash ∧
    p.statement.outcome = ctx.crypto.outcomeHash s.network o

theorem settle_authority {ctx : Ctx A} {route : SessionRoute} {id : Nat} {p : Proof} {o : Outcome}
    {w w' : World (State A)} (h : (settle ctx route id p o).run w = .ok ((), w')) :
    ∃ s, w.fam.sessions id = some s ∧ route.accepts ctx s = true ∧
      ctx.mayRelay s = true ∧ BoundStatement ctx s p o ∧ verifiedHistory ctx.crypto s p o = true := by
  obtain ⟨s, t, m, hs, hg, _⟩ := settle_ok.1 h
  simp only [settleGuards, statementGuards, List.cons_append, List.nil_append, passed_cons,
    Bool.and_eq_true, beq_iff_eq, Bool.or_eq_true, decide_eq_true_eq] at hg
  obtain ⟨hr, ha, hph, _, _, hst, _, hv, _⟩ := hg
  refine ⟨s, hs, hr, ha, ?_, hv⟩
  exact ⟨hph.elim (fun h => h.elim .inl fun h => .inr (.inl h)) fun h => .inr (.inr h),
    hst.1.1.1.1.1.1.1.1.2, hst.1.1.1.1.1.1.1.1.1.2, hst.1.1.1.1.1.2, hst.1.1.1.1.1.1.1.2,
    hst.1.1.1.1.2⟩

def settleGameSession (ctx : Ctx A) (id : Nat) (p : Proof) (o : Outcome) : Prog (State A) Unit :=
  settle ctx .game id p o

theorem settleGameSession_ok {ctx : Ctx A} {id : Nat} {p : Proof} {o : Outcome}
    {w w' : World (State A)} {u : Unit} :
    (settleGameSession ctx id p o).run w = .ok (u, w') ↔ Settled ctx .game id p o w w' :=
  settle_ok (route := .game)

theorem settleGameSession_within (ctx : Ctx A) (id : Nat) (p : Proof) (o : Outcome) :
    (settleGameSession ctx id p o).Within custodyEffects :=
  settle_within ctx .game id p o

theorem settleGameSession_conserves {ctx : Ctx A} {id : Nat} {p : Proof} {o : Outcome}
    {w w' : World (State A)} (h : (settleGameSession ctx id p o).run w = .ok ((), w')) :
    w'.ledger.supply = w.ledger.supply :=
  conserves (settleGameSession_within ctx id p o) h

/-- The installed instruction cannot authorize the Stock replay verifier. -/
theorem settleGameSession_authority {ctx : Ctx A} {id : Nat} {p : Proof} {o : Outcome}
    {w w' : World (State A)} (h : (settleGameSession ctx id p o).run w = .ok ((), w')) :
    ∃ s, w.fam.sessions id = some s ∧ s.profile ≠ ctx.crypto.stockProfile ∧
      BoundStatement ctx s p o ∧ ctx.crypto.verifyHistory p s.manifest o (historyOf s) = true := by
  obtain ⟨s, hs, hr, _, hb, hv⟩ := settle_authority (route := .game) h
  have hp : s.profile ≠ ctx.crypto.stockProfile := by simpa [SessionRoute.accepts] using hr
  exact ⟨s, hs, hp, hb, by simpa [verifiedHistory, hp] using hv⟩

/-- Changing the entry asset cannot change an installed settlement or its rejection. -/
theorem settle_entry_asset (ctx : Ctx A) (asset : Option AssetDefId) (id : Nat)
    (p : Proof) (o : Outcome) (w : World (State A)) :
    (settleGameSession { ctx with policy := { ctx.policy with asset := asset } } id p o).run w =
      (settleGameSession ctx id p o).run w := by
  with_unfolding_all rfl

isi "iroha.instruction.v1::game::SettleGameSessionV1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/game.rs::impl Execute for SettleGameSessionV1",
    "crates/iroha_core/src/smartcontracts/isi/game.rs::fn settle_session",
    "crates/iroha_core_privacy/src/execution_proofs/registry.rs::pub fn verify_game_proof_for_history_v1",
    "crates/iroha_core/src/smartcontracts/isi/game.rs::fn validate_statement",
    "crates/iroha_core/src/smartcontracts/isi/game.rs::fn check_authority",
    "crates/iroha_data_model/src/game.rs::pub fn validate_for_manifest",
    "crates/iroha_data_model/src/game.rs::fn validate_for_algorithm",
    "crates/iroha_data_model/src/game.rs::pub fn gameplay_algorithm",
    "crates/iroha_data_model/src/game.rs::pub fn game_custody_account_v1",
    "crates/iroha_data_model/src/game.rs::pub fn replay_game_dispute_root_v1",
    "crates/iroha_data_model/src/game.rs::fn dispute_root(",
    "crates/iroha_data_model/src/game.rs::pub fn from_replay_session",
    "crates/iroha_data_model/src/game.rs::fn from_admission_parts",
    "crates/iroha_data_model/src/game.rs::pub fn game_winner_amounts_v1",
    "crates/iroha_core/src/smartcontracts/isi/game.rs::fn payout(",
    "crates/iroha_core/src/smartcontracts/isi/game.rs::fn winner_amounts",
    "crates/iroha_core/src/smartcontracts/isi/game_items.rs::pub(super) fn prepare_item_payouts",
    "crates/iroha_core/src/smartcontracts/isi/nft_custody.rs::pub(in crate::smartcontracts::isi) fn prepare_nft_releases_v1"]
  model := settleGameSession
  characterization := [settleGameSession_ok]
  effects := [settleGameSession_within]
  authority := [settleGameSession_authority, settle_entry_asset]
  conservation := [settleGameSession_conserves]

def settleStockSession (ctx : Ctx A) (id : Nat) (p : Proof) (o : Outcome) : Prog (State A) Unit :=
  settle ctx .stock id p o

theorem settleStockSession_ok {ctx : Ctx A} {id : Nat} {p : Proof} {o : Outcome}
    {w w' : World (State A)} {u : Unit} :
    (settleStockSession ctx id p o).run w = .ok (u, w') ↔ Settled ctx .stock id p o w w' :=
  settle_ok (route := .stock)

theorem settleStockSession_within (ctx : Ctx A) (id : Nat) (p : Proof) (o : Outcome) :
    (settleStockSession ctx id p o).Within custodyEffects :=
  settle_within ctx .stock id p o

theorem settleStockSession_conserves {ctx : Ctx A} {id : Nat} {p : Proof} {o : Outcome}
    {w w' : World (State A)} (h : (settleStockSession ctx id p o).run w = .ok ((), w')) :
    w'.ledger.supply = w.ledger.supply :=
  conserves (settleStockSession_within ctx id p o) h

/-- Only selected Stock sessions awaiting proof qualify for protective completion. The relayer
must use ML-DSA-65 and the declared result and proof must match the retained state exactly. -/
theorem settleStockSession_authority {ctx : Ctx A} {id : Nat} {p : Proof} {o : Outcome}
    {w w' : World (State A)} (h : (settleStockSession ctx id p o).run w = .ok ((), w')) :
    ∃ s, w.fam.sessions id = some s ∧ ctx.policy.stock ≠ .dormant ∧
      s.profile = ctx.crypto.stockProfile ∧ ctx.crypto.stockWallet ctx.relayer = true ∧
      BoundStatement ctx s p o ∧ o.tick + s.manifest.batchTicks ≤ u32Max ∧
      s.nextTick ≤ o.tick + s.manifest.batchTicks ∧ s.phase = .proof ∧ s.pending = none ∧
      stockEnvelope ctx.crypto p = true ∧ ctx.crypto.stockFromState s = some (p, o) := by
  obtain ⟨s, hs, hr, ha, hb, hv⟩ := settle_authority (route := .stock) h
  have hp : ctx.policy.stock ≠ .dormant ∧ s.profile = ctx.crypto.stockProfile := by
    simpa [SessionRoute.accepts, Bool.and_eq_true, bne_iff_ne] using hr
  simp [Ctx.mayRelay, Crypto.authority, hp.2] at ha
  exact ⟨s, hs, hp.1, hp.2, ha.2, hb, by
    simpa only [verifiedHistory, if_pos hp.2, decide_eq_true_eq] using hv⟩

/-- Settlement requires the proof phase and checked coverage of the last forced batch. -/
theorem settleStockSession_covered {ctx : Ctx A} {id : Nat} {p : Proof} {o : Outcome}
    {w w' : World (State A)} (h : (settleStockSession ctx id p o).run w = .ok ((), w')) :
    ∃ s, w.fam.sessions id = some s ∧ s.phase = .proof ∧
      s.nextTick ≤ o.tick + s.manifest.batchTicks ∧ o.tick + s.manifest.batchTicks ≤ u32Max := by
  obtain ⟨s, hs, _, _, _, _, bound, covered, phase, _⟩ := settleStockSession_authority h
  exact ⟨s, hs, phase, covered, bound⟩

/-- Agreement on a given session is a separate conformance obligation for the race engine.
Under that hypothesis, an independent replay produces the same proof and result. -/
theorem settleStockSession_replay {ctx : Ctx A} {id : Nat} {p : Proof} {o : Outcome}
    {w w' : World (State A)} {s : Session}
    (h : (settleStockSession ctx id p o).run w = .ok ((), w'))
    (hs : w.fam.sessions id = some s)
    (agreement : ctx.crypto.stockFromReplay s = ctx.crypto.stockFromState s) :
    ctx.crypto.stockFromReplay s = some (p, o) := by
  obtain ⟨t, ht, _, _, _, _, _, _, _, _, _, he⟩ := settleStockSession_authority h
  have same := Option.some.inj (ht.symm.trans hs)
  subst t
  exact agreement.trans he

/-- Changing the entry asset cannot change the settlement of an admitted Stock session. -/
theorem settleStockSession_entry_asset (ctx : Ctx A) (asset : Option AssetDefId) (id : Nat)
    (p : Proof) (o : Outcome) (w : World (State A)) :
    (settleStockSession { ctx with policy := { ctx.policy with asset := asset } } id p o).run w =
      (settleStockSession ctx id p o).run w := by
  with_unfolding_all rfl

/-- Closing Stock admission preserves both accepted and refused settlement outcomes. -/
theorem settle_through_restriction (ctx : Ctx A) (id : Nat) (p : Proof) (o : Outcome)
    (w : World (State A)) :
    (settleStockSession { ctx with policy := ⟨ctx.policy.asset, .restricted⟩ } id p o).run w =
      (settleStockSession { ctx with policy := ⟨ctx.policy.asset, .admitting⟩ } id p o).run w := by
  with_unfolding_all rfl

isi "iroha.instruction.v1::game::SettleStockSessionV1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/game.rs::impl Execute for SettleStockSessionV1",
    "crates/iroha_core/src/runtime/obligations.rs::pub fn step(",
    "crates/iroha_core/src/runtime/obligations.rs::fn stock_race_step(",
    "crates/iroha_core/src/smartcontracts/isi/game.rs::fn settle_session",
    "crates/iroha_core/src/smartcontracts/isi/game.rs::pub(super) fn get(st",
    "crates/iroha_core/src/smartcontracts/isi/game.rs::fn replay_selected",
    "crates/iroha_core/src/runtime/stock_replay.rs::pub fn selected(",
    "crates/iroha_data_model/src/game/stock.rs::pub fn stock_source_commitment_v1",
    "crates/iroha_core_privacy/src/execution_proofs/stock.rs::pub fn settle_stock_v1",
    "crates/iroha_core_privacy/src/execution_proofs/stock.rs::pub(super) fn profile(",
    "crates/iroha_core_privacy/src/execution_proofs/stock.rs::fn validate_envelope(",
    "crates/iroha_core_privacy/src/execution_proofs/stock.rs::fn retained_state(",
    "crates/iroha_core_privacy/src/execution_proofs/stock.rs::fn retained_transcript(",
    "crates/iroha_core_privacy/src/execution_proofs/stock.rs::fn retained_history(",
    "crates/iroha_core_privacy/src/execution_proofs/stock.rs::fn terminal(",
    "crates/iroha_core_privacy/src/execution_proofs/stock.rs::fn outcome(",
    "crates/iroha_core_privacy/src/execution_proofs/stock.rs::fn statement(",
    "crates/iroha_core_privacy/src/execution_proofs/stock.rs::pub fn derive_stock_settlement_v1",
    "crates/iroha_core_privacy/src/execution_proofs/stock.rs::pub fn verify_stock_settlement_v1",
    "crates/iroha_core/src/smartcontracts/isi/game.rs::fn validate_statement",
    "crates/iroha_core/src/smartcontracts/isi/game.rs::fn check_authority",
    "crates/iroha_data_model/src/game.rs::pub fn validate_for_manifest",
    "crates/iroha_data_model/src/game.rs::fn validate_for_algorithm",
    "crates/iroha_data_model/src/game.rs::pub fn gameplay_algorithm",
    "crates/iroha_data_model/src/game.rs::pub fn game_custody_account_v1",
    "crates/iroha_data_model/src/game.rs::pub fn replay_game_dispute_root_v1",
    "crates/iroha_data_model/src/game.rs::fn dispute_root(",
    "crates/iroha_data_model/src/game.rs::pub fn from_replay_session",
    "crates/iroha_data_model/src/game.rs::fn from_admission_parts",
    "crates/iroha_data_model/src/game.rs::pub fn game_winner_amounts_v1",
    "crates/iroha_core/src/smartcontracts/isi/game.rs::fn payout(",
    "crates/iroha_core/src/smartcontracts/isi/game.rs::fn winner_amounts",
    "crates/iroha_core/src/smartcontracts/isi/game_items.rs::pub(super) fn prepare_item_payouts",
    "crates/iroha_core/src/smartcontracts/isi/nft_custody.rs::pub(in crate::smartcontracts::isi) fn prepare_nft_releases_v1"]
  model := settleStockSession
  characterization := [settleStockSession_ok]
  effects := [settleStockSession_within]
  authority := [settleStockSession_authority, settleStockSession_entry_asset, settle_through_restriction]
  conservation := [settleStockSession_conserves]
  invariant := [settleStockSession_covered]

/-! ## Lobby expiry -/

def expireGuards (ctx : Ctx A) (f : State A) (l : Ledger) (s : Session) : Guards :=
  [(s.phase == .lobby && decide (s.deadline.height < ctx.height) &&
    decide (s.players.length < s.manifest.minPlayers), .policy), (ctx.mayRelay s, .policy)] ++
  itemAwardGuards ctx l f.nft s []

def cancelledSession (ctx : Ctx A) (t : Session) : Session :=
  { itemsAwarded ctx t [] with
    phase := .cancelled
    terminalAt := some ctx.height
    rosterHash := ctx.crypto.rosterHash t.network t.id (itemsAwarded ctx t []).admission }

/-- The refund of an unstartable lobby. -/
def refund (ctx : Ctx A) (s : Session) : P A Session :=
  if s.players.isEmpty then pure s else payout ctx s (List.range s.players.length) true

def Refunded (ctx : Ctx A) (s : Session) (w : World (State A)) (t : Session)
    (m : World (State A)) : Prop :=
  (s.players = [] ∧ t = s ∧ m = w) ∨
  (s.players ≠ [] ∧ PaidOut ctx s (List.range s.players.length) true w t m)

theorem refund_ok {ctx : Ctx A} {s t : Session} {w m : World (State A)} :
    (refund ctx s).run w = .ok (t, m) ↔ Refunded ctx s w t m := by
  unfold refund Refunded
  by_cases h : s.players = []
  · rw [if_pos (by simp [h]), pure_ok_iff]
    constructor
    · rintro ⟨rfl, rfl⟩; exact .inl ⟨h, rfl, rfl⟩
    · rintro (⟨_, rfl, rfl⟩ | ⟨h0, _⟩)
      · exact ⟨rfl, rfl⟩
      · exact absurd h h0
  · rw [if_neg (by simp [h]), payout_ok]
    constructor
    · exact fun hp => .inr ⟨h, hp⟩
    · rintro (⟨h0, _⟩ | ⟨_, hp⟩)
      · exact absurd h0 h
      · exact hp

theorem refund_within (ctx : Ctx A) (s : Session) : (refund ctx s).Within custodyEffects := by
  unfold refund
  split
  · exact .pure _
  · exact payout_within ..

def expire (ctx : Ctx A) (id : Nat) : Prog (State A) Unit := do
  let s ← load id
  let w ← view
  checkAll (expireGuards ctx w.fam w.ledger s)
  let t ← refund ctx s
  modifyFam fun f => withReleases f s []
  require (ctx.crypto.admitted (cancelledSession ctx t)) .policy
  save ctx (cancelledSession ctx t)

theorem expire_ok {ctx : Ctx A} {id : Nat} {w w' : World (State A)} {u : Unit} :
    (expire ctx id).run w = .ok (u, w') ↔
      ∃ s t m, w.fam.sessions id = some s ∧ Passed (expireGuards ctx w.fam w.ledger s) ∧
        Refunded ctx s w t m ∧ ctx.crypto.admitted (cancelledSession ctx t) = true ∧
        Savable ctx (withReleases m.fam s []) (cancelledSession ctx t) ∧
        w' = { m with
          fam := stored (withReleases m.fam s []) (sealed ctx (cancelledSession ctx t)) } := by
  unfold expire
  constructor
  · intro r0
    obtain ⟨s, _, a1, r1⟩ := bind_ok_iff.1 r0
    obtain ⟨hs, rfl⟩ := load_ok.1 a1
    obtain ⟨_, _, a2, r2⟩ := bind_ok_iff.1 r1
    obtain ⟨rfl, rfl⟩ := view_ok_iff.1 a2
    obtain ⟨_, _, a3, r3⟩ := bind_ok_iff.1 r2
    obtain ⟨hg, rfl⟩ := checkAll_ok.1 a3
    obtain ⟨t, m, a4, r4⟩ := bind_ok_iff.1 r3
    obtain ⟨_, _, a5, r5⟩ := bind_ok_iff.1 r4
    obtain rfl := modifyFam_ok_iff.1 a5
    obtain ⟨_, _, a6, r6⟩ := bind_ok_iff.1 r5
    obtain ⟨hv, rfl⟩ := require_ok_iff.1 a6
    obtain ⟨hs', rfl⟩ := save_ok.1 r6
    exact ⟨s, t, m, hs, hg, refund_ok.1 a4, hv, hs', rfl⟩
  · rintro ⟨s, t, m, hs, hg, hp, hv, hs', rfl⟩
    exact bind_ok_iff.2 ⟨s, w, load_ok.2 ⟨hs, rfl⟩, bind_ok_iff.2 ⟨w, w, view_ok_iff.2 ⟨rfl, rfl⟩,
      bind_ok_iff.2 ⟨(), w, checkAll_ok.2 ⟨hg, rfl⟩, bind_ok_iff.2 ⟨t, m, refund_ok.2 hp,
        bind_ok_iff.2 ⟨(), _, modifyFam_ok_iff.2 rfl, bind_ok_iff.2 ⟨(), _,
          require_ok_iff.2 ⟨hv, rfl⟩, save_ok.2 ⟨hs', rfl⟩⟩⟩⟩⟩⟩⟩

theorem expire_within (ctx : Ctx A) (id : Nat) : (expire ctx id).Within custodyEffects := by
  unfold expire
  exact .bind (load_within id) fun _ => .bind .view fun _ => .bind (checkAll_within _) fun _ =>
    .bind (refund_within ..) fun _ => .bind (.modifyFam rfl _) fun _ =>
      .bind (.require _ _) fun _ => save_within rfl ctx _

theorem expire_conserves {ctx : Ctx A} {id : Nat} {w w' : World (State A)}
    (h : (expire ctx id).run w = .ok ((), w')) : w'.ledger.supply = w.ledger.supply :=
  conserves (expire_within ctx id) h

/-- Only a lobby that can no longer start is refunded. -/
theorem expire_unstartable {ctx : Ctx A} {id : Nat} {w w' : World (State A)}
    (h : (expire ctx id).run w = .ok ((), w')) :
    ∃ s, w.fam.sessions id = some s ∧ s.phase = .lobby ∧ s.deadline.height < ctx.height ∧
      s.players.length < s.manifest.minPlayers := by
  obtain ⟨s, t, m, hs, hg, _⟩ := expire_ok.1 h
  simp only [expireGuards, List.cons_append, List.nil_append, passed_cons, Bool.and_eq_true,
    beq_iff_eq, decide_eq_true_eq] at hg
  exact ⟨s, hs, hg.1.1.1, hg.1.1.2, hg.1.2⟩

theorem expire_permissionless (ctx : Ctx A) (id : Nat) (w m : World (State A)) {s t : Session}
    (hs : w.fam.sessions id = some s) (hg : Passed (expireGuards ctx w.fam w.ledger s))
    (hr : Refunded ctx s w t m)
    (ha : ctx.crypto.admitted (cancelledSession ctx t) = true)
    (hv : Savable ctx (withReleases m.fam s []) (cancelledSession ctx t)) :
    ∃ w', (expire ctx id).run w = .ok ((), w') :=
  ⟨_, expire_ok.2 ⟨s, t, m, hs, hg, hr, ha, hv, rfl⟩⟩

/-- Refunds use the recorded stake asset even if the entry policy has changed. -/
theorem expire_entry_asset (ctx : Ctx A) (asset : Option AssetDefId) (id : Nat)
    (w : World (State A)) :
    (expire { ctx with policy := { ctx.policy with asset := asset } } id).run w =
      (expire ctx id).run w := by
  with_unfolding_all rfl

/-- Restricting new Stock entries leaves lobby refunds available under their original terms. -/
theorem expire_through_restriction (ctx : Ctx A) (id : Nat) (w : World (State A)) :
    (expire { ctx with policy := ⟨ctx.policy.asset, .restricted⟩ } id).run w =
      (expire { ctx with policy := ⟨ctx.policy.asset, .admitting⟩ } id).run w := by
  with_unfolding_all rfl

isi "iroha.instruction.v1::game::ExpireGameSessionV1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/game.rs::impl Execute for ExpireGameSessionV1",
    "crates/iroha_core/src/smartcontracts/isi/game.rs::fn refund_amounts"]
  model := expire
  characterization := [expire_ok]
  effects := [expire_within]
  authority := [expire_permissionless, expire_entry_asset, expire_through_restriction]
  conservation := [expire_conserves]
  invariant := [expire_unstartable]

end Iroha.Isi.Game
