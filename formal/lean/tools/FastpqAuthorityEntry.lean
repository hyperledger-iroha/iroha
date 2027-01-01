import FastpqPayloadLinked

/-! The ordinary caller allocates 496 bytes, saves the five incoming
register pairs, and calls the first helper. Resume separately at its
return PC. The tag test has the same instruction sequence as the
later ordinary copy gate but its two successors are different. -/
namespace Fastpq.Security.AuthorityNative.Entry
open GuardSave (CPU Bank set)
open WideStack (Stack get)
open DeployConsumer (Image)
open DeployFile (instructions)
open DeployVerify (contents readCode)
set_option maxRecDepth 22000
set_option maxHeartbeats 960000

def first : List Nat :=
  [0xd107c3ff,0xa91a67fa,0xa91b5ff8,0xa91c57f6,0xa91d4ff4,0xa91e7bfd,
   0x910783fd,0xaa0103f5,0xaa0003f3,0x910203f6,0x910283e8,0xaa0103e0,0x950952fc]
def gate : List Nat := [0x394283e8,0x7103fd1f,0x54000500]
def second : List Nat := [0xd10383a8,0xaa1503e0,0x9509808c]

def check (disk : Stack) : Bool :=
  DeployFlow.Normal.HashReturn.check disk && contents disk 0x105bc3b3c first &&
    contents disk 0x105bc3b70 gate && contents disk 0x105bc3c18 second

variable {disk m : Stack} {s h p : Nat} {a : CPU}

theorem base (ok : check disk = true) : DeployFlow.Normal.HashReturn.check disk = true := by
  simp only [check,Bool.and_eq_true_iff] at ok
  exact ok.1.1.1

theorem fetched (ok : check disk = true) (img : Image disk m h s) :
    instructions m s (s+0x105bc3b3c) 13 = some first ∧
    instructions m s (s+0x105bc3b70) 3 = some gate ∧
    instructions m s (s+0x105bc3c18) 3 = some second := by
  simp only [check,Bool.and_eq_true_iff] at ok
  exact ⟨readCode img (by decide) (by decide) (by decide) ok.1.1.2,
    readCode img (by decide) (by decide) (by decide) ok.1.2,
    readCode img (by decide) (by decide) (by decide) ok.2⟩

def opening : List GuardSave.Op :=
  [.subSP 496,.stp 26 25 416,.stp 24 23 432,.stp 22 21 448,.stp 20 19 464,.stp 29 30 480,
    .addSP 29 480,.mov 21 1,.mov 19 0,.addSP 22 128,.addSP 8 160,.mov 0 1,.call 69553136]

theorem decoded : first.mapM GuardSave.decode = some opening ∧
    gate.mapM DeployFlow.Normal.Copy.decode = some [.load 8 31 160 1,.cmp 8 255,.beq 160] ∧
    second.mapM PayloadNative.Copy.decode =
      some [.sub 8 29 224,.core (.mov 0 21),.core (.call 69599792)] := by decide +kernel

def run (s : Nat) (a : CPU) : Option CPU := do
  let ws ← instructions a.mem s a.pc 13
  GuardSave.run a ws

def bind (s : Nat) (a : CPU) : Option CPU := do
  let ws ← instructions a.mem s a.pc 3
  let ops ← ws.mapM PayloadNative.Copy.decode
  return (ops.foldl PayloadNative.Copy.step ⟨a,fun _ => []⟩).cpu

def resume (s : Nat) (a : CPU) : Option CPU := do
  let b ← DeployFlow.Normal.Copy.block s 3 a
  if b.pc = a.pc+168 then bind s b else some b

structure Called (s p : Nat) (a b : CPU) : Prop where
  sp : b.sp = p
  pc : b.pc = s+0x109e1875c
  x0 : b.reg 0 = a.reg 1
  x8 : b.reg 8 = (p+160).toUInt64
  x19 : b.reg 19 = a.reg 0
  x21 : b.reg 21 = a.reg 1
  x22 : b.reg 22 = (p+128).toUInt64
  fp : b.reg 29 = (p+480).toUInt64
  lr : b.reg 30 = (s+0x105bc3b70).toUInt64
  saved : get b.mem (p+416) 80 = get (DeployFlow.Normal.Place.pairs a.mem p a.reg) (p+416) 80
  outside : ∀ i, i < p+416 ∨ p+496 ≤ i → b.mem i = a.mem i
  slot : (b.reg 8).toNat = p+160

structure Bound (s : Nat) (a b : CPU) : Prop where
  sp : b.sp = a.sp
  mem : b.mem = a.mem
  pc : b.pc = s+0x109e23e50
  x0 : b.reg 0 = a.reg 21
  x8 : b.reg 8 = (a.sp+256).toUInt64
  lr : b.reg 30 = (s+0x105bc3c24).toUInt64
  regs : ∀ i, 19 ≤ i → i ≤ 29 → b.reg i = a.reg i

private def active (r : Bank) (p pc : Nat) : Bank :=
  let t := set (set (set r 29 (p+480).toUInt64) 21 (r 1)) 19 (r 0)
  let t := set (set t 22 (p+128).toUInt64) 8 (p+160).toUInt64
  set (set t 0 (r 1)) 30 (pc+52).toUInt64

private def called (a : CPU) (p : Nat) : CPU :=
  ⟨p,a.pc+48+69553136,active a.reg p a.pc,DeployFlow.Normal.Place.pairs a.mem p a.reg⟩

