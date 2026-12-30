import FastpqDeployGuardWords
import FastpqGuardPowerFrame

/-! Two arm64 call sites in the deployment image, at root word 12 and
strict word 466. SP denotes the bottom of the calling frame. FP is formed
by the decoded strict prologue. Its preservation up to word 464 and the
control path reaching each call remain obligations of the enclosing run.
The CPU model uses natural-number PCs and SP, and 64-bit integer registers. -/
namespace Fastpq.Security.GuardPowerCaller
open WideStack (Stack)
open GuardSave (Bank CPU set)
open GuardPowerFrame (decodeSub subStep)
open DeployWords (pow58Entry)
open ReturnSave (store)
set_option maxRecDepth 16384
set_option maxHeartbeats 750000

inductive Site where
  | root
  | strict
  deriving Repr, DecidableEq

def words : Site → List Nat
  | .root => DeployWords.root
  | .strict => DeployWords.strict

def entry : Site → Nat
  | .root => DeployWords.rootEntry
  | .strict => DeployWords.strictEntry

def start : Site → Nat | .root => 10 | .strict => 464
def input : Site → Nat | .root => 80 | .strict => 336
def output : Site → Nat | .root => 40 | .strict => 584
def frame : Site → Nat | .root => 224 | .strict => 816
def scratch : Site → Nat | .root => 192 | .strict => 720
def distance : Site → Nat | .root => 69976 | .strict => 70472
def branch (k : Site) (slide : Nat) := slide+entry k+4*(start k+2)
def resume (k : Site) (slide : Nat) := branch k slide+4

/-- Only positive BL offsets occur here. GuardSave.decode checks the
sign bit as part of the opcode. SP writes and shifted forms are excluded. -/
inductive Op where
  | add (d n : Nat)
  | sub (d n : Nat)
  | bl (n : Nat)
  deriving Repr, DecidableEq

def decode (w : Nat) : Option Op :=
  match GuardSave.decode w with
  | some (.addSP d n) => if d < 31 then some (.add d n) else none
  | some (.call n) => some (.bl n)
  | _ =>
    match decodeSub w with
    | some (d,29,n) => some (.sub d n)
    | _ => none

def step (s : CPU) : Op → CPU
  | .add d n => GuardSave.step s (.addSP d n)
  | .sub d n => subStep s (d,29,n)
  | .bl n => GuardSave.step s (.call n)

def ops : Site → List Op
  | .root => [.add 8 40,.add 0 80,.bl 69976]
  | .strict => [.sub 8 216,.add 0 336,.bl 70472]

def triple (k : Site) := ((words k).drop (start k)).take 3

theorem sites (k : Site) : (triple k).mapM decode = some (ops k) := by
  cases k <;> rfl

theorem links (slide : Nat) :
    branch .root slide = slide+0x107cef664 ∧ resume .root slide = slide+0x107cef668 ∧
    branch .strict slide = slide+0x107cef474 ∧ resume .strict slide = slide+0x107cef478 ∧
    ∀ k, branch k slide+distance k = slide+pow58Entry := by
  simp only [branch,resume,start,entry,distance,Nat.add_assoc]
  refine ⟨rfl,rfl,rfl,rfl,?_⟩
  intro k
  cases k <;> rfl

def issue (k : Site) (s : Stack) (sp slide : Nat) (r : Bank) : Option CPU :=
  let t : CPU := ⟨sp,slide+entry k+4*start k,r,s⟩
  ((triple k).mapM decode).map fun ins => ins.foldl step t

def parameters (k : Site) (r : Bank) (sp slide : Nat) : Bank :=
  set (set (set r 8 (sp+output k).toUInt64) 0 (sp+input k).toUInt64)
    30 (resume k slide).toUInt64

private theorem sub216 (sp : Nat) :
    (sp+800).toUInt64 - (216 : Nat).toUInt64 = (sp+584).toUInt64 := by
  change UInt64.ofNat ((sp+584)+216) - UInt64.ofNat 216 = UInt64.ofNat (sp+584)
  rw [UInt64.ofNat_add (sp+584) 216,UInt64.add_sub_cancel]

/-- Only the frame pointer is read from the old integer register bank,
and only at the strict site. BL writes its own fall-through PC to X30. -/
theorem issued (k : Site) (s : Stack) (sp slide : Nat) (r : Bank)
    (fp : k = .strict → r 29 = (sp+800).toUInt64) :
    issue k s sp slide r = some ⟨sp,slide+pow58Entry,parameters k r sp slide,s⟩ := by
  rw [issue,sites]
  cases k with
  | root =>
    simp only [ops,Option.map_some,List.foldl_cons,List.foldl_nil,step,GuardSave.step,
      Nat.add_assoc]
    rfl
  | strict =>
    simp only [ops,Option.map_some,List.foldl_cons,List.foldl_nil,step,GuardSave.step,
      GuardPowerFrame.subStep,fp rfl,sub216,Nat.add_assoc]
    rfl

