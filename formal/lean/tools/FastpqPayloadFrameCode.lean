import FastpqPayloadInitCode

/-! The first 21 instructions of the finalizer, stopping before LDRB.
The input pointer is X1. The packed image is fetched through the same
readCode lemma as the caller. Each vector load observes the current stack. -/
namespace Fastpq.Security.PayloadNative.Frame
open GuardSave (CPU set)
open WideStack (Stack get put)
open DeployConsumer (Image)
open DeployFile (instructions)
open DeployVerify (contents readCode)
set_option maxHeartbeats 1200000
set_option maxRecDepth 22000

def code : List Nat :=
  [0xa9bd6ffc,0xa9014ff4,0xa9027bfd,0x910083fd,0xd10743ff,0xaa0003f3,
   0x3dc03022,0x910003f4,0xad440420,0xad0407e0,0xad450420,0x3d802be0,
   0xad058be1,0xad420420,0xad0207e0,0xad430420,0xad0307e0,0xad400420,
   0xad0007e0,0xad410420,0xad0107e0]

def check (disk : Stack) : Bool :=
  DeployFlow.Normal.HashReturn.check disk && contents disk 0x107d9da7c code

theorem base {disk : Stack} (ok : check disk = true) :
    DeployFlow.Normal.HashReturn.check disk = true :=
  (Bool.and_eq_true_iff.mp ok).1

theorem fetched {disk m : Stack} {s h : Nat} (ok : check disk = true) (img : Image disk m h s) :
    instructions m s (s+0x107d9da7c) 21 = some code :=
  readCode img (by decide) (by decide) (by decide) (Bool.and_eq_true_iff.mp ok).2

inductive Op where
  | init (op : Init.Op)
  | ldp (x y base off : Nat)
  | str (x off : Nat)
  deriving DecidableEq, Repr

def decode (w : Nat) : Option Op :=
  let d := w%32
  let n := w/32%32
  let t := w/1024%32
  if w/2^21 = 0xad400000/2^21 ∧ n < 31 ∧ d ≠ t then
    some (.ldp d t n (16*(w/32768%64)))
  else if w/2^22 = 0x3d800000/2^22 ∧ n = 31 then some (.str d (16*(w/1024%4096)))
  else (Init.decode w).map Op.init

def start : List Op :=
  [.init (.save 28 27 48),.init (.core (.stp 20 19 16)),.init (.core (.stp 29 30 32)),
    .init (.core (.addSP 29 32)),.init (.core (.subSP 464)),.init (.core (.mov 19 0))]

def high : List Op :=
  [.init (.vector 2 1 192),.init (.core (.addSP 20 0)),.ldp 0 1 1 128,
   .init (.pair 0 1 128),.ldp 0 1 1 160,.str 0 160,.init (.pair 1 2 176)]

def pair (k : Nat) : List Op := [.ldp 0 1 1 k,.init (.pair 0 1 k)]

theorem decoded : code.mapM decode = some
    (start ++ high ++ pair 64 ++ pair 96 ++ pair 0 ++ pair 32) := by decide +kernel

def step (t : Init.Local) (op : Op) : Init.Local :=
  let a := t.cpu
  let c := {a with pc := a.pc+4}
  match op with
  | .init op => Init.step t op
  | .ldp x y n off =>
    let p := (a.reg n).toNat+off
    ⟨c,fun i => if i = x then get a.mem p 16 else if i = y then get a.mem (p+16) 16 else t.simd i⟩
  | .str x off => {t with cpu := {c with mem := put a.mem (a.sp+off) (t.simd x)}}

def run (s : Nat) (a : CPU) : Option CPU := do
  let ws ← instructions a.mem s a.pc 21
  let ops ← ws.mapM decode
  return (ops.foldl step ⟨a,fun _ => []⟩).cpu

#print axioms base
#print axioms fetched
#print axioms decoded
end Fastpq.Security.PayloadNative.Frame
