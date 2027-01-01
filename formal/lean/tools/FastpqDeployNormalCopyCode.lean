import FastpqDeployNormalWrapperCode

/-! Decode the three-word tag test and the 16 instructions on its
successful edge. General registers use UInt64 and Q0 holds 16 bytes.
All displacement arithmetic uses natural numbers. The execution proof
checks representable addresses and the negative FP displacements.
The earlier instructions setting X29, X22 and X24 are separate anchors.
Their values at the tag test are premises across intervening calls. -/
namespace Fastpq.Security.DeployFlow.Normal.Copy
open GuardSave (CPU set)
open WideStack (Stack get put)
open NoritoProof (Bytes)
open DecoderRefinement (writeLE little)
open DeployConsumer (Image)
open DeployFile (instructions)
open DeployVerify (contents readCode)
set_option maxRecDepth 20000
set_option maxHeartbeats 950000

def entry : Nat := 0x105bc3dd0
def body : Nat := 0x105bc3e78
def gate : List Nat := [0x394283e8,0x7103fd1f,0x54000500]
def words : List Nat :=
  [0xb84212c8,0xb81883a8,0xb940a7e8,0xb8003308,
   0x794153e8,0x3cc2a2c0,0x3d8023e0,0xf84392c9,
   0xf800f2c9,0x3dc023e0,0x3d801be0,0xf806f3e9,
   0x3dc01be0,0xf81a03a9,0x3c809300,0x78007308]

def check (disk : Stack) : Bool :=
  Normal.check disk && contents disk 0x105bc3b54 [0x910783fd] &&
    contents disk 0x105bc3b60 [0x910203f6] && contents disk 0x105bc3c6c [0xd101e3b8] &&
    contents disk entry gate && contents disk body words

variable {s h : Nat} {disk m : Stack} {a : CPU}

theorem base (ok : check disk = true) : Normal.check disk = true := by
  simp only [check,Bool.and_eq_true_iff] at ok
  exact ok.1.1.1.1.1

theorem fetched (ok : check disk = true) (img : Image disk m h s) :
    instructions m s (s+entry) 3 = some gate ∧
    instructions m s (s+body) 16 = some words := by
  simp only [check,Bool.and_eq_true_iff] at ok
  exact ⟨readCode img (by decide) (by decide) (by decide) ok.1.2,
    readCode img (by decide) (by decide) (by decide) ok.2⟩

theorem anchors (ok : check disk = true) (img : Image disk m h s) :
    instructions m s (s+0x105bc3b54) 1 = some [0x910783fd] ∧
    instructions m s (s+0x105bc3b60) 1 = some [0x910203f6] ∧
    instructions m s (s+0x105bc3c6c) 1 = some [0xd101e3b8] := by
  simp only [check,Bool.and_eq_true_iff] at ok
  exact ⟨readCode img (by decide) (by decide) (by decide) ok.1.1.1.1.2,
    readCode img (by decide) (by decide) (by decide) ok.1.1.1.2,
    readCode img (by decide) (by decide) (by decide) ok.1.1.2⟩

theorem bases (b : CPU) (fp : (b.reg 29).toNat = b.sp+480) :
    Normal.step b 0x910783fd = some {b with pc := b.pc+4,reg := set b.reg 29 (b.sp+480).toUInt64} ∧
    Normal.step b 0x910203f6 = some {b with pc := b.pc+4,reg := set b.reg 22 (b.sp+128).toUInt64} ∧
    Normal.step b 0xd101e3b8 = some {b with pc := b.pc+4,reg := set b.reg 24 (b.sp+360).toUInt64} := by
  refine ⟨rfl,rfl,?_⟩
  change (if 120 ≤ (b.reg 29).toNat then
      some {b with pc := b.pc+4,reg := set b.reg 24 ((b.reg 29).toNat-120).toUInt64}
      else none) = _
  rw [fp,DeployStrictExit.selected (show 120 ≤ b.sp+480 by omega),
    show b.sp+480-120 = b.sp+360 by omega]

inductive Op where
  | load (d n off width : Nat)
  | store (d n off back width : Nat)
  | loadQ (n off : Nat)
  | storeQ (n off : Nat)
  | cmp (n value : Nat)
  | beq (off : Nat)
  deriving Repr, DecidableEq

