import FastpqReturnSave

/-! The arm64 Graviola return path. The outer frame saves ten registers
and the inlined double-scalar code saves a further eight. Both paths
return through the caller's link register. This projection permits
arbitrary writes to the working slots between the paired stores and
loads. It assumes the body stays within those slots.
TODO: derive the write footprint from the full double-scalar trace. -/
namespace Fastpq.Security.ReturnFrame
open ScalarMachine (Caller)
open WideStack (Stack sp src get)
open ReturnSave (scratch enter leave outer inner)
set_option maxRecDepth 8192
set_option maxHeartbeats 1600000

def prologue : List Nat := [0xa9bb67fa,0xa9015ff8,0xa90257f6,0xa9034ff4,0xa9047bfd,0x910103fd,0xd10c43ff]

def push : List Nat := [0xa9bf53f3,0xa9bf5bf5,0xa9bf63f7,0xa9bf7bf9,0xd11683ff,0xaa0003f9]

def pop : List Nat := [0x911683ff,0xa8c17bf9,0xa8c163f7,0xa8c15bf5,0xa8c153f3,0x14000c89]

def reject : List Nat := [0x528000a0]

def restore : List Nat := [0x910c43ff,0xa9447bfd,0xa9434ff4,0xa94257f6,0xa9415ff8,0xa8c567fa,0xd65f03c0]

/-- Re-encode the SP-relative instructions from their register and
displacement fields. The pair immediate counts signed 64-bit slots. -/
def stpPre (x y n : Nat) := 0xa9800000 + (128-n/8)*32768 + y*1024 + 31*32 + x
def stpOff (x y n : Nat) := 0xa9000000 + (n/8)*32768 + y*1024 + 31*32 + x
def ldpPost (x y n : Nat) := 0xa8c00000 + (n/8)*32768 + y*1024 + 31*32 + x
def ldpOff (x y n : Nat) := 0xa9400000 + (n/8)*32768 + y*1024 + 31*32 + x
def addSp (x n : Nat) := 0x91000000 + n*1024 + 31*32 + x
def subSp (n : Nat) := 0xd1000000 + n*1024 + 31*32 + 31

def opening := [stpPre 26 25 80,stpOff 24 23 16,stpOff 22 21 32,stpOff 20 19 48,
  stpOff 29 30 64,addSp 29 64,subSp 784]

def pushing := [stpPre 19 20 16,stpPre 21 22 16,stpPre 23 24 16,stpPre 25 30 16,
  subSp 1440,0xaa000000 + 31*32 + 25]

def popping := [addSp 31 1440,ldpPost 25 30 16,ldpPost 23 24 16,ldpPost 21 22 16,
  ldpPost 19 20 16,0x14000000 + (23164-10328)/4]

def closing := [addSp 31 784,ldpOff 29 30 64,ldpOff 20 19 48,ldpOff 22 21 32,
  ldpOff 24 23 16,ldpPost 26 25 80,0xd65f0000 + 30*32]

theorem encodings :
    ScalarLink.linked.take 7 = prologue ∧ prologue = opening ∧ push = pushing ∧
    pop = popping ∧ restore = closing ∧ reject = [0x52800000 + 5*32] := by
  exact ⟨rfl,rfl,rfl,rfl,rfl,rfl⟩

/-- PC-relative B at +10328 jumps over four embedded helper bodies.
CBZ X0 at word 51 reaches MOV W0,#5. -/
def next (pc instruction : Nat) := pc + instruction%2^26*4

theorem targets (slide : Nat) :
    next (slide+ScalarLink.entry+10328) (pop[5]!) = slide+ScalarLink.entry+23164 ∧
    slide+ScalarLink.entry+(ScalarMachine.exitAt false).1*4 =
      slide+ScalarLink.entry+23256 := by
  change slide+ScalarLink.entry+10328+12836 = _ ∧ _
  exact ⟨by omega,rfl⟩

def groupSP (a : Caller) := sp a-64-1440

