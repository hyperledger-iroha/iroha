import Iroha.Isi.Privacy.Pools

/-! The funded turnstile in asset.rs, prepare_privacy_reserve_allowance_update. This component
pairs its checked arithmetic with the shared ledger movement. The complete transfer path also
applies asset source controls, UID metadata and retail-fee observations. This component is not
registered as a complete instruction. -/
namespace Iroha.Isi.Privacy.Reserve
open Pools (Custody Owner)

inductive Direction where | deposit | withdraw deriving DecidableEq

structure Transfer where
  fromKey : AssetKey
  toKey : AssetKey
  amount : Nat
  owner : Owner
  direction : Direction

def Transfer.reserve (t : Transfer) := if t.direction = .deposit then t.toKey else t.fromKey

def Owner.valid (o : Owner) : Bool := o.digest != 0 && o.group.valid &&
  [.ironwood, .orchard, Protocol.ivm].contains o.group.protocol

def allowance (t : Transfer) (old : Nat) : Option Nat :=
  match t.direction with
  | .deposit => checkedAdd old t.amount
  | .withdraw => checkedSub old t.amount

structure State where
  rows : Protocol × Nat → Option Custody

def key (hash : AssetKey → Option Nat) (t : Transfer) :=
  (t.owner.group.protocol, (hash t.reserve).getD 0)

def original (s : State) (hash : AssetKey → Option Nat) (t : Transfer) :=
  (s.rows (key hash t)).map Custody.allowance

def checks (hash : AssetKey → Option Nat) (t : Transfer) (w : World State) : List (Bool × Err) :=
  let asset := t.reserve
  let id := (hash asset).getD 0
  let records := [Protocol.ironwood, .orchard, .ivm].filterMap (fun p =>
    (w.fam.rows (p,id)).map (fun r => (p,r)))
  let old := (original w.fam hash t).getD 0
  [(t.fromKey != t.toKey && t.fromKey.definition == t.toKey.definition &&
    t.fromKey.scope == t.toKey.scope && t.amount != 0, .policy),
   ((hash asset).isSome, .malformed),
   (records.all (fun (p,r) => Owner.valid r.owner && r.asset == asset && r.owner.group.protocol == p), .policy),
   (records.map (fun (_,r) => r.owner) == [t.owner], .policy),
   ((original w.fam hash t).isSome, .notFound),
   (decide (old ≤ w.ledger.amount asset), .policy), ((allowance t old).isSome, .arithmetic)]

def after (hash : AssetKey → Option Nat) (t : Transfer) (s : State) : State :=
  let old := (original s hash t).getD 0
  ⟨putRow s.rows (key hash t) (some ⟨t.reserve,t.owner,(allowance t old).getD 0⟩)⟩

def applyFunded (hash : AssetKey → Option Nat) (t : Transfer) : Prog State Unit := do
  let w ← view
  checkAll (checks hash t w)
  move t.fromKey t.toKey t.amount
  setFam (after hash t w.fam)

