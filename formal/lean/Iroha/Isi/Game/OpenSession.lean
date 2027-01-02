import Iroha.Isi.Game.Open

/-! `OpenGameSessionV1`: bounded rules, an unused identifier, an empty derived custody account and
proved payout capacity before any entry fee can be accepted. -/

namespace Iroha.Isi.Game
variable {A : Type}

structure OpenArgs where
  id : Nat
  manifest : Manifest
  asset : AssetDefId
  stake : Nat
  deadline : Nat
  deriving DecidableEq

/-- The first compound rejection. -/
def rulesOk (ctx : Ctx A) (a : OpenArgs) : Bool :=
  let m := a.manifest
  m.version == 1 && decide (1 ≤ m.maxPlayers ∧ m.maxPlayers ≤ maxPlayers) &&
  m.minPlayers != 0 && decide (m.minPlayers ≤ m.maxPlayers) &&
  m.batchTicks != 0 && decide (m.batchTicks ≤ 256) &&
  m.maxTicks != 0 && decide (m.maxTicks ≤ 1000000) && m.maxTicks % m.batchTicks == 0 &&
  decide (m.maxTicks / m.batchTicks ≤ 4096) &&
  decide (m.maxTicks / m.batchTicks * m.maxPlayers * m.maxInput ≤ 4194304) &&
  m.maxInput != 0 && decide (m.maxInput ≤ 4096) && decide (m.maxData ≤ 4096) &&
  decide (m.parameters.length ≤ 65536) && !(m.payout == .noPayout && a.stake != 0) &&
  decide (ctx.height < a.deadline) &&
  (ctx.deadline 300).any (fun d => decide (a.deadline ≤ d.height))

/-- The frozen payout scale, when the stake is admissible. -/
def openScale (f : State A) (l : Ledger) (a : OpenArgs) : Option Nat :=
  if a.stake = 0 then some 0
  else match l.spec a.asset with
    | none => none
    | some spec =>
      let scale := spec.scale.getD maxScale
      if f.globalScoped a.asset = true ∧ spec.admits a.stake = true ∧
          payoutCapacity a.stake a.manifest.maxPlayers scale = true then some scale else none

def openCustody (ctx : Ctx A) (a : OpenArgs) : AccountId :=
  ctx.crypto.custody ctx.network a.id a.asset

/-- Only entry checks the fee asset. Existing claims and refunds retain their original asset. -/
def stockAssetOk (ctx : Ctx A) (m : Manifest) (asset : AssetDefId) (stake : Nat) : Bool :=
  stake == 0 || m.profile != ctx.crypto.stockProfile ||
    (m.payout == .equalWinnersOrRefund && ctx.policy.asset == some asset)

def openGuards (ctx : Ctx A) (f : State A) (l : Ledger) (who : AccountId) (a : OpenArgs) : Guards :=
  [ (rulesOk ctx a, .policy),
    ((f.sessions a.id).isNone, .alreadyExists),
    (ctx.crypto.authority a.manifest.profile who && ctx.crypto.accessOk a.manifest, .malformed),
    (l.account who, .notFound),
    (ctx.crypto.validManifest a.manifest, .policy),
    (stockAssetOk ctx a.manifest a.asset a.stake, .policy),
    ((openScale f l a).isSome, .policy),
    (a.manifest.profile != ctx.crypto.stockProfile || ctx.policy.stock == .admitting, .policy),
    (f.poolReserve (openCustody ctx a) == some false, .policy) ]

/-- `assets_in_account_iter(custody)` is empty. -/
def CustodyEmpty (l : Ledger) (c : AccountId) : Prop := ∀ k : AssetKey, k.account = c → l.bal k = none

def newSession (ctx : Ctx A) (scale : Nat) (a : OpenArgs) : Session where
  id := a.id
  network := ctx.network
  manifest := a.manifest
  profile := a.manifest.profile
  manifestHash := ctx.crypto.manifestHash ctx.network a.manifest
  asset := a.asset
  stake := a.stake
  payoutScale := scale
  custody := openCustody ctx a
  liability := 0
  claims := []
  items := []
  resources := []
  players := []
  rosterHash := ctx.crypto.emptyHash
  phase := .lobby
  revision := 0
  epoch := 0
  deadline := ⟨a.deadline, 0⟩
  checkpoint := none
  simulation := []
  pending := none
  nextTick := 0
  commitments := []
  reveals := []
  anchors := []
  batches := []
  disputeRoot := ctx.crypto.emptyHash
  verification := none
  terminalAt := none
  result := none

