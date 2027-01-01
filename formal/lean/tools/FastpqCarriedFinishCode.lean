import FastpqAuthorityAdmission

/-! The deployed authority helper computes the two signature references and
writes the single-key descriptor. Its backward branch targets the epilogue.
Fetch that epilogue from memory after all five stores. -/
namespace Fastpq.Security.CarriedNative.Finish
open GuardSave (CPU set)
open WideStack (Stack put)
open DeployConsumer (Image)
open DeployFile (instructions)
open DeployVerify (contents readCode)
open DeployFlow.Digest (load)
open DecoderRefinement (writeLE)
set_option maxRecDepth 17000
set_option maxHeartbeats 840000

def body : List Nat :=
  [0x91062368,0xf940c769,0xb100053f,0x9a8803e8,0x91072369,0x33185f53,
   0xa9005719,0xf9000b16,0x79003313,0x39006b14,0xa9022309,0x17ffffed]
def tail : List Nat :=
  [0xa9527bfd,0xa9514ff4,0xa95057f6,0xa94f5ff8,0xa94e67fa,0xa94d6ffc,0x9104c3ff,0xd65f03c0]

def check (disk : Stack) : Bool :=
  DeployFlow.Normal.HashReturn.check disk &&
    contents disk 0x109e24194 body && contents disk 0x109e24174 tail

variable {disk m : Stack} {s h : Nat}

theorem base (ok : check disk = true) : DeployFlow.Normal.HashReturn.check disk = true := by
  simp only [check,Bool.and_eq_true_iff] at ok
  exact ok.1.1

structure Code (m : Stack) (s : Nat) : Prop where
  store : instructions m s (s+0x109e24194) 12 = some body
  epilogue : instructions m s (s+0x109e24174) 8 = some tail

theorem fetched (ok : check disk = true) (img : Image disk m h s) : Code m s := by
  simp only [check,Bool.and_eq_true_iff] at ok
  exact ⟨readCode img (by decide) (by decide) (by decide) ok.1.2,
    readCode img (by decide) (by decide) (by decide) ok.2⟩

inductive Op where
  | core (v : GuardSave.Op)
  | add (d n k : Nat)
  | ldr (d n off : Nat)
  | cmn (n k : Nat)
  | zeroEq (d e : Nat)
  | bfi8 (d n : Nat)
  | stp (d e n off : Nat)
  | str (size d n off : Nat)
  | back (bytes : Nat)
  deriving DecidableEq, Repr

/-- Selected CSEL Xd, XZR, Xe, EQ and BFI Wd, Wn, #8, #24 forms.
The stores use unsigned offsets and the branch uses a negative displacement. -/
def decode (w : Nat) : Option Op :=
  let d := w%32
  let n := w/32%32
  let e := w/1024%32
  let k := w/1024%4096
  let r := w/65536%32
  if w/2^22 = 0x91000000/2^22 ∧ n < 31 ∧ d < 31 then some (.add d n k)
  else if w/2^22 = 0xf9400000/2^22 ∧ n < 31 ∧ d < 31 then some (.ldr d n (8*k))
  else if w/2^22 = 0xb1000000/2^22 ∧ n < 31 ∧ d = 31 then some (.cmn n k)
  else if w/2^21 = 0x9a800000/2^21 ∧ w/32%2048 = 31 ∧ r < 31 ∧ d < 31 then
    some (.zeroEq d r)
  else if w/1024 = 0x33185c00/1024 ∧ d < 31 ∧ n < 31 then some (.bfi8 d n)
  else if w/2^21 = 0xa9000000/2^21 ∧ d < 31 ∧ e < 31 ∧ n < 31 then
    some (.stp d e n (8*(w/32768%64)))
  else if w/2^22 = 0xf9000000/2^22 ∧ d < 31 ∧ n < 31 then some (.str 8 d n (8*k))
  else if w/2^22 = 0x79000000/2^22 ∧ d < 31 ∧ n < 31 then some (.str 2 d n (2*k))
  else if w/2^22 = 0x39000000/2^22 ∧ d < 31 ∧ n < 31 then some (.str 1 d n k)
  else if w/2^25 = 0x16000000/2^25 then some (.back (4*(2^26-w%2^26)))
  else (GuardSave.decode w).map Op.core

def success : List Op :=
  [.add 8 27 392,.ldr 9 27 392,.cmn 9 1,.zeroEq 8 8,.add 9 27 456,.bfi8 19 26,
   .stp 25 21 24 0,.str 8 22 24 16,.str 2 19 24 24,.str 1 20 24 26,
   .stp 9 8 24 32,.back 76]
def close : List Op :=
  [.core (.ldp 29 30 288),.core (.ldp 20 19 272),.core (.ldp 22 21 256),
   .core (.ldp 24 23 240),.core (.ldp 26 25 224),.core (.ldp 28 27 208),
   .core (.addSP 31 304),.core (.ret 30)]

theorem decoded : body.mapM decode = some success ∧ tail.mapM decode = some close := by
  decide +kernel

/-- BFI inserts the low 24 bits of the source in bits 8 through 31.
A write to Wd clears bits 32 through 63 of Xd. -/
def insert (d n : UInt64) : UInt64 :=
  (d.toNat%256 + (n.toNat%2^24)*256).toUInt64

structure Local where
  cpu : CPU
  z : Bool

def step (t : Local) (op : Op) : Local :=
  let a := t.cpu
  let c := {a with pc := a.pc+4}
  let next := fun d v => {t with cpu := {c with reg := set a.reg d v}}
  let store := fun m => {t with cpu := {c with mem := m}}
  match op with
  | .core v => {t with cpu := GuardSave.step a v}
  | .add d n k => next d (a.reg n + k.toUInt64)
  | .ldr d n k => next d (load a.mem (a.reg n + k.toUInt64).toNat)
  | .cmn n k => ⟨c,decide (a.reg n + k.toUInt64 = 0)⟩
  | .zeroEq d e => next d (if t.z then 0 else a.reg e)
  | .bfi8 d n => next d (insert (a.reg d) (a.reg n))
  | .stp d e n off =>
    store (ReturnSave.store a.mem ((a.reg n).toNat+off) (a.reg d,a.reg e))
  | .str size d n off =>
    store (put a.mem ((a.reg n).toNat+off) (writeLE size (a.reg d).toNat))
  | .back k => {t with cpu := {a with pc := a.pc-k}}

/-- CMN sets Z before CSEL reads it. The epilogue does not consult Z. -/
def execute (ops : List Op) (a : CPU) := (ops.foldl step ⟨a,false⟩).cpu

def block (s n : Nat) (a : CPU) : Option CPU := do
  let words ← instructions a.mem s a.pc n
  let ops ← words.mapM decode
  return execute ops a

def run (s : Nat) (a : CPU) : Option CPU := do
  let b ← block s 12 a
  block s 8 b

theorem folded {a : CPU} {n : Nat} {ws : List Nat} {ops : List Op}
    (read : instructions a.mem s a.pc n = some ws) (dec : ws.mapM decode = some ops) :
    block s n a = some (execute ops a) := by
  simp only [block,read,dec,Option.bind_eq_bind,Option.bind_some,Option.pure_def]

#print axioms base
#print axioms fetched
#print axioms decoded
#print axioms folded
end Fastpq.Security.CarriedNative.Finish
