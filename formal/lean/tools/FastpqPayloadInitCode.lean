import FastpqPayloadAdmission

/-! The ordinary hash writer's arm64 entry, up to the direct call to the
bare encoder. The four vector loads use two distinct constant pages.
Instruction decoding here covers only the forms in this slice. -/
namespace Fastpq.Security.PayloadNative.Init
open NoritoProof (Bytes)
open GuardSave (CPU set)
open WideStack (Stack get put)
open DeployConsumer (Image)
open DeployVerify (contents readCode)
open DeployFile (instructions pos)
set_option maxRecDepth 18000
set_option maxHeartbeats 1150000

def entry := 0x105169b38
def encoder := 0x106aefd38
def code : List Nat :=
  [0xa9bd57f6,0xa9014ff4,0xa9027bfd,0x910083fd,0xd10803ff,0xaa0803f3,0x910003f4,
   0x90072748,0x3dc02d00,0x90072628,0x3dc3a901,0xad0007e0,0x90072628,0x3dc3ad00,
   0x90072628,0x3dc3b101,0xad0107e0,0xf90023ff,0x390323ff,0x910343e8,0x910003e1,
   0x52800042,0x9466186a]

def first : Bytes := [40,201,189,242,103,230,9,106,59,167,202,132,133,174,103,187]
def second : Bytes := [43,248,148,254,114,243,110,60,241,54,29,95,58,245,79,165]
def third : Bytes := [209,130,230,173,127,82,14,81,31,108,62,43,140,104,5,155]
def fourth : Bytes := [107,189,65,251,171,217,131,31,121,33,126,19,25,205,224,91]

def chain (v : BlakeCore.Digest) : Bytes := (List.range 64).map (BlakeCore.byte v)

theorem initial : (first ++ second) ++ (third ++ fourth) = chain PaymentDigest.payment.initial :=
  by decide +kernel

def literal (disk : Stack) (addr : Nat) (bs : Bytes) :=
  get disk (pos DeployMach.image.constants addr) bs.length == bs

def check (disk : Stack) :=
  DeployFlow.Normal.HashReturn.check disk && contents disk entry code &&
    literal disk 0x1136510b0 first && literal disk 0x11362dea0 second &&
    literal disk 0x11362deb0 third && literal disk 0x11362dec0 fourth

theorem base {disk : Stack} (ok : check disk = true) :
    DeployFlow.Normal.HashReturn.check disk = true := by
  simp only [check,Bool.and_eq_true_iff] at ok
  exact ok.1.1.1.1.1

structure Loaded (m : Stack) (s : Nat) : Prop where
  one : get m (s+0x1136510b0) 16 = first
  two : get m (s+0x11362dea0) 16 = second
  three : get m (s+0x11362deb0) 16 = third
  four : get m (s+0x11362dec0) 16 = fourth

theorem fetched {disk m : Stack} {h s : Nat} (ok : check disk = true) (img : Image disk m h s) :
    instructions m s (s+entry) 23 = some code ∧ Loaded m s := by
  simp only [check,literal,Bool.and_eq_true_iff] at ok
  have data {addr : Nat} {b : Bytes} (width : b.length = 16)
      (fit : DeployFile.within DeployMach.image.constants addr b.length)
      (read : (get disk (pos DeployMach.image.constants addr) b.length == b) = true) :
      get m (s+addr) 16 = b := by
    rw [← width]; exact img.text.region (.inr rfl) fit (eq_of_beq read)
  exact ⟨readCode img (by decide) (by decide) (by decide) ok.1.1.1.1.2,
    data rfl (by decide) ok.1.1.1.2,data rfl (by decide) ok.1.1.2,
    data rfl (by decide) ok.1.2,data rfl (by decide) ok.2⟩

inductive Op
  | core (o : GuardSave.Op)
  | save (d t dec : Nat)
  | adrp (d pages : Nat)
  | vector (q n off : Nat)
  | pair (q t off : Nat)
  | zero (k len : Nat)
  | imm (d n : Nat)
  deriving DecidableEq, Repr

def decode (w : Nat) : Option Op :=
  let d := w%32
  let n := w/32%32
  let k := w/32768%128
  let t := w/1024%32
  let imm := w/1024%4096
  if w/2^22 = 0xa9800000/2^22 ∧ k ≥ 64 ∧ n = 31 ∧ d < 31 ∧ t < 31 then
    some (.save d t (8*(128-k)))
  else if w/2^31 = 1 ∧ w/2^23%64 = 32 ∧ d < 31 then
    some (.adrp d (w/32%2^18*4+w/2^29%4))
  else if w/2^22 = 0x3dc00000/2^22 ∧ n < 31 then some (.vector d n (16*imm))
  else if w/2^22 = 0xad000000/2^22 ∧ n = 31 ∧ k < 64 then some (.pair d t (16*k))
  else if w/2^22 = 0xf9000000/2^22 ∧ n = 31 ∧ d = 31 then some (.zero (8*imm) 8)
  else if w/2^22 = 0x39000000/2^22 ∧ n = 31 ∧ d = 31 then some (.zero imm 1)
  else if w/2^21 = 0x52800000/2^21 ∧ d < 31 then some (.imm d (w/32%65536))
  else (GuardSave.decode w).map Op.core

def prologue : List Op :=
  [.save 22 21 48,.core (.stp 20 19 16),.core (.stp 29 30 32),.core (.addSP 29 32),
    .core (.subSP 512),.core (.mov 19 8),.core (.addSP 20 0)]
def low : List Op :=
  [.adrp 8 0xe4e8,.vector 0 8 176,.adrp 8 0xe4c4,.vector 1 8 3744,.pair 0 1 0]
def high : List Op :=
  [.adrp 8 0xe4c4,.vector 0 8 3760,.adrp 8 0xe4c4,.vector 1 8 3776,.pair 0 1 32]
def call : List Op :=
  [.zero 64 8,.zero 200 1,.core (.addSP 8 208),.core (.addSP 1 0),
    .imm 2 2,.core (.call 26763688)]

theorem decoded : code.mapM decode = some (prologue ++ low ++ high ++ call) := by decide +kernel

structure Local where
  cpu : CPU
  simd : Nat → Bytes

def step (t : Local) (op : Op) : Local :=
  let a := t.cpu
  let c := {a with pc := a.pc+4}
  let write := fun d x => {t with cpu := {c with reg := set a.reg d x}}
  let store := fun off bs => {t with cpu := {c with mem := put a.mem (a.sp+off) bs}}
  match op with
  | .core o => {t with cpu := GuardSave.step a o}
  | .save d n k =>
    let p := a.sp-k
    {t with cpu := {c with sp := p,mem := ReturnSave.store a.mem p (a.reg d,a.reg n)}}
  | .adrp d pages => write d ((a.pc/4096+pages)*4096).toUInt64
  | .vector q n off =>
    ⟨c,fun i => if i = q then get a.mem ((a.reg n).toNat+off) 16 else t.simd i⟩
  | .pair q n off => store off (t.simd q ++ t.simd n)
  | .zero off len => store off (List.replicate len 0)
  | .imm d n => write d n.toUInt64

def run (s : Nat) (a : CPU) : Option CPU := do
  let ws ← instructions a.mem s a.pc 23
  let ops ← ws.mapM decode
  return (ops.foldl step ⟨a,fun _ => []⟩).cpu

#print axioms initial
#print axioms base
#print axioms fetched
#print axioms decoded
end Fastpq.Security.PayloadNative.Init
