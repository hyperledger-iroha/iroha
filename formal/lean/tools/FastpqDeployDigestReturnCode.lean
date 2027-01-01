import FastpqDeployDigestInput

/-! The five blocks used on successful digest return. Decode the
nonnegative offsets and the branch immediates in these blocks. Q0 and
the equality bit are local, each defined before use within a block.
As for GuardSave, addresses are mathematical naturals. The attachment
to loaded memory below establishes bounds for the selected execution. -/
namespace Fastpq.Security.DeployFlow.Digest
open GuardSave (CPU set)
open WideStack (Stack get put)
open NoritoProof (Bytes)
open DeployFile (instructions)
open DeployConsumer (Image)
open DeployVerify (contents readCode)
set_option maxHeartbeats 1000000
set_option maxRecDepth 24000

def first : List Nat :=
  [0x3943bfe8,0x32000108,0x3dc037e0,0x3c801260,0x3ccdf280,0x3d800660,
   0x39008268,0x39000275,0x910803ff,0xa9427bfd,0xa9414ff4,0xa8c357f6,0xd65f03c0]
def test : List Nat := [0x394003e8,0x7103fd1f,0x54000380]
def halves : List Nat :=
  [0x52800008,0x3cc013e0,0x3c801260,0x3cc113e0,0x3c811260,0x1400000d]
def last : List Nat := [0x39000268,0xa94d7bfd,0xa94c4ff4,0x910383ff,0xd65f03c0]
def gate : List Nat := [0x394283e8,0x36000108]

def check (disk : Stack) : Bool :=
  Caller.check disk && contents disk entry first && contents disk bridge test &&
    contents disk 0x105b6cf98 halves && contents disk 0x105b6cfe0 last && contents disk inspect gate

theorem fetched {s h : Nat} {disk m : Stack} (ok : check disk = true) (img : Image disk m h s) :
    Caller.check disk = true ∧
    instructions m s (s+entry) 13 = some first ∧ instructions m s (s+bridge) 3 = some test ∧
    instructions m s (s+0x105b6cf98) 6 = some halves ∧
    instructions m s (s+0x105b6cfe0) 5 = some last ∧ instructions m s (s+inspect) 2 = some gate := by
  simp only [check,Bool.and_eq_true_iff] at ok
  exact ⟨ok.1.1.1.1.1,readCode img (by decide) (by decide) (by decide) ok.1.1.1.1.2,
    readCode img (by decide) (by decide) (by decide) ok.1.1.1.2,
    readCode img (by decide) (by decide) (by decide) ok.1.1.2,
    readCode img (by decide) (by decide) (by decide) ok.1.2,
    readCode img (by decide) (by decide) (by decide) ok.2⟩

inductive Op where
  | core (op : GuardSave.Op)
  | ldpPost (x y inc : Nat)
  | ldrb (d n off : Nat)
  | strb (d n off : Nat)
  | ldrQ (n off : Nat)
  | strQ (n off : Nat)
  | orOne (d n : Nat)
  | movz (d value : Nat)
  | cmp (n value : Nat)
  | beq (off : Nat)
  | tbz0 (d off : Nat)
  | b (off : Nat)
  deriving DecidableEq, Repr

