import FastpqPayloadLinked

/-! Entry to the witness public-key helper and the success path after
the byte comparison. The constructor, its result checks and the byte
comparison lie between the two executions. Fetch the common epilogue
from memory after writing the helper result. -/
namespace Fastpq.Security.AuthorityNative.Decode
open GuardSave (CPU set)
open WideStack (Stack put)
open DeployConsumer (Image)
open DeployFile (instructions)
open DeployVerify (contents readCode)
open DecoderRefinement (writeLE)
set_option maxRecDepth 17000
set_option maxHeartbeats 840000

def entry : List Nat :=
  [0xd10183ff,0xa9025ff8,0xa90357f6,0xa9044ff4,0xa9057bfd,0x910143fd,
   0xaa0203f6,0xaa0103f7,0xaa0003f4,0xaa0803f3,0x910023e8,0x977d6ff1]
def gate : List Nat := [0x34000580]
def body : List Nat := [0xa900e275,0x92800008,0xf9000268,0x17fffff7]
def tail : List Nat := [0xa9457bfd,0xa9444ff4,0xa94357f6,0xa9425ff8,0x910183ff,0xd65f03c0]

def check (disk : Stack) : Bool :=
  DeployFlow.Normal.HashReturn.check disk &&
    contents disk 0x109e310d8 entry && contents disk 0x109e31148 gate &&
    contents disk 0x109e311f8 body && contents disk 0x109e311e0 tail

variable {disk m : Stack} {s h : Nat}

theorem base (ok : check disk = true) : DeployFlow.Normal.HashReturn.check disk = true := by
  simp only [check,Bool.and_eq_true_iff] at ok
  exact ok.1.1.1.1

structure Code (m : Stack) (s : Nat) : Prop where
  prologue : instructions m s (s+0x109e310d8) 12 = some entry
  test : instructions m s (s+0x109e31148) 1 = some gate
  store : instructions m s (s+0x109e311f8) 4 = some body
  epilogue : instructions m s (s+0x109e311e0) 6 = some tail

theorem fetched (ok : check disk = true) (img : Image disk m h s) : Code m s := by
  simp only [check,Bool.and_eq_true_iff] at ok
  exact ⟨readCode img (by decide) (by decide) (by decide) ok.1.1.1.2,
    readCode img (by decide) (by decide) (by decide) ok.1.1.2,
    readCode img (by decide) (by decide) (by decide) ok.1.2,
    readCode img (by decide) (by decide) (by decide) ok.2⟩

inductive Op where
  | core (v : GuardSave.Op)
  | linkBack (bytes : Nat)
  | cbzW (d bytes : Nat)
  | stp (d e n off : Nat)
  | ones (d : Nat)
  | str (d n off : Nat)
  | back (bytes : Nat)
  deriving DecidableEq, Repr

/-- Extend the stack decoder with downward BL/B, forward CBZ on
the low word, unsigned register-based stores, and MOVN Xd, #0. -/
def decode (w : Nat) : Option Op :=
  let d := w%32
  let n := w/32%32
  let e := w/1024%32
  let back := 4*(2^26-w%2^26)
  if w/2^25 = 0x96000000/2^25 then some (.linkBack back)
  else if w/2^25 = 0x16000000/2^25 then some (.back back)
  else if w/2^23 = 0x34000000/2^23 ∧ d < 31 then some (.cbzW d (4*(w/32%2^18)))
  else if w/2^21 = 0xa9000000/2^21 ∧ d < 31 ∧ e < 31 ∧ n < 31 then
    some (.stp d e n (8*(w/32768%64)))
  else if w/32 = 0x92800000/32 ∧ d < 31 then some (.ones d)
  else if w/2^22 = 0xf9000000/2^22 ∧ d < 31 ∧ n < 31 then
    some (.str d n (8*(w/1024%4096)))
  else (GuardSave.decode w).map Op.core

def start : List Op :=
  [.core (.subSP 96),.core (.stp 24 23 32),.core (.stp 22 21 48),.core (.stp 20 19 64),
   .core (.stp 29 30 80),.core (.addSP 29 80),.core (.mov 22 2),.core (.mov 23 1),
   .core (.mov 20 0),.core (.mov 19 8),.core (.addSP 8 8),.linkBack 0x20a403c]
def success : List Op := [.stp 21 24 19 8,.ones 8,.str 8 19 0,.back 36]
def close : List Op :=
  [.core (.ldp 29 30 80),.core (.ldp 20 19 64),.core (.ldp 22 21 48),
   .core (.ldp 24 23 32),.core (.addSP 31 96),.core (.ret 30)]

theorem decoded : entry.mapM decode = some start ∧ gate.mapM decode = some [.cbzW 0 176] ∧
    body.mapM decode = some success ∧ tail.mapM decode = some close := by decide +kernel

def step (a : CPU) (op : Op) : CPU :=
  let t := {a with pc := a.pc+4}
  match op with
  | .core v => GuardSave.step a v
  | .linkBack k => {t with pc := a.pc-k,reg := set a.reg 30 t.pc.toUInt64}
  | .cbzW d k => {a with pc := a.pc + (if (a.reg d).toUInt32 = 0 then k else 4)}
  | .stp d e n off =>
    {t with mem := ReturnSave.store a.mem ((a.reg n).toNat+off) (a.reg d,a.reg e)}
  | .ones d => {t with reg := set a.reg d 0xffffffffffffffff}
  | .str d n off => {t with mem := put a.mem ((a.reg n).toNat+off) (writeLE 8 (a.reg d).toNat)}
  | .back k => {t with pc := a.pc-k}

def block (s n : Nat) (a : CPU) : Option CPU := do
  let words ← instructions a.mem s a.pc n
  let ops ← words.mapM decode
  return ops.foldl step a

def run (s : Nat) (a : CPU) := block s 12 a

def resume (s : Nat) (a : CPU) : Option CPU := do
  let b ← block s 1 a
  if b.pc = s+0x109e311f8 then
    let c ← block s 4 b
    block s 6 c
  else some b

theorem folded {a : CPU} {n : Nat} {ws : List Nat} {ops : List Op}
    (read : instructions a.mem s a.pc n = some ws) (dec : ws.mapM decode = some ops) :
    block s n a = some (ops.foldl step a) := by
  simp only [block,read,dec,Option.bind_eq_bind,Option.bind_some,Option.pure_def]

#print axioms base
#print axioms fetched
#print axioms decoded
#print axioms folded
end Fastpq.Security.AuthorityNative.Decode
