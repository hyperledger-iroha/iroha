import Iroha.Isi.Nexus.Base

/-! `AdvanceMusubiPinOutboxV1` and `CheckMusubiPinOutboxV1`
(`smartcontracts/isi/musubi/pin_outbox.rs`). The one-use `PinOutboxOperationOrigin` is transaction
memory: `origin` is what `capture_pin_outbox_operation_origin` retained for this direct instruction,
and the encoding of the instruction and its hash are opaque. -/

namespace Iroha.Isi.Musubi.Outbox
open Iroha.Isi.Nexus

structure HighWater where
  network : Nat
  authority : AccountId
  session : Nat
  revision : Nat
  inventory : Nat
  height : Nat
  tx : Nat
  deriving DecidableEq

/-- `MusubiPinOutboxHighWaterV1::validate_fields` (the version is the type). -/
def HighWater.valid (net : Nat → Bool) (r : HighWater) : Bool :=
  net r.network && r.session != 0 && r.revision != 0 && r.inventory != 0 && r.height != 0 && r.tx != 0

structure Origin where
  signed : Nat
  entry : Nat
  index : Nat
  instruction : Nat
  isCheck : Bool
  deriving DecidableEq

structure State where
  height : Nat
  network : Nat
  /-- Canonical block hashes and executed receipt identities, oldest first. -/
  hashes : List Nat
  receipts : List Nat
  origin : Option Origin
  txHash : Option Nat
  entryHash : Option Nat
  callHash : Option Nat
  entryIndex : Option Nat
  /-- `execution_root_scope == Global`. -/
  global : Bool
  rows : Table AccountId HighWater

abbrev W := World State

structure Advance where
  network : Nat
  authority : AccountId
  session : Nat
  expectedRevision : Nat
  expectedInventory : Nat
  inventory : Nat
  deriving DecidableEq

structure Floor where
  height : Nat
  hash : Nat
  context : Nat
  deriving DecidableEq

structure Check where
  network : Nat
  authority : AccountId
  session : Nat
  inventory : Nat
  challenge : Nat
  floor : Floor
  expected : Option HighWater
  deriving DecidableEq

structure Crypto where
  networkOk : Nat → Bool
  advanceHash : Advance → Nat
  checkHash : Check → Nat

/-- `consume_origin`: this very signed, sole, direct instruction, on the Global root. -/
def originGuards (s : State) (o : Origin) (hash : Nat) (isCheck : Bool) (a pin : AccountId)
    (net : Nat) : Guards :=
  [(a == pin && net == s.network && s.txHash == some o.signed && s.entryHash == some o.entry &&
     s.callHash == some o.entry && s.entryIndex == some o.index && hash == o.instruction &&
     isCheck == o.isCheck, .unauthorized),
   (s.global, .policy)]

/-! ## Advance -/

def Advance.valid (C : Crypto) (m : Advance) : Bool :=
  C.networkOk m.network && m.session != 0 && m.inventory != 0 && m.inventory != m.expectedInventory &&
    ((m.expectedRevision == 0) == (m.expectedInventory == 0))

def Advance.predecessor (m : Advance) (a : AccountId) : Option HighWater → Bool
  | none => m.expectedRevision == 0
  | some r => r.network == m.network && r.authority == a && r.session == m.session &&
      r.revision == m.expectedRevision && r.inventory == m.expectedInventory

def Advance.row (m : Advance) (h tx rev : Nat) : HighWater :=
  ⟨m.network, m.authority, m.session, rev, m.inventory, h, tx⟩

def Advance.exec (C : Crypto) (a : AccountId) (m : Advance) : Prog State Unit := do
  let w ← view
  let o ← expect w.fam.origin .unauthorized
  checkAll (originGuards w.fam o (C.advanceHash m) false a m.authority m.network)
  require (m.valid C) .malformed
  require (m.predecessor a (w.fam.rows.get a)) .policy
  let rev ← expect (addMax u64Max m.expectedRevision 1) .arithmetic
  setFam { w.fam with rows := w.fam.rows.put a (m.row w.fam.height o.signed rev) }

theorem Advance.ok_iff (C : Crypto) (a : AccountId) (m : Advance) (w w' : W) :
    (Advance.exec C a m).run w = .ok ((), w') ↔ ∃ o, w.fam.origin = some o ∧
      (originGuards w.fam o (C.advanceHash m) false a m.authority m.network).hold ∧
      m.valid C = true ∧ m.predecessor a (w.fam.rows.get a) = true ∧
      ∃ rev, addMax u64Max m.expectedRevision 1 = some rev ∧
        w' = { w with fam := { w.fam with
          rows := w.fam.rows.put a (m.row w.fam.height o.signed rev) } } := by
  isi_ok [Advance.exec, checkAll_ok]

