import FastpqDeployNormalStepCode

/-! The first conditional load follows the transaction pointer only
when the first two field comparisons both matched. Each block records
the relevant condition bit of the preceding compare. -/
namespace Fastpq.Security.DeployFlow.Normal.Step
open GuardSave (CPU set Bank)
open WideStack (Stack get)
open DeployFile (instructions)
open Digest (load)
set_option maxHeartbeats 180000
set_option maxRecDepth 26000

def word (m : Stack) (p : Nat) : UInt64 := (DecoderRefinement.little (get m p 4)).toUInt64

structure Local where
  cpu : CPU
  flag : Bool

def step (t : Local) (op : Op) : Local :=
  let a := t.cpu
  let c := {a with pc := a.pc+4}
  let write := fun d x => {t with cpu := {c with reg := set a.reg d x}}
  let jump := fun off => {t with cpu := {a with pc := a.pc+off}}
  let compare := fun b => Local.mk c b
  let w := fun n => if n = 31 then 0 else (a.reg n).toNat % 2^32
  let addr := fun n k => (if n = 31 then a.sp else (a.reg n).toNat)+k
  match op with
  | .core op => {t with cpu := GuardSave.step a op}
  | .push x y dec =>
    let sp := a.sp-dec
    {t with cpu := {c with sp,mem := ReturnSave.store a.mem sp (a.reg x,a.reg y)}}
  | .ldr d n off =>
    let v := load a.mem (addr n off)
    if d = 31 then {t with cpu := c} else write d v
  | .ldrb d n off => write d (a.mem (addr n off)).toUInt64
  | .ldrw d n off => write d (word a.mem (addr n off))
  | .cmpX n imm => compare (a.reg n == imm.toUInt64)
  | .ccmpEq n imm => compare (t.flag && (a.reg n).toUInt32 == imm.toUInt32)
  | .csetEq d => write d (if t.flag then 1 else 0)
  | .bne off => jump (if t.flag then 4 else off)
  | .b off => jump off
  | .subX d n off => write d (a.reg n - off.toUInt64)
  | .movz d imm => write d imm.toUInt64
  | .movk d hi => write d ((a.reg d).toNat%65536+65536*hi).toUInt64
  | .addW d n m => write d ((w n+w m)%2^32).toUInt64
  | .cmpW n m => compare (decide (w n > w m))
  | .selHi d n m | .selEq d n m => write d (if t.flag then w n else w m).toUInt64
  | .cmpI n imm => compare (decide (imm < w n ∧ w n < 2^31))
  | .bgt off => jump (if t.flag then off else 4)
  | .cbz d off => jump (if w d = 0 then off else 4)
  | .tbz0 d off => jump (if (a.reg d).toNat%2 = 0 then off else 4)
  | .back bytes =>
    {t with cpu := {a with pc := a.pc-bytes,reg := set a.reg 30 c.pc.toUInt64}}

def block (s n : Nat) (a : CPU) : Option CPU := do
  let code ← instructions a.mem s a.pc n
  let ops ← code.mapM decode
  return (ops.foldl step ⟨a,false⟩).cpu

def beginning (s : Nat) (a : CPU) : Option CPU := do
  let b ← block s 19 a
  if b.pc = s+0x105bc700c then block s 4 b
  else if b.pc = s+0x105bc701c then block s 1 b
  else none

def saved (a : CPU) : Stack :=
  let q := a.sp-96
  let m := ReturnSave.store a.mem q (a.reg 28,a.reg 27)
  let m := ReturnSave.store m (q+16) (a.reg 26,a.reg 25)
  let m := ReturnSave.store m (q+32) (a.reg 24,a.reg 23)
  let m := ReturnSave.store m (q+48) (a.reg 22,a.reg 21)
  let m := ReturnSave.store m (q+64) (a.reg 20,a.reg 19)
  ReturnSave.store m (q+80) (a.reg 29,a.reg 30)

theorem outside (a : CPU) (i : Nat) (depth : 2736 ≤ a.sp)
    (sep : i < a.sp-96 ∨ a.sp ≤ i) : saved a i = a.mem i := by
  simp (disch := simp only [CompactFields.width]; omega) only
    [saved,ReturnSave.store,ChallengeStack.pair,WideStack.outside]

def eligible (m : Stack) (c : Nat) : Bool := load m c == 2 && m (c+24) == 0
def tx (m : Stack) (c : Nat) : UInt64 := load m (c+56)
def single (m : Stack) (c : Nat) : Bool :=
  eligible m c && load m ((tx m c).toNat+464) == 64

structure Began (s : Nat) (a b : CPU) : Prop where
  pc : b.pc = s+0x105bc7020
  stack : b.sp = a.sp-2736
  mem : b.mem = saved a
  x19 : b.reg 19 = a.reg 2
  x20 : b.reg 20 = a.reg 0
  x21 : b.reg 21 = tx (saved a) (a.reg 1).toNat
  x22 : b.reg 22 = a.reg 1
  x28 : b.reg 28 = if single (saved a) (a.reg 1).toNat then 1 else 0
  fp : b.reg 29 = (a.sp-96+80).toUInt64

variable {a : CPU} {s n : Nat} {code : List Nat} {ops : List Op}

