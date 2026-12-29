import FastpqDispatchDecision
import FastpqDispatchGuardWords
import FastpqDispatchSlice

/-! The original signed item in the native lifecycle selector. This is
the Instructions arm of Executable. The Batch arm has a different slice
type and remains outside these instruction windows. Model the getter,
enumerated index, nullable slice result, is_some_and and pointer comparison
on arbitrary represented objects. The entrypoint hash call separates
the lookup and comparison. Its result does not enter the comparison.
TODO: derive the representation, private stack, imported helper targets
and hash return contract from the loaded program. -/

-- Rust: crates/iroha_core/src/state/trigger_lifecycle.rs::pub(crate) fn direct_trigger_lifecycle_origin(
-- Rust: crates/iroha_data_model/src/transaction/signed.rs::pub fn instructions(&self)
-- Rust: crates/iroha_primitives/src/const_vec.rs::impl<T> Deref for ConstVec<T>
namespace Fastpq.Security.DispatchSlot
open DispatchGuardWords
open DispatchOriginWords (originPointerPC originPointer)
open DispatchDecision (Saved slotPC)
open DispatchCapture (exec target)
open DispatchNative (Data put destination)
open DispatchOrigin (Context Input)
open DispatchCopy (Bytes word)
open AuthenticatedExecution (Evidence)
set_option maxRecDepth 10000
set_option maxHeartbeats 170000

/-- Intra-object calls and jumps at the Core object offsets. Calls 73
and 75 use external symbols. Slots 92 and 93 consume the returned bit. -/
def Edges : Prop :=
  bodyLoadPC = slotPC 52 ∧ slotCheckPC = slotPC 86 ∧
  target bodyLoadPC bodyLoad 1 instructionsPC = some instructionsPC ∧
  target instructionsPC instructions 2 payloadBodyPC = some payloadBodyPC ∧
  bodyLoad[21]? = some 0x94000000 ∧ bodyLoad[23]? = some 0x94000000 ∧
  bodyLoad[25]?.map (destination (bodyLoadPC+100)) = some slotCheckPC ∧
  target slotCheckPC slotCheck 2 entryHashPC = some entryHashPC ∧
  target slotCheckPC slotCheck 5 ptrSomePC = some ptrSomePC ∧
  target ptrSomePC ptrSome 12 ptrEqPC = some ptrEqPC ∧
  slotCheckPC+24 = originPointerPC

theorem edges : Edges := by unfold Edges; decide +kernel

/-- MOV X8,#2^63, ADD, SUBS and CSEL HS. Values below the high-bit
threshold select variant 3. The addition wraps modulo the register width. -/
def discriminant (x10 : Nat) : Nat :=
  if 2^63 ≤ x10 then (x10 + 2^63) % 2^64 else 3

theorem instructions_iff (m : Bytes) (p : Nat) :
    discriminant (word m p) = 0 ↔ word m p = 2^63 := by
  have range := DispatchCopy.word_lt m p
  unfold discriminant
  split <;> omega

/-- SignedTransaction passes X0 unchanged to TransactionPayload. The
latter returns the executable reference by adding the field offset. -/
private def loadPayload (sp : Nat) (read tag : Nat → Nat) (y : Data) : Option Data := do
  let a ← exec sp read (bodyLoad.take 1) y
  guard (instructions = [0xa9bf7bfd,0x910003fd,0x94000000,0xa8c17bfd,0xd65f03c0] ∧
    payloadBody[1]? = some 0xd65f03c0)
  let b ← exec sp read (payloadBody.take 1) a
  let c ← exec sp read ((bodyLoad.drop 2).take 2) b
  guard ((bodyLoad.drop 4).take 6 =
    [0xd2f00008,0x8b080148,0xd2f0000b,0x52800069,0xeb0b014a,0x9a892108])
  exec sp read ((bodyLoad.drop 10).take 1) (put c 8 (tag (c.reg 10)))

def decode (sp : Nat) (m : Bytes) (y : Data) :=
  loadPayload sp (word m) discriminant y

private def vectorCode (sp : Nat) (m : Bytes) (a : Data) : Option Data := do
  let cbz ← bodyLoad[11]?
  guard (cbz / 2^24 = 0xb4 ∧ cbz % 32 = 8)
  let pc := 11 + cbz/32%2^19
  guard (pc = 19)
  exec sp (word m) ((bodyLoad.drop pc).take 2) a

private def takeVector (sp : Nat) (m : Bytes) (a : Data) : Option Data :=
  if a.reg 8 = 0 then vectorCode sp m a else none

def vector (sp : Nat) (m : Bytes) (y : Data) :=
  (decode sp m y).bind (takeVector sp m)

private theorem arm (sp : Nat) (m : Bytes) (a : Data) :
    takeVector sp m a =
      (if a.reg 8 = 0 then some (put (put a 8 (a.slot 24)) 0 (a.slot 24+8)) else none) := by
  unfold takeVector
  split <;> rfl

private theorem loaded (sp : Nat) (read tag : Nat → Nat) (y : Data) :
    ∃ a, loadPayload sp read tag y = some a ∧
      a.reg 8 = tag (read (y.slot 56+160)) ∧
      a.slot 24 = y.slot 56+160 ∧ a.slot 56 = y.slot 56 ∧
      a.slot 64 = y.slot 64 ∧ a.slot 72 = y.slot 72 := by
  let p := y.slot 56+160
  let t := put y 0 (y.slot 56)
  let b := put t 0 p
  let c := put (DispatchNative.store b 24 p) 10 (read p)
  let n := tag (read p)
  let a := DispatchNative.store (put c 8 n) 32 n
  exact ⟨a,rfl,rfl,rfl,rfl,rfl,rfl⟩

private theorem decoded (sp : Nat) (m : Bytes) (y : Data) :
    ∃ a, decode sp m y = some a ∧
      a.reg 8 = discriminant (word m (y.slot 56+160)) ∧
      a.slot 24 = y.slot 56+160 ∧ a.slot 56 = y.slot 56 ∧
      a.slot 64 = y.slot 64 ∧ a.slot 72 = y.slot 72 :=
  loaded sp (word m) discriminant y

theorem vector_iff (sp : Nat) (m : Bytes) (y : Data) :
    (vector sp m y).isSome = true ↔ word m (y.slot 56+160) = 2^63 := by
  obtain ⟨a,got,reg,_⟩ := decoded sp m y
  simp only [vector,got,Option.bind_some,arm,reg,instructions_iff]
  split <;> simp_all

/-- SUBS X8,X1,X0 and CSET W0,EQ compare the two addresses. The
captured candidate precedes the submitted slot at the closure call. -/
def pointerEq (candidate submitted : Nat) : Option Nat := do
  guard (DispatchGuardWords.ptrEq = [0xeb000028,0x1a9f17e0,0xd65f03c0])
  return if (submitted + 2^64 - candidate) % 2^64 = 0 then 1 else 0

private def someArm (m : Data) (flag : Nat) : Option Bool := do
  let pc ← DispatchCapture.branch ptrSome 8 flag
  let stored ← if pc = 10 then do
      let args ← exec 0 (fun _ => 0) ((ptrSome.drop pc).take 2) m
      let w0 ← pointerEq (args.reg 0) (args.reg 1)
      guard ((ptrSome.drop 13).take 2 = [0x381ff3a0,0x14000003])
      pure (w0 % 256)
    else do
      guard (pc = 15 ∧ (ptrSome.drop pc).take 2 = [0x381ff3bf,0x14000001])
      pure 0
  guard (ptrSome.drop 17 = [0x385ff3a8,0x12000100,0xa9427bfd,0x9100c3ff,0xd65f03c0])
  return decide (stored % 2 = 1)

/-- The None arm skips the closure. A null submitted slot therefore
fails even if the candidate register is also zero. -/
def someAnd (submitted candidate : Nat) : Option Bool := do
  let empty : Data := ⟨fun _ => 0,fun _ => 0⟩
  guard (ptrSome.take 3 = [0xd100c3ff,0xa9027bfd,0x910083fd] ∧
    (ptrSome.drop 6).take 2 = [0xf1000108,0x9a9f07e8])
  let s ← exec 0 (fun _ => 0) ((ptrSome.drop 3).take 3) (put (put empty 0 submitted) 1 candidate)
  someArm s (if s.reg 8 = 0 then 0 else 1)

theorem sameAddress (submitted candidate : Nat)
    (width : submitted < 2^64) (addr : candidate < 2^64) :
    someAnd submitted candidate = some (decide (submitted ≠ 0 ∧ submitted = candidate)) := by
  let empty : Data := ⟨fun _ => 0,fun _ => 0⟩
  let frame := (exec 0 (fun _ => 0) ((ptrSome.drop 3).take 3)
    (put (put empty 0 submitted) 1 candidate)).getD empty
  change someArm frame (if submitted = 0 then 0 else 1) = _
  by_cases lost : submitted = 0
  · simp only [lost,↓reduceIte]
    rfl
  have eq : pointerEq candidate submitted = some (if submitted = candidate then 1 else 0) := by
    have iff : (submitted + 2^64 - candidate) % 2^64 = 0 ↔ submitted = candidate := by omega
    change some (if (submitted + 2^64 - candidate) % 2^64 = 0 then 1 else 0) = _
    simp only [iff]
  have arm : someArm frame 1 =
      (pointerEq candidate submitted).map (fun w => decide (w % 256 % 2 = 1)) := rfl
  simp only [lost,↓reduceIte,arm,eq]
  by_cases same : submitted = candidate
  · subst candidate
    simp [lost]
  · simp [same]

/-- The executable's first word is a niche discriminant. Its Instructions
field starts eight bytes later and contains the data address and length. -/
structure Layout (m : Bytes) (tx base len : Nat) : Prop where
  tag : word m (tx+160) = 2^63
  vec : DispatchSlice.Vec m (tx+168) base len
  ptr : base ≠ 0
  limit : base+16*len < 2^64
  room : tx+184 ≤ 2^64

/-- Enter the Instructions arm and call ConstVec::deref followed by
slice::get. X2 is loaded from the saved index slot. The nullable result
is spilled at SP+120 before calling hash_as_entrypoint. -/
def request (sp : Nat) (m : Bytes) (y : Data) : Option Data := do
  let v ← vector sp m y
  let (data,len) ← DispatchSlice.deref m (v.reg 0)
  let args ← exec sp (word m) ((bodyLoad.drop 22).take 1) (put (put v 0 data) 1 len)
  let submitted ← DispatchSlice.get (args.reg 0) (args.reg 1) (args.reg 2)
  let frame ← exec sp (word m) ((bodyLoad.drop 24).take 1) (put args 0 submitted)
  exec sp (word m) (slotCheck.take 2) frame

/-- Only the two private slots are needed after the hash call. The
temporary hash buffer starts at SP+133, beyond both pointer spills. -/
def resume (sp : Nat) (z : Data) : Option Bool := do
  let args ← exec sp (fun _ => 0) ((slotCheck.drop 3).take 2) z
  someAnd (args.reg 0) (args.reg 1)

def test (sp : Nat) (m : Bytes) (y : Data) : Option Bool :=
  (request sp m y).bind (resume sp)

variable {sp : Nat} {a y : Data} {m : Bytes} {base len : Nat}

theorem requested (saved : Saved sp a y) (layout : Layout m (a.reg 1) base len)
    (idx : a.reg 3 < 2^64) :
    ∃ q, request sp m y = some q ∧ q.reg 0 = a.reg 1 ∧ q.reg 8 = sp+133 ∧
      q.slot 64 = a.reg 2 ∧
      q.slot 120 = (if a.reg 3 < len then base+16*a.reg 3 else 0) := by
  obtain ⟨z,got,tag,body,tx,candidate,index⟩ := decoded sp m y
  rw [saved.tx,layout.tag] at tag
  have zero : z.reg 8 = 0 := tag.trans (by decide +kernel)
  let v := put (put z 8 (z.slot 24)) 0 (z.slot 24+8)
  have vec : vector sp m y = some v := by
    simp only [vector,got,Option.bind_some,arm,zero,↓reduceIte,v]
  have arg : v.reg 0 = a.reg 1 + 168 := by
    change z.slot 24 + 8 = _
    rw [body,saved.tx]
  let args := put (put (put v 0 base) 1 len) 2 (a.reg 3)
  have loaded : exec sp (word m) ((bodyLoad.drop 22).take 1) (put (put v 0 base) 1 len) =
      some args := by
    change some (put (put (put v 0 base) 1 len) 2 (z.slot 72)) = _
    rw [index,saved.index]
  let pointer := if a.reg 3 < len then base+16*a.reg 3 else 0
  have lookup : DispatchSlice.get (args.reg 0) (args.reg 1) (args.reg 2) = some pointer :=
    DispatchSlice.get_ok base len (a.reg 3) layout.ptr layout.limit idx
  have slice := DispatchSlice.deref_ok layout.vec
  simp only [request,vec,bind,Option.bind_some,arg,slice,loaded,lookup]
  let frame := DispatchNative.store (put args 0 pointer) 120 pointer
  exact ⟨put (put frame 0 (z.slot 56)) 8 (sp+133),rfl,tx.trans saved.tx,rfl,
    candidate.trans saved.instruction,rfl⟩

theorem compared (saved : Saved sp a y) (layout : Layout m (a.reg 1) base len)
    (addr : a.reg 2 < 2^64) (idx : a.reg 3 < 2^64) :
    ∃ q, request sp m y = some q ∧ q.reg 0 = a.reg 1 ∧ q.reg 8 = sp+133 ∧
      ∀ z : Data, z.slot 64 = q.slot 64 → z.slot 120 = q.slot 120 →
        resume sp z = some (decide (a.reg 3 < len ∧ base+16*a.reg 3 = a.reg 2)) := by
  obtain ⟨q,req,tx,buf,candidate,slot⟩ := requested saved layout idx
  refine ⟨q,req,tx,buf,?_⟩
  intro z original submitted
  change someAnd (z.slot 120) (z.slot 64) = _
  rw [submitted,original,candidate,slot]
  have room := layout.limit
  have pos := layout.ptr
  by_cases yes : a.reg 3 < len
  · simp [yes,sameAddress (base+16*a.reg 3) _ (by omega) addr,pos]
  · simp [yes,sameAddress 0 _ (by decide) addr]

theorem agreement (saved : Saved sp a y) (layout : Layout m (a.reg 1) base len)
    (addr : a.reg 2 < 2^64) (idx : a.reg 3 < 2^64) (c : Context) (x : Input)
    (body : x.body = .instructions base len) (candidate : a.reg 2 = x.address)
    (index : a.reg 3 = x.index) :
    test sp m y = some (DispatchOrigin.test c x .same) := by
  obtain ⟨q,ran,_,_,ok⟩ := compared saved layout addr idx
  rw [test,ran,Option.bind_some,ok q rfl rfl,DispatchOrigin.test,body,← candidate,← index]
  by_cases hit : a.reg 3 < len <;> simp [DispatchOrigin.slot,hit]

variable {d : Evidence}

theorem singleton (single : d.tx.payload.instructions = [.transfer d.action])
    (saved : Saved sp a y) (layout : Layout m (a.reg 1) base 1) (item : a.reg 2 = base)
    (index : a.reg 3 = 0) (c : Context) :
    test sp m y = some true ∧ DispatchOrigin.test c (DispatchOrigin.input d base a.reg) .same = true := by
  have width : a.reg 2 < 2^64 := by have := layout.limit; omega
  have idx : a.reg 3 < 2^64 := by omega
  have same := agreement saved layout width idx c (DispatchOrigin.input d base a.reg)
    (by simp [DispatchOrigin.input,single]) rfl rfl
  have hit : DispatchOrigin.test c (DispatchOrigin.input d base a.reg) .same = true := by
    simp [DispatchOrigin.test,DispatchOrigin.input,DispatchOrigin.slot,single,index,item]
  exact ⟨by rw [same,hit],hit⟩

/-- The first successor is entrypoint verification. A failed comparison
branches to the rejection code without checking the entrypoint. -/
theorem next (bit : Bool) :
    DispatchDecision.branch originPointerPC originPointer 0 bit =
      some (if bit then slotPC 100 else slotPC 94) := by
  cases bit <;> rfl

def Verified (d : Evidence) : Prop :=
  Edges ∧
  (∀ sp m y, (vector sp m y).isSome = true ↔ word m (y.slot 56+160) = 2^63) ∧
  (∀ bit, DispatchDecision.branch originPointerPC originPointer 0 bit =
    some (if bit then slotPC 100 else slotPC 94)) ∧
  (∀ {sp : Nat} {a y : Data} {m : Bytes} {base len : Nat}, Saved sp a y →
    Layout m (a.reg 1) base len → a.reg 2 < 2^64 → a.reg 3 < 2^64 →
    ∀ (c : Context) (x : Input), x.body = .instructions base len →
      a.reg 2 = x.address → a.reg 3 = x.index →
      test sp m y = some (DispatchOrigin.test c x .same)) ∧
  (∀ {sp : Nat} {a y : Data} {m : Bytes} {base : Nat}, Saved sp a y →
    Layout m (a.reg 1) base 1 → a.reg 2 = base → a.reg 3 = 0 → ∀ c : Context,
      test sp m y = some true ∧
      DispatchOrigin.test c (DispatchOrigin.input d base a.reg) .same = true)

theorem verified (single : d.tx.payload.instructions = [.transfer d.action]) : Verified d :=
  ⟨edges,vector_iff,next,@agreement,fun saved layout item idx c => singleton single saved layout item idx c⟩

#print axioms edges
#print axioms instructions_iff
#print axioms vector_iff
#print axioms sameAddress
#print axioms requested
#print axioms compared
#print axioms agreement
#print axioms singleton
#print axioms next
#print axioms verified
end Fastpq.Security.DispatchSlot
