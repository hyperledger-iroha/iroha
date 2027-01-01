import FastpqPayloadAdmission

/-! The finalizer tail after the compression call. Check the 29 words
through RET. The paired stores at negative FP displacements initialize
the source of the following two groups of unscaled vector transfers.
The model uses ordinary byte-addressed memory without page faults. -/
namespace Fastpq.Security.PayloadNative.Store
open DeployFlow
open GuardSave (CPU)
open WideStack (Stack get put)
open NoritoProof (Bytes)
open DeployFile (instructions)
open DeployConsumer (Image)
open DeployVerify (contents readCode)
set_option maxHeartbeats 1050000
set_option maxRecDepth 20000

def entry := 0x107d9db18

def words : List Nat :=
  [0x6f00e400,0xad3c03a0,0xad3b03a0,0xad3e03a0,0xad3d03a0,
   0x3cd703a0,0x3cd803a1,0x3cd903a2,0x3cd603a3,0x3c8483e3,0x3c8783e2,0x3c8683e1,0x3c8583e0,
   0x3cdb03a0,0x3cdc03a1,0x3cdd03a2,0x3cda03a3,0x3c888283,0x3c8b8282,0x3c8a8281,0x3c898280,
   0x390323ff,0xad4007e0,0xad000660,0x910743ff,0xa9427bfd,0xa9414ff4,0xa8c36ffc,0xd65f03c0]

def check (disk : Stack) : Bool :=
  Normal.HashReturn.check disk && contents disk entry words

theorem base {disk : Stack} (ok : check disk = true) : Normal.HashReturn.check disk = true :=
  (Bool.and_eq_true_iff.mp ok).1

theorem fetched {disk m : Stack} {s h : Nat} (ok : check disk = true) (img : Image disk m h s) :
    instructions m s (s+entry) 29 = some words :=
  readCode img (by decide) (by decide) (by decide) (Bool.and_eq_true_iff.mp ok).2

inductive Op where
  | zeroQ
  | saveZeros (back : Nat)
  | readQ (d back : Nat)
  | writeQ (d n off : Nat)
  | zeroByte (off : Nat)
  | readPair
  | storePair
  | other (x : Digest.Op)
  deriving DecidableEq, Repr

/-- Accept the MOVI and pair forms here, FP-relative negative LDUR,
nonnegative STUR and STRB WZR. Delegate scalar return instructions to
the same decoder used for the enclosing digest return. -/
def decode (w : Nat) : Option Op :=
  let d := w%32
  let n := w/32%32
  let imm := w/4096%512
  if w = 0x6f00e400 then some .zeroQ
  else if w/2^21 = 0xad200000/2^21 ∧ w%32768 = 29*32 then
    some (.saveZeros (16*(128-w/32768%128)))
  else if w/2^20 = 0x3cd ∧ w/1024%4 = 0 ∧ n = 29 ∧ d < 4 then
    some (.readQ d (512-imm))
  else if w/2^20 = 0x3c8 ∧ w/1024%4 = 0 ∧ d < 4 then
    some (.writeQ d n imm)
  else if w/2^22 = 0x39000000/2^22 ∧ n = 31 ∧ d = 31 then
    some (.zeroByte (w/1024%4096))
  else if w = 0xad4007e0 then some .readPair
  else if w = 0xad000660 then some .storePair
  else (Digest.decode w).map Op.other

def zeros : List Op :=
  [.zeroQ,.saveZeros 128,.saveZeros 160,.saveZeros 64,.saveZeros 96]
def low : List Op :=
  [.readQ 0 144,.readQ 1 128,.readQ 2 112,.readQ 3 160,
   .writeQ 3 31 72,.writeQ 2 31 120,.writeQ 1 31 104,.writeQ 0 31 88]
def high : List Op :=
  [.readQ 0 80,.readQ 1 64,.readQ 2 48,.readQ 3 96,
   .writeQ 3 20 136,.writeQ 2 20 184,.writeQ 1 20 168,.writeQ 0 20 152]
def result : List Op := [.zeroByte 200,.readPair,.storePair]
def leave : List Op :=
  [.other (.core (.addSP 31 464)),.other (.core (.ldp 29 30 32)),
   .other (.core (.ldp 20 19 16)),.other (.ldpPost 28 27 48),.other (.core (.ret 30))]

theorem decoded : words.mapM decode = some (zeros ++ low ++ high ++ result ++ leave) := by
  decide +kernel

structure Local where
  cpu : CPU
  vec : Nat → Bytes

def step (t : Local) (op : Op) : Local :=
  let a := t.cpu
  let c := {a with pc := a.pc+4}
  let v := t.vec
  let save := fun p bs => Local.mk {c with mem := put a.mem p bs} v
  let update := fun d bs => Local.mk c (fun i => if i = d then bs else v i)
  match op with
  | .zeroQ => update 0 (List.replicate 16 0)
  | .saveZeros back => save ((a.reg 29).toNat-back) (v 0 ++ v 0)
  | .readQ d back => update d (get a.mem ((a.reg 29).toNat-back) 16)
  | .writeQ d n off => save ((if n = 31 then a.sp else (a.reg n).toNat)+off) (v d)
  | .zeroByte off => save (a.sp+off) [0]
  | .readPair =>
    ⟨c,fun i => if i = 0 then get a.mem a.sp 16 else
      if i = 1 then get a.mem (a.sp+16) 16 else v i⟩
  | .storePair => save (a.reg 19).toNat (v 0 ++ v 1)
  | .other x => ⟨(Digest.step ⟨a,[],false⟩ x).cpu,v⟩

/-- The selected program defines each vector before its first use. -/
def run (s : Nat) (a : CPU) : Option CPU := do
  let code ← instructions a.mem s a.pc 29
  let ops ← code.mapM decode
  return (ops.foldl step ⟨a,fun _ => []⟩).cpu

theorem folded {disk : Stack} {s h : Nat} {a : CPU}
    (ok : check disk = true) (img : Image disk a.mem h s) (pc : a.pc = s+entry) :
    run s a = some ((zeros ++ low ++ high ++ result ++ leave).foldl step ⟨a,fun _ => []⟩).cpu := by
  have read : instructions a.mem s a.pc 29 = some words := pc ▸ fetched ok img
  simp only [run,read,decoded,Option.bind_eq_bind,Option.bind_some,Option.pure_def]

#print axioms base
#print axioms fetched
#print axioms decoded
#print axioms folded
end Fastpq.Security.PayloadNative.Store
