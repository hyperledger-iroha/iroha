import FastpqPayloadLinked

/-! The single-authority path from the bound-key return to the
witness helper. Each straight-line slice ends at a branch, call or
return. The next slice checks the actual successor and its bytes. -/
namespace Fastpq.Security.AuthorityNative.Auth
open GuardSave (CPU set)
open WideStack (Stack get put)
open NoritoProof (Bytes)
open DeployFile (instructions)
open DeployVerify (contents readCode)
open DeployConsumer (Image)
open DeployFlow.Digest (load)
open DecoderRefinement (writeLE)
set_option maxHeartbeats 1050000
set_option maxRecDepth 20000

def gate : List Nat := [0xf85203b7,0x3cc882c0,0x3cc982c1,0xad0507e0,0xb10006ff,0x540007e0]
def pack : List Nat := [0xf85483a8,0xad4507e0,0x3c8083e0,0x3c8183e1,0xf90003f7,
  0xf90017e8,0xd101e3a8,0x910003e0,0x94fc6e7b]
def tag : List Nat := [0xf9400009,0xf100093f,0x54000101]
def single : List Nat := [0x39406009,0xa940ac0a,0x5280004c,0xa900290c,
  0xf900090b,0x39006109,0xd65f03c0]
def status : List Nat := [0xf85883a8,0xb100051f,0x540006c0]
def choose : List Nat := [0xd101e3b8,0xf100091f,0x540004a0]
def confirm : List Nat := [0xf1000aff,0x54000301]
def send : List Nat := [0xa9408be1,0x394063e0,0x910283e8,0x9509b4ef]

def check (disk : Stack) :=
  DeployFlow.Normal.HashReturn.check disk &&
    contents disk 0x105bc3c24 gate && contents disk 0x105bc3c3c pack &&
    contents disk 0x109adf648 tag && contents disk 0x109adf654 single &&
    contents disk 0x105bc3c60 status && contents disk 0x105bc3c6c choose &&
    contents disk 0x105bc3d08 confirm && contents disk 0x105bc3d10 send

theorem base {disk : Stack} (ok : check disk = true) :
    DeployFlow.Normal.HashReturn.check disk = true := by
  simp only [check,Bool.and_eq_true_iff] at ok
  exact ok.1.1.1.1.1.1.1.1

structure Code (m : Stack) (s : Nat) : Prop where
  initial : instructions m s (s+0x105bc3c24) 6 = some gate
  setup : instructions m s (s+0x105bc3c3c) 9 = some pack
  inspect : instructions m s (s+0x109adf648) 3 = some tag
  produce : instructions m s (s+0x109adf654) 7 = some single
  result : instructions m s (s+0x105bc3c60) 3 = some status
  select : instructions m s (s+0x105bc3c6c) 3 = some choose
  kind : instructions m s (s+0x105bc3d08) 2 = some confirm
  call : instructions m s (s+0x105bc3d10) 4 = some send

theorem fetched {disk m : Stack} {s h : Nat} (ok : check disk = true) (img : Image disk m h s) :
    Code m s := by
  simp only [check,Bool.and_eq_true_iff] at ok
  exact ⟨readCode img (by decide) (by decide) (by decide) ok.1.1.1.1.1.1.1.2,
    readCode img (by decide) (by decide) (by decide) ok.1.1.1.1.1.1.2,
    readCode img (by decide) (by decide) (by decide) ok.1.1.1.1.1.2,
    readCode img (by decide) (by decide) (by decide) ok.1.1.1.1.2,
    readCode img (by decide) (by decide) (by decide) ok.1.1.1.2,
    readCode img (by decide) (by decide) (by decide) ok.1.1.2,
    readCode img (by decide) (by decide) (by decide) ok.1.2,
    readCode img (by decide) (by decide) (by decide) ok.2⟩

inductive Op where
  | ldur (d n back : Nat)
  | ldurQ (d n k : Nat)
  | stpQ (d e k : Nat)
  | ldpQ (d e k : Nat)
  | sturQ (d k : Nat)
  | cmn (n k : Nat)
  | cmp (n k : Nat)
  | branch (eq : Bool) (bytes : Nat)
  | sub (d n k : Nat)
  | ldr (d n k : Nat)
  | ldrb (d n k : Nat)
  | ldp (d e n k : Nat)
  | stp (d e n k : Nat)
  | str (d n k : Nat)
  | strb (d n k : Nat)
  | movW (d k : Nat)
  | core (op : GuardSave.Op)
  deriving DecidableEq, Repr