/-- Restrict vector data registers to Q0. ORR uses the 32-bit
logical immediate N=0, immr=0, imms=0, which expands to one. -/
def decode (w : Nat) : Option Op :=
  let d := w%32
  let n := w/32%32
  let v := w/1024%4096
  let b := w/1024%32
  if w/2^21 = 0xa8c00000/2^21 ∧ n = 31 ∧ d < 31 ∧ b < 31 ∧ d ≠ b then
    some (.ldpPost d b (8*(w/32768%64)))
  else if w/2^22 = 0x39400000/2^22 ∧ d < 31 then some (.ldrb d n v)
  else if w/2^22 = 0x39000000/2^22 ∧ d < 31 then some (.strb d n v)
  else if w/2^22 = 0x3dc00000/2^22 ∧ d = 0 then some (.ldrQ n (16*v))
  else if w/2^22 = 0x3d800000/2^22 ∧ d = 0 then some (.strQ n (16*v))
  else if w/2^20 = 0x3cc ∧ v%4 = 0 ∧ d = 0 then some (.ldrQ n (w/4096%256))
  else if w/2^20 = 0x3c8 ∧ v%4 = 0 ∧ d = 0 then some (.strQ n (w/4096%256))
  else if w/1024 = 0x32000000/1024 ∧ d < 31 ∧ n < 31 then some (.orOne d n)
  else if w/2^21 = 0x52800000/2^21 ∧ d < 31 then some (.movz d (w/32%65536))
  else if w/2^22 = 0x71000000/2^22 ∧ d = 31 ∧ n < 31 then some (.cmp n v)
  else if w/2^23 = 0x54000000/2^23 ∧ d = 0 then some (.beq (4*(w/32%262144)))
  else if w/2^18 = 0x36000000/2^18 ∧ d < 31 then some (.tbz0 d (4*(w/32%8192)))
  else if w/2^25 = 0x14000000/2^25 then some (.b (4*(w%2^25)))
  else (GuardSave.decode w).map Op.core

structure Local where
  cpu : CPU
  q : Bytes
  z : Bool

def step (t : Local) (op : Op) : Local :=
  let a := t.cpu
  let c := {a with pc := a.pc+4}
  let write := fun d x => {t with cpu := {c with reg := set a.reg d x}}
  let store := fun n off xs => {t with cpu := {c with mem := put a.mem (CopyDigest.address a n off) xs}}
  let jump := fun off => {t with cpu := {a with pc := a.pc+off}}
  match op with
  | .core x => {t with cpu := GuardSave.step a x}
  | .ldpPost x y inc =>
    let v := GuardSave.step a (.ldp x y 0)
    {t with cpu := {v with sp := a.sp+inc}}
  | .ldrb d n off => write d (a.mem (CopyDigest.address a n off)).toUInt64
  | .strb d n off => store n off [(a.reg d).toUInt8]
  | .ldrQ n off => {t with cpu := c, q := get a.mem (CopyDigest.address a n off) 16}
  | .strQ n off => store n off t.q
  | .orOne d n => write d ((a.reg n).toUInt32 ||| 1).toUInt64
  | .movz d value => write d value.toUInt64
  | .cmp n value => {t with cpu := c, z := decide ((a.reg n).toUInt32.toNat = value)}
  | .beq off => jump (if t.z then off else 4)
  | .tbz0 d off => jump (if (a.reg d).toNat%2 = 0 then off else 4)
  | .b off => jump off

def block (s n : Nat) (a : CPU) : Option CPU := do
  let code ← instructions a.mem s a.pc n
  let ops ← code.mapM decode
  return (ops.foldl step ⟨a,[],false⟩).cpu

def run (s : Nat) (a : CPU) : Option CPU := do
  let b ← block s 13 a
  let c ← block s 3 b
  let d ← block s 6 c
  let e ← block s 5 d
  block s 2 e

def one : List Op :=
  [.ldrb 8 31 239,.orOne 8 8,.ldrQ 31 208,.strQ 19 1,.ldrQ 20 223,.strQ 19 16,
   .strb 8 19 32,.strb 21 19 0,.core (.addSP 31 512),.core (.ldp 29 30 32),
   .core (.ldp 20 19 16),.ldpPost 22 21 48,.core (.ret 30)]
def two : List Op := [.ldrb 8 31 0,.cmp 8 255,.beq 112]
def three : List Op := [.movz 8 0,.ldrQ 31 1,.strQ 19 1,.ldrQ 31 17,.strQ 19 17,.b 52]
def four : List Op := [.strb 8 19 0,.core (.ldp 29 30 208),.core (.ldp 20 19 192),
  .core (.addSP 31 224),.core (.ret 30)]
def five : List Op := [.ldrb 8 31 160,.tbz0 8 32]

theorem decoded : first.mapM decode = some one ∧ test.mapM decode = some two ∧
    halves.mapM decode = some three ∧ last.mapM decode = some four ∧
    gate.mapM decode = some five := by decide +kernel

#print axioms fetched
#print axioms decoded
end Fastpq.Security.DeployFlow.Digest