theorem Advance.within (C : Crypto) (a : AccountId) (m : Advance) :
    (Advance.exec C a m).Within Effects.tables := by
  unfold Advance.exec; effects [checkAll_within]

/-- Only the pin authority's own directly signed instruction advances its row. -/
theorem Advance.authority_signed {C a m} {w w' : W} (h : (Advance.exec C a m).run w = .ok ((), w')) :
    a = m.authority ∧ ∃ o, w.fam.origin = some o ∧ o.instruction = C.advanceHash m ∧
      w.fam.txHash = some o.signed := by
  obtain ⟨o, ho, hg, _⟩ := (ok_iff ..).1 h
  have h0 := hg.nth 0 rfl
  simp only [Bool.and_eq_true, beq_iff_eq] at h0
  exact ⟨h0.1.1.1.1.1.1.1, o, ho, h0.1.2.symm, h0.1.1.1.1.1.2⟩

/-- The row moves from the expected revision to exactly the next one. -/
theorem Advance.monotone {C a m} {w w' : W} (h : (Advance.exec C a m).run w = .ok ((), w')) :
    ∃ r, w'.fam.rows.get a = some r ∧ r.revision = m.expectedRevision + 1 ∧
      (∀ q, w.fam.rows.get a = some q → q.revision < r.revision ∧ q.session = r.session ∧
        q.inventory ≠ r.inventory) ∧ (∀ b, b ≠ a → w'.fam.rows.get b = w.fam.rows.get b) := by
  obtain ⟨o, _, _, hv, hp, rev, hr, rfl⟩ := (ok_iff ..).1 h
  obtain ⟨_, rfl⟩ := addMax_some.1 hr
  refine ⟨m.row w.fam.height o.signed (m.expectedRevision + 1), by simp, rfl, ?_, ?_⟩
  · intro q hq
    rw [hq] at hp
    simp only [predecessor, Bool.and_eq_true, beq_iff_eq] at hp
    simp only [valid, Bool.and_eq_true, bne_iff_ne] at hv
    refine ⟨?_, hp.1.1.2, ?_⟩
    · show q.revision < m.expectedRevision + 1
      rw [hp.1.2]; exact Nat.lt_succ_self _
    · show q.inventory ≠ m.inventory
      rw [hp.2]; exact fun e => hv.1.2 e.symm
  · intro b hb
    simp [Ne.symm hb]

/-- An accepted advance cannot be replayed. -/
theorem Advance.no_replay {C a b m} {w w' w'' : W} (h : (Advance.exec C a m).run w = .ok ((), w')) :
    (Advance.exec C b m).run w' ≠ .ok ((), w'') := by
  intro h2
  obtain ⟨r, hr, hrev, _⟩ := monotone h
  have ha := (authority_signed h).1
  have hb := (authority_signed h2).1
  rw [hb, ← ha] at h2
  obtain ⟨o, _, _, _, hp, _⟩ := (ok_iff ..).1 h2
  rw [hr] at hp
  simp only [predecessor, Bool.and_eq_true, beq_iff_eq] at hp
  have := hp.1.2
  omega

/-! ## Check -/

def Floor.valid (f : Floor) : Bool := f.height != 0 && f.hash != 0 && f.context != 0

def Check.valid (C : Crypto) (m : Check) : Bool :=
  m.floor.valid && C.networkOk m.network && m.session != 0 && m.inventory != 0 && m.challenge != 0 &&
    m.expected.all (fun r => r.valid C.networkOk && r.network == m.network &&
      r.authority == m.authority && r.session == m.session && r.inventory == m.inventory)

/-- `MAX_FLOOR_DISTANCE`. -/
def maxFloorDistance : Nat := 256

/-- `authenticate_musubi_pin_outbox_floor`: an earlier canonical block within the admitted distance
and its executed receipt. -/
def Floor.authentic (s : State) (f : Floor) : Bool :=
  f.valid && decide (f.height < s.height) && decide (s.height - f.height ≤ maxFloorDistance) &&
    s.hashes[f.height - 1]? == some f.hash && s.receipts[f.height - 1]? == some f.context

def Check.guards (C : Crypto) (a : AccountId) (m : Check) (s : State) (o : Origin) : Guards :=
  originGuards s o (C.checkHash m) true a m.authority m.network ++
  [(m.valid C, .malformed), (m.floor.authentic s, .policy), (m.expected == s.rows.get a, .policy)]

