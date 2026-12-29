import FastpqDispatchCaller

/-! Stack construction and copying of the metered closure in arm64 Core.
Windows are addressed by the PC of their first word. Calls through
unresolved external symbols and the intervening lifecycle operations
have separate contracts. -/

-- Rust: crates/iroha_core/src/executor.rs::fn execute_metered_instructions(
-- Rust: crates/iroha_core/src/state/trigger_lifecycle.rs::pub(crate) fn with_trigger_lifecycle_origin<
namespace Fastpq.Security.DispatchCapture
open DispatchNative
set_option maxRecDepth 8192
set_option maxHeartbeats 600000

def setupPC : Nat := 0x86ad628
def setup : List Nat :=
  [0xf94187e0, 0xf94167e8, 0xf940efe9, 0xf94177ea, 0xf94173eb, 0x910ce3ec,
   0x914007e2, 0x9126e042, 0xf90cdfec, 0xf90ce3eb, 0xf90ce7ea, 0xf90cebe9,
   0x913463e9, 0xf90cefe9, 0xf9400108, 0x91400be1, 0x91124021, 0xf9124be8,
   0xb9593fe8, 0xb9249be8, 0x914007e8, 0x91250108, 0x94000000]

def lifeEntryPC : Nat := 0x9517a4
def lifeEntry : List Nat :=
  [0xa9be6ffc, 0xa9017bfd, 0x910043fd, 0xd10903ff, 0xf90023e8, 0xf90027e0,
   0xf9002be1, 0xf9002fe2]

def lifeCheckPC : Nat := 0x95183c
def lifeCheck : List Nat :=
  [0x394273e8, 0x53001d08, 0x7103fd08, 0x9a9f07e8, 0x37000048, 0x1400000b]

def lifeDirectPC : Nat := 0x95187c
def lifeDirect : List Nat :=
  [0xf9402fe1, 0x381bf3bf, 0x9101a3e0, 0xf9001be0, 0x52800508, 0xaa0803e2,
   0x94000000, 0xf9401be0, 0xf94023e8, 0xf94027e1, 0x94000000, 0x140000b3]

def lifeCatchPC : Nat := 0x95190c
def lifeCatch : List Nat :=
  [0xf9402fe1, 0x381bf3bf, 0xd10403a0, 0xf90013e0, 0x52800508, 0xaa0803e2,
   0x94000000, 0xf94027e8, 0xf94013e1, 0xf81283a8, 0x910483e0, 0xf90017e0,
   0x52800608, 0xaa0803e2, 0x94000000, 0xf94017e0, 0x9102a3e8, 0x94000000]

def lifeResultPC : Nat := 0x951a00
def lifeResult : List Nat :=
  [0xf94057e9, 0xd2800008, 0xb1000929, 0x9a9f1508, 0x37000048, 0x1400000e,
   0xf94027e8, 0x381be3bf, 0x52800029, 0x381bc3a9, 0xf9405bea, 0xf9405fe9,
   0xf81a83aa, 0xf81b03a9, 0xf950b508, 0xf9000be8, 0x92400908, 0xb40002a8,
   0x14000019, 0x381bd3bf, 0x9102a3e1, 0xd10343a0, 0xf90003e0, 0x52800f08,
   0xaa0803e2, 0xf90007e2, 0x94000000, 0xf94023e0, 0xf94003e1, 0xf94007e2,
   0x94000000, 0x381bd3bf, 0x381be3bf, 0x14000001, 0x910903ff, 0xa9417bfd,
   0xa8c26ffc, 0xd65f03c0]

def lifeResumePC : Nat := 0x951b74
def lifeResume : List Nat := [0x17ffffc5]

/-- The two direct branches skip both result copies and reach the shared epilogue. -/
theorem directResume :
    lifeDirect[11]?.map (destination (lifeDirectPC+44)) = some lifeResumePC ∧
    lifeResume[0]?.map (destination lifeResumePC) = some (lifeResultPC+34*4) := by
  exact ⟨rfl,rfl⟩

def thunkPC : Nat := 0x5544188
def thunk : List Nat :=
  [0xd10143ff, 0xa9047bfd, 0x910103fd, 0xf9000be8, 0xaa0003e1, 0xf90007e1,
   0x910063e0, 0xf90003e0, 0x52800508, 0xaa0803e2, 0x94000000, 0xf94003e0,
   0xf94007e9, 0xf9400be8, 0xf9401521, 0x94000000, 0xa9447bfd, 0x910143ff,
   0xd65f03c0]

def meterOriginPC : Nat := 0x86ac518
def meterOrigin : List Nat :=
  [0x914007ea, 0x9124d14a, 0xf90167ea]

def meterSpillPC : Nat := 0x86ac530
def meterSpill : List Nat :=
  [0xf90173e0, 0xf90187e1, 0xf90177e2, 0xf9018fe3, 0xf9017be4, 0xf9017fe5,
   0xf9018be6, 0xf9019fe7]

/-- Reload the fee input and capture its transaction at SP+816. -/
def meterFeePC : Nat := 0x86ac5a0
def meterFee : List Nat :=
  [0xf9418be6, 0xf9418fe3, 0xf94193e8, 0x394200c9, 0xb9032fe9, 0xf9400069,
   0xf9019be9]

-- Rust: crates/iroha_core/src/executor.rs::pub(crate) fn transaction(&self) -> &'a SignedTransaction
def feeTransactionPC : Nat := 0x84313bc
def feeTransaction : List Nat := [0xf9400000, 0xd65f03c0]

-- Rust: crates/iroha_core/src/executor.rs::pub(crate) fn new(transaction: &'a SignedTransaction)
def feeNewPC : Nat := 0x84316b4
def feeNew : List Nat :=
  [0xd10243ff, 0xa9087bfd, 0x910203fd, 0xf9000be8, 0xf90007e0, 0x9100e3e0,
   0xf9001fff, 0x910083e8, 0x94000000, 0xd100c3a8, 0xf9000fe8, 0x94000000,
   0xf94007e0, 0xf9400be8, 0xf9400fe1, 0xf9000100, 0x3dc00be0, 0x3c808100,
   0xf9401be9, 0xf9000d09, 0x91008100, 0x52800608, 0xaa0803e2, 0x94000000,
   0xa9487bfd, 0x910243ff, 0xd65f03c0]

def feeCellPC : Nat := 0x789dc50
def feeCell : List Nat :=
  [0xd10083ff, 0xaa0803e9, 0x3dc00000, 0x3d8003e0, 0xf9400808, 0xf9000be8,
   0x3dc003e0, 0x3d800120, 0xf9400be8, 0xf9000928, 0x910083ff, 0xd65f03c0]

def feeOncePC : Nat := 0x650e514
def feeOnce : List Nat :=
  [0xd10243ff, 0xa9087bfd, 0x910203fd, 0xf90007e8, 0xd100c3a1, 0xf81d03bf,
   0x910083e0, 0xf9000be0, 0x52800608, 0xaa0803e2, 0xf9000fe2, 0x94000000,
   0xf94007e0, 0xf9400be1, 0xf9400fe2, 0x94000000, 0xa9487bfd, 0x910243ff,
   0xd65f03c0]

def iterNextPC : Nat := 0x86acae4
def iterNext : List Nat :=
  [0x9133c3e0, 0x94000000]

def iterSpillPC : Nat := 0x86acaec
def iterSpill : List Nat :=
  [0xf900f3e0, 0xf900f7e1, 0x14000001, 0xf940f7e8, 0xf940f3e9, 0xf90687e9,
   0xf9068be8, 0xf9468be8, 0xf1000108, 0x9a9f07e8, 0x37000048, 0x1400000d,
   0xf9419be1, 0xf94187e0, 0xf94687e8, 0xf9068fe8, 0xf9468be2, 0xf900efe2]

def originCallPC : Nat := 0x86ad600
def originCall : List Nat :=
  [0xf94187e0, 0xf9419be1, 0xf940efe2, 0xf9468fe3, 0x914007e8, 0x9124d108,
   0x52800029, 0x12000124, 0x94000000, 0x14000001]


/-- Interpret the straight-line register and stack transfers between
control instructions. Slots are byte offsets from the local frame base.
The full-width and half-width accesses here are to disjoint objects.
Loads via a general register have an explicit input word map. -/
abbrev Heap := Nat → Nat

def step (sp : Nat) (h : Heap) (w : Nat) (m : Data) : Option Data := do
  let d := w % 32
  let n := w / 32 % 32
  let imm := w / 1024 % 4096
  let get := fun off => if n = 31 then m.slot off else h (m.reg n + off)
  if w / 2^22 = 0xf9400000 / 2^22 then
    return put m d (get (8*imm))
  if w / 2^22 = 0x39400000 / 2^22 then
    return put m d (get imm % 256)
  if w / 2^22 = 0xb9400000 / 2^22 then
    return put m d (get (4*imm) % 2^32)
  if w / 2^22 = 0xf9000000 / 2^22 then
    guard (n = 31)
    return store m (8*imm) (m.reg d)
  if w / 2^22 = 0xb9000000 / 2^22 then
    guard (n = 31)
    return store m (4*imm) (m.reg d % 2^32)
  if w / 2^23 = 0x91000000 / 2^23 then
    let x := if n = 31 then sp else m.reg n
    return put m d (x + if w / 2^22 % 2 = 1 then imm * 4096 else imm)
  if w / 2^21 = 0x52800000 / 2^21 then
    return put m d (w / 32 % 65536)
  match w with
  | 0xaa0003e1 => return put m 1 (m.reg 0)
  | 0xaa0803e2 => return put m 2 (m.reg 8)
  | 0x12000124 => return put m 4 (m.reg 9 % 2)
  | 0x14000001 => return m
  | 0x381bf3bf => return store m (m.reg 29 - sp - 65) 0
  | 0xd10403a0 => return put m 0 (m.reg 29 - 256)
  | 0xf81283a8 => return store m (m.reg 29 - sp - 216) (m.reg 8)
  | _ => none

def exec (sp : Nat) (h : Heap) : List Nat → Data → Option Data
  | [], m => some m
  | w::ws, m => (step sp h w m).bind (exec sp h ws)

/-- Read through the relocation, at the index of the BL itself. -/
def target (pc : Nat) (ws : List Nat) (i dst : Nat) : Option Nat := do
  let w ← ws[i]?
  let word ← relocate w (pc+4*i) dst
  return destination (pc+4*i) word

def originPC : Nat := 0x66f1a58
def catchPC : Nat := 0x2d42f3c

theorem destinations :
    target originCallPC originCall 8 originPC = some originPC ∧
    target setupPC setup 22 lifeEntryPC = some lifeEntryPC ∧
    target lifeDirectPC lifeDirect 10 DispatchCaller.callerPC = some DispatchCaller.callerPC ∧
    target lifeCatchPC lifeCatch 17 catchPC = some catchPC ∧
    target thunkPC thunk 15 DispatchCaller.callerPC = some DispatchCaller.callerPC := by
  exact ⟨rfl,rfl,rfl,rfl,rfl⟩

/-- At the meter entry x4,x5 hold the signed slice. x7 carries optional
attachment custody. The origin output is at an unaligned byte offset. -/
structure Spilled (sp : Nat) (r : Heap) (a : Heap) : Prop where
  origin : a 712 = sp+6452
  executor : a 736 = r 0
  state : a 776 = r 1
  signer : a 744 = r 2
  first : a 752 = r 4
  count : a 760 = r 5
  custody : a 824 = r 7

theorem spills (sp : Nat) (h r a : Heap) :
    ∃ m, exec sp h (meterOrigin ++ meterSpill) ⟨r,a⟩ = some m ∧ Spilled sp r m.slot := by
  let run := exec sp h (meterOrigin ++ meterSpill) ⟨r,a⟩
  refine ⟨run.getD ⟨r,a⟩, ?_, ?_⟩
  · rfl
  constructor
  · change sp + 4096 + 2356 = sp + (4096+2356)
    exact Nat.add_assoc ..
  all_goals rfl

theorem enumerator (sp : Nat) (h : Heap) (m : Data) :
    ∃ x, exec sp h (iterNext.take 1) m = some x ∧ x.reg 0 = sp+3312 ∧
      iterNext[1]? = some 0x94000000 := by
  exact ⟨put m 0 (sp+3312),rfl,rfl,rfl⟩

/-- The conditional tests x1 (the item pointer) rather than x0 (the
index). A missing item jumps over both the capture and the handler. -/
def branch (ws : List Nat) (i x : Nat) : Option Nat := do
  let w ← ws[i]?
  let fall ← ws[i+1]?
  guard (w = 0x37000048 ∧ fall / 2^26 = 5)
  if x % 2 = 1 then return i + (w / 32 % 2^14)
  return i + 1 + fall % 2^26

def following (sp : Nat) (h : Heap) (m : Data) : Option (Nat × Data) := do
  let x ← exec sp h (iterSpill.take 8) m
  guard (iterSpill[8]? = some 0xf1000108 ∧ iterSpill[9]? = some 0x9a9f07e8)
  let y := put x 8 (if x.reg 8 = 0 then 0 else 1)
  let pc ← branch iterSpill 10 (y.reg 8)
  if pc = 12 then return (18, ← exec sp h (iterSpill.drop 12) y)
  return (pc,y)

theorem exhausted (sp : Nat) (h : Heap) (m : Data) (no : m.reg 1 = 0) :
    (following sp h m).map Prod.fst = some 24 := by
  let x := (exec sp h (iterSpill.take 8) m).getD m
  have ran : exec sp h (iterSpill.take 8) m = some x := rfl
  have v : x.reg 8 = 0 := no
  unfold following
  rw [ran]
  simp only [Option.bind_eq_bind, Option.bind_some]
  simp only [v]
  rfl

theorem item (sp : Nat) (h : Heap) (m : Data) (live : m.reg 1 ≠ 0) :
    ∃ x, following sp h m = some (18,x) ∧ x.slot 3352 = m.reg 0 ∧ x.slot 472 = m.reg 1 ∧
      x.slot 816 = m.slot 816 ∧ ∀ r, Spilled sp r m.slot → Spilled sp r x.slot := by
  let x := (exec sp h (iterSpill.take 8) m).getD m
  have ran : exec sp h (iterSpill.take 8) m = some x := rfl
  have v : x.reg 8 ≠ 0 := live
  refine ⟨(exec sp h (iterSpill.drop 12) (put x 8 1)).getD x, ?_, rfl, rfl, rfl, ?_⟩
  · unfold following
    rw [ran]
    simp only [Option.bind_eq_bind, Option.bind_some]
    simp only [v, ↓reduceIte]
    rfl
  · intro r p
    exact ⟨p.origin,p.executor,p.state,p.signer,p.first,p.count,p.custody⟩

/-- Registers at direct_trigger_lifecycle_origin. The output structure
occupies 12 bytes beginning at SP+0x1934. -/
theorem origin (sp : Nat) (h : Heap) (m : Data) :
    ∃ x, exec sp h (originCall.take 8) m = some x ∧
      x.reg 0 = m.slot 776 ∧ x.reg 1 = m.slot 816 ∧
      x.reg 2 = m.slot 472 ∧ x.reg 3 = m.slot 3352 ∧
      x.reg 4 = 1 ∧ x.reg 8 = sp+6452 ∧ x.slot = m.slot ∧
      destination (originCallPC+36) (originCall[9]?.getD 0) = setupPC := by
  let x := (exec sp h (originCall.take 8) m).getD m
  refine ⟨x,rfl,rfl,rfl,rfl,rfl,rfl,?_,rfl,rfl⟩
  exact Nat.add_assoc sp 4096 2356

structure Packed (sp : Nat) (r : Heap) (x : Data) : Prop where
  state : x.reg 0 = r 1
  origin : x.reg 1 = sp+9360
  address : x.reg 2 = sp+6584
  result : x.reg 8 = sp+6464
  custody : x.slot 6584 = sp+824
  executor : x.slot 6592 = r 0
  authority : x.slot 6600 = r 2
  instruction : x.slot 6608 = r 4
  ordinal : x.slot 6616 = sp+3352
  niche : x.slot 824 = r 7
  index : x.slot 3352 = 0

theorem pack (sp : Nat) (h r : Heap) (m : Data) (saved : Spilled sp r m.slot)
    (idx : m.slot 3352 = 0) (first : m.slot 472 = r 4) :
    ∃ x, exec sp h (setup.take 22) m = some x ∧ Packed sp r x ∧
      x.slot 9360 = h (sp+6452) ∧ x.slot 9368 = m.slot 6460 % 2^32 := by
  let x := (exec sp h (setup.take 22) m).getD m
  refine ⟨x,rfl,?_,?_,?_⟩
  · exact ⟨saved.state, Nat.add_assoc sp 8192 1168, Nat.add_assoc sp 4096 2488,
      Nat.add_assoc sp 4096 2368, rfl,saved.executor,saved.signer,first,rfl,saved.custody,idx⟩
  · exact congrArg h saved.origin
  · exact Nat.mod_mod _ _

/-- Execute the two prologues from their incoming stack pointers.
Frame offsets count from the low address after both adjustments. -/
def enter (sp : Nat) (ws : List Nat) (m : Data) : Option (Nat × Data) := do
  match ws with
  | 0xa9be6ffc :: 0xa9017bfd :: 0x910043fd :: 0xd10903ff :: more =>
    guard (608 ≤ sp)
    let s := sp-32
    let y := save (store (store m 576 (m.reg 28)) 584 (m.reg 27)) 592
    return (s-576, ← exec (s-576) m.slot more (put y 29 (s+16)))
  | 0xd10143ff :: 0xa9047bfd :: 0x910103fd :: more =>
    guard (80 ≤ sp)
    let s := sp-80
    return (s, ← exec s m.slot more (put (save m 64) 29 (s+64)))
  | _ => none

theorem lifecycle (l : Nat) (m : Data) :
    ∃ x, enter (l+608) lifeEntry m = some (l,x) ∧
      x.reg 29 = l+592 ∧ x.slot 64 = m.reg 8 ∧ x.slot 72 = m.reg 0 ∧
      x.slot 80 = m.reg 1 ∧ x.slot 88 = m.reg 2 ∧
      x.slot 592 = m.reg 29 ∧ x.slot 600 = m.reg 30 := by
  let y := save (store (store m 576 (m.reg 28)) 584 (m.reg 27)) 592
  let x := (exec l m.slot (lifeEntry.drop 4) (put y 29 (l+592))).getD y
  refine ⟨x,?_,rfl,rfl,rfl,rfl,rfl,rfl,rfl⟩
  have ok : 608 ≤ l+608 := by omega
  have base : l+608-32-576 = l := by omega
  have fp : l+608-32+16 = l+592 := by omega
  unfold enter lifeEntry
  simp only [guard,ok,↓reduceIte,pure_bind,base,fp]
  rfl

/-- The origin tag returned at SP+156 controls the call shape. The branch
at offset 42 tests the result of comparing the low byte with 255. -/
def decision (tag : Nat) : Option Nat := do
  guard (lifeCheck.take 4 = [0x394273e8,0x53001d08,0x7103fd08,0x9a9f07e8])
  let i ← branch lifeCheck 4 (if tag % 256 = 255 then 0 else 1)
  return lifeCheckPC+4*i

theorem route (tag : Nat) :
    decision tag = some (if tag % 256 = 255 then lifeDirectPC else lifeEntryPC+44*4) := by
  unfold decision
  split <;> rfl

/-- The memcpy import can replace every scratch register. It leaves
private spill slots outside its destination intact. -/
theorem plain (l : Nat) (h : Heap) (m : Data) (fp : m.reg 29 = l+592) :
    ∃ x, exec l h (lifeDirect.take 6) m = some x ∧
      x.reg 0 = l+104 ∧ x.reg 1 = m.slot 88 ∧ x.reg 2 = 40 ∧
      x.slot 48 = l+104 ∧ x.slot 64 = m.slot 64 ∧ x.slot 72 = m.slot 72 := by
  let x := (exec l h (lifeDirect.take 6) m).getD m
  refine ⟨x,rfl,rfl,rfl,rfl,rfl,?_,?_⟩
  · change (store (store m (m.reg 29 - l - 65) 0) 48 (l+104)).slot 64 = m.slot 64
    rw [fp,Nat.add_sub_cancel_left]
    rfl
  · change (store (store m (m.reg 29 - l - 65) 0) 48 (l+104)).slot 72 = m.slot 72
    rw [fp,Nat.add_sub_cancel_left]
    rfl

theorem plainCall (l : Nat) (h : Heap) (m : Data) :
    ∃ x, exec l h ((lifeDirect.drop 7).take 3) m = some x ∧
      x.reg 0 = m.slot 48 ∧ x.reg 1 = m.slot 72 ∧ x.reg 8 = m.slot 64 := by
  exact ⟨(exec l h ((lifeDirect.drop 7).take 3) m).getD m,rfl,rfl,rfl,rfl⟩

theorem wrapped (l : Nat) (h : Heap) (m : Data) (fp : m.reg 29 = l+592) :
    ∃ x, exec l h (lifeCatch.take 6) m = some x ∧
      x.reg 0 = l+336 ∧ x.reg 1 = m.slot 88 ∧ x.reg 2 = 40 ∧
      x.slot 32 = l+336 ∧ x.slot 72 = m.slot 72 := by
  let x := (exec l h (lifeCatch.take 6) m).getD m
  have sub : m.reg 29 - 256 = l+336 := by omega
  refine ⟨x,rfl,sub,rfl,rfl,sub,?_⟩
  change (store (store m (m.reg 29 - l - 65) 0) 32 (m.reg 29 - 256)).slot 72 = _
  rw [fp,Nat.add_sub_cancel_left]
  rfl

theorem packageState (l : Nat) (h : Heap) (m : Data) (fp : m.reg 29 = l+592) :
    ∃ x, exec l h ((lifeCatch.drop 7).take 7) m = some x ∧
      x.reg 0 = l+288 ∧ x.reg 1 = m.slot 32 ∧ x.reg 2 = 48 ∧
      x.slot 376 = m.slot 72 ∧ x.slot 40 = l+288 := by
  let x := (exec l h ((lifeCatch.drop 7).take 7) m).getD m
  refine ⟨x,rfl,rfl,rfl,rfl,?_,rfl⟩
  change (store (store m (m.reg 29 - l - 216) (m.slot 72)) 40 (l+288)).slot 376 = _
  rw [fp,Nat.add_sub_cancel_left]
  rfl

theorem wrapCall (l : Nat) (h : Heap) (m : Data) :
    ∃ x, exec l h ((lifeCatch.drop 15).take 2) m = some x ∧
      x.reg 0 = m.slot 40 ∧ x.reg 8 = l+168 := by
  exact ⟨(exec l h ((lifeCatch.drop 15).take 2) m).getD m,rfl,rfl,rfl⟩

theorem unwindEntry (t : Nat) (m : Data) :
    ∃ x, enter (t+80) (thunk.take 10) m = some (t,x) ∧
      x.reg 0 = t+24 ∧ x.reg 1 = m.reg 0 ∧ x.reg 2 = 40 ∧
      x.slot 0 = t+24 ∧ x.slot 8 = m.reg 0 ∧ x.slot 16 = m.reg 8 := by
  let y := put (save m 64) 29 (t+64)
  let x := (exec t m.slot ((thunk.take 10).drop 3) y).getD y
  refine ⟨x,?_,rfl,rfl,rfl,rfl,rfl,rfl⟩
  have ok : 80 ≤ t+80 := by omega
  change enter (t+80) (0xd10143ff :: 0xa9047bfd :: 0x910103fd ::
    ((thunk.take 10).drop 3)) m = _
  unfold enter
  simp only [guard,ok,↓reduceIte,pure_bind,Nat.add_sub_cancel]
  rfl

theorem unwindCall (t : Nat) (h : Heap) (m : Data) :
    ∃ x, exec t h ((thunk.drop 11).take 4) m = some x ∧
      x.reg 0 = m.slot 0 ∧ x.reg 1 = h (m.slot 8 + 40) ∧ x.reg 8 = m.slot 16 := by
  exact ⟨(exec t h ((thunk.drop 11).take 4) m).getD m,rfl,rfl,rfl,rfl⟩

#print axioms directResume
#print axioms destinations
#print axioms spills
#print axioms enumerator
#print axioms exhausted
#print axioms item
#print axioms origin
#print axioms pack
#print axioms lifecycle
#print axioms route
#print axioms plain
#print axioms plainCall
#print axioms wrapped
#print axioms packageState
#print axioms wrapCall
#print axioms unwindEntry
#print axioms unwindCall
end Fastpq.Security.DispatchCapture