theorem folded (rd : instructions a.mem s a.pc n = some code)
    (dec : code.mapM decode = some ops) :
    block s n a = some (ops.foldl step ⟨a,false⟩).cpu := by
  simp only [block,rd,dec,Option.bind_eq_bind,Option.bind_some,Option.pure_def]

private def preparedFrame (a : CPU) : CPU :=
  ⟨a.sp-96-2640,a.pc+36,set a.reg 29 (a.sp-96+80).toUInt64,saved a⟩

private def moved (a : CPU) : CPU :=
  let c := (a.reg 1).toNat
  let r := set (set (set a.reg 19 (a.reg 2)) 22 (a.reg 1)) 20 (a.reg 0)
  let r := set (set r 21 (tx a.mem c)) 8 (load a.mem c)
  {a with pc := a.pc+24,reg := set r 9 (a.mem (c+24)).toUInt64}

private def decideKey (a : CPU) : CPU :=
  let ok := (a.reg 8 == 2 && (a.reg 9).toUInt32 == 0)
  {a with pc := a.pc+12+(if ok then 4 else 20),reg := set a.reg 8 (if ok then 1 else 0)}

private def front (a : CPU) := decideKey (moved (preparedFrame a))

private theorem front_eq (a : CPU) : (prelude.foldl step ⟨a,false⟩).cpu = front a := by
  have pushed : (prelude.take 9).foldl step ⟨a,false⟩ = ⟨preparedFrame a,false⟩ := by rfl
  have assigned (b : CPU) :
      ((prelude.drop 9).take 6).foldl step ⟨b,false⟩ = ⟨moved b,false⟩ := by rfl
  have selected (b : CPU) :
      ((prelude.drop 15).foldl step ⟨b,false⟩).cpu = decideKey b := by rfl
  rw [show prelude = (prelude.take 9 ++ (prelude.drop 9).take 6) ++ prelude.drop 15 by rfl,
    List.foldl_append,List.foldl_append,pushed,assigned,selected]
  rfl

private theorem first (pos : a.pc = s+entry) : (front a).pc =
    if eligible (saved a) (a.reg 1).toNat then s+0x105bc700c else s+0x105bc701c := by
  have eq (b : UInt8) : (b.toUInt64.toUInt32 == 0) = (b == 0) := by
    apply Bool.eq_iff_iff.mpr
    simp only [beq_iff_eq,← UInt32.toNat_inj,← UInt8.toNat_inj]
    simp
  change a.pc+72+(if (load (saved a) (a.reg 1).toNat == 2 &&
    (saved a ((a.reg 1).toNat+24)).toUInt64.toUInt32 == 0) then 4 else 20) = _
  rw [eq,pos]
  unfold eligible entry
  split <;> omega

theorem otherwiseBranch {c : Prop} [Decidable c] (no : ¬ c) {α : Type} {x y : α} :
    (if c then x else y) = y := by simp [no]

theorem began (rd : instructions a.mem s a.pc 19 = some start)
    (next : Code (saved a) s) (pos : a.pc = s+entry) :
    ∃ b, beginning s a = some b ∧ Began s a b := by
  have f : block s 19 a = some (front a) := by
    rw [folded rd decoded.1,front_eq]
  have p := first pos
  have mem : (front a).mem = saved a := rfl
  have stk : (front a).sp = a.sp-2736 := by
    change a.sp-96-2640 = _
    omega
  unfold beginning
  rw [f,Option.bind_eq_bind,Option.bind_some]
  cases e : eligible (saved a) (a.reg 1).toNat
  · simp only [e,Bool.false_eq_true,↓reduceIte] at p
    have v : (front a).pc ≠ s+0x105bc700c := by omega
    rw [otherwiseBranch v,DeployStrictExit.selected p]
    have r : instructions (front a).mem s (front a).pc 1 = some clear := by
      rw [mem,p];exact next.no
    refine ⟨_,folded r decoded.2.2.1,?_,stk,mem,rfl,rfl,rfl,rfl,?_,rfl⟩
    · change (front a).pc+4 = _
      omega
    · simp only [single,e,Bool.false_and,Bool.false_eq_true,↓reduceIte];rfl
  · simp only [e,↓reduceIte] at p
    rw [DeployStrictExit.selected p]
    have r : instructions (front a).mem s (front a).pc 4 = some size := by
      rw [mem,p];exact next.len
    refine ⟨_,folded r decoded.2.1,?_,stk,mem,rfl,rfl,rfl,rfl,?_,rfl⟩
    · change (front a).pc+12+8 = _
      omega
    · have est (b : CPU) : (lengthOps.foldl step ⟨b,false⟩).cpu.reg 28 =
          if load b.mem ((b.reg 21).toNat+464) == 64 then 1 else 0 := by
          simp only [lengthOps,List.foldl_cons,List.foldl_nil,step,GuardSave.set,
            ↓reduceIte]
          rfl
      rw [est,mem,show (front a).reg 21 = tx (saved a) (a.reg 1).toNat by rfl]
      simp only [single,e,Bool.true_and]

#print axioms outside
#print axioms folded
#print axioms otherwiseBranch
#print axioms began
end Fastpq.Security.DeployFlow.Normal.Step