/-- The two helper frame sizes are 160 and 192 bytes. The reserve here
includes the larger one. Helpers run below the group work area. -/
theorem allocation (a : Caller) (depth : 2560 ≤ a.sp) :
    sp a + 784 = a.sp-80 ∧ sp a + 864 = a.sp ∧
    (sp a-16)-16-16-16 = sp a-64 ∧
    (sp a-64)+48 = sp a-16 ∧
    groupSP a + 1440 = sp a-64 ∧ groupSP a + 1440+64 = sp a ∧
    groupSP a - 192 = a.sp-2560 ∧ groupSP a - 160 ≥ a.sp-2560 ∧
    groupSP a % 16 = 0 ∧ (groupSP a - 192)%16 = 0 ∧
    src a + 64 ≤ a.sp-80 ∧ a.sp < 2^64 := by
  have alignment := a.aligned
  have hi := a.high
  unfold groupSP src sp
  repeat' constructor <;> omega

/-- Arbitrary final contents of the working area of the outer frame.
This includes the field operation's output and the encoding at SP+512. -/
def working (a : Caller) (s t : Stack) :=
  scratch (enter s (a.sp-80) (outer a)) t (sp a) (a.sp-80)

/-- The four pre-indexed stores separate the group scratch area from
the verifier's scratch area. The argument lr can take any value. -/
def nested (a : Caller) (s t : Stack) (lr : UInt64) :=
  scratch (ReturnSave.push (working a s t) (sp a-64) (inner a lr)) t
    (a.sp-2560) (sp a-64)

def unwind (a : Caller) (s t : Stack) (lr : UInt64) :=
  ReturnSave.pop (nested a s t lr) (groupSP a+1440)

theorem restored (a : Caller) (s t : Stack) (lr : UInt64) (depth : 2560 ≤ a.sp) :
    unwind a s t lr = inner a lr := by
  have off : groupSP a+1440 = sp a-64 := by unfold groupSP sp; omega
  rw [unwind,off,nested,ReturnSave.keptInner _ _ _ _ _ (by omega),ReturnSave.innerRoundtrip]

theorem outerSaved (a : Caller) (s t : Stack) :
    leave (working a s t) (sp a+784) = outer a := by
  have lo := a.low
  have off : sp a+784 = a.sp-80 := by unfold sp;omega
  rw [off,working,ReturnSave.keptOuter _ _ _ _ _ (by omega),ReturnSave.outerRoundtrip]

theorem both (a : Caller) (s t : Stack) (lr : UInt64) (depth : 2560 ≤ a.sp) :
    leave (nested a s t lr) (groupSP a+1440+64+784) = outer a := by
  have off : groupSP a+1440+64 = sp a := by unfold groupSP sp; omega
  rw [off,nested,ReturnSave.keptOuter _ _ _ _ _ (by omega),
    ReturnSave.innerApart _ _ _ _ (by omega),outerSaved]

/-- The signature must survive the group operation as well as the hash
calls. The larger interval matters for inputs below the caller's SP. -/
def SignatureSafe (a : Caller) :=
  (a.reg 1).toNat+64 ≤ a.sp-2560 ∨ a.sp ≤ (a.reg 1).toNat ∧ (a.reg 1).toNat+64 ≤ 2^64

def readBack (a : Caller) (s t : Stack) (lr : UInt64) :=
  get (nested a s t lr) (unwind a s t lr).x19_20.1.toNat 64

theorem signature (a : Caller) (s t : Stack) (lr : UInt64)
    (deep : 2560 ≤ a.sp) (safe : SignatureSafe a) :
    readBack a s t lr = get s (a.reg 1).toNat 64 := by
  unfold SignatureSafe at safe
  rw [readBack,restored _ _ _ _ deep]
  change get (nested a s t lr) (a.reg 1).toNat 64 = _
  rw [nested,ReturnSave.clear _ _ _ _ _ _ (by unfold sp;omega),
    ReturnSave.pushedApart _ _ _ _ _ (by unfold sp;omega),
    working,ReturnSave.clear _ _ _ _ _ _ (by unfold sp;omega),
    ReturnSave.outerApart _ _ _ _ _ (by omega)]

structure Exit where
  sp : Nat
  regs : ReturnSave.Outer
  pc : UInt64
  w0 : Nat

/-- Execute the five LDPs and RET. The last load advances SP by 80
and RET reads X30 from the first restored pair. -/
def close (m : Stack) (base value : Nat) : Exit :=
  let regs := leave m (base+784)
  ⟨base+784+80,regs,regs.fp_lr.2,value%2^32⟩

