import FastpqDeployOuterErrorCode

/-! Both rejection tags reach the conversion code. These basic blocks
are specialized to the exact fetched encodings. Uncovered branches
return none. The conditional offsets in these blocks are all positive.
LDR reads the dispatcher result after all three pairs are saved. -/
namespace Fastpq.Security.DeployFlow.OuterError
open GuardSave (CPU set)
open WideStack (Stack get)
open DeployConsumer (Image)
open DecoderRefinement (writeLE little)
open DeployStrictExit (selected)
set_option maxHeartbeats 1350000
set_option maxRecDepth 28000

def dst (a : CPU) : UInt64 := a.reg 29 - 128

def spill (a : CPU) (lr : UInt64) : Stack :=
  let p := a.sp-96
  let m := ReturnSave.store a.mem (p+48) (a.reg 22,a.reg 21)
  let m := ReturnSave.store m (p+64) (a.reg 20,a.reg 19)
  ReturnSave.store m (p+80) (a.reg 29,lr)

def forward (pc w : Nat) := pc + w/32%524288 * 4

/-- Signed GT for a 64-bit register against a small positive immediate. -/
def gt (x n : Nat) := decide (x < 2^63 ∧ n < x)

def select (x : Nat) : Nat := if x < 4 then 4 else x-4

def route (s : Nat) (m : Stack) (p x : Nat) : Option Nat :=
  if gt x 3 then
    let q := forward (p+28) 0x5400018c
    let r := forward (q+4) 0x5400024c
    if Fetched s m q .above ∧ gt x 5 = true ∧ Fetched s m r .six ∧ x = 6 then
      some (forward (r+4) 0x54000560)
    else none
  else
    let q := p+32
    if Fetched s m q .below ∧ gt x 1 = false ∧ x ≠ 0 then
      some (forward (q+8) 0xb5000408)
    else none

def result (a : CPU) (lr : UInt64) (x pc : Nat) : CPU :=
  let r := set (set (set a.reg 8 (dst a)) 0 (a.sp+160).toUInt64) 30 lr
  let r := set (set r 29 (a.sp-96+80).toUInt64) 19 (r 8)
  ⟨a.sp-96, pc, set (set r 9 4) 8 x.toUInt64, spill a lr⟩

def run (s : Nat) (a : CPU) : Option CPU :=
  let entry := GuardControl.target (a.pc+8) 0x9591ab45
  let lr := (a.pc+12).toUInt64
  let m := spill a lr
  let x0 := (a.sp+160).toUInt64
  if 96 ≤ a.sp ∧ a.sp+168 ≤ 2^64 ∧ Fetched s a.mem a.pc .caller ∧
      Fetched s a.mem entry .save ∧ Fetched s m (entry+16) .inspect then
    let x := select (little (get m x0.toNat 8))
    (route s m (entry+16) x).map (result a lr x)
  else none

structure Routed (s t : Nat) (a b : CPU) : Prop where
  next : b.pc = s+(if t = 5 then 0x107e011bc else 0x107e0125c)
  stack : b.sp = a.sp-96
  bytes : b.mem = spill a (s+0x1019963f4).toUInt64
  x0 : (b.reg 0).toNat = a.sp+160
  x8 : (b.reg 8).toNat = t-4
  x19 : b.reg 19 = dst a
  fp : (b.reg 29).toNat = a.sp-96+80
  link : (b.reg 30).toNat = s+0x1019963f4

variable {a b : CPU} {disk m : Stack} {s t h : Nat}

theorem outside (a : CPU) (lr : UInt64) (i : Nat) (sep : i < a.sp-96 ∨ a.sp ≤ i)
    (depth : 96 ≤ a.sp) : spill a lr i = a.mem i := by
  simp (disch := simp only [CompactFields.width]; omega) only
    [spill,ReturnSave.store,ChallengeStack.pair,WideStack.outside]

