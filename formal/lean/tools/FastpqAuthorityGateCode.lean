import FastpqPayloadLinked

/-! The compact key response check at the return of PublicKey::from_bytes.
Decode the conditional branches independently. CBZ guards the byte load
on the zero-length path. The conditional compare writes NZCV=0 when the
algorithm comparison fails. -/
namespace Fastpq.Security.AuthorityNative.Gate
open WideStack (Stack)
open DeployFile (instructions)
open DeployVerify (contents readCode)
open DeployConsumer (Image)
open GuardSave (CPU set)
open DeployFlow.Digest (load)
set_option maxRecDepth 20000
set_option maxHeartbeats 970000

def status : List Nat := [0xf94007e8,0xb100091f,0x540004c1]
def pair : List Nat := [0xa94163f5,0xb40001b8]
def tag : List Nat := [0x394002a8,0x7100351f,0x54000142]
def valid : List Nat := [0xd1000709,0x6b34011f,0xfa560120,0x540000c1]
def call : List Nat := [0x910006a0,0xaa1703e1,0xaa1603e2,0x9567be41]

def check (disk : Stack) :=
  DeployFlow.Normal.HashReturn.check disk && contents disk 0x109e31108 status &&
    contents disk 0x109e31114 pair && contents disk 0x109e3111c tag &&
    contents disk 0x109e31128 valid && contents disk 0x109e31138 call

theorem base {disk : Stack} (ok : check disk = true) :
    DeployFlow.Normal.HashReturn.check disk = true := by
  simp only [check,Bool.and_eq_true_iff] at ok
  exact ok.1.1.1.1.1

structure Code (m : Stack) (s : Nat) : Prop where
  one : instructions m s (s+0x109e31108) 3 = some status
  two : instructions m s (s+0x109e31114) 2 = some pair
  three : instructions m s (s+0x109e3111c) 3 = some tag
  four : instructions m s (s+0x109e31128) 4 = some valid
  five : instructions m s (s+0x109e31138) 4 = some call

theorem fetched {disk m : Stack} {s h : Nat} (ok : check disk = true)
    (img : Image disk m h s) : Code m s := by
  simp only [check,Bool.and_eq_true_iff] at ok
  exact ⟨readCode img (by decide) (by decide) (by decide) ok.1.1.1.1.2,
    readCode img (by decide) (by decide) (by decide) ok.1.1.1.2,
    readCode img (by decide) (by decide) (by decide) ok.1.1.2,
    readCode img (by decide) (by decide) (by decide) ok.1.2,
    readCode img (by decide) (by decide) (by decide) ok.2⟩

inductive Op
  | core (o : GuardSave.Op)
  | ldr (d off : Nat)
  | cmn (n imm : Nat)
  | bne (off : Nat)
  | cbz (d off : Nat)
  | ldrb (d n off : Nat)
  | cmpW (n imm : Nat)
  | bhs (off : Nat)
  | sub (d n imm : Nat)
  | cmpByte (n r : Nat)
  | ccmp (n r : Nat)
  | add (d n imm : Nat)
  deriving DecidableEq, Repr

def decode (w : Nat) : Option Op :=
  let d := w%32
  let n := w/32%32
  let r := w/65536%32
  let k := w/1024%4096
  let j := w/32%524288
  if w/2^22 = 0x3e5 ∧ n = 31 ∧ d < 31 then some (.ldr d (8*k))
  else if w/2^22 = 0x2c4 ∧ d = 31 ∧ n < 31 then some (.cmn n k)
  else if w/2^24 = 0x54 ∧ d = 1 ∧ j < 2^18 then some (.bne (j*4))
  else if w/2^24 = 0xb4 ∧ d < 31 ∧ j < 2^18 then some (.cbz d (j*4))
  else if w/2^22 = 0xe5 ∧ d < 31 ∧ n < 31 then some (.ldrb d n k)
  else if w/2^22 = 0x1c4 ∧ d = 31 ∧ n < 31 then some (.cmpW n k)
  else if w/2^24 = 0x54 ∧ d = 2 ∧ j < 2^18 then some (.bhs (j*4))
  else if w/2^22 = 0x344 ∧ d < 31 ∧ n < 31 then some (.sub d n k)
  else if w/2^21 = 0x359 ∧ d = 31 ∧ n < 31 ∧ r < 31 ∧ w/1024%64 = 0 then some (.cmpByte n r)
  else if w/2^21 = 0x7d2 ∧ d = 0 ∧ n < 31 ∧ r < 31 ∧ w/1024%64 = 0 then some (.ccmp n r)
  else if w/2^22 = 0x244 ∧ d < 31 ∧ n < 31 then some (.add d n k)
  else (GuardSave.decode w).map Op.core

theorem decoded :
    status.mapM decode = some [.ldr 8 8,.cmn 8 2,.bne 152] ∧
    pair.mapM decode = some [.core (.ldp 21 24 16),.cbz 24 52] ∧
    tag.mapM decode = some [.ldrb 8 21 0,.cmpW 8 13,.bhs 40] ∧
    valid.mapM decode = some [.sub 9 24 1,.cmpByte 8 20,.ccmp 9 22,.bne 24] ∧
    call.mapM decode = some [.add 0 21 1,.core (.mov 1 23),.core (.mov 2 22),
      .core (.call 0x59ef904)] := by decide +kernel

/-- The flag is the live condition at the next branch, Z except that
CMP W followed by B.HS uses C. Each block defines it before any read. -/
structure Local where
  cpu : CPU
  flag : Bool

def step (v : Local) (op : Op) : Local :=
  let a := v.cpu
  let c := {a with pc := a.pc+4}
  let write := fun d x => {v with cpu := {c with reg := set a.reg d x}}
  let jump := fun j => {v with cpu := {a with pc := a.pc+j}}
  match op with
  | .core o => {v with cpu := GuardSave.step a o}
  | .ldr d k => write d (load a.mem (a.sp+k))
  | .cmn n x => ⟨c, decide (a.reg n+x.toUInt64 = 0)⟩
  | .bne k => jump (if v.flag then 4 else k)
  | .cbz d k => jump (if a.reg d = 0 then k else 4)
  | .ldrb d n k => write d (a.mem ((a.reg n).toNat+k)).toUInt64
  | .cmpW n k => ⟨c,decide (k ≤ (a.reg n).toUInt32.toNat)⟩
  | .bhs k => jump (if v.flag then k else 4)
  | .sub d n k => write d (a.reg n-k.toUInt64)
  | .cmpByte n r => ⟨c,decide ((a.reg n).toUInt32 = (a.reg r).toUInt8.toUInt32)⟩
  | .ccmp n r => ⟨c,v.flag && decide (a.reg n = a.reg r)⟩
  | .add d n k => write d (a.reg n+k.toUInt64)

def block (s n : Nat) (a : CPU) : Option CPU := do
  let ws ← instructions a.mem s a.pc n
  let ops ← ws.mapM decode
  return (ops.foldl step ⟨a,false⟩).cpu

def run (s : Nat) (a : CPU) : Option CPU := do
  let b ← block s 3 a
  if b.pc ≠ s+0x109e31114 then return b
  let c ← block s 2 b
  if c.pc ≠ s+0x109e3111c then return c
  let d ← block s 3 c
  if d.pc ≠ s+0x109e31128 then return d
  let e ← block s 4 d
  if e.pc ≠ s+0x109e31138 then return e
  block s 4 e

#print axioms base
#print axioms fetched
#print axioms decoded
end Fastpq.Security.AuthorityNative.Gate