/-- Limit LDUR and vector STUR to nonnegative imm9, and B.EQ to
forward destinations. Scalar STUR accepts either sign. Unsigned
loads and stores scale the 12-bit immediate by the transfer size. -/
def decode (w : Nat) : Option Op :=
  let n := w/32%32
  let d := w%32
  let k := w/1024%4096
  let u := w/4096%512
  let store := fun size =>
    if u < 256 then some (.store d n u 0 size) else some (.store d n 0 (512-u) size)
  if w/2^22 = 0x39400000/2^22 ∧ d < 31 then some (.load d n k 1)
  else if w/2^22 = 0x79400000/2^22 ∧ d < 31 then some (.load d n (2*k) 2)
  else if w/2^22 = 0xb9400000/2^22 ∧ d < 31 then some (.load d n (4*k) 4)
  else if w/2^22 = 0x3dc00000/2^22 ∧ d = 0 then some (.loadQ n (16*k))
  else if w/2^22 = 0x3d800000/2^22 ∧ d = 0 then some (.storeQ n (16*k))
  else if w/2^22 = 0x71000000/2^22 ∧ d = 31 ∧ n < 31 then some (.cmp n k)
  else if w/2^23 = 0x54000000/2^23 ∧ d = 0 then some (.beq (4*(w/32%262144)))
  else if k%4 ≠ 0 then none
  else if w/2^20 = 0xb84 ∧ d < 31 then some (.load d n u 4)
  else if w/2^20 = 0xf84 ∧ d < 31 then some (.load d n u 8)
  else if w/2^20 = 0x3cc ∧ d = 0 then some (.loadQ n u)
  else if w/2^20 = 0x3c8 ∧ d = 0 then some (.storeQ n u)
  else if w/2^21 = 0x78000000/2^21 ∧ d < 31 then store 2
  else if w/2^21 = 0xb8000000/2^21 ∧ d < 31 then store 4
  else if w/2^21 = 0xf8000000/2^21 ∧ d < 31 then store 8
  else none

def testOps : List Op := [.load 8 31 160 1,.cmp 8 255,.beq 160]

def first : List Op :=
  [.load 8 22 33 4,.store 8 29 0 120 4,.load 8 31 164 4,.store 8 24 3 0 4,
   .load 8 31 168 2]

def second : List Op :=
  [.loadQ 22 42,.storeQ 31 128,.load 9 22 57 8,.store 9 22 15 0 8,
   .loadQ 31 128,.storeQ 31 96,.store 9 31 111 0 8,.loadQ 31 96]

def third : List Op := [.store 9 29 0 96 8,.storeQ 24 9,.store 8 24 7 0 2]

theorem decoded : gate.mapM decode = some testOps ∧
    words.mapM decode = some (first ++ second ++ third) := by decide +kernel

structure Local where
  cpu : CPU
  q : Bytes
  z : Bool

def read (m : Stack) (p n : Nat) : UInt64 := (little (get m p n)).toUInt64

def step (v : Local) (op : Op) : Local :=
  let a := v.cpu
  let c := {a with pc := a.pc+4}
  let addr := fun n off => (if n = 31 then a.sp else (a.reg n).toNat)+off
  match op with
  | .load d n off width =>
    {v with cpu := {c with reg := set a.reg d (read a.mem (addr n off) width)}}
  | .store d n off back width =>
    {v with cpu := {c with mem := put a.mem (addr n off-back) (writeLE width (a.reg d).toNat)}}
  | .loadQ n off => {v with cpu := c,q := get a.mem (addr n off) 16}
  | .storeQ n off => {v with cpu := {c with mem := put a.mem (addr n off) v.q}}
  | .cmp n k => {v with cpu := c,z := decide ((a.reg n).toUInt32.toNat = k)}
  | .beq off => {v with cpu := {a with pc := a.pc+(if v.z then off else 4)}}

def block (s n : Nat) (a : CPU) : Option CPU := do
  let ws ← instructions a.mem s a.pc n
  let ops ← ws.mapM decode
  return (ops.foldl step ⟨a,[],false⟩).cpu

/-- An encoding refusal stops at the fallthrough PC. Only the taken
branch continues through the unaligned copy. -/
def run (s : Nat) (a : CPU) : Option CPU := do
  let b ← block s 3 a
  if b.pc = s+body then block s 16 b else some b

#print axioms base
#print axioms fetched
#print axioms anchors
#print axioms bases
#print axioms decoded
end Fastpq.Security.DeployFlow.Normal.Copy