theorem unchanged (a : CPU) (lr : UInt64) (i n : Nat) (lo : a.sp ≤ i) (depth : 96 ≤ a.sp) :
    get (spill a lr) i n = get a.mem i n := by
  simp (disch := omega) only [spill,ReturnSave.elsewhere]

private theorem path (img : Image disk m h s) (ok : check disk = true)
    (valid : t = 5 ∨ t = 10) :
    route s m (s+addr .inspect) (select t) =
      some (s+(if t = 5 then 0x107e011bc else 0x107e0125c)) := by
  rcases valid with rfl|rfl
  · have below := fetched img ok .below
    simp only [addr] at below
    simp only [route,select,gt,forward,addr,Nat.reducePow,Nat.reduceLT,Nat.reduceSub,
      Nat.add_assoc,Nat.reduceDiv,Nat.reduceMod,Nat.reduceMul,Nat.reduceAdd,
      below,↓reduceIte,true_and,decide_false,Bool.false_eq_true]
    exact selected (show (1:Nat) ≠ 0 by decide)
  · have above := fetched img ok .above
    have six := fetched img ok .six
    simp only [addr] at above six
    simp only [route,select,gt,forward,addr,Nat.reducePow,Nat.reduceLT,Nat.reduceSub,
      Nat.add_assoc,Nat.reduceDiv,Nat.reduceMod,Nat.reduceMul,Nat.reduceAdd,
      above,six,↓reduceIte,true_and,decide_true,show (10:Nat) ≠ 5 by decide]

theorem routed (img : Image disk a.mem h s) (ok : check disk = true)
    (pos : a.pc = s+0x1019963e8) (depth : 96 ≤ a.sp) (fit : a.sp+192 ≤ 2^64)
    (sep : a.sp ≤ s+0x100000000 ∨ s+0x118d08000 ≤ a.sp-96)
    (tag : get a.mem (a.sp+160) 8 = writeLE 8 t) (valid : t = 5 ∨ t = 10) :
    ∃ b, run s a = some b ∧ Routed s t a b ∧ Image disk b.mem h s := by
  let lr := (s+0x1019963f4).toUInt64
  let m := spill a lr
  have im : Image disk m h s := ⟨img.accepted,img.layout,img.text.afterReturn
    (fun i lo hi => outside a lr i (by omega) depth)⟩
  have target : GuardControl.target (s+0x1019963e8+8) 0x9591ab45 = s+addr .save := by
    rw [Nat.add_assoc,GuardControl.shifted s _ _ (by decide)]
    rfl
  have at0 : (a.sp+160).toUInt64.toNat = a.sp+160 := GuardPowerBytes.repr (by omega)
  have eq : little (get m (a.sp+160) 8) = t := by
    rw [unchanged a lr _ _ (by omega) depth,tag,DeployDalekMemory.littleWord,
        Nat.mod_eq_of_lt (show t < 2^64 by omega)]
  have good : 96 ≤ a.sp ∧ a.sp+168 ≤ 2^64 ∧ Fetched s a.mem (s+0x1019963e8) .caller ∧
      Fetched s a.mem (s+addr .save) .save ∧ Fetched s m (s+addr .inspect) .inspect :=
    ⟨depth,by omega,fetched img ok .caller,fetched img ok .save,fetched im ok .inspect⟩
  refine ⟨result a lr (select t) (s+(if t = 5 then 0x107e011bc else 0x107e0125c)),?_,?_,im⟩
  · dsimp only [run]
    rw [pos,target,show s+addr .save+16 = s+addr .inspect from rfl,
      show (s+0x1019963e8+12).toUInt64 = lr from rfl,show spill a lr = m from rfl,selected good,at0,eq,path im ok valid]
    rfl
  have lim : s+0x118d08000 ≤ 2^64 := img.layout.fits
  exact ⟨rfl,rfl,rfl,at0,by rcases valid with rfl|rfl <;> rfl,rfl,
    GuardPowerBytes.repr (by omega),GuardPowerBytes.repr (by omega)⟩

#print axioms outside
#print axioms unchanged
#print axioms routed
end Fastpq.Security.DeployFlow.OuterError
