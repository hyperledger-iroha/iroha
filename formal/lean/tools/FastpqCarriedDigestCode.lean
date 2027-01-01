import FastpqAuthorityAdmission

/-! Fetch the status test, the call to the commitment helper and the
post-call tag dispatch. BL and the caller's continuation are separate
execution segments. No behavior of the helper is built into either one. -/
namespace Fastpq.Security.CarriedNative.Digest
open GuardSave (CPU set)
open WideStack (Stack)
open DeployConsumer (Image)
open DeployFile (instructions)
open DeployVerify (contents readCode)
open AuthorityNative.Gate (Local)
set_option maxRecDepth 17000
set_option maxHeartbeats 840000

def gate : List Nat := [0xf94003e8,0xb100091f,0x540006c1]
def call : List Nat := [0x9101a3e8,0xaa1303e0,0xaa1503e1,0xaa1603e2,0x97eb3f5c]
def tag : List Nat := [0x3941a3e8,0x360002a8]
def reject : List Nat := [0x14000029]

def check (disk : Stack) : Bool :=
  DeployFlow.Normal.HashReturn.check disk &&
    contents disk 0x109e23f60 gate && contents disk 0x109e23f6c call &&
    contents disk 0x109e23f80 tag && contents disk 0x109e23f88 reject

variable {disk m : Stack} {s h : Nat}

theorem base (ok : check disk = true) : DeployFlow.Normal.HashReturn.check disk = true := by
  simp only [check,Bool.and_eq_true_iff] at ok
  exact ok.1.1.1.1

structure Code (m : Stack) (s : Nat) : Prop where
  status : instructions m s (s+0x109e23f60) 3 = some gate
  invoke : instructions m s (s+0x109e23f6c) 5 = some call
  test : instructions m s (s+0x109e23f80) 2 = some tag
  fail : instructions m s (s+0x109e23f88) 1 = some reject

theorem fetched (ok : check disk = true) (img : Image disk m h s) : Code m s := by
  simp only [check,Bool.and_eq_true_iff] at ok
  exact ⟨readCode img (by decide) (by decide) (by decide) ok.1.1.1.2,
    readCode img (by decide) (by decide) (by decide) ok.1.1.2,
    readCode img (by decide) (by decide) (by decide) ok.1.2,
    readCode img (by decide) (by decide) (by decide) ok.2⟩

inductive Op where
  | prev (op : AuthorityNative.Gate.Op)
  | linkBack (bytes : Nat)
  | ldrb (d off : Nat)
  | tbz0 (d off : Nat)
  | jump (bytes : Nat)
  deriving DecidableEq, Repr

/-- Reuse the parser gate's stack loads, CMN, B.NE and register decoder.
Add backward BL, unsigned LDRB on SP, forward TBZ Wd, #0 and forward B. -/
def decode (w : Nat) : Option Op :=
  let d := w%32
  let n := w/32%32
  if w/2^25 = 0x96000000/2^25 then some (.linkBack (4*(2^26-w%2^26)))
  else if w/2^22 = 0x39400000/2^22 ∧ n = 31 ∧ d < 31 then some (.ldrb d (w/1024%4096))
  else if w/2^18 = 0x36000000/2^18 ∧ d < 31 then some (.tbz0 d (4*(w/32%2^13)))
  else if w/2^25 = 0x14000000/2^25 then some (.jump (4*(w%2^25)))
  else (AuthorityNative.Gate.decode w).map Op.prev

def enter : List Op :=
  [.prev (.ldr 8 0),.prev (.cmn 8 2),.prev (.bne 216)]
def send : List Op :=
  [.prev (.core (.addSP 8 104)),.prev (.core (.mov 0 19)),.prev (.core (.mov 1 21)),
   .prev (.core (.mov 2 22)),.linkBack 0x530290]

theorem decoded :
    gate.mapM decode = some enter ∧ call.mapM decode = some send ∧
    tag.mapM decode = some [.ldrb 8 104,.tbz0 8 84] ∧
    reject.mapM decode = some [.jump 164] := by decide +kernel

def step (v : Local) (op : Op) : Local :=
  let a := v.cpu
  let c := {a with pc := a.pc+4}
  match op with
  | .prev op => AuthorityNative.Gate.step v op
  | .linkBack k => {v with cpu := {a with pc := a.pc-k,reg := set a.reg 30 c.pc.toUInt64}}
  | .ldrb d k =>
    let x := a.mem (a.sp+k).toUInt64.toNat
    {v with cpu := {c with reg := set a.reg d x.toUInt64}}
  | .tbz0 d k =>
    {v with cpu := {a with pc := a.pc+(if (a.reg d).toNat%2 = 0 then k else 4)}}
  | .jump k => {v with cpu := {a with pc := a.pc+k}}

def block (s n : Nat) (a : CPU) : Option CPU := do
  let words ← instructions a.mem s a.pc n
  let ops ← words.mapM decode
  return (ops.foldl step ⟨a,false⟩).cpu

def run (s : Nat) (a : CPU) : Option CPU := do
  let b ← block s 3 a
  if b.pc = s+0x109e23f6c then block s 5 b else some b

def resume (s : Nat) (a : CPU) : Option CPU := do
  let b ← block s 2 a
  if b.pc = s+0x109e23f88 then block s 1 b else some b

theorem folded {a : CPU} {n : Nat} {ws : List Nat} {ops : List Op}
    (read : instructions a.mem s a.pc n = some ws) (dec : ws.mapM decode = some ops) :
    block s n a = some (ops.foldl step ⟨a,false⟩).cpu := by
  simp only [block,read,dec,Option.bind_eq_bind,Option.bind_some,Option.pure_def]

#print axioms base
#print axioms fetched
#print axioms decoded
#print axioms folded
end Fastpq.Security.CarriedNative.Digest
