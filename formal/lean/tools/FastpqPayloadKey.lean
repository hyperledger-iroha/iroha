import FastpqPayloadAdmission

/-! The return gate of the ordinary key helper and the call of the
payload hash function. The alternative LDP is an independent entry,
after a different callee. No behavior of either helper is assumed.
As in the caller model, a block fetch precedes its execution, memory
is a total byte stack and stack addresses use natural numbers. -/
namespace Fastpq.Security.PayloadNative.Key
open DeployFlow.Digest (load)
open GuardSave (CPU set)
open WideStack (Stack put)
open DecoderRefinement (writeLE)
open DeployConsumer (Image)
open DeployFile (instructions)
open DeployVerify (contents readCode)
set_option maxHeartbeats 750000
set_option maxRecDepth 18000

def gate : List Nat := [0xf94053e8,0xb100051f,0x54000261]
def fast : List Nat := [0xa94adff4,0x14000024]
def other : List Nat := [0xa9795fb4]
def call : List Nat := [0xa9055ff4,0x910283e8,0xaa1503e0,0x97d6975b]

def check (disk : Stack) : Bool :=
  DeployFlow.Normal.HashReturn.check disk &&
    contents disk 0x105bc3d20 gate && contents disk 0x105bc3d2c fast &&
    contents disk 0x105bc3dbc other && contents disk 0x105bc3dc0 call

variable {disk m : Stack} {s h : Nat} {a : CPU}

theorem base (ok : check disk = true) : DeployFlow.Normal.HashReturn.check disk = true := by
  simp only [check,Bool.and_eq_true_iff] at ok
  exact ok.1.1.1.1

structure Code (m : Stack) (s : Nat) : Prop where
  tag : instructions m s (s+0x105bc3d20) 3 = some gate
  success : instructions m s (s+0x105bc3d2c) 2 = some fast
  alt : instructions m s (s+0x105bc3dbc) 1 = some other
  hash : instructions m s (s+0x105bc3dc0) 4 = some call

theorem fetched (ok : check disk = true) (img : Image disk m h s) : Code m s := by
  simp only [check,Bool.and_eq_true_iff] at ok
  exact ⟨readCode img (by decide) (by decide) (by decide) ok.1.1.1.2,
    readCode img (by decide) (by decide) (by decide) ok.1.1.2,
    readCode img (by decide) (by decide) (by decide) ok.1.2,
    readCode img (by decide) (by decide) (by decide) ok.2⟩

inductive Op where
  | ldr (d off : Nat)
  | cmn (n value : Nat)
  | bne (off : Nat)
  | ldp (x y off : Nat)
  | ldpFP (x y back : Nat)
  | branch (off : Nat)
  | stp (x y off : Nat)
  | addSP (d off : Nat)
  | mov (d src : Nat)
  | bl (back : Nat)
  deriving DecidableEq, Repr

/-- Selected forms with unsigned SP offsets, negative FP offset,
forward B and B.NE, and backward BL. CMN retains the zero flag. -/
def decode (w : Nat) : Option Op :=
  let d := w%32
  let n := w/32%32
  let y := w/1024%32
  let imm := w/1024%4096
  let pair := w/32768%128
  let src := w/65536%32
  if w/2^22 = 0xf9400000/2^22 ∧ n = 31 ∧ d < 31 then some (.ldr d (8*imm))
  else if w/2^22 = 0xb1000000/2^22 ∧ n < 31 ∧ d = 31 then some (.cmn n imm)
  else if w/2^23 = 0x54000000/2^23 ∧ d = 1 then some (.bne (4*(w/32%2^18)))
  else if w/2^21 = 0xa9400000/2^21 ∧ n = 31 ∧ d < 31 ∧ y < 31 ∧ d ≠ y then
    some (.ldp d y (8*pair))
  else if w/2^21 = 0xa9600000/2^21 ∧ n = 29 ∧ d < 31 ∧ y < 31 ∧ d ≠ y then
    some (.ldpFP d y (8*(128-pair)))
  else if w/2^25 = 0x14000000/2^25 then some (.branch (4*(w%2^25)))
  else if w/2^21 = 0xa9000000/2^21 ∧ n = 31 ∧ d < 31 ∧ y < 31 then
    some (.stp d y (8*pair))
  else if w/2^22 = 0x91000000/2^22 ∧ n = 31 ∧ d < 31 then some (.addSP d imm)
  else if w/2^21 = 0xaa000000/2^21 ∧ w/32%2048 = 31 ∧ d < 31 ∧ src < 31 then
    some (.mov d src)
  else if w/2^25 = 0x96000000/2^25 then some (.bl (4*(2^26-w%2^26)))
  else none