open Classical in
noncomputable def openSession (ctx : Ctx A) (who : AccountId) (a : OpenArgs) :
    Prog (State A) Unit := do
  let w ← view
  checkAll (openGuards ctx w.fam w.ledger who a)
  let scale ← expect (openScale w.fam w.ledger a) .policy
  require (decide (CustodyEmpty w.ledger (openCustody ctx a))) .policy
  registerProfile ctx a.manifest.profile
  ledgers (if w.ledger.account (openCustody ctx a) then [] else
    [.account (openCustody ctx a) true])
  save ctx (newSession ctx scale a)

/-- The custody account after the handler's conditional creation. -/
def withCustody (l : Ledger) (c : AccountId) : Ledger :=
  if l.account c then l else { l with account := fun x => if x = c then true else l.account x }

theorem withCustody_bal (l : Ledger) (c : AccountId) :
    (withCustody l c).bal = l.bal ∧ (withCustody l c).supply = l.supply ∧
    (withCustody l c).spec = l.spec ∧ (withCustody l c).account c = true ∧
    ∀ x, l.account x = true → (withCustody l c).account x = true := by
  unfold withCustody
  split
  · simp [*]
  · refine ⟨rfl, rfl, rfl, by simp, fun x h => by simp [h]⟩

theorem replay_custody (l : Ledger) (c : AccountId) :
    replay (if l.account c then [] else [.account c true]) l = .ok (withCustody l c) := by
  unfold withCustody
  split <;> simp [replay, LedgerEvent.apply]

