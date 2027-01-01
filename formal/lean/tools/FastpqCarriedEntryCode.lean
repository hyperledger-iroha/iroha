import FastpqAuthorityAdmission

/-! Single-key witness-binding path. Check each basic block in the
current memory at the PC reached by its predecessor. The Z flag is
live across the CBZ after the bundle comparison. -/
namespace Fastpq.Security.CarriedNative.Entry
open GuardSave (CPU set)
open WideStack (Stack)
open DeployFile (instructions)
open DeployVerify (contents readCode)
open DeployConsumer (Image)
open DeployFlow.Digest (load)
set_option maxHeartbeats 1000000
set_option maxRecDepth 16000

structure Single (a : CPU) : Prop where
  tag : a.mem ((a.reg 0).toNat+416) = 0
  alg : a.mem ((a.reg 0).toNat+417) = 0
  classId : (a.mem ((a.reg 0).toNat+308)).toNat / 8 % 4 = 0
  bundle : load a.mem ((a.reg 0).toNat+392) = 0xffffffffffffffff

def prologue : List Nat := [0xd104c3ff,0xa90d6ffc,0xa90e67fa,0xa90f5ff8,0xa91057f6,
  0xa9114ff4,0xa9127bfd,0x910483fd,0x39468009,0x340000c9]
def classify : List Nat := [0x39468413,0x52800059,0x3944d00a,0x5280006b,0x6a4a0d6c,0x7100059f,
  0x5280002c,0x1a8c058c,0x6a4a0d6a,0x1a8c03ec,0x7100099f,0x54000061]
def matchTag : List Nat := [0x6b0c013f,0x54000101]
def inputs : List Nat := [0xa95b5815,0xf940c40b,0xb100057f,0x340000ca]
def bundle : List Nat := [0x54000060]
def selectKey : List Nat := [0xaa0003fb,0xaa0803f8,0x34000249]
def call : List Nat := [0x910003e8,0xaa1303e0,0xaa1503e1,0xaa1603e2,0x940034b5]

def check (disk : Stack) :=
  DeployFlow.Normal.HashReturn.check disk && contents disk 0x109e23e50 prologue &&
    contents disk 0x109e23e8c classify && contents disk 0x109e23ec4 matchTag &&
    contents disk 0x109e23ecc inputs && contents disk 0x109e23ef0 bundle &&
    contents disk 0x109e23efc selectKey && contents disk 0x109e23f4c call

theorem base {disk : Stack} (ok : check disk = true) :
    DeployFlow.Normal.HashReturn.check disk = true := by
  simp only [check,Bool.and_eq_true_iff] at ok
  exact ok.1.1.1.1.1.1.1

structure Code (m : Stack) (s : Nat) : Prop where
  start : instructions m s (s+0x109e23e50) 10 = some prologue
  kind : instructions m s (s+0x109e23e8c) 12 = some classify
  tag : instructions m s (s+0x109e23ec4) 2 = some matchTag
  args : instructions m s (s+0x109e23ecc) 4 = some inputs
  absent : instructions m s (s+0x109e23ef0) 1 = some bundle
  key : instructions m s (s+0x109e23efc) 3 = some selectKey
  invoke : instructions m s (s+0x109e23f4c) 5 = some call

theorem fetched {disk m : Stack} {s h : Nat} (ok : check disk = true) (img : Image disk m h s) :
    Code m s := by
  simp only [check,Bool.and_eq_true_iff] at ok
  exact ⟨readCode img (by decide) (by decide) (by decide) ok.1.1.1.1.1.1.2,
    readCode img (by decide) (by decide) (by decide) ok.1.1.1.1.1.2,
    readCode img (by decide) (by decide) (by decide) ok.1.1.1.1.2,
    readCode img (by decide) (by decide) (by decide) ok.1.1.1.2,
    readCode img (by decide) (by decide) (by decide) ok.1.1.2,
    readCode img (by decide) (by decide) (by decide) ok.1.2,
    readCode img (by decide) (by decide) (by decide) ok.2⟩

