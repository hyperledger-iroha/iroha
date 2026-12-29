import FastpqDispatchOrigin
import FastpqDispatchOriginWords
import FastpqDispatchOriginLayout

/-! Native branches and result transfers of the lifecycle origin selector.
Compare each conditional displacement and following B with the offsets in
the Core object. The intervening predicate calls supply their typed results.
TODO: derive those results, reference validity and the private frame across
the omitted calls from one execution of the loaded selector. -/

-- Rust: crates/iroha_core/src/state/trigger_lifecycle.rs::pub(crate) fn direct_trigger_lifecycle_origin(
-- Rust: crates/iroha_core/src/state/trigger_lifecycle.rs::pub(crate) fn with_trigger_lifecycle_policy<
namespace Fastpq.Security.DispatchDecision
open DispatchOriginWords DispatchOriginLayout
open DispatchOrigin (Context Input test)
open DispatchNative (Data put store destination)
open DispatchScope (Origin Policy)
set_option maxHeartbeats 800000
set_option maxRecDepth 8192

inductive Route where
  | fallback | rejected | narrow

/-- Decode TBNZ Wn,#0 followed by B. Both displacements are signed
and relative to their own instruction. -/
def branch (pc : Nat) (ws : List Nat) (reg : Nat) (bit : Bool) : Option Nat := do
  let w ← ws[0]?
  let b ← ws[1]?
  guard (w / 2^19 = 0x37000000 / 2^19 ∧ w % 32 = reg ∧ b / 2^26 = 5)
  let offset := w / 32 % 2^14
  if bit then return if offset < 2^13 then pc + 4*offset else pc + 4*offset - 2^16
  return destination (pc+4) b

def slotPC (i : Nat) := originEntryPC+4*i

/-- The bit is the result of the preceding test. The successor must
lead to the next computation or directly to one of the two copies. -/
def edge (pc : Nat) (ws : List Nat) (reg yes no : Nat) (bit : Bool)
    (a b : Option Route) : Option Route := do
  let dst ← branch pc ws reg bit
  if dst = slotPC yes then a else if dst = slotPC no then b else none

def route (c : Context) (x : Input) : Option Route :=
  let miss := some Route.rejected
  let off := some Route.fallback
  let i := edge originSelectPC originSelect 0 94 161 (test c x .missing) miss (some .narrow)
  let t := edge originTxHashPC originTxHash 0 94 156 (test c x .txNe) miss i
  let h := edge originCallHashPC originCallHash 0 94 137 (test c x .callNe) miss t
  let e := edge originEntryHashPC originEntryHash 0 94 113 (test c x .networkNe) miss h
  let p := edge originPointerPC originPointer 0 100 94 (test c x .same) e miss
  let a := edge originCallbackPC originCallback 0 39 52 (test c x .active) off p
  let b := edge (originBodyPC+4) (originBody.drop 1) 8 48 39 (test c x .direct) a off
  edge originEnabledPC originEnabled 0 45 39 (test c x .enabled) b off

def early (c : Context) (x : Input) : Prop :=
  c.enabled = true ∧ x.direct = true ∧ c.active = false

def checked (c : Context) (x : Input) : Prop :=
  DispatchOrigin.slot x.body x.index = some x.address ∧ DispatchOrigin.Matches c x.entry

theorem branches (c : Context) (x : Input) :
    route c x = some (if @decide (early c x) (by unfold early; infer_instance) then
      if @decide (checked c x) (by unfold checked DispatchOrigin.Matches; infer_instance)
      then .narrow else .rejected else .fallback) := by
  have a (v : Bool) (j k : Option Route) :
      edge originEnabledPC originEnabled 0 45 39 v j k = if v then j else k := by cases v <;> rfl
  have b (v : Bool) (j k : Option Route) :
      edge (originBodyPC+4) (originBody.drop 1) 8 48 39 v j k = if v then j else k := by cases v <;> rfl
  have f (v : Bool) (j k : Option Route) :
      edge originCallbackPC originCallback 0 39 52 v j k = if v then j else k := by cases v <;> rfl
  have p (v : Bool) (j k : Option Route) :
      edge originPointerPC originPointer 0 100 94 v j k = if v then j else k := by cases v <;> rfl
  have e (v : Bool) (j k : Option Route) :
      edge originEntryHashPC originEntryHash 0 94 113 v j k = if v then j else k := by cases v <;> rfl
  have h (v : Bool) (j k : Option Route) :
      edge originCallHashPC originCallHash 0 94 137 v j k = if v then j else k := by cases v <;> rfl
  have t (v : Bool) (j k : Option Route) :
      edge originTxHashPC originTxHash 0 94 156 v j k = if v then j else k := by cases v <;> rfl
  have i (v : Bool) (j k : Option Route) :
      edge originSelectPC originSelect 0 94 161 v j k = if v then j else k := by cases v <;> rfl
  simp only [route,a,b,f,p,e,h,t,i,test,decide_eq_true_eq,early,checked,DispatchOrigin.Matches]
  clear a b f p e h t i
  repeat' first | rfl | split
  all_goals simp_all

def expected (c : Context) (x : Input) (path : Route) : Origin :=
  match path with
  | .narrow => if x.index < 2^32 then .directNetworkInstruction (UInt32.ofNat x.index)
    else DispatchOrigin.derived c.journal
  | _ => DispatchOrigin.derived c.journal

theorem agreement (c : Context) (x : Input) :
    ∃ path, route c x = some path ∧ DispatchOrigin.origin c x = some (expected c x path) := by
  refine ⟨_,branches c x,?_⟩
  rw [DispatchOrigin.result]
  simp only [DispatchOrigin.eligible,early,checked,DispatchOrigin.Matches,decide_eq_true_eq]
  repeat' first | rfl | split
  all_goals simp_all [expected] <;> grind

/-- The policy helper receives the discriminant and payload of
Option<u32> in W1 and W2, with the policy in W3. Its result keeps
both padding bytes in the first word and the entire last word. -/
def makePolicy (w1 w2 w3 : Nat) (prior : Raw) : Option (Option Raw) := do
  guard (policyEntry = [0xd10143ff,0xa9047bfd,0x910103fd,0xf90007e8,0xf9000be0,
    0xb9001fe3,0xf90013e4,0xb81ec3a1,0xb81f03a2,0xb85ec3a8,0xaa0803e0,0xaa0003e8,
    0x37000048,0x1400000d,0xf94013e2,0xf9400be0,0xf94007e8])
  let pc ← branch (policyEntryPC+48) (policyEntry.drop 12) 8 (decide (w1 % 2^32 % 2 = 1))
  if pc = policyEntryPC+104 then return none
  guard (pc+12 = policyFieldsPC ∧ policyFields =
    [0xb9401fe9,0xb85f03aa,0xd10033a1,0xb81f83aa,0x381f53a9,0x52800049,0x381f43a9])
  let w9 := w3 % 2^32
  let w10 := w2 % 2^32
  let tag := policyFields[5]! / 32 % 65536
  return some ⟨prior.head / 65536 * 65536 + w9 % 256 * 256 + tag,w10,prior.last⟩

theorem policyFields_ok (i : UInt32) (p : Policy) {prior : Raw} (fit : Fits prior) :
    makePolicy 0 i.toNat (policy p) prior = some none ∧
    ∃ a, makePolicy 1 i.toNat (policy p) prior = some (some a) ∧ Fits a ∧
      Rep a (.invocationPolicy i p) := by
  have small : policy p < 256 := by cases p <;> decide
  have width : i.toNat < 2^32 := i.toNat_lt
  refine ⟨rfl,⟨prior.head / 65536 * 65536 + policy p % 2^32 % 256 * 256 + 2,
    i.toNat % 2^32,prior.last⟩,rfl,?_,?_⟩
  · simp only [Fits] at *
    omega
  · simp only [Rep,Raw.tag]
    omega

/-- The selector's SP is the low end of its 432-byte frame. The BL
to the derived helper places a temporary result at SP+108. -/
def enter (sp : Nat) (m : Data) : Option Data := do
  guard (originEntry.take 5 = [0xd106c3ff,0xa9196ffc,0xa91a7bfd,0x910683fd,0xd102e7a9])
  let a := DispatchNative.save (store (store m 400 (m.reg 28)) 408 (m.reg 27)) 416
  let b := put (put a 29 (sp+416)) 9 (sp+416-185)
  DispatchCapture.exec sp (fun _ => 0) ((originEntry.drop 5).take 8) b

structure Saved (sp : Nat) (m y : Data) : Prop where
  fp : y.reg 29 = sp+416
  derived : y.reg 8 = sp+108
  state : y.reg 0 = m.reg 0
  base : y.slot 40 = sp+231
  out : y.slot 48 = m.reg 8
  tx : y.slot 56 = m.reg 1
  instruction : y.slot 64 = m.reg 2
  index : y.slot 72 = m.reg 3
  flag : y.slot 84 = m.reg 4 % 2^32
  savedState : y.slot 88 = m.reg 0
  x28 : y.slot 400 = m.reg 28
  x27 : y.slot 408 = m.reg 27
  parent : y.slot 416 = m.reg 29
  lr : y.slot 424 = m.reg 30

theorem saved (sp : Nat) (m : Data) : ∃ y, enter sp m = some y ∧ Saved sp m y := by
  let y := (enter sp m).getD m
  refine ⟨y,rfl,rfl,rfl,rfl,?_,rfl,rfl,rfl,rfl,rfl,rfl,rfl,rfl,rfl,rfl⟩
  change sp+416-185 = sp+231
  omega

def place (m : Data) (a : Raw) : Data := store (store m 108 a.low) 116 a.last

/-- Execute the two identical fallback copies. The B following each
copy must reach the common epilogue at slot 178. -/
def copyOut (pc : Nat) (ws : List Nat) (m : Data) : Option (Nat × Raw) := do
  guard (ws.take 5 = [0xf9401be9,0xf846c3e8,0xf9000128,0xb94077e8,0xb9000928])
  let b ← ws[5]?
  guard (b / 2^26 = 5 ∧ destination (pc+20) b = slotPC 178)
  return (m.slot 48,unpack (m.slot 108) (m.slot 116 % 2^32))

theorem copies {sp : Nat} {m y : Data} (keep : Saved sp m y)
    {a : Raw} (fit : Fits a) :
    copyOut originFallbackPC originFallback (place y a) = some (m.reg 8,a) ∧
    copyOut originRejectedPC originRejected (place y a) = some (m.reg 8,a) := by
  have h : some (y.slot 48,unpack a.low (a.last % 2^32)) = some (m.reg 8,a) := by
    rw [Nat.mod_eq_of_lt fit.2.2,unpack_low fit,keep.out]
  exact ⟨h,h⟩

/-- STUR and LDUR shuttle Result<u32,_> through three distinct spill
slots. W9 carries the upper word of the derived origin into the default
argument of map_or. Relative offsets are measured from this frame. -/
def pass (sp : Nat) (m : Data) (x0 : Nat) : Option Data := do
  guard ((originSelect.drop 4).take 13 =
    [0xf94017ea,0xf9401be8,0xf8089140,0xf8489149,0xf8061149,0xf8461149,
     0xf8091149,0xf8491140,0xf846c3e9,0xd10083a1,0xf8099149,0xb94077e9,0xb81e83a9])
  let n := put (put m 10 (m.slot 40)) 8 (m.slot 48)
  let q := n.reg 10 - sp
  let a := store n (q+137) x0
  let b := store a (q+97) (a.slot (q+137))
  let c := store b (q+145) (b.slot (q+97))
  let d := put (put c 0 (c.slot (q+145))) 1 (c.reg 29-32)
  let e := store d (q+153) (d.slot 108)
  return store e (e.reg 29-sp-24) (e.slot 116 % 2^32)

def argument (sp : Nat) (d : Data) : Raw :=
  unpack (d.slot (d.reg 1-sp)) (d.slot (d.reg 1-sp+8))

theorem passed {sp : Nat} {m y : Data} (keep : Saved sp m y)
    {a : Raw} (fit : Fits a) (x0 : Nat) :
    ∃ d, pass sp (place y a) x0 = some d ∧ d.reg 0 = x0 ∧ d.reg 1 = sp+384 ∧
      d.reg 8 = m.reg 8 ∧ argument sp d = a := by
  have base : y.slot 40 - sp = 231 := by rw [keep.base]; omega
  have ptr : y.reg 29 - 32 = sp+384 := by rw [keep.fp]; omega
  have tail : y.reg 29 - sp - 24 = 392 := by rw [keep.fp]; omega
  let d := (pass sp (place y a) x0).getD y
  have addr : d.reg 1 = sp+384 := ptr
  refine ⟨d,rfl,?_,addr,keep.out,?_⟩
  · simp [d,pass,guard,store,put,place,originSelect]
  · unfold argument
    rw [addr,Nat.add_sub_cancel_left]
    have low : d.slot 384 = a.low := by
      simp [d,pass,guard,store,put,place,base,tail,originSelect]
    have hi : d.slot 392 = a.last := by
      simp [d,pass,guard,store,put,place,base,tail,originSelect,Nat.mod_eq_of_lt fit.2.2]
    rw [low,show 384+8 = (392:Nat) by decide,hi,unpack_low fit]

def Edges : Prop :=
  DispatchCapture.originPC = originEntryPC ∧
  DispatchCapture.target originEntryPC originEntry 13 derivedEntryPC = some derivedEntryPC ∧
  originBody[0]? = some 0xb94057e8 ∧ originSelect[2]? = some 0xf94027e0 ∧
  DispatchCapture.target originSelectPC originSelect 3 tryIndexPC = some tryIndexPC ∧
  DispatchCapture.target originSelectPC originSelect 17 mapOrPC = some mapOrPC ∧
  originSelect[18]?.map (destination (originSelectPC+72)) = some (slotPC 178) ∧
  originSelectPC+76 = slotPC 178

theorem edges : Edges := by unfold Edges; decide +kernel

def leave (sp : Nat) (m : Data) : Option (Nat × Data) := do
  guard (originSelect.drop 19 = [0xa95a7bfd,0xa9596ffc,0x9106c3ff,0xd65f03c0])
  return (sp+432,put (put (DispatchNative.restore m 416) 28 (m.slot 400)) 27 (m.slot 408))

theorem restored {sp : Nat} {m y : Data} (keep : Saved sp m y) (a : Raw) :
    ∃ out, leave sp (place y a) = some (sp+432,out) ∧ out.reg 29 = m.reg 29 ∧
        out.reg 30 = m.reg 30 ∧ out.reg 28 = m.reg 28 ∧ out.reg 27 = m.reg 27 :=
  ⟨put (put (DispatchNative.restore (place y a) 416) 28 (y.slot 400)) 27 (y.slot 408),
    rfl,keep.parent,keep.lr,keep.x28,keep.x27⟩

#print axioms branches
#print axioms agreement
#print axioms policyFields_ok
#print axioms saved
#print axioms copies
#print axioms passed
#print axioms edges
#print axioms restored
end Fastpq.Security.DispatchDecision
