import FastpqPayloadAdmission

/-! Hash finalizer from the pending-byte load to the memcpy BL, and
from its return to the final compression BL. The two blocks fetch from
the supplied CPUs independently. -/
namespace Fastpq.Security.PayloadNative.Middle
open GuardSave (CPU set)
open WideStack (Stack put)
open NoritoProof (Bytes)
open DeployFile (instructions)
open DeployVerify (contents readCode)
open DeployConsumer (Image)
open DecoderRefinement (writeLE)
open DeployFlow.Digest (load)
set_option maxHeartbeats 750000
set_option maxRecDepth 22000

def first : List Nat :=
  [0x394323e2,0xf94023e8,0x8b020108,0xf90023e8,0x6f00e400,0xad0683e0,
   0xad0783e0,0xad0883e0,0xad0983e0,0x910343e0,0x91012281,0x95ea0bd4]
def last : List Nat :=
  [0x390323ff,0x910003e0,0x910343e1,0x92800002,0xd2800003,0x960b4d4d]

def check (disk : Stack) : Bool :=
  DeployFlow.Normal.HashReturn.check disk && contents disk 0x107d9dad0 first &&
    contents disk 0x107d9db00 last

theorem base {disk : Stack} (ok : check disk = true) :
    DeployFlow.Normal.HashReturn.check disk = true := by
  simp only [check,Bool.and_eq_true_iff] at ok
  exact ok.1.1

theorem fetched {disk m : Stack} {s h : Nat} (ok : check disk = true) (img : Image disk m h s) :
    instructions m s (s+0x107d9dad0) 12 = some first ∧
    instructions m s (s+0x107d9db00) 6 = some last := by
  simp only [check,Bool.and_eq_true_iff] at ok
  exact ⟨readCode img (by decide) (by decide) (by decide) ok.1.2,
    readCode img (by decide) (by decide) (by decide) ok.2⟩

inductive Op where
  | ldrb (d k : Nat)
  | ldr (d k : Nat)
  | add (d n m : Nat)
  | str (d k : Nat)
  | zero
  | pair (k : Nat)
  | addImm (d n k : Nat)
  | clear (k : Nat)
  | movn (d value : Nat)
  | movz (d value : Nat)
  | back (off : Nat)
  | core (op : GuardSave.Op)
  deriving DecidableEq, Repr

/-- Vector data in this slice use Q0 only. Both MOVN and MOVZ have
unshifted immediates, ADD uses LSL #0 or an unshifted immediate. -/
def decode (w : Nat) : Option Op :=
  let d := w%32
  let n := w/32%32
  let m := w/65536%32
  let k := w/1024%4096
  if w/2^22 = 0x39400000/2^22 ∧ n = 31 ∧ d < 31 then some (.ldrb d k)
  else if w/2^22 = 0xf9400000/2^22 ∧ n = 31 ∧ d < 31 then some (.ldr d (8*k))
  else if w/2^21 = 0x8b000000/2^21 ∧ w/1024%64 = 0 ∧ d < 31 ∧ n < 31 ∧ m < 31 then
    some (.add d n m)
  else if w/2^22 = 0xf9000000/2^22 ∧ n = 31 ∧ d < 31 then some (.str d (8*k))
  else if w = 0x6f00e400 then some .zero
  else if w/2^21 = 0xad000000/2^21 ∧ w/1024%32 = 0 ∧ n = 31 ∧ d = 0 then
    some (.pair (16*(w/32768%64)))
  else if w/2^22 = 0x91000000/2^22 ∧ n < 31 ∧ d < 31 then some (.addImm d n k)
  else if w/2^22 = 0x39000000/2^22 ∧ n = 31 ∧ d = 31 then some (.clear k)
  else if w/2^21 = 0x92800000/2^21 ∧ d < 31 then some (.movn d (w/32%65536))
  else if w/2^21 = 0xd2800000/2^21 ∧ d < 31 then some (.movz d (w/32%65536))
  else if w/2^25 = 0x96000000/2^25 then some (.back (4*(2^26-w%2^26)))
  else (GuardSave.decode w).map Op.core

def update : List Op := [.ldrb 2 200,.ldr 8 64,.add 8 8 2,.str 8 64]
def blank : List Op := [.zero,.pair 208,.pair 240,.pair 272,.pair 304]
def send : List Op := [.core (.addSP 0 208),.addImm 1 20 72,.core (.call 0x7a82f50)]
def compress : List Op :=
  [.clear 200,.core (.addSP 0 0),.core (.addSP 1 208),.movn 2 0,.movz 3 0,.back 0x7d2cacc]

theorem decoded : first.mapM decode = some (update ++ blank ++ send) ∧
    last.mapM decode = some compress := by decide +kernel

structure Local where
  cpu : CPU
  q : Bytes

def step (t : Local) (op : Op) : Local :=
  let a := t.cpu
  let c := {a with pc := a.pc+4}
  let write := fun d x => {t with cpu := {c with reg := set a.reg d x}}
  let store := fun k v => {t with cpu := {c with mem := put a.mem (a.sp+k) v}}
  match op with
  | .core op => {t with cpu := GuardSave.step a op}
  | .ldrb d k => write d (a.mem (a.sp+k)).toUInt64
  | .ldr d k => write d (load a.mem (a.sp+k))
  | .add d n m => write d (a.reg n+a.reg m)
  | .str d k => store k (writeLE 8 (a.reg d).toNat)
  | .zero => ⟨c,List.replicate 16 0⟩
  | .pair k => store k (t.q++t.q)
  | .addImm d n k => write d (a.reg n+k.toUInt64)
  | .clear k => store k [0]
  | .movn d v => write d (~~~v.toUInt64)
  | .movz d v => write d v.toUInt64
  | .back bytes =>
    {t with cpu := {a with pc := a.pc-bytes,reg := set a.reg 30 c.pc.toUInt64}}

def block (s n : Nat) (a : CPU) : Option CPU := do
  let words ← instructions a.mem s a.pc n
  let ops ← words.mapM decode
  return (ops.foldl step ⟨a,[]⟩).cpu

def start (s : Nat) (a : CPU) := block s 12 a
def resume (s : Nat) (a : CPU) := block s 6 a

#print axioms base
#print axioms fetched
#print axioms decoded
end Fastpq.Security.PayloadNative.Middle