private theorem start (rd : instructions a.mem s a.pc 13 = some first) (stack : a.sp = p+496) :
    run s a = some (called a p) := by
  simp only [run,rd,Option.bind_eq_bind,Option.bind_some,GuardSave.run,decoded.1,Option.map_some,
    opening,List.foldl_cons,List.foldl_nil,GuardSave.step,stack,Nat.add_sub_cancel,
    show (29 : Nat) ≠ 31 by decide,show (22 : Nat) ≠ 31 by decide,show (8 : Nat) ≠ 31 by decide,
    ↓reduceIte]
  rfl

private theorem unchanged (m : Stack) (p : Nat) (r : Bank) (i : Nat)
    (apart : i < p+416 ∨ p+496 ≤ i) : DeployFlow.Normal.Place.pairs m p r i = m i := by
  simp (disch := simp only [CompactFields.width];omega) only
    [DeployFlow.Normal.Place.pairs,ReturnSave.store,ChallengeStack.pair,WideStack.outside]

theorem invoked (ok : check disk = true) (img : Image disk a.mem h s)
    (pc : a.pc = s+0x105bc3b3c) (stack : a.sp = p+496) (fits : p+496 < 2^64) :
    ∃ b, run s a = some b ∧ Called s p a b := by
  have rd : instructions a.mem s a.pc 13 = some first := by rw [pc];exact (fetched ok img).1
  have target : a.pc+48+69553136 = s+0x109e1875c := by omega
  have link : a.pc+52 = s+0x105bc3b70 := by omega
  exact ⟨called a p,start rd stack,rfl,target,rfl,rfl,rfl,rfl,rfl,rfl,
    congrArg Nat.toUInt64 link,rfl,unchanged _ _ _,GuardPowerBytes.repr (by omega)⟩

private def entered (a : CPU) : CPU :=
  let r := set (set a.reg 8 (a.sp+256).toUInt64) 0 (a.reg 21)
  ⟨a.sp,a.pc+8+69599792,set r 30 (a.pc+12).toUInt64,a.mem⟩

private theorem bind_eq (rd : instructions a.mem s a.pc 3 = some second)
    (fits : a.sp+496 < 2^64) (fp : a.reg 29 = (a.sp+480).toUInt64) :
    bind s a = some (entered a) := by
  have addr : a.reg 29 - (224 : Nat).toUInt64 = (a.sp+256).toUInt64 := by
    apply UInt64.toNat_inj.mp
    rw [GuardPowerBytes.repr (show a.sp+256 < 2^64 by omega),UInt64.toNat_sub,fp,
      GuardPowerBytes.repr (show a.sp+480 < 2^64 by omega)]
    change (2^64-224+(a.sp+480))%2^64 = _
    omega
  simp only [bind,rd,decoded.2.2,Option.bind_eq_bind,Option.bind_some,Option.pure_def,
    List.foldl_cons,List.foldl_nil,PayloadNative.Copy.step,GuardSave.step,addr]
  rfl

private theorem tested (ok : check disk = true) (img : Image disk a.mem h s)
    (pc : a.pc = s+0x105bc3b70) :
    DeployFlow.Normal.Copy.block s 3 a = some
      (if a.mem (a.sp+160) = 255 then DeployFlow.Normal.Copy.passed a
      else DeployFlow.Normal.Copy.failed a) := by
  apply DeployFlow.Normal.Copy.tested
  rw [pc]
  exact (fetched ok img).2.1

theorem next (ok : check disk = true) (img : Image disk a.mem h s)
    (pc : a.pc = s+0x105bc3b70) (fits : a.sp+496 < 2^64)
    (fp : a.reg 29 = (a.sp+480).toUInt64) (tag : a.mem (a.sp+160) = 255) :
    ∃ b, resume s a = some b ∧ Bound s a b := by
  let u := DeployFlow.Normal.Copy.passed a
  have go : u.pc = a.pc+168 := rfl
  have atPC : u.pc = s+0x105bc3c18 := by omega
  have rd : instructions u.mem s u.pc 3 = some second := by rw [atPC];exact (fetched ok img).2.2
  have target : u.pc+8+69599792 = s+0x109e23e50 := by omega
  have link : u.pc+12 = s+0x105bc3c24 := by omega
  refine ⟨entered u,?_,rfl,rfl,target,rfl,rfl,congrArg Nat.toUInt64 link,?_⟩
  · rw [resume,tested ok img pc,DeployStrictExit.selected tag,Option.bind_eq_bind,Option.bind_some]
    rw [DeployStrictExit.selected go]
    exact bind_eq rd fits fp
  · intro i lo hi
    simp only [entered,u,DeployFlow.Normal.Copy.passed,GuardSave.set,show i ≠ 30 by omega,
      show i ≠ 0 by omega,show i ≠ 8 by omega,↓reduceIte]

theorem refused (ok : check disk = true) (img : Image disk a.mem h s)
    (pc : a.pc = s+0x105bc3b70) (tag : a.mem (a.sp+160) ≠ 255) :
    resume s a = some {a with pc := s+0x105bc3b7c,reg := set a.reg 8 (a.mem (a.sp+160)).toUInt64} := by
  have skip : (DeployFlow.Normal.Copy.failed a).pc ≠ a.pc+168 := by
    change a.pc+12 ≠ a.pc+168
    omega
  simp only [resume,tested ok img pc,tag,↓reduceIte,Option.bind_eq_bind,Option.bind_some,skip]
  unfold DeployFlow.Normal.Copy.failed
  rw [show a.pc+12 = s+0x105bc3b7c by omega]

#print axioms base
#print axioms fetched
#print axioms decoded
#print axioms invoked
#print axioms next
#print axioms refused
end Fastpq.Security.AuthorityNative.Entry
