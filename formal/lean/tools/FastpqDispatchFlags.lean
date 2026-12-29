import FastpqDispatchDecision
import FastpqDispatchJournal
import FastpqDispatchGuardWords
import FastpqDispatchOptions

/-! Inputs to the lifecycle selector's enable, direct-body, callback and
index branches. The four computations use the saved selector arguments
and the bytes of the state. Each result is conditional on reaching its
window. The enable helper skips the seal read when a journal is present.
TODO: derive field placement, reference validity, import resolution and
preservation of the private slots from the loaded node. -/

-- Rust: crates/iroha_core/src/state/trigger_lifecycle.rs::pub(crate) fn direct_trigger_lifecycle_origin(
-- Rust: crates/iroha_core/src/smartcontracts/isi/triggers/set_lifecycle_journal.rs::pub(crate) fn lifecycle_enabled(
-- Rust: crates/iroha_core/src/state.rs::pub(crate) fn execution_callback_active(
namespace Fastpq.Security.DispatchFlags
open DispatchGuardWords (enableLoad enableLoadPC enableCall enableCallPC enable enablePC
  journalSome journalSomePC activeCall activeCallPC activePC indexCheck indexCheckPC)
open DispatchOriginWords (originEnabledPC originBodyPC originBody originCallbackPC originSelectPC)
open DispatchDecision (Saved branch slotPC)
open DispatchOrigin (Context Input test)
open DispatchNative (Data destination)
open DispatchCapture (exec target)
open DispatchJournal (Valid Represents journal skips guarded)
open DispatchCopy (Bytes word readLE)
open DispatchScope (State)
open DispatchOptions (Seal Index sealSome indexNone seal_ok index_ok)
open DispatchProviderWords (sealSomePC indexNonePC)
set_option maxHeartbeats 450000
set_option maxRecDepth 8192

variable {σ : Type}

/-- The exact active depth is immaterial. Its stored value is the
little-endian u16 that backs the typed callback predicate. -/
structure Fields (m : Bytes) (state : Nat) (s : State σ) (c : Context) : Prop where
  valid : Valid m state
  rep : Represents m (journal m state) s
  «seal» : journal m state + 602 ≤ 2^64 ∧ Seal m (journal m state + 601) s.sealed
  depth : state+9790 ≤ 2^64 ∧ ∃ d : UInt16, readLE m (state+9788) 2 = d.toNat ∧
    c.active = decide (d ≠ 0)
  index : Index m (state+320) c.entryIndex

/-- The two invalid-pointer paths fall outside the retained windows.
External calls use the provider member offsets as test placements. -/
def Edges : Prop :=
  enableLoadPC = slotPC 14 ∧ skips enableLoadPC enableLoad 4 = some (slotPC 20) ∧
  skips enableLoadPC enableLoad 9 = some enableCallPC ∧
  target enableCallPC enableCall 2 enablePC = some enablePC ∧
  enableCallPC+12 = originEnabledPC ∧
  target enablePC enable 4 journalSomePC = some journalSomePC ∧
  branch (enablePC+20) (enable.drop 5) 0 true = some (enablePC+48) ∧
  branch (enablePC+20) (enable.drop 5) 0 false = some (enablePC+28) ∧
  target enablePC enable 9 sealSomePC = some sealSomePC ∧
  enable[11]?.map (destination (enablePC+44)) = some (enablePC+60) ∧
  enable[14]?.map (destination (enablePC+56)) = some (enablePC+60) ∧
  originBodyPC = slotPC 45 ∧ activeCallPC = slotPC 48 ∧
  target activeCallPC activeCall 1 activePC = some activePC ∧
  activeCallPC+8 = originCallbackPC ∧ indexCheckPC = slotPC 156 ∧
  target indexCheckPC indexCheck 2 indexNonePC = some indexNonePC ∧
  indexCheckPC+12 = originSelectPC

theorem edges : Edges := by unfold Edges; decide +kernel

def checked (m : Bytes) (z : Data) : Option Nat := do
  guard (enableLoad.drop 3 == [0x92400908,0xb4000048,0x14000006,0xf94033e8,
    0xf1000108,0x1a9f17e8,0x36000108,0x1400000c])
  guard (z.reg 8 % 8 = 0 ∧ z.slot 96 ≠ 0)
  let x ← exec 0 (word m) (enableCall.take 2) z
  return x.reg 0

/-- All stack references here are SP-relative slots. Load the state
pointer at offset 88, spill the world at 96, check it and add 0x4c0. -/
def argument (m : Bytes) (y : Data) : Option Nat :=
  (exec 0 (word m) (enableLoad.take 3) y).bind (checked m)

theorem argument_ok (m : Bytes) (y : Data) (valid : Valid m (y.slot 88)) :
    argument m y = some (journal m (y.slot 88)) := by
  let z := (exec 0 (word m) (enableLoad.take 3) y).getD y
  have first : exec 0 (word m) (enableLoad.take 3) y = some z := rfl
  have ptr : z.reg 8 % 8 = 0 ∧ z.slot 96 ≠ 0 := ⟨valid.1,valid.2.1⟩
  rw [argument,first,Option.bind_some]
  simp only [checked,guarded ptr]
  rfl

/-- SUBS/CSET NE on the full journal niche, then SUBS/CSET EQ
on the resulting single bit. -/
def present (m : Bytes) (p : Nat) : Option Bool := do
  guard (journalSome == [0xf9400008,0xf1000908,0x9a9f07e8,0xf1000508,0x1a9f17e0,0xd65f03c0])
  let x8 := if word m p = journalSome[1]! / 1024 % 4096 then 0 else 1
  return decide (x8 = journalSome[3]! / 1024 % 4096)

/-- On the taken edge W8 is one. The other edge loads the saved journal
address and adds the seal offset for the external is_some call. Both arms
use the byte spill at FP-1 before masking W0. -/
def lifecycle (m : Bytes) (p : Nat) (readSeal : Nat → Option Bool) : Option Bool := do
  guard (enable == [0xd10083ff,0xa9017bfd,0x910043fd,0xf90003e0,0x94000000,
    0x370000e0,0x14000001,0xf94003e8,0x91096500,0x94000000,0x381ff3a0,
    0x14000004,0x52800028,0x381ff3a8,0x14000001,0x385ff3a8,0x12000100,
    0xa9417bfd,0x910083ff,0xd65f03c0])
  let ip ← branch (enablePC+20) (enable.drop 5) 0 (← present m p)
  let spill : Nat ← if ip = enablePC+48 then pure (enable[12]! / 32 % 65536)
    else do
      guard (ip = enablePC+28)
      let bit ← readSeal (p + enable[8]! / 1024 % 4096)
      pure (if bit then 1 else 0)
  return decide (spill % 256 % 2 = 1)

theorem live (m : Bytes) (p : Nat) (on : word m p ≠ 2) (readSeal : Nat → Option Bool) :
    lifecycle m p readSeal = some true := by
  have bit : present m p = some true := by
    simp only [present,show journalSome[1]! / 1024 % 4096 = 2 from rfl,on,↓reduceIte]
    rfl
  rw [lifecycle,bit]
  rfl

theorem empty (m : Bytes) (p : Nat) (off : word m p = 2)
    (readSeal : Nat → Option Bool) (b : Bool) (read : readSeal (p+601) = some b) :
    lifecycle m p readSeal = some b := by
  have bit : present m p = some false := by
    unfold present
    rw [off]
    rfl
  simp only [lifecycle,bit,show enable[8]! / 1024 % 4096 = 601 from rfl,read]
  cases b <;> rfl

def enabled (m : Bytes) (y : Data) : Option Bool :=
  (argument m y).bind fun p => lifecycle m p (sealSome m)

def direct (y : Data) : Option Bool := do
  let a ← exec 0 (fun _ => 0) (originBody.take 1) y
  return decide (a.reg 8 % 2 = 1)

def active (m : Bytes) (y : Data) : Option Bool := do
  let a ← exec 0 (word m) (activeCall.take 1) y
  guard (DispatchGuardWords.active ==
    [0x5284c788,0x78686808,0x53003d08,0x71000108,0x1a9f07e0,0xd65f03c0])
  let x8 := DispatchGuardWords.active[0]! / 32 % 65536
  let half := readLE m (a.reg 0+x8) 2
  return decide (half % 65536 ≠ 0)

def missing (m : Bytes) (y : Data) : Option Bool := do
  let a ← exec 0 (word m) (indexCheck.take 2) y
  indexNone m (a.reg 0)

variable {m : Bytes} {sp : Nat} {r y : Data} {s : State σ} {c : Context}

theorem enable_ok (y : Data) (f : Fields m (y.slot 88) s c) :
    enabled m y = some (s.origin.isSome || s.sealed.isSome) := by
  rw [enabled,argument_ok m y f.valid,Option.bind_some]
  cases h : s.journal with
  | none =>
    simp only [DispatchScope.State.origin,h,Option.map_none,Option.isSome_none,Bool.false_or]
    exact empty m _ (f.rep.1.mpr h) _ _ (seal_ok f.seal.2)
  | some j =>
    have on : word m (journal m (y.slot 88)) ≠ 2 := by
      intro eq
      rw [f.rep.1.mp eq] at h
      cases h
    simp only [DispatchScope.State.origin,h,Option.map_some,Option.isSome_some,Bool.true_or]
    exact live m _ on _

theorem active_ok (y : Data) (f : Fields m (y.slot 88) s c) :
    active m y = some c.active := by
  obtain ⟨d,depth,value⟩ := f.depth.2
  have bound : d.toNat < 65536 := d.toNat_lt
  have zero : d.toNat = 0 ↔ d = 0 := UInt16.toNat_inj (b := 0)
  change some (decide (readLE m (y.slot 88+9788) 2 % 65536 ≠ 0)) = _
  rw [depth,Nat.mod_eq_of_lt bound,value]
  simp [zero]

def Agrees (m : Bytes) (y : Data) (s : State σ) (c : Context) (x : Input) : Prop :=
  let ctx := {c with journal := s.origin, sealed := s.sealed}
  enabled m y = some (test ctx x .enabled) ∧ direct y = some (test ctx x .direct) ∧
  active m y = some (test ctx x .active) ∧ missing m y = some (test ctx x .missing)

theorem flags (x : Input) (keep : Saved sp r y) (fields : Fields m (r.reg 0) s c)
    (bit : r.reg 4 = if x.direct then 1 else 0) : Agrees m y s c x := by
  have f : Fields m (y.slot 88) s c := by rw [keep.savedState]; exact fields
  refine ⟨enable_ok y f,?_,active_ok (c := c) y f,?_⟩
  · change some (decide (y.slot 84 % 2^32 % 2 = 1)) = some x.direct
    rw [keep.flag,bit]
    cases x.direct <;> rfl
  · change indexNone m (y.slot 88+320) = some (decide (c.entryIndex = none))
    rw [index_ok f.index]
    cases c.entryIndex <;> rfl

def Verified : Prop :=
  Edges ∧ (∀ m p, word m p ≠ 2 → ∀ readSeal, lifecycle m p readSeal = some true) ∧
  ∀ {σ : Type} {m : Bytes} {sp : Nat} {r y : Data} {s : State σ} {c : Context} (x : Input),
    Saved sp r y → Fields m (r.reg 0) s c → r.reg 4 = (if x.direct then 1 else 0) →
    Agrees m y s c x

theorem verified : Verified := ⟨edges,live,fun x => flags x⟩

#print axioms edges
#print axioms argument_ok
#print axioms live
#print axioms empty
#print axioms enable_ok
#print axioms active_ok
#print axioms flags
#print axioms verified

end Fastpq.Security.DispatchFlags