theorem decoded :
    gate.mapM decode = some [.ldr 8 160,.cmn 8 1,.bne 76] ∧
    fast.mapM decode = some [.ldp 20 23 168,.branch 144] ∧
    other.mapM decode = some [.ldpFP 20 23 112] ∧
    call.mapM decode = some [.stp 20 23 80,.addSP 8 160,.mov 0 21,.bl 10855060] := by
  decide +kernel

structure Local where
  cpu : CPU
  z : Bool

def step (v : Local) (op : Op) : Local :=
  let a := v.cpu
  let c := {a with pc := a.pc+4}
  let next := fun r => {v with cpu := {c with reg := r}}
  let jump := fun off => {v with cpu := {a with pc := a.pc+off}}
  let pair := fun x y p =>
    next (set (set a.reg x (load a.mem p)) y (load a.mem (p+8)))
  match op with
  | .ldr d off => next (set a.reg d (load a.mem (a.sp+off)))
  | .cmn n imm => ⟨c,decide (a.reg n + imm.toUInt64 = 0)⟩
  | .bne off => jump (if v.z then 4 else off)
  | .ldp x y off => pair x y (a.sp+off)
  | .ldpFP x y back => pair x y ((a.reg 29).toNat-back)
  | .branch off => jump off
  | .stp x y off =>
    let bytes := writeLE 8 (a.reg x).toNat ++ writeLE 8 (a.reg y).toNat
    {v with cpu := {c with mem := put a.mem (a.sp+off) bytes}}
  | .addSP d off => next (set a.reg d (a.sp+off).toUInt64)
  | .mov d src => next (set a.reg d (a.reg src))
  | .bl back => {v with cpu := {a with pc := a.pc-back,reg := set a.reg 30 c.pc.toUInt64}}

def block (s n : Nat) (a : CPU) : Option CPU := do
  let ws ← instructions a.mem s a.pc n
  let ops ← ws.mapM decode
  return (ops.foldl step ⟨a,false⟩).cpu

def run (s : Nat) (a : CPU) : Option CPU := do
  let b ← block s 3 a
  if b.pc = a.pc+12 then
    let c ← block s 2 b
    block s 4 c
  else some b

def resume (s : Nat) (a : CPU) : Option CPU := do
  let c ← block s 1 a
  block s 4 c

structure CalledAt (a b : CPU) (off target link : Nat) : Prop where
  sp : b.sp = a.sp
  pc : b.pc = target
  x0 : b.reg 0 = a.reg 21
  x8 : b.reg 8 = (a.sp+160).toUInt64
  x20 : b.reg 20 = load a.mem (a.sp+off)
  x23 : b.reg 23 = load a.mem (a.sp+off+8)
  x21 : b.reg 21 = a.reg 21
  x22 : b.reg 22 = a.reg 22
  x24 : b.reg 24 = a.reg 24
  x29 : b.reg 29 = a.reg 29
  lr : b.reg 30 = link.toUInt64
  mem : b.mem = put a.mem (a.sp+80) (writeLE 8 (b.reg 20).toNat ++ writeLE 8 (b.reg 23).toNat)

