import FastpqAuthorityAdmission

/-! Prologue and success continuation of the authority validator
wrapper. The inner call is separate. CBZ observes the full X0 and the
nonzero edge stops before the first ownership-handling instruction. -/
namespace Fastpq.Security.CarriedNative.Wrap
open GuardSave (CPU set)
open WideStack (Stack)
open DeployVerify (contents readCode)
open DeployFile (instructions)
open AuthorityNative
set_option maxHeartbeats 850000
set_option maxRecDepth 20000

def entry : Nat := 0x109e31230
def first : List Nat :=
  [0xd102c3ff,0xa9075ff8,0xa90857f6,0xa9094ff4,0xa90a7bfd,
   0x910283fd,0xaa0003f4,0xaa0803f3,0x977d34cc]
def gate : List Nat := [0xb40000c0]
def post : List Nat := [0x92800028,0xf9000268,0x14000036]
def tail : List Nat := [0xa94a7bfd,0xa9494ff4,0xa94857f6,0xa9475ff8,0x9102c3ff,0xd65f03c0]

def check (disk : Stack) : Bool :=
  DeployFlow.Normal.HashReturn.check disk && contents disk entry first &&
    contents disk 0x109e31254 gate && contents disk 0x109e3126c post &&
    contents disk 0x109e3134c tail

variable {disk m : Stack} {s h : Nat}

theorem base (ok : check disk = true) : DeployFlow.Normal.HashReturn.check disk = true := by
  simp only [check,Bool.and_eq_true_iff] at ok
  exact ok.1.1.1.1

structure Code (m : Stack) (s : Nat) : Prop where
  prologue : instructions m s (s+entry) 9 = some first
  test : instructions m s (s+0x109e31254) 1 = some gate
  store : instructions m s (s+0x109e3126c) 3 = some post
  epilogue : instructions m s (s+0x109e3134c) 6 = some tail

theorem fetched (ok : check disk = true) (img : DeployConsumer.Image disk m h s) :
    Code m s := by
  simp only [check,Bool.and_eq_true_iff] at ok
  exact ⟨readCode img (by decide) (by decide) (by decide) ok.1.1.1.2,
    readCode img (by decide) (by decide) (by decide) ok.1.1.2,
    readCode img (by decide) (by decide) (by decide) ok.1.2,
    readCode img (by decide) (by decide) (by decide) ok.2⟩

inductive Op where
  | inner (v : Decode.Op)
  | cbz (d off : Nat)
  | movn (d imm : Nat)
  | jump (off : Nat)
  deriving Repr, DecidableEq

/-- Extend the key helper decoder with forward branches, 64-bit CBZ
and MOVN with its immediate in the low halfword. -/
def decode (w : Nat) : Option Op :=
  let d := w%32
  if w/2^23 = 0xb4000000/2^23 ∧ d < 31 then some (.cbz d (4*(w/32%262144)))
  else if w/2^21 = 0x92800000/2^21 ∧ d < 31 then some (.movn d (w/32%65536))
  else if w/2^25 = 0x14000000/2^25 then some (.jump (4*(w%2^26)))
  else (Decode.decode w).map Op.inner

def opening : List Op :=
  [.inner (.core (.subSP 176)),.inner (.core (.stp 24 23 112)),
   .inner (.core (.stp 22 21 128)),.inner (.core (.stp 20 19 144)),
   .inner (.core (.stp 29 30 160)),.inner (.core (.addSP 29 160)),
   .inner (.core (.mov 20 0)),.inner (.core (.mov 19 8)),.inner (.linkBack 0x20b2cd0)]
def success : List Op := [.movn 8 1,.inner (.str 8 19 0),.jump 216]
def closing : List Op :=
  [.inner (.core (.ldp 29 30 160)),.inner (.core (.ldp 20 19 144)),
   .inner (.core (.ldp 22 21 128)),.inner (.core (.ldp 24 23 112)),
   .inner (.core (.addSP 31 176)),.inner (.core (.ret 30))]

theorem decoded : first.mapM decode = some opening ∧ gate.mapM decode = some [.cbz 0 24] ∧
    post.mapM decode = some success ∧ tail.mapM decode = some closing := by decide +kernel

def step (a : CPU) : Op → CPU
  | .inner v => Decode.step a v
  | .cbz d off => {a with pc := a.pc + (if a.reg d = 0 then off else 4)}
  | .movn d imm => {a with pc := a.pc+4,reg := set a.reg d (~~~imm.toUInt64)}
  | .jump off => {a with pc := a.pc+off}

def block (s n : Nat) (a : CPU) : Option CPU := do
  let words ← instructions a.mem s a.pc n
  let ops ← words.mapM decode
  return ops.foldl step a

def run (s : Nat) (a : CPU) := block s 9 a

def leave (s : Nat) (c : CPU) : Option CPU := do
  let b ← block s 1 c
  if b.pc = s+0x109e3126c then
    let t ← block s 3 b
    block s 6 t
  else some b

theorem folded {a : CPU} {n : Nat} {ws : List Nat} {ops : List Op}
    (rd : instructions a.mem s a.pc n = some ws) (decoded : ws.mapM decode = some ops) :
    block s n a = some (ops.foldl step a) := by
  simp only [block,rd,decoded,Option.bind_eq_bind,Option.bind_some,Option.pure_def]

#print axioms base
#print axioms fetched
#print axioms decoded
#print axioms folded
end Fastpq.Security.CarriedNative.Wrap
