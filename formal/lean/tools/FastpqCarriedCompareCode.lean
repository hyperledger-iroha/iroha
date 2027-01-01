import FastpqAuthorityAdmission

/-! The straight-line 50-byte comparison after a successful authority
return. The only observed condition flag is Z. Each CCMP takes the
previous Z as its condition and selects NZCV = 0 when it is false. -/
namespace Fastpq.Security.CarriedNative.Compare
open GuardSave (CPU set)
open WideStack (Stack)
open DeployFile (instructions)
open DeployVerify (contents readCode)
open DeployFlow.Normal.Copy (read)
set_option maxHeartbeats 950000
set_option maxRecDepth 18000

def entry : Nat := 0x109e23fd8
def words : List Nat :=
  [0x9101a3e8,0x9104d369,0xf84693ea,0xf84713eb,0xa940352c,
   0xf84793ee,0xf841910f,0xa9414530,0xf8421100,0xf8429101,
   0xa9420d22,0x78431108,0x79406129,0xeb0c015f,0xfa4d0160,
   0xfa5001c0,0xfa5101e0,0xfa420000,0xfa430020,0xfa490100,0x54000b60]

def check (disk : Stack) : Bool :=
  DeployFlow.Normal.HashReturn.check disk && contents disk entry words

theorem base {disk : Stack} (ok : check disk = true) :
    DeployFlow.Normal.HashReturn.check disk = true := (Bool.and_eq_true_iff.mp ok).1

theorem fetched {disk m : Stack} {s h : Nat} (ok : check disk = true)
    (img : DeployConsumer.Image disk m h s) : instructions m s (s+entry) 21 = some words :=
  readCode img (by decide) (by decide) (by decide) (Bool.and_eq_true_iff.mp ok).2

inductive Op where
  | add (d n off : Nat)
  | load (d n off size : Nat)
  | pair (d e n off : Nat)
  | cmp (n m : Nat)
  | ccmp (n m : Nat)
  | beq (off : Nat)
  deriving Repr, DecidableEq

/-- Nonnegative byte displacements for unscaled loads, scaled
displacements for LDP and LDRH, and a forward B.EQ. Compare only
unshifted X registers and recognize CCMP with EQ and zero flags. -/
def decode (w : Nat) : Option Op :=
  let d := w%32
  let n := w/32%32
  let m := w/65536%32
  let e := w/1024%32
  let k := w/1024%4096
  let u := w/4096%256
  if w/2^22 = 0x91000000/2^22 ∧ d < 31 then some (.add d n k)
  else if w/2^20 = 0xf84 ∧ k%4 = 0 ∧ d < 31 then some (.load d n u 8)
  else if w/2^20 = 0x784 ∧ k%4 = 0 ∧ d < 31 then some (.load d n u 2)
  else if w/2^22 = 0x79400000/2^22 ∧ d < 31 then some (.load d n (2*k) 2)
  else if w/2^21 = 0xa9400000/2^21 ∧ d < 31 ∧ e < 31 ∧ d ≠ e then
    some (.pair d e n (8*(w/32768%64)))
  else if w/2^23 = 0x54000000/2^23 ∧ d = 0 then some (.beq (4*(w/32%262144)))
  else if k%64 ≠ 0 ∨ n = 31 ∨ m = 31 then none
  else if w/2^21 = 0xeb000000/2^21 ∧ d = 31 then some (.cmp n m)
  else if w/2^21 = 0xfa400000/2^21 ∧ d = 0 then some (.ccmp n m)
  else none

def loads : List Op :=
  [.add 8 31 104,.add 9 27 308,.load 10 31 105 8,.load 11 31 113 8,
   .pair 12 13 9 0,.load 14 31 121 8,.load 15 8 25 8,.pair 16 17 9 16,
   .load 0 8 33 8,.load 1 8 41 8,.pair 2 3 9 32,.load 8 8 49 2,.load 9 9 48 2]

def tests : List Op :=
  [.cmp 10 12,.ccmp 11 13,.ccmp 14 16,.ccmp 15 17,.ccmp 0 2,.ccmp 1 3,.ccmp 8 9,
   .beq 364]

theorem decoded : words.mapM decode = some (loads ++ tests) := by decide +kernel

structure Local where
  cpu : CPU
  z : Bool

def step (t : Local) (op : Op) : Local :=
  let a := t.cpu
  let next := {a with pc := a.pc+4}
  let addr := fun n off => (if n = 31 then a.sp else (a.reg n).toNat)+off
  let write := fun d val => {t with cpu := {next with reg := set a.reg d val}}
  match op with
  | .add d n off => write d (addr n off).toUInt64
  | .load d n off size => write d (read a.mem (addr n off) size)
  | .pair d e n off =>
    let p := addr n off
    let r := set a.reg d (read a.mem p 8)
    {t with cpu := {next with reg := set r e (read a.mem (p+8) 8)}}
  | .cmp n m => ⟨next,a.reg n == a.reg m⟩
  | .ccmp n m => ⟨next,t.z && a.reg n == a.reg m⟩
  | .beq off => {t with cpu := {a with pc := if t.z then a.pc+off else a.pc+4}}

def run (s : Nat) (a : CPU) : Option CPU := do
  let ws ← instructions a.mem s a.pc 21
  let ops ← ws.mapM decode
  return (ops.foldl step ⟨a,false⟩).cpu

#print axioms base
#print axioms fetched
#print axioms decoded
end Fastpq.Security.CarriedNative.Compare