abbrev CalledFrom (s : Nat) (a b : CPU) (off : Nat) : Prop :=
  CalledAt a b off (s+0x105169b38) (s+0x105bc3dd0)

abbrev Called (s : Nat) (a b : CPU) : Prop := CalledFrom s a b 168

private theorem folded {n : Nat} {ws : List Nat} {ops : List Op}
    (rd : instructions a.mem s a.pc n = some ws) (dec : ws.mapM decode = some ops) :
    block s n a = some (ops.foldl step ⟨a,false⟩).cpu := by
  simp only [block,rd,dec,Option.bind_eq_bind,Option.bind_some,Option.pure_def]

theorem zero (x : UInt64) : x+1 = 0 ↔ x = 0xffffffffffffffff := by
  constructor
  · intro eq
    have n := congrArg UInt64.toNat eq
    rw [UInt64.toNat_add] at n
    change (x.toNat+1)%2^64 = 0 at n
    have fit : x.toNat < 2^64 := x.toNat_lt
    apply UInt64.toNat_inj.mp
    change x.toNat = 0xffffffffffffffff
    omega
  · rintro rfl
    rfl

private def tested (a : CPU) (target : Nat) : CPU :=
  {a with pc := target,reg := set a.reg 8 (load a.mem (a.sp+160))}

private theorem gate_eq (code : Code a.mem s) (pc : a.pc = s+0x105bc3d20) :
    block s 3 a = some (tested a (if load a.mem (a.sp+160) = 0xffffffffffffffff
      then s+0x105bc3d2c else s+0x105bc3d74)) := by
  have rd : instructions a.mem s a.pc 3 = some gate := by rw [pc]; exact code.tag
  rw [folded rd decoded.1]
  have read8 (n : UInt64) : set a.reg 8 n 8 = n := rfl
  simp only [List.foldl_cons,List.foldl_nil,step,read8,decide_eq_true_eq,
    show (1 : Nat).toUInt64 = 1 by rfl,zero,tested]
  split <;> congr 2 <;> omega

private def paired (a : CPU) (p off : Nat) : CPU :=
  let r := set a.reg 20 (load a.mem (a.sp+off))
  {a with pc := p,reg := set r 23 (load a.mem (a.sp+off+8))}

private def finish (c : CPU) : CPU :=
  let r := set (set c.reg 8 (c.sp+160).toUInt64) 0 (c.reg 21)
  let bytes := writeLE 8 (c.reg 20).toNat ++ writeLE 8 (c.reg 23).toNat
  ⟨c.sp,c.pc+12-10855060,set r 30 (c.pc+16).toUInt64,put c.mem (c.sp+80) bytes⟩

private theorem finish_eq (rd : instructions a.mem s a.pc 4 = some call) :
    block s 4 a = some (finish a) := folded rd decoded.2.2.2

private theorem hit (r : GuardSave.Bank) (i : Nat) (x : UInt64) :
    set r i x i = x := by simp [GuardSave.set]

private theorem miss (r : GuardSave.Bank) (i j : Nat) (x : UInt64) (h : j ≠ i) :
    set r i x j = r j := by simp only [GuardSave.set,h,↓reduceIte]

private theorem effect (a : CPU) (p off : Nat) :
    CalledAt a (finish (paired a p off)) off (p+12-10855060) (p+16) := by
  constructor <;> simp (disch := decide) only [finish,paired,hit,miss]

private theorem sent (code : Code a.mem s) (off : Nat) :
    ∃ b, block s 4 (paired a (s+0x105bc3dc0) off) = some b ∧ CalledFrom s a b off := by
  have rd : instructions (paired a (s+0x105bc3dc0) off).mem s (paired a (s+0x105bc3dc0) off).pc 4 = some call :=
    code.hash
  refine ⟨finish (paired a (s+0x105bc3dc0) off),finish_eq rd,?_⟩
  have dest : s+0x105bc3dc0+12-10855060 = s+0x105169b38 := by omega
  have link : s+0x105bc3dc0+16 = s+0x105bc3dd0 := by omega
  have result := effect a (s+0x105bc3dc0) off
  rw [dest,link] at result
  exact result