theorem openSession_ok {ctx : Ctx A} {who : AccountId} {a : OpenArgs} {w w' : World (State A)}
    {u : Unit} :
    (openSession ctx who a).run w = .ok (u, w') ↔
      Passed (openGuards ctx w.fam w.ledger who a) ∧
      ∃ scale, openScale w.fam w.ledger a = some scale ∧
        CustodyEmpty w.ledger (openCustody ctx a) ∧
        profileOk ctx w.fam a.manifest.profile = true ∧
        Savable ctx (withProfile ctx w.fam a.manifest.profile) (newSession ctx scale a) ∧
        w' = ⟨withCustody w.ledger (openCustody ctx a), w.authz,
          stored (withProfile ctx w.fam a.manifest.profile)
            (sealed ctx (newSession ctx scale a))⟩ := by
  isi_ok [openSession, checkAll_ok, registerProfile_ok, ledgers_ok, save_ok, replay_custody,
    Except.ok.injEq]

theorem custodyCreation_allowed (b : Bool) (c : AccountId) :
    ∀ e ∈ (if b then [] else [.account c true] : List LedgerEvent),
      Effects.allows { fam := true, registers := true } e = true := by
  cases b <;> simp [Effects.allows]

theorem openSession_within (ctx : Ctx A) (who : AccountId) (a : OpenArgs) :
    (openSession ctx who a).Within { fam := true, registers := true } := by
  unfold openSession
  effects [checkAll_within, registerProfile_within rfl ctx _, save_within rfl ctx _,
    ledgers_within (custodyCreation_allowed _ _)]

/-- Opening moves no value: balances and totals are untouched. -/
theorem openSession_value {ctx : Ctx A} {who : AccountId} {a : OpenArgs} {w w' : World (State A)}
    (h : (openSession ctx who a).run w = .ok ((), w')) :
    w'.ledger.bal = w.ledger.bal ∧ w'.ledger.supply = w.ledger.supply :=
  (openSession_within ctx who a).ledger_eq rfl rfl rfl rfl h

/-- A session identifier is used once. -/
theorem openSession_once {ctx : Ctx A} {who : AccountId} {a : OpenArgs} {w w' : World (State A)}
    (h : (openSession ctx who a).run w = .ok ((), w')) (who' : AccountId) (b : OpenArgs)
    (hb : b.id = a.id) (w₂ : World (State A)) :
    (openSession ctx who' b).run w' ≠ .ok ((), w₂) := by
  intro h₂
  obtain ⟨_, scale, _, _, _, _, rfl⟩ := openSession_ok.1 h
  obtain ⟨hg, _⟩ := openSession_ok.1 h₂
  simp [openGuards, passed_cons, hb, stored, newSession, sealed] at hg

/-- A registered account may open a session; no permission is consulted. -/
theorem openSession_authority {ctx : Ctx A} {who : AccountId} {a : OpenArgs}
    {w w' : World (State A)} (h : (openSession ctx who a).run w = .ok ((), w')) :
    w.ledger.account who = true ∧ rulesOk ctx a = true ∧
      (a.stake ≠ 0 → ∃ scale, payoutCapacity a.stake a.manifest.maxPlayers scale = true) := by
  obtain ⟨hg, scale, hs, _⟩ := openSession_ok.1 h
  simp only [openGuards, passed_cons] at hg
  refine ⟨hg.2.2.2.1, hg.1, fun hne => ?_⟩
  unfold openScale at hs
  rw [if_neg hne] at hs
  split at hs
  · cases hs
  · rename_i spec _
    dsimp only at hs
    split at hs
    · exact ⟨_, by rename_i hc; exact hc.2.2⟩
    · cases hs

/-- A successful paid Stock open pins the original root asset and payout rule. -/
theorem openSession_stock {ctx : Ctx A} {who : AccountId} {a : OpenArgs}
    {w w' : World (State A)} (h : (openSession ctx who a).run w = .ok ((), w'))
    (hp : a.manifest.profile = ctx.crypto.stockProfile) (hn : a.stake ≠ 0) :
    a.manifest.payout = .equalWinnersOrRefund ∧ ctx.policy.asset = some a.asset := by
  obtain ⟨hg, _⟩ := openSession_ok.1 h
  simp only [openGuards, passed_cons] at hg
  simpa [stockAssetOk, hp, hn] using hg.2.2.2.2.2.1

/-- Stock admission must be open even for an unstaked session. -/
theorem openSession_stock_admission {ctx : Ctx A} {who : AccountId} {a : OpenArgs}
    {w w' : World (State A)} (h : (openSession ctx who a).run w = .ok ((), w'))
    (hp : a.manifest.profile = ctx.crypto.stockProfile) :
    ctx.policy.stock = .admitting := by
  obtain ⟨hg, _⟩ := openSession_ok.1 h
  simp only [openGuards, passed_cons] at hg
  simpa [hp] using hg.2.2.2.2.2.2.2.1

/-- The custody of a new session is never the reserve of a private pool, which could not pay out. -/
theorem openSession_reserve {ctx : Ctx A} {who : AccountId} {a : OpenArgs}
    {w w' : World (State A)} (h : (openSession ctx who a).run w = .ok ((), w')) :
    w.fam.poolReserve (openCustody ctx a) = some false := by
  obtain ⟨hg, _⟩ := openSession_ok.1 h
  simp only [openGuards, passed_cons] at hg
  simpa using hg.2.2.2.2.2.2.2.2.1

isi "iroha.instruction.v1::game::OpenGameSessionV1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/game.rs::impl Execute for OpenGameSessionV1",
    "crates/iroha_core/src/smartcontracts/isi/game.rs::fn stock_admission_open",
    "crates/iroha_core/src/smartcontracts/isi/game.rs::fn check_stock_asset",
    "crates/iroha_core/src/smartcontracts/isi/game.rs::fn validate_payout_capacity",
    "crates/iroha_data_model/src/game.rs::macro_rules! game_session_records",
    "crates/iroha_data_model/src/game.rs::game_session_records! {",
    "crates/iroha_data_model/src/game.rs::impl TryFrom<SignedStockCheckpointV1> for SignedGameCheckpointV1",
    "crates/iroha_core/src/smartcontracts/isi/game.rs::fn save(st",
    "crates/iroha_core/src/smartcontracts/isi/game.rs::fn update_session_indexes",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::pub(crate) fn backs_privacy_pool("]
  model := openSession
  characterization := [openSession_ok]
  effects := [openSession_within]
  authority := [openSession_authority, openSession_stock, openSession_stock_admission]
  conservation := [openSession_value]
  invariant := [openSession_once, openSession_reserve]

end Iroha.Isi.Game