inductive Op where
  | ldrb (d n k : Nat)
  | cbzW (d k : Nat)
  | movW (d imm : Nat)
  | andsW (d n m shift : Nat)
  | cmpW (n imm : Nat)
  | cincNE (d n : Nat)
  | cselZero (d m : Nat)
  | cmpRegW (n m : Nat)
  | branch (eq : Bool) (k : Nat)
  | ldp (d e n k : Nat)
  | ldr (d n k : Nat)
  | cmn (n imm : Nat)
  | core (op : GuardSave.Op)
  deriving DecidableEq, Repr

/-- Forward branches, ANDS with LSR, unshifted immediate and register
comparisons, CINC with NE, and CSEL with EQ and WZR as the first source. -/
def decode (w : Nat) : Option Op :=
  let d := w%32
  let n := w/32%32
  let m := w/65536%32
  let e := w/1024%32
  let k := w/1024%4096
  let delta := 4*(w/32%2^18)
  if w/2^22 = 0x39400000/2^22 ∧ n < 31 ∧ d < 31 then some (.ldrb d n k)
  else if w/2^23 = 0x34000000/2^23 ∧ d < 31 then some (.cbzW d delta)
  else if w/2^21 = 0x52800000/2^21 ∧ d < 31 then some (.movW d (w/32%65536))
  else if w/2^21 = 0x6a400000/2^21 ∧ w/32768%2 = 0 ∧ n < 31 ∧ m < 31 ∧ d < 31 then
    some (.andsW d n m e)
  else if w/2^22 = 0x71000000/2^22 ∧ n < 31 ∧ d = 31 then some (.cmpW n k)
  else if w/2^21 = 0x1a800000/2^21 ∧ w/1024%64 = 1 ∧ n = m ∧ n < 31 ∧ d < 31 then
    some (.cincNE d n)
  else if w/2^21 = 0x1a800000/2^21 ∧ w/1024%64 = 0 ∧ n = 31 ∧ m < 31 ∧ d < 31 then
    some (.cselZero d m)
  else if w/2^21 = 0x6b000000/2^21 ∧ w/1024%64 = 0 ∧ n < 31 ∧ m < 31 ∧ d = 31 then
    some (.cmpRegW n m)
  else if w/2^23 = 0x54000000/2^23 ∧ d < 2 then some (.branch (d == 0) delta)
  else if w/2^21 = 0xa9400000/2^21 ∧ n < 31 ∧ d < 31 ∧ e < 31 ∧ d ≠ e then
    some (.ldp d e n (8*(w/32768%64)))
  else if w/2^22 = 0xf9400000/2^22 ∧ n < 31 ∧ d < 31 then some (.ldr d n (8*k))
  else if w/2^22 = 0xb1000000/2^22 ∧ n < 31 ∧ d = 31 then some (.cmn n k)
  else (GuardSave.decode w).map Op.core

def opening : List Op := [.core (.subSP 304),.core (.stp 28 27 208),.core (.stp 26 25 224),
  .core (.stp 24 23 240),.core (.stp 22 21 256),.core (.stp 20 19 272),.core (.stp 29 30 288),
  .core (.addSP 29 288),.ldrb 9 0 416,.cbzW 9 24]
def fields : List Op := [.ldrb 19 0 417,.movW 25 2,.ldrb 10 0 308,.movW 11 3]
def masks : List Op := [.andsW 12 11 10 3,.cmpW 12 1,.movW 12 1,.cincNE 12 12,
  .andsW 10 11 10 3,.cselZero 12 12,.cmpW 12 2,.branch false 12]
def agree : List Op := [.cmpRegW 9 12,.branch false 32]
def readArgs : List Op := [.ldp 21 22 0 432,.ldr 11 0 392,.cmn 11 1,.cbzW 10 24]
def missing : List Op := [.branch true 12]
def mode : List Op := [.core (.mov 27 0),.core (.mov 24 8),.cbzW 9 72]
def send : List Op := [.core (.addSP 8 0),.core (.mov 0 19),.core (.mov 1 21),
  .core (.mov 2 22),.core (.call 0xd2d4)]