theorem pointers (k : Site) (r : Bank) (sp slide : Nat) (room : sp+frame k < 2^64)
    (valid : slide+pow58Entry < 2^64) :
    (parameters k r sp slide 0).toNat = sp+input k ∧
    (parameters k r sp slide 8).toNat = sp+output k ∧
    (parameters k r sp slide 30).toNat = resume k slide ∧
    ∀ i, i ≠ 0 → i ≠ 8 → i ≠ 30 → parameters k r sp slide i = r i := by
  have exactAddr (x : Nat) (h : x < 2^64) : x.toUInt64.toNat = x := by
    rw [Nat.toUInt64,UInt64.toNat_ofNat',Nat.mod_eq_of_lt h]
  refine ⟨exactAddr (sp+input k) ?_,exactAddr (sp+output k) ?_,exactAddr (resume k slide) ?_,?_⟩
  · cases k <;> simp only [input,frame] at * <;> omega
  · cases k <;> simp only [output,frame] at * <;> omega
  · have reach := (links slide).2.2.2.2 k
    unfold resume
    cases k <;> simp only [distance] at reach <;> omega
  · intro i a b c
    simp only [parameters,GuardSave.set,a,b,c,↓reduceIte]

/-- Both 40-byte operands fit between the caller's SP and its first
saved register. Neither overlaps the other's bytes or the lower callee. -/
theorem slots (k : Site) (sp : Nat) :
    sp ≤ sp+input k ∧ sp ≤ sp+output k ∧
    sp+input k+40 ≤ sp+scratch k ∧ sp+output k+40 ≤ sp+scratch k ∧
    (sp+input k+40 ≤ sp+output k ∨ sp+output k+40 ≤ sp+input k) ∧
    sp+scratch k < sp+frame k := by
  cases k <;> simp only [input,output,scratch,frame] <;> omega

/-- The instruction stream and each memory operand stay in range under
the indicated slide and stack bounds. -/
theorem bounds (k : Site) (sp slide : Nat) (room : sp+frame k < 2^64)
    (valid : slide+pow58Entry < 2^64) (aligned : slide%4 = 0)
    (stack : (sp+frame k)%16 = 0) :
    sp%16 = 0 ∧ (branch k slide)%4 = 0 ∧ (slide+pow58Entry)%4 = 0 ∧
    slide+entry k+4*start k < branch k slide ∧ branch k slide < resume k slide ∧
    resume k slide < slide+pow58Entry ∧ resume k slide < 2^64 ∧
    sp+input k+40 < 2^64 ∧ sp+output k+40 < 2^64 ∧
    (k = .strict → 216 ≤ sp+800 ∧ sp+800 < 2^64) := by
  cases k <;> simp only [branch,resume,input,output,frame,start,entry,
    DeployWords.strictEntry,DeployWords.rootEntry,DeployWords.pow58Entry,reduceCtorEq,
    false_implies,true_implies,and_true] at * <;> omega

-- Both prologues use only the stack addressing modes in GuardKeyFrame.
def count : Site → Nat | .root => 4 | .strict => 8
def opening : Site → List GuardKeyFrame.Op
  | .root =>
    [.plain (.subSP 224),.plain (.stp 20 19 192),.plain (.stp 29 30 208),
      .plain (.addSP 29 208)]
  | .strict =>
    [.pre 28 27 96,.plain (.stp 26 25 16),.plain (.stp 24 23 32),
      .plain (.stp 22 21 48),.plain (.stp 20 19 64),.plain (.stp 29 30 80),
      .plain (.addSP 29 80),.plain (.subSP 720)]

theorem prologues (k : Site) :
    ((words k).take (count k)).mapM GuardKeyFrame.decode = some (opening k) := by
  cases k <;> rfl

def enter (k : Site) (s : Stack) (sp slide : Nat) (r : Bank) : Option CPU :=
  GuardKeyFrame.run ⟨sp+frame k,slide+entry k,r,s⟩ ((words k).take (count k))

def save (k : Site) (s : Stack) (sp : Nat) (r : Bank) : Stack :=
  let p := sp+scratch k
  match k with
  | .root => store (store s p (r 20,r 19)) (p+16) (r 29,r 30)
  | .strict =>
    let m := store s p (r 28,r 27)
    let m := store m (p+16) (r 26,r 25)
    let m := store m (p+32) (r 24,r 23)
    let m := store m (p+48) (r 22,r 21)
    let m := store m (p+64) (r 20,r 19)
    store m (p+80) (r 29,r 30)

def started (k : Site) (r : Bank) (sp : Nat) :=
  set r 29 (sp+(frame k-16)).toUInt64

theorem entered (k : Site) (s : Stack) (sp slide : Nat) (r : Bank) :
    enter k s sp slide r = some ⟨sp,slide+entry k+4*count k,started k r sp,save k s sp r⟩ := by
  rw [enter,GuardKeyFrame.run,prologues]
  cases k <;> simp only [Option.map_some,opening,frame,List.foldl_cons,List.foldl_nil,
    GuardKeyFrame.step,GuardSave.step,show (29 : Nat) ≠ 31 by decide,↓reduceIte,
    show sp+816-96 = sp+720 by omega,Nat.add_sub_cancel] <;> rfl

theorem formed (s : Stack) (sp slide : Nat) (r : Bank) :
    enter .strict s sp slide r =
      some ⟨sp,slide+DeployWords.strictEntry+32,set r 29 (sp+800).toUInt64,save .strict s sp r⟩ :=
  entered .strict s sp slide r

theorem outside (k : Site) (s : Stack) (sp : Nat) (r : Bank) (i : Nat)
    (h : i < sp+scratch k ∨ sp+frame k ≤ i) : save k s sp r i = s i := by
  cases k <;> simp only [scratch,frame] at h <;>
    simp (disch := simp only [CompactFields.width]; omega) only
      [save,scratch,ReturnSave.store,ChallengeStack.pair,WideStack.outside]

#print axioms sites
#print axioms links
#print axioms issued
#print axioms pointers
#print axioms slots
#print axioms bounds
#print axioms prologues
#print axioms entered
#print axioms formed
#print axioms outside
end Fastpq.Security.GuardPowerCaller