/-- Negative LDUR X, nonnegative vector displacements, unshifted
immediates and forward EQ/NE branches. SP is allowed as an address
base. The remaining forms use the existing register interpreter. -/
def decode (w : Nat) : Option Op :=
  let d := w%32
  let n := w/32%32
  let e := w/1024%32
  let k := w/1024%4096
  let off := w/4096%512
  let pair := w/32768%64
  if w/2^20 = 0xf8500000/2^20 ∧ w/1024%4 = 0 ∧ n < 31 ∧ d < 31 then
    some (.ldur d n (512-off))
  else if w/2^20 = 0x3cc00000/2^20 ∧ w/1024%4 = 0 ∧ n < 31 then some (.ldurQ d n off)
  else if w/2^21 = 0xad000000/2^21 ∧ n = 31 then some (.stpQ d e (16*pair))
  else if w/2^21 = 0xad400000/2^21 ∧ n = 31 ∧ d ≠ e then some (.ldpQ d e (16*pair))
  else if w/2^20 = 0x3c800000/2^20 ∧ w/1024%4 = 0 ∧ n = 31 then some (.sturQ d off)
  else if w/2^22 = 0xb1000000/2^22 ∧ n < 31 ∧ d = 31 then some (.cmn n k)
  else if w/2^22 = 0xf1000000/2^22 ∧ n < 31 ∧ d = 31 then some (.cmp n k)
  else if w/2^23 = 0x54000000/2^23 ∧ d < 2 then some (.branch (d == 0) (4*(w/32%2^18)))
  else if w/2^22 = 0xd1000000/2^22 ∧ n < 31 ∧ d < 31 then some (.sub d n k)
  else if w/2^22 = 0xf9400000/2^22 ∧ d < 31 then some (.ldr d n (8*k))
  else if w/2^22 = 0x39400000/2^22 ∧ d < 31 then some (.ldrb d n k)
  else if w/2^21 = 0xa9400000/2^21 ∧ d < 31 ∧ e < 31 ∧ d ≠ e then some (.ldp d e n (8*pair))
  else if w/2^21 = 0xa9000000/2^21 ∧ d < 31 ∧ e < 31 then some (.stp d e n (8*pair))
  else if w/2^22 = 0xf9000000/2^22 ∧ d < 31 then some (.str d n (8*k))
  else if w/2^22 = 0x39000000/2^22 ∧ d < 31 then some (.strb d n k)
  else if w/2^21 = 0x52800000/2^21 ∧ d < 31 then some (.movW d (w/32%65536))
  else (GuardSave.decode w).map Op.core

def gateOps : List Op := [.ldur 23 29 224,.ldurQ 0 22 136,.ldurQ 1 22 152,.stpQ 0 1 160,
  .cmn 23 1,.branch true 252]
def packOps : List Op := [.ldur 8 29 184,.ldpQ 0 1 160,.sturQ 0 8,.sturQ 1 24,.str 23 31 0,
  .str 8 31 40,.sub 8 29 120,.core (.addSP 0 0),.core (.call 0x3f1b9ec)]
def tagOps : List Op := [.ldr 9 0 0,.cmp 9 2,.branch false 32]
def singleOps : List Op := [.ldrb 9 0 24,.ldp 10 11 0 8,.movW 12 2,.stp 12 10 8 0,
  .str 11 8 16,.strb 9 8 24,.core (.ret 30)]
def statusOps : List Op := [.ldur 8 29 120,.cmn 8 1,.branch true 216]
def chooseOps : List Op := [.sub 24 29 120,.cmp 8 2,.branch true 148]
def confirmOps : List Op := [.cmp 23 2,.branch false 96]
def sendOps : List Op := [.ldp 1 2 31 8,.ldrb 0 31 24,.core (.addSP 8 160),.core (.call 0x426d3bc)]

