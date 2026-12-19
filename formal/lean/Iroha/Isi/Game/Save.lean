import Iroha.Isi.Game.State

/-! `update_session_indexes` and `save`: every transition re-checks immutability of identity,
admitted items and closed awards, maintains the custody and retention indexes, increments the
revision and recomputes the dispute root. The session event is emitted by Rust and not state. -/

namespace Iroha.Isi.Game
variable {A : Type}

def itemIdentity (i : ItemStake) := (i.slot, i.nft, i.custody, i.metadata)
def resourceIdentity (r : Resource) :=
  (r.slot, r.nft, r.metadata, r.role, r.owner, r.custody, r.reservedAt)

/-- `referenced_game_wallets`. -/
def wallets (s : Session) : List AccountId :=
  if (s.items ≠ [] ∨ s.resources ≠ []) ∧ s.phase.closed = false then s.players.map (·.account)
  else if s.liability = 0 then []
  else if s.phase.closed then
    (s.claims.filter fun c => c.remaining != 0).filterMap fun c =>
      (s.players[c.slot]?).map (·.account)
  else s.players.map (·.account)

/-- Closed awards keep their slots and amounts, and what is unpaid never grows. -/
def claimsOnlyShrink (old new : List Claim) : Bool :=
  (old.map fun c => (c.slot, c.amount)) == (new.map fun c => (c.slot, c.amount)) &&
  (List.zip old new).all fun p => decide (p.2.remaining ≤ p.1.remaining)

def closedStable (o s : Session) : Bool :=
  o.phase == s.phase && o.items == s.items && o.resources == s.resources &&
  o.terminalAt == s.terminalAt && o.result == s.result && claimsOnlyShrink o.claims s.claims

def funded (s : Session) : Bool := s.liability != 0
def oldWallets (old : Option Session) : List AccountId := old.elim [] wallets
def oldFunded (old : Option Session) : Bool := old.elim false funded

def indexGuards (f : State A) (s : Session) : Guards :=
  let old := f.sessions s.id
  [ (old.all (fun o => o.custody == s.custody && o.asset == s.asset), .policy),
    (old.all (fun o => o.phase == .lobby ||
      (o.items.map itemIdentity == s.items.map itemIdentity &&
       o.resources.map resourceIdentity == s.resources.map resourceIdentity)), .policy),
    (old.all (fun o => !o.phase.closed || closedStable o s), .policy),
    ((f.custodyOf s.custody).all (· == s.id), .policy),
    ((oldWallets old).all (fun a => (wallets s).contains a || decide (0 < f.accountRefs a)),
      .arithmetic),
    ((wallets s).all (fun a => (oldWallets old).contains a ||
      decide (f.accountRefs a + 1 ≤ u32Max)), .arithmetic),
    (oldFunded old == funded s || (if funded s then decide (f.assetRefs s.asset + 1 ≤ u32Max)
      else decide (0 < f.assetRefs s.asset)), .arithmetic) ]

/-- The indexes and the record after a successful save. -/
def stored (f : State A) (s : Session) : State A :=
  let old := f.sessions s.id
  { f with
    sessions := put f.sessions s.id (some s)
    custodyOf := put f.custodyOf s.custody (some s.id)
    accountRefs := fun a =>
      if (oldWallets old).contains a && !(wallets s).contains a then f.accountRefs a - 1
      else if (wallets s).contains a && !(oldWallets old).contains a then f.accountRefs a + 1
      else f.accountRefs a
    assetRefs := fun d =>
      if d = s.asset ∧ oldFunded old ≠ funded s then
        (if funded s then f.assetRefs d + 1 else f.assetRefs d - 1) else f.assetRefs d }

/-- The record `save` writes. -/
def sealed (ctx : Ctx A) (s : Session) : Session :=
  { s with
    revision := s.revision + 1
    disputeRoot := ctx.crypto.disputeRoot s.network s.id s.epoch (s.checkpoint.map (·.body))
      s.anchors s.batches }

def save (ctx : Ctx A) (s : Session) : P A Unit := do
  require (decide (s.revision + 1 ≤ u64Max)) .arithmetic
  let w ← view
  checkAll (indexGuards w.fam (sealed ctx s))
  setFam (stored w.fam (sealed ctx s))

/-- Everything `save` refuses. -/
structure Savable (ctx : Ctx A) (f : State A) (s : Session) : Prop where
  revision : s.revision + 1 ≤ u64Max
  indexes : Passed (indexGuards f (sealed ctx s))

theorem save_ok {ctx : Ctx A} {s : Session} {w w' : World (State A)} {u : Unit} :
    (save ctx s).run w = .ok (u, w') ↔
      Savable ctx w.fam s ∧ w' = { w with fam := stored w.fam (sealed ctx s) } := by
  isi_ok [save, checkAll_ok]
  constructor
  · rintro ⟨h1, h2, rfl⟩; exact ⟨⟨h1, h2⟩, rfl⟩
  · rintro ⟨⟨h1, h2⟩, rfl⟩; exact ⟨h1, h2, rfl⟩

theorem save_within {c : Effects} (hc : c.fam = true) (ctx : Ctx A) (s : Session) :
    (save ctx s).Within c := by
  unfold save; effects [checkAll_within, Prog.Within.setFam hc]

@[simp] theorem sealed_id (ctx : Ctx A) (s : Session) : (sealed ctx s).id = s.id := rfl
@[simp] theorem sealed_phase (ctx : Ctx A) (s : Session) : (sealed ctx s).phase = s.phase := rfl
@[simp] theorem sealed_custody (ctx : Ctx A) (s : Session) :
    (sealed ctx s).custody = s.custody := rfl
@[simp] theorem sealed_asset (ctx : Ctx A) (s : Session) : (sealed ctx s).asset = s.asset := rfl

/-- The identity of custody is fixed at the first save. -/
theorem Savable.custody_fixed {ctx : Ctx A} {f : State A} {s o : Session}
    (h : Savable ctx f s) (ho : f.sessions s.id = some o) :
    o.custody = s.custody ∧ o.asset = s.asset := by
  have := h.indexes (_, .policy) (List.mem_cons_self ..)
  simpa [ho] using this

/-- A closed session keeps its phase, award set, items and result for ever. -/
theorem Savable.closed_fixed {ctx : Ctx A} {f : State A} {s o : Session}
    (h : Savable ctx f s) (ho : f.sessions s.id = some o) (hc : o.phase.closed = true) :
    closedStable o (sealed ctx s) = true := by
  have hp := h.indexes
  unfold indexGuards at hp
  simp only [passed_cons, sealed_id, ho, Option.all_some, hc] at hp
  simpa using hp.2.2.1

/-- Another session can never share this custody account. -/
theorem Savable.custody_exclusive {ctx : Ctx A} {f : State A} {s : Session}
    (h : Savable ctx f s) : ∀ i, f.custodyOf s.custody = some i → i = s.id := by
  intro i hi
  have hp := h.indexes
  unfold indexGuards at hp
  simp only [passed_cons, sealed_custody, hi, Option.all_some, sealed_id, beq_iff_eq] at hp
  exact hp.2.2.2.1

attribute [irreducible] save

end Iroha.Isi.Game