private theorem fast_eq (rd : instructions a.mem s a.pc 2 = some fast)
    (pc : a.pc = s+0x105bc3d2c) : block s 2 a = some (paired a (s+0x105bc3dc0) 168) := by
  have dest : a.pc+4+144 = s+0x105bc3dc0 := by omega
  rw [folded rd decoded.2.1]
  simp only [List.foldl_cons,List.foldl_nil,step,paired,dest]

private theorem taken {b c d : CPU} (r : block s 3 a = some b)
    (fall : b.pc = a.pc+12) (p : block s 2 b = some c) (q : block s 4 c = some d) :
    run s a = some d := by
  simp only [run,r,Option.bind_eq_bind,Option.bind_some,fall,↓reduceIte,p,q]

private theorem skip {b : CPU} (r : block s 3 a = some b)
    (jump : b.pc ≠ a.pc+12) : run s a = some b := by
  simp only [run,r,Option.bind_eq_bind,Option.bind_some,jump,↓reduceIte]

theorem invoked (ok : check disk = true) (img : Image disk a.mem h s)
    (pc : a.pc = s+0x105bc3d20) (tag : load a.mem (a.sp+160) = 0xffffffffffffffff) :
    ∃ b, run s a = some b ∧ Called s a b := by
  have code := fetched ok img
  let v := tested a (s+0x105bc3d2c)
  have fall : v.pc = a.pc+12 := by change s+0x105bc3d2c = _;omega
  have r : block s 3 a = some v := by rw [gate_eq code pc,DeployStrictExit.selected tag]
  have rd : instructions v.mem s v.pc 2 = some fast := code.success
  obtain ⟨b,done,post⟩ := sent (a:=v) code 168
  refine ⟨b,taken r fall (fast_eq rd rfl) done,post.sp,post.pc,post.x0,post.x8,
    post.x20,post.x23,post.x21,post.x22,post.x24,post.x29,post.lr,post.mem⟩

theorem refused (ok : check disk = true) (img : Image disk a.mem h s)
    (pc : a.pc = s+0x105bc3d20) (tag : load a.mem (a.sp+160) ≠ 0xffffffffffffffff) :
    run s a = some {a with pc := s+0x105bc3d74,reg := set a.reg 8 (load a.mem (a.sp+160))} := by
  have eq := gate_eq (fetched ok img) pc
  simp only [tag,↓reduceIte] at eq
  apply skip eq
  change s+0x105bc3d74 ≠ a.pc+12
  omega

theorem alternate (ok : check disk = true) (img : Image disk a.mem h s)
    (pc : a.pc = s+0x105bc3dbc) (fp : (a.reg 29).toNat = a.sp+480) :
    ∃ b, resume s a = some b ∧ CalledFrom s a b 368 := by
  have code := fetched ok img
  have rd : instructions a.mem s a.pc 1 = some other := by rw [pc]; exact code.alt
  have pair : block s 1 a = some (paired a (s+0x105bc3dc0) 368) := by
    rw [folded rd decoded.2.2.1]
    change some (CPU.mk a.sp (a.pc+4)
      (set (set a.reg 20 (load a.mem ((a.reg 29).toNat-112))) 23
        (load a.mem ((a.reg 29).toNat-112+8))) a.mem) = _
    rw [fp,show a.sp+480-112 = a.sp+368 by omega,pc,Nat.add_assoc s 0x105bc3dbc]
    rfl
  obtain ⟨b,done,post⟩ := sent code 368
  exact ⟨b,by rw [resume,pair,Option.bind_eq_bind,Option.bind_some,done],post⟩

#print axioms base
#print axioms fetched
#print axioms decoded
#print axioms zero
#print axioms invoked
#print axioms refused
#print axioms alternate
end Fastpq.Security.PayloadNative.Key