def Check.exec (C : Crypto) (a : AccountId) (m : Check) : Prog State Unit := do
  let w ← view
  let o ← expect w.fam.origin .unauthorized
  checkAll (Check.guards C a m w.fam o)

theorem Check.ok_iff (C : Crypto) (a : AccountId) (m : Check) (w w' : W) :
    (Check.exec C a m).run w = .ok ((), w') ↔ ∃ o, w.fam.origin = some o ∧
      (Check.guards C a m w.fam o).hold ∧ w' = w := by
  isi_ok [Check.exec, checkAll_ok]

theorem Check.within (C : Crypto) (a : AccountId) (m : Check) :
    (Check.exec C a m).Within Effects.none := by
  unfold Check.exec; effects [checkAll_within]

theorem Check.authority_signed {C a m} {w w' : W} (h : (Check.exec C a m).run w = .ok ((), w')) :
    a = m.authority := by
  obtain ⟨o, _, hg, _⟩ := (ok_iff ..).1 h
  have h0 := hg.nth 0 rfl
  simp only [Bool.and_eq_true, beq_iff_eq] at h0
  exact h0.1.1.1.1.1.1.1

/-- Success means that the complete current row is the expected one, under a recent floor. -/
theorem Check.exact {C a m} {w w' : W} (h : (Check.exec C a m).run w = .ok ((), w')) :
    w.fam.rows.get a = m.expected ∧ w' = w ∧ m.floor.height < w.fam.height ∧
      w.fam.height - m.floor.height ≤ maxFloorDistance := by
  obtain ⟨o, _, hg, rfl⟩ := (ok_iff ..).1 h
  have h3 := hg.nth 3 rfl
  have h4 := hg.nth 4 rfl
  simp only [Floor.authentic, Bool.and_eq_true, decide_eq_true_eq, beq_iff_eq] at h3 h4
  exact ⟨h4.symm, rfl, h3.1.1.1.2, h3.1.1.2⟩

/-! ## Reachability -/

inductive Step (C : Crypto) (w w' : W) : Prop
  | advance (a m) (h : (Advance.exec C a m).run w = .ok ((), w'))
  | check (a m) (h : (Check.exec C a m).run w = .ok ((), w'))
  | env (h : w'.fam.rows = w.fam.rows)

inductive Reachable (C : Crypto) (start : W) : W → Prop
  | start : Reachable C start start
  | step {w w'} : Reachable C start w → Step C w w' → Reachable C start w'

/-- Every high water only grows and stays in its session. -/
theorem Reachable.grows {C : Crypto} {s w : W} (h : Reachable C s w) :
    ∀ a q, s.fam.rows.get a = some q → ∃ r, w.fam.rows.get a = some r ∧ q.revision ≤ r.revision ∧
      q.session = r.session := by
  induction h with
  | start => exact fun a q h => ⟨q, h, Nat.le_refl _, rfl⟩
  | step _ hs ih =>
    intro a q hq
    obtain ⟨r, hr, hle, hse⟩ := ih a q hq
    cases hs with
    | advance b m h =>
      obtain ⟨t, ht, _, hold, hoth⟩ := Advance.monotone h
      by_cases hab : a = b
      · subst hab
        have := hold r hr
        exact ⟨t, ht, by omega, hse.trans this.2.1⟩
      · exact ⟨r, (hoth a hab).trans hr, hle, hse⟩
    | check b m h =>
      obtain ⟨_, _, _, rfl⟩ := (Check.ok_iff ..).1 h
      exact ⟨r, hr, hle, hse⟩
    | env h => exact ⟨r, h ▸ hr, hle, hse⟩

isi "iroha.musubi.v1.pin_outbox.advance" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/musubi/pin_outbox.rs::impl Execute for AdvanceMusubiPinOutboxV1", "crates/iroha_core/src/smartcontracts/isi/musubi/pin_outbox.rs::fn consume_origin", "crates/iroha_core/src/smartcontracts/isi/musubi/pin_outbox.rs::pub fn capture_pin_outbox_operation_origin("]
  model := Advance.exec
  characterization := [Advance.ok_iff]
  effects := [Advance.within]
  authority := [Advance.authority_signed]
  invariant := [Advance.monotone, Advance.no_replay]

isi "iroha.musubi.v1.pin_outbox.check" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/musubi/pin_outbox.rs::impl Execute for CheckMusubiPinOutboxV1", "crates/iroha_core/src/state/committed_execution_read.rs::pub(crate) fn authenticate_musubi_pin_outbox_floor("]
  model := Check.exec
  characterization := [Check.ok_iff]
  effects := [Check.within]
  authority := [Check.authority_signed]
  property := [Check.exact]

end Iroha.Isi.Musubi.Outbox