def returnTo (a : Caller) (value : Nat) : Exit := ⟨a.sp,outer a,a.reg 30,value⟩

/-- The scalar failure goes directly to MOV W0,#5 and the common exit.
Decode the unsigned immediate field of this MOVZ instruction. -/
def early (start bad finish : List Nat) (a : Caller) (s t : Stack) : Option Exit := do
  guard (start = opening ∧ bad = [0x52800000 + 5*32] ∧ finish = closing)
  let mov ← bad[0]?
  return close (working a s t) (sp a) (mov/32%2^16)

theorem rejected (a : Caller) (s t : Stack) :
    early prologue reject restore a s t = some (returnTo a 5) := by
  change some (close (working a s t) (sp a) 5) = _
  have n := a.low
  have eq : sp a+784+80 = a.sp := by unfold sp;omega
  rw [close,outerSaved,eq]
  rfl

structure Completion where
  bodySP : Nat
  x25 : UInt64
  recovered : ReturnSave.Inner
  restoredSP : Nat
  nextOffset : Nat
  result : Exit

def completed (a : Caller) (lr : UInt64) (value : Nat) : Completion :=
  ⟨groupSP a,(src a).toUInt64,inner a lr,sp a,23164,returnTo a value⟩

/-- The inlined routine moves the output address in X0 into X25,
restores four pairs and branches to the encoding at +23164. The encoding
and comparison supply value, which the closing instructions leave in W0.
The transient link lr can differ from the caller's X30. -/
def execute (start enterCode leaveCode finish : List Nat) (a : Caller)
    (s t : Stack) (lr : UInt64) (value : Nat) : Option Completion := do
  guard (start = opening ∧ enterCode = pushing ∧ leaveCode = popping ∧ finish = closing)
  guard (2560 ≤ a.sp)
  let jump ← leaveCode[5]?
  let restoredSP := groupSP a+1440+64
  return ⟨groupSP a,(src a).toUInt64,unwind a s t lr,restoredSP,next 10328 jump,
    close (nested a s t lr) restoredSP value⟩

theorem computed (a : Caller) (s t : Stack) (lr : UInt64)
    (depth : 2560 ≤ a.sp) (value : Nat) (small : value < 2^32) :
    execute prologue push pop restore a s t lr value = some (completed a lr value) := by
  have off : groupSP a+1440+64 = sp a := by unfold groupSP sp;omega
  have eq : groupSP a+1440+64+784+80 = a.sp := by unfold groupSP sp;omega
  have save := restored a s t lr depth
  simp only [execute,depth,guard,↓reduceIte]
  change some (Completion.mk (groupSP a) (src a).toUInt64 (unwind a s t lr)
    (groupSP a+1440+64) 23164 (close (nested a s t lr) (groupSP a+1440+64) value)) = _
  rw [close,both _ _ _ _ depth,eq,off,save,Nat.mod_eq_of_lt small]
  rfl

/-- W0 alone is independent of the scratch bytes and transient link. -/
def refuse (start bad finish : List Nat) (a : Caller) (s : Stack) : Option Nat :=
  (early start bad finish a s s).map (·.w0)

def checked (start enterCode leaveCode finish : List Nat) (a : Caller)
    (s : Stack) (value : Nat) : Option Nat :=
  (execute start enterCode leaveCode finish a s s 0 value).map (·.result.w0)

theorem refused (a : Caller) (s : Stack) : refuse prologue reject restore a s = some 5 := by
  rw [refuse,rejected]
  rfl

theorem returned (a : Caller) (s : Stack) (depth : 2560 ≤ a.sp)
    (value : Nat) (small : value < 2^32) :
    checked prologue push pop restore a s value = some value := by
  rw [checked,computed a s s 0 depth value small]
  rfl

theorem projection (a : Caller) (s t : Stack) (lr : UInt64)
    (depth : 2560 ≤ a.sp) (value : Nat) (small : value < 2^32) :
    (execute prologue push pop restore a s t lr value).map (·.result.w0) =
      checked prologue push pop restore a s value ∧
    (early prologue reject restore a s t).map (·.w0) = refuse prologue reject restore a s := by
  rw [computed a s t lr depth value small,returned _ _ depth value small,
    rejected,refused]
  exact ⟨rfl,rfl⟩

end Fastpq.Security.ReturnFrame