theorem success (hash : AssetKey → Option Nat) (t : Transfer) (w w' : World State) :
    (applyFunded hash t).run w = .ok ((), w') ↔ (∀ g ∈ checks hash t w, g.1 = true) ∧
    ∃ l, w.ledger.move t.fromKey t.toKey t.amount = .ok l ∧ w' = ⟨l,w.authz,after hash t w.fam⟩ := by
  isi_ok [applyFunded, checkAll_ok]
  apply and_congr_right
  intro _
  constructor
  · rintro ⟨_, ⟨l, hl, rfl⟩, rfl⟩
    exact ⟨l, hl, rfl⟩
  · rintro ⟨l, hl, rfl⟩
    exact ⟨_, ⟨l, hl, rfl⟩, rfl⟩

theorem effects_bounded (hash : AssetKey → Option Nat) (t : Transfer) :
    (applyFunded hash t).Within Effects.transfers := by
  unfold applyFunded
  effects [checkAll_within]

def credited (t : Transfer) := if t.direction = .deposit then t.amount else 0
def debited (t : Transfer) := if t.direction = .withdraw then t.amount else 0

/-- Independent equations for the public reserve balance and its spending authority. -/
theorem accounting {hash t w w'} (h : (applyFunded hash t).run w = .ok ((), w')) :
    let pre := (original w.fam hash t).getD 0
    let post := (original w'.fam hash t).getD 0
    post + debited t = pre + credited t ∧
    w'.ledger.amount t.reserve + debited t = w.ledger.amount t.reserve + credited t ∧
    post ≤ w'.ledger.amount t.reserve ∧ w'.ledger.supply = w.ledger.supply := by
  obtain ⟨hg, l, hl, rfl⟩ := (success ..).1 h
  have ha := hg ((allowance t ((original w.fam hash t).getD 0)).isSome, .arithmetic) (by simp [checks])
  have hb := hg (decide (((original w.fam hash t).getD 0) ≤ w.ledger.amount t.reserve), .policy) (by simp [checks])
  have hn := hg (t.fromKey != t.toKey && t.fromKey.definition == t.toKey.definition &&
    t.fromKey.scope == t.toKey.scope && t.amount != 0, .policy) (by simp [checks])
  have hne : t.fromKey ≠ t.toKey := by
    simp only [Bool.and_eq_true, bne_iff_ne] at hn
    exact hn.1.1.1
  have hback : (original w.fam hash t).getD 0 ≤ w.ledger.amount t.reserve := of_decide_eq_true hb
  obtain ⟨_, hle, _, _, _, hs, _, _, hm⟩ := Ledger.move_ok hl
  have hpost : (original (after hash t w.fam) hash t).getD 0 =
      (allowance t ((original w.fam hash t).getD 0)).getD 0 := by simp [original, after, putRow]
  change (original (after hash t w.fam) hash t).getD 0 + _ = _ ∧ _ ∧ _ ∧ _
  rw [hpost]
  cases hd : t.direction with
  | deposit =>
    obtain ⟨n, hn⟩ := Option.isSome_iff_exists.mp ha
    have hsum := (checkedAdd_eq_some.mp (by simpa [allowance,hd] using hn)).2
    have he := hm t.toKey
    simp only [Transfer.reserve, hd, if_true, credited, debited, reduceCtorEq, if_false,
      Nat.add_zero, hn, Option.getD_some, hsum] at *
    simp [hne, Ne.symm hne] at he
    exact ⟨trivial, he, by omega, hs⟩
  | withdraw =>
    obtain ⟨n, hn⟩ := Option.isSome_iff_exists.mp ha
    obtain ⟨hcov,_,hdiff⟩ := checkedSub_eq_some.mp (by simpa [allowance,hd] using hn)
    have he := hm t.fromKey
    simp only [Transfer.reserve, hd, if_true, credited, debited, reduceCtorEq, if_false,
      Nat.add_zero, hn, Option.getD_some, hdiff] at *
    simp [hne] at he
    exact ⟨by omega, by omega, by omega, hs⟩

/-- A trace for one exact custody key across deposits and withdrawals. The environment fixes
the reserve hash and the initial owner; transfer amounts, directions and peers may vary. -/
inductive FundedTrace (hash : AssetKey → Option Nat) (owner : Owner) (asset : AssetKey)
    (start : World State) : World State → Nat → Nat → Prop
  | initial : FundedTrace hash owner asset start start 0 0
  | step : FundedTrace hash owner asset start w ins outs →
      t.reserve = asset → t.owner = owner → (applyFunded hash t).run w = .ok ((),w') →
      FundedTrace hash owner asset start w' (ins + credited t) (outs + debited t)

def balance (s : State) (hash : AssetKey → Option Nat) (o : Owner) (a : AssetKey) : Nat :=
  ((s.rows (o.group.protocol, (hash a).getD 0)).map Custody.allowance).getD 0

theorem trace_equation {hash : AssetKey → Option Nat} (h : FundedTrace hash o a start w ins outs) :
    balance w.fam hash o a + outs = balance start.fam hash o a + ins := by
  induction h with
  | initial => rfl
  | step _ ha ho hs ih =>
    have ht := (accounting hs).1
    simp only [original, key, ha, ho] at ht
    unfold balance at ih ⊢
    omega

theorem withdrawals_bounded {hash : AssetKey → Option Nat} (h : FundedTrace hash o a start w ins outs)
    (initial : balance start.fam hash o a = 0) : outs ≤ ins := by
  have ht := trace_equation h
  rw [initial] at ht
  omega

end Iroha.Isi.Privacy.Reserve