theorem decoded :
    prologue.mapM decode = some opening ∧ classify.mapM decode = some (fields ++ masks) ∧
    matchTag.mapM decode = some agree ∧ inputs.mapM decode = some readArgs ∧
    bundle.mapM decode = some missing ∧ selectKey.mapM decode = some mode ∧
    call.mapM decode = some send := by decide +kernel

structure State where
  cpu : CPU
  z : Bool

def addr (r : UInt64) (k : Nat) : Nat := (r.toNat+k)%2^64

def masked (x y : UInt64) (k : Nat) : UInt64 :=
  (y.toUInt32.toNat / 2^k &&& x.toUInt32.toNat).toUInt64

def step (v : State) (op : Op) : State :=
  let a := v.cpu
  let t := {a with pc := a.pc+4}
  let w := fun i => (a.reg i).toUInt32
  let next := fun r => {v with cpu := {t with reg := r}}
  let jump := fun k => {v with cpu := {a with pc := a.pc+k}}
  match op with
  | .ldrb d n k => next (set a.reg d (a.mem (addr (a.reg n) k)).toUInt64)
  | .cbzW d k => jump (if w d = 0 then k else 4)
  | .movW d k => next (set a.reg d k.toUInt64)
  | .andsW d n m k =>
    let z := masked (a.reg n) (a.reg m) k
    ⟨{t with reg := set a.reg d z},decide (z = 0)⟩
  | .cmpW n k => ⟨t,decide (w n = k.toUInt32)⟩
  | .cincNE d n => next (set a.reg d (if v.z then w n else w n+1).toUInt64)
  | .cselZero d m => next (set a.reg d (if v.z then 0 else (w m).toUInt64))
  | .cmpRegW n m => ⟨t,decide (w n = w m)⟩
  | .branch eq k => jump (if v.z = eq then k else 4)
  | .ldp d e n k => next (set (set a.reg d (load a.mem (addr (a.reg n) k)))
      e (load a.mem (addr (a.reg n) (k+8))))
  | .ldr d n k => next (set a.reg d (load a.mem (addr (a.reg n) k)))
  | .cmn n k => ⟨t,decide (a.reg n+k.toUInt64 = 0)⟩
  | .core op => {v with cpu := GuardSave.step a op}

def block (s pc : Nat) (ws : List Nat) (v : State) : Option State := do
  if v.cpu.pc ≠ s+pc then none else
    let raw ← instructions v.cpu.mem s v.cpu.pc ws.length
    if raw ≠ ws then none else
      let ops ← raw.mapM decode
      return ops.foldl step v

def run (s : Nat) (a : CPU) : Option CPU := do
  let b ← block s 0x109e23e50 prologue ⟨a,false⟩
  let c ← block s 0x109e23e8c classify b
  let d ← block s 0x109e23ec4 matchTag c
  let e ← block s 0x109e23ecc inputs d
  let g ← block s 0x109e23ef0 bundle e
  let h ← block s 0x109e23efc selectKey g
  let i ← block s 0x109e23f4c call h
  return i.cpu

theorem issued {v : State} {s pc : Nat} {ws : List Nat} {ops : List Op}
    (pos : v.cpu.pc = s+pc) (rd : instructions v.cpu.mem s (s+pc) ws.length = some ws)
    (dec : ws.mapM decode = some ops) : block s pc ws v = some (ops.foldl step v) := by
  simp only [block,pos,ne_eq,not_true_eq_false,↓reduceIte,rd,dec,
    Option.bind_eq_bind,Option.bind_some,Option.pure_def]

#print axioms base
#print axioms fetched
#print axioms decoded
#print axioms issued
end Fastpq.Security.CarriedNative.Entry
