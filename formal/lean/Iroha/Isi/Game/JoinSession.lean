import Iroha.Isi.Game.Join

/-! The complete `JoinGameSessionV1` handler and `StakeGameItemV1`. -/

namespace Iroha.Isi.Game
variable {A : Type}

def joinSession (ctx : Ctx A) (who : AccountId) (a : JoinArgs) : Prog (State A) Unit := do
  let s ← load a.id
  let w ← view
  checkAll (joinGuards ctx w.fam w.ledger s who a)
  fund ctx s who
  reserveNfts (joinRecords ctx s who a)
  save ctx (joined ctx s who a)

/-- The world after funding and equipment reservation. -/
def equipped (ctx : Ctx A) (s : Session) (who : AccountId) (a : JoinArgs) (m : World (State A)) :
    World (State A) :=
  let rs := joinRecords ctx s who a
  ⟨withAccounts m.ledger rs, m.authz, { m.fam with nft := m.fam.nft.reserveAll rs }⟩

theorem joinSession_ok {ctx : Ctx A} {who : AccountId} {a : JoinArgs} {w w' : World (State A)}
    {u : Unit} :
    (joinSession ctx who a).run w = .ok (u, w') ↔
      ∃ s m, w.fam.sessions a.id = some s ∧ Passed (joinGuards ctx w.fam w.ledger s who a) ∧
        Funded ctx s who w m ∧ Savable ctx (equipped ctx s who a m).fam (joined ctx s who a) ∧
        w' = { equipped ctx s who a m with
          fam := stored (equipped ctx s who a m).fam (sealed ctx (joined ctx s who a)) } := by
  unfold joinSession
  simp only [bind_ok_iff, load_ok, view_ok_iff, checkAll_ok, fund_ok, reserveNfts_ok, save_ok]
  constructor
  · rintro ⟨s, _, ⟨hs, rfl⟩, _, _, ⟨rfl, rfl⟩, _, _, ⟨hg, rfl⟩, _, m, hf, _, _, rfl, hv, rfl⟩
    exact ⟨s, m, hs, hg, hf, hv, rfl⟩
  · rintro ⟨s, m, hs, hg, hf, hv, rfl⟩
    exact ⟨s, w, ⟨hs, rfl⟩, w, w, ⟨rfl, rfl⟩, (), w, ⟨hg, rfl⟩, (), m, hf, (), _, rfl, hv, rfl⟩

theorem joinSession_within (ctx : Ctx A) (who : AccountId) (a : JoinArgs) :
    (joinSession ctx who a).Within custodyEffects := by
  unfold joinSession
  effects [load_within a.id, checkAll_within, fund_within ctx _ who, reserveNfts_within _,
    save_within rfl ctx _]

theorem joinSession_conserves {ctx : Ctx A} {who : AccountId} {a : JoinArgs} {w w' : World (State A)}
    (h : (joinSession ctx who a).run w = .ok ((), w')) : w'.ledger.supply = w.ledger.supply :=
  conserves (joinSession_within ctx who a) h

/-- The joining wallet signed exactly the retained terms, has not joined before, is not the custody
account and used a fresh key. Paid entries require either full Stock replay
admission or a separately qualified compiled proof profile. -/
theorem joinSession_authority {ctx : Ctx A} {who : AccountId} {a : JoinArgs} {w w' : World (State A)}
    (h : (joinSession ctx who a).run w = .ok ((), w')) :
    ∃ s, w.fam.sessions a.id = some s ∧ w.ledger.account who = true ∧
      a.manifestHash = s.manifestHash ∧ a.asset = s.asset ∧ a.stake = s.stake ∧
      s.phase = .lobby ∧ ctx.height ≤ s.deadline.height ∧ who ≠ s.custody ∧
      (∀ p ∈ s.players, p.account ≠ who ∧ p.key ≠ a.key) ∧
      (s.stake ≠ 0 →
        (s.profile = ctx.crypto.stockProfile ∧ stockEntry ctx s who a = true) ∨
        (s.profile ≠ ctx.crypto.stockProfile ∧
          ∃ p, ctx.crypto.compiled s.profile = some p ∧ p.qualified = true)) := by
  obtain ⟨s, m, hs, hg, _⟩ := joinSession_ok.1 h
  refine ⟨s, hs, ?_⟩
  simp only [joinGuards, List.cons_append, passed_cons, Bool.and_eq_true, beq_iff_eq, bne_iff_ne,
    decide_eq_true_eq, Bool.not_eq_true', Bool.or_eq_true, Option.any_eq_true] at hg
  obtain ⟨⟨⟨h1, h2⟩, h3⟩, _, _, hq, hph, hc, hd, _, _, _, hp, ha, _⟩ := hg
  refine ⟨ha, h1, h2, h3, hph, hd, hc, ?_, ?_⟩
  · intro p hp'
    have := List.any_eq_false.1 hp p hp'
    simpa [not_or] using this
  · intro hne
    unfold joinFunding at hq
    split at hq
    · exact Or.inl ⟨by assumption, hq⟩
    · rename_i hother
      exact Or.inr ⟨hother, by simpa [hne, Option.any_eq_true] using hq⟩

/-- The seat limit of the manifest. -/
theorem joinSession_bounded {ctx : Ctx A} {who : AccountId} {a : JoinArgs} {w w' : World (State A)}
    (h : (joinSession ctx who a).run w = .ok ((), w')) :
    ∃ s, w.fam.sessions a.id = some s ∧ s.players.length < s.manifest.maxPlayers := by
  obtain ⟨s, m, hs, hg, _⟩ := joinSession_ok.1 h
  refine ⟨s, hs, ?_⟩
  simp only [joinGuards, List.cons_append, passed_cons, decide_eq_true_eq] at hg
  exact hg.2.2.2.2.2.2.2.1

/-- On paid Stock entry the original policy selects the signed stake asset.
    All preceding stakes are accounted for and the prospective roster is admissible. -/
theorem joinSession_stock {ctx : Ctx A} {who : AccountId} {a : JoinArgs}
    {w w' : World (State A)} {s : Session}
    (h : (joinSession ctx who a).run w = .ok ((), w'))
    (hs : w.fam.sessions a.id = some s) (hp : s.profile = ctx.crypto.stockProfile)
    (hn : s.stake ≠ 0) :
    ctx.policy.asset = some a.asset ∧ s.manifest.payout = .equalWinnersOrRefund ∧
      s.liability = s.stake * s.players.length ∧ ctx.crypto.admitted (joined ctx s who a) = true := by
  obtain ⟨t, ht, _, _, ha, _, _, _, _, _, hpaid⟩ := joinSession_authority h
  rw [hs] at ht
  cases ht
  rcases hpaid hn with ⟨_, he⟩ | ⟨hne, _⟩
  · simp only [stockEntry, Bool.and_eq_true, beq_iff_eq, and_assoc] at he
    obtain ⟨_, hm, _, hasset, _, _, _, _, hpool, hadmit, _⟩ := he
    have hprofile := hm.symm.trans hp
    have terms : s.manifest.payout = .equalWinnersOrRefund ∧ ctx.policy.asset = some s.asset := by
      simpa [stockAssetOk, hprofile, hn] using hasset
    exact ⟨ha.symm ▸ terms.2, terms.1, hpool, hadmit⟩
  · exact False.elim (hne hp)

/-- An open lobby cannot bypass a restriction imposed after opening it. -/
theorem joinSession_stock_admission {ctx : Ctx A} {who : AccountId} {a : JoinArgs}
    {w w' : World (State A)} {s : Session}
    (h : (joinSession ctx who a).run w = .ok ((), w'))
    (hs : w.fam.sessions a.id = some s) (hp : s.profile = ctx.crypto.stockProfile) :
    ctx.policy.stock = .admitting := by
  obtain ⟨t, _, ht, hg, _⟩ := joinSession_ok.1 h
  have he := Option.some.inj (ht.symm.trans hs)
  subst t
  simp only [joinGuards, List.cons_append, passed_cons] at hg
  have hf := hg.2.2.2.1
  simp only [joinFunding, if_pos hp, stockEntry, Bool.and_eq_true, beq_iff_eq] at hf
  exact hf.2

isi "iroha.instruction.v1::game::JoinGameSessionV1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/game.rs::impl Execute for JoinGameSessionV1",
    "crates/iroha_core/src/smartcontracts/isi/game.rs::fn stock_admission_open",
    "crates/iroha_core/src/smartcontracts/isi/game.rs::fn check_stock_asset",
    "crates/iroha_core/src/smartcontracts/isi/game.rs::fn check_stock_admission",
    "crates/iroha_core/src/smartcontracts/isi/game.rs::fn validate_invitation",
    "crates/iroha_core/src/smartcontracts/isi/game_resources.rs::pub(super) fn prepare_admission",
    "crates/iroha_core/src/smartcontracts/isi/nft_custody.rs::pub(in crate::smartcontracts::isi) fn prepare_nft_reservations_v1",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::pub(in crate::smartcontracts::isi) fn execute_verified_game_movement"]
  model := joinSession
  characterization := [joinSession_ok]
  effects := [joinSession_within]
  authority := [joinSession_authority, joinSession_stock, joinSession_stock_admission]
  conservation := [joinSession_conserves]
  invariant := [joinSession_bounded]

/-! ## Item wagers -/

structure ItemArgs where
  id : Nat
  nft : NftId
  manifestHash : Nat
  deriving DecidableEq

def seatOf (s : Session) (who : AccountId) : Option Nat :=
  s.players.findIdx? fun p => p.account == who

def wagerRecord (ctx : Ctx A) (s : Session) (who : AccountId) (a : ItemArgs) (i : NftItem) :
    NftRecord :=
  reservation ctx s.id .gameWager who (a.nft, ctx.crypto.metadataHash i.content)

/-- Insert in permanent slot order (the Rust push and stable sort; slots are unique). -/
def insertItem (x : ItemStake) : List ItemStake → List ItemStake
  | [] => [x]
  | y :: ys => if x.slot < y.slot then x :: y :: ys else y :: insertItem x ys

def wagered (ctx : Ctx A) (s : Session) (slot : Nat) (a : ItemArgs) (i : NftItem) : Session :=
  { s with items := insertItem ⟨slot, a.nft, ctx.crypto.nftCustody ctx.network s.id .gameWager a.nft,
      ctx.crypto.metadataHash i.content, none, false⟩ s.items }

def itemGuards (ctx : Ctx A) (l : Ledger) (s : Session) (slot : Nat) (a : ItemArgs) : Guards :=
  [ (s.phase == .lobby && decide (ctx.height ≤ s.deadline.height) && a.manifestHash == s.manifestHash &&
      decide (s.items.length < 32) && !s.items.any (fun i => i.slot == slot), .policy),
    (decide (slot ≤ 255), .arithmetic),
    (s.players.all (fun p => l.account p.account), .notFound),
    ((ctx.crypto.compiled s.profile).any (·.qualified), .policy),
    (s.profile != ctx.crypto.stockProfile, .policy) ]

def stakeItem (ctx : Ctx A) (who : AccountId) (a : ItemArgs) : Prog (State A) Unit := do
  let s ← load a.id
  let slot ← expect (seatOf s who) .unauthorized
  let w ← view
  checkAll (itemGuards ctx w.ledger s slot a)
  let i ← expect (w.fam.nft.items a.nft) .notFound
  checkAll (reserveGuards ctx w.ledger w.fam.nft who s.id .gameWager
    [(a.nft, ctx.crypto.metadataHash i.content)])
  require (ctx.crypto.admitted (wagered ctx s slot a i)) .policy
  reserveNfts [wagerRecord ctx s who a i]
  save ctx (wagered ctx s slot a i)

def wagerWorld (ctx : Ctx A) (s : Session) (who : AccountId) (a : ItemArgs) (i : NftItem)
    (w : World (State A)) : World (State A) :=
  let rs := [wagerRecord ctx s who a i]
  ⟨withAccounts w.ledger rs, w.authz, { w.fam with nft := w.fam.nft.reserveAll rs }⟩

theorem stakeItem_ok {ctx : Ctx A} {who : AccountId} {a : ItemArgs} {w w' : World (State A)}
    {u : Unit} :
    (stakeItem ctx who a).run w = .ok (u, w') ↔
      ∃ s slot i, w.fam.sessions a.id = some s ∧ seatOf s who = some slot ∧
        Passed (itemGuards ctx w.ledger s slot a) ∧ w.fam.nft.items a.nft = some i ∧
        Passed (reserveGuards ctx w.ledger w.fam.nft who s.id .gameWager
          [(a.nft, ctx.crypto.metadataHash i.content)]) ∧
        ctx.crypto.admitted (wagered ctx s slot a i) = true ∧
        Savable ctx (wagerWorld ctx s who a i w).fam (wagered ctx s slot a i) ∧
        w' = { wagerWorld ctx s who a i w with
          fam := stored (wagerWorld ctx s who a i w).fam
            (sealed ctx (wagered ctx s slot a i)) } := by
  unfold stakeItem
  simp only [bind_ok_iff, load_ok, view_ok_iff, checkAll_ok, expect_ok_iff, require_ok_iff,
    reserveNfts_ok, save_ok]
  constructor
  · rintro ⟨s, _, ⟨hs, rfl⟩, slot, _, ⟨hq, rfl⟩, _, _, ⟨rfl, rfl⟩, _, _, ⟨hg, rfl⟩,
      i, _, ⟨hi, rfl⟩, _, _, ⟨hr, rfl⟩, _, _, ⟨hv, rfl⟩, _, _, rfl, hsv, rfl⟩
    exact ⟨s, slot, i, hs, hq, hg, hi, hr, hv, hsv, rfl⟩
  · rintro ⟨s, slot, i, hs, hq, hg, hi, hr, hv, hsv, rfl⟩
    exact ⟨s, w, ⟨hs, rfl⟩, slot, w, ⟨hq, rfl⟩, w, w, ⟨rfl, rfl⟩, (), w, ⟨hg, rfl⟩,
      i, w, ⟨hi, rfl⟩, (), w, ⟨hr, rfl⟩, (), w, ⟨hv, rfl⟩, (), _, rfl, hsv, rfl⟩

theorem stakeItem_within (ctx : Ctx A) (who : AccountId) (a : ItemArgs) :
    (stakeItem ctx who a).Within custodyEffects := by
  unfold stakeItem
  effects [load_within a.id, checkAll_within, reserveNfts_within _, save_within rfl ctx _]

theorem stakeItem_conserves {ctx : Ctx A} {who : AccountId} {a : ItemArgs} {w w' : World (State A)}
    (h : (stakeItem ctx who a).run w = .ok ((), w')) : w'.ledger.supply = w.ledger.supply :=
  conserves (stakeItem_within ctx who a) h

/-- Only a joined wallet that owns the NFT may wager it, before the lobby deadline, and every
possible winner's account still exists. -/
theorem stakeItem_authority {ctx : Ctx A} {who : AccountId} {a : ItemArgs} {w w' : World (State A)}
    (h : (stakeItem ctx who a).run w = .ok ((), w')) :
    ∃ s i, w.fam.sessions a.id = some s ∧ (∃ p ∈ s.players, p.account = who) ∧
      w.fam.nft.items a.nft = some i ∧ i.owner = who ∧ s.phase = .lobby ∧
      ctx.height ≤ s.deadline.height ∧ ∀ p ∈ s.players, w.ledger.account p.account = true := by
  obtain ⟨s, slot, i, hs, hq, hg, hi, hr, _⟩ := stakeItem_ok.1 h
  simp only [itemGuards, passed_cons, Bool.and_eq_true, beq_iff_eq, decide_eq_true_eq] at hg
  simp only [reserveGuards, passed_cons, List.all_cons, List.all_nil, Bool.and_true, hi,
    Option.any_some, Bool.and_eq_true, beq_iff_eq] at hr
  refine ⟨s, i, hs, ?_, hi, hr.2.2.2.2.1.2.1, hg.1.1.1.1.1, hg.1.1.1.1.2, ?_⟩
  · unfold seatOf at hq
    obtain ⟨hlt, hp, _⟩ := List.findIdx?_eq_some_iff_getElem.1 hq
    exact ⟨_, List.getElem_mem hlt, by simpa using hp⟩
  · exact fun p hp => List.all_eq_true.1 hg.2.2.1 p hp

isi "iroha.instruction.v1::game::StakeGameItemV1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/game_items.rs::impl Execute for StakeGameItemV1",
    "crates/iroha_core/src/smartcontracts/isi/game_items.rs::fn prepare_item_reservation",
    "crates/iroha_core/src/smartcontracts/isi/game_items.rs::fn validate_item_admission"]
  model := stakeItem
  characterization := [stakeItem_ok]
  effects := [stakeItem_within]
  authority := [stakeItem_authority]
  conservation := [stakeItem_conserves]

end Iroha.Isi.Game