theorem decoded :
    gate.mapM decode = some gateOps ∧ pack.mapM decode = some packOps ∧
    tag.mapM decode = some tagOps ∧ single.mapM decode = some singleOps ∧
    status.mapM decode = some statusOps ∧ choose.mapM decode = some chooseOps ∧
    confirm.mapM decode = some confirmOps ∧ send.mapM decode = some sendOps := by decide +kernel

structure Local where
  cpu : CPU
  q : Nat → Bytes
  z : Bool

def address (a : CPU) (n : Nat) := if n = 31 then a.sp else (a.reg n).toNat

def step (t : Local) (op : Op) : Local :=
  let a := t.cpu
  let c := {a with pc := a.pc+4}
  let next := fun r => {t with cpu := {c with reg := r}}
  let loadQ := fun d v => {t with cpu := c,q := fun j => if j = d then v else t.q j}
  let store := fun m => {t with cpu := {c with mem := m}}
  let word := fun d => writeLE 8 (a.reg d).toNat
  let p := fun n k => address a n+k
  match op with
  | .ldur d n k => next (set a.reg d (load a.mem ((a.reg n).toNat-k)))
  | .ldurQ d n k => loadQ d (get a.mem (p n k) 16)
  | .stpQ d e k => store (put (put a.mem (a.sp+k) (t.q d)) (a.sp+k+16) (t.q e))
  | .ldpQ d e k =>
    {t with cpu := c,q := fun j => if j = d then get a.mem (a.sp+k) 16
      else if j = e then get a.mem (a.sp+k+16) 16 else t.q j}
  | .sturQ d k => store (put a.mem (a.sp+k) (t.q d))
  | .cmn n k => {t with cpu := c,z := decide (a.reg n + k.toUInt64 = 0)}
  | .cmp n k => {t with cpu := c,z := decide (a.reg n = k.toUInt64)}
  | .branch eq off => {t with cpu := {a with pc := a.pc+(if t.z = eq then off else 4)}}
  | .sub d n k => next (set a.reg d (a.reg n-k.toUInt64))
  | .ldr d n k => next (set a.reg d (load a.mem (p n k)))
  | .ldrb d n k => next (set a.reg d (a.mem (p n k)).toUInt64)
  | .ldp d e n k =>
    let atPtr := p n k
    next (set (set a.reg d (load a.mem atPtr)) e (load a.mem (atPtr+8)))
  | .stp d e n k =>
    let atPtr := p n k
    store (put (put a.mem atPtr (word d)) (atPtr+8) (word e))
  | .str d n k => store (put a.mem (p n k) (word d))
  | .strb d n k => store (put a.mem (p n k) [(a.reg d).toUInt8])
  | .movW d k => next (set a.reg d k.toUInt64)
  | .core op => {t with cpu := GuardSave.step a op}

/-- Q registers and Z have no live inputs across these eight boundaries. -/
def execute (ops : List Op) (a : CPU) := (ops.foldl step ⟨a,fun _ => [],false⟩).cpu

def block (s pc : Nat) (expected : List Nat) (a : CPU) : Option CPU := do
  if a.pc ≠ s+pc then none else
    let ws ← instructions a.mem s a.pc expected.length
    if ws ≠ expected then none else
      let ops ← ws.mapM decode
      return execute ops a

def run (s : Nat) (a : CPU) : Option CPU := do
  let b ← block s 0x105bc3c24 gate a
  let c ← block s 0x105bc3c3c pack b
  let d ← block s 0x109adf648 tag c
  let e ← block s 0x109adf654 single d
  let g ← block s 0x105bc3c60 status e
  let h ← block s 0x105bc3c6c choose g
  let i ← block s 0x105bc3d08 confirm h
  block s 0x105bc3d10 send i

theorem issued {a : CPU} {s pc : Nat} {ws : List Nat} {ops : List Op}
    (pos : a.pc = s+pc) (rd : instructions a.mem s (s+pc) ws.length = some ws)
    (dec : ws.mapM decode = some ops) : block s pc ws a = some (execute ops a) := by
  simp only [block,pos,ne_eq,not_true_eq_false,↓reduceIte,rd,dec,
    Option.bind_eq_bind,Option.bind_some,Option.pure_def]

#print axioms base
#print axioms fetched
#print axioms decoded
#print axioms issued
end Fastpq.Security.AuthorityNative.Auth
