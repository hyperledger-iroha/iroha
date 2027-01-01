import FastpqDeployAdmissionPrepared
import FastpqDeployAdmissionRun

/-! Load the two unaligned 16-byte halves from the signing input
before the paired vector store. The LDUR and STP forms used here have
nonnegative offsets. Read both vector registers from the two loads.
Only the general register bank, PC, SP and byte memory escape this slice. -/
namespace Fastpq.Security.DeployFlow.CopyDigest
open GuardSave (CPU)
open WideStack (Stack get put)
open NoritoProof (Bytes)
open DeployConsumer (Image)
set_option maxRecDepth 18000
set_option maxHeartbeats 520000

def entry : Nat := 0x1019963b8
def words : List Nat := [0x3cc412c0,0x3cc312c1,0xad0383e1]

def check (disk : Stack) : Bool :=
  DeployAdmission.callerCheck disk && DeployVerify.contents disk entry words

theorem base {disk : Stack} (ok : check disk = true) : DeployAdmission.callerCheck disk = true :=
  (Bool.and_eq_true_iff.mp ok).1

inductive Op where
  | ldur (d n off : Nat)
  | stp (d e n off : Nat)
  deriving DecidableEq, Repr

/-- In the pinned forms the sign bit of imm9 or imm7 is zero.
The latter is scaled by 16. Both use the vector register file. -/
def decode (w : Nat) : Option Op :=
  if w/2^20 = 0x3cc ∧ w/1024%4 = 0 then
    some (.ldur (w%32) (w/32%32) (w/4096%256))
  else if w/2^21 = 0x568 then
    some (.stp (w%32) (w/1024%32) (w/32%32) (16*(w/32768%64)))
  else none

def ops : List Op := [.ldur 0 22 65,.ldur 1 22 49,.stp 1 0 31 112]

theorem decoded : words.mapM decode = some ops := by decide +kernel

structure State where
  cpu : CPU
  q : Nat → Option Bytes

def address (a : CPU) (n off : Nat) :=
  (if n = 31 then a.sp else (a.reg n).toNat) + off

def step (v : State) : Op → Option State
  | .ldur d n off => do
    let p := address v.cpu n off
    guard (p+16 ≤ 2^64)
    let lane := get v.cpu.mem p 16
    return ⟨{v.cpu with pc := v.cpu.pc+4}, fun i => if i = d then some lane else v.q i⟩
  | .stp d e n off => do
    let p := address v.cpu n off
    guard (p+32 ≤ 2^64)
    let low ← v.q d
    let high ← v.q e
    guard (low.length = 16 ∧ high.length = 16)
    return ⟨{v.cpu with pc := v.cpu.pc+4, mem := put v.cpu.mem p (low ++ high)},v.q⟩

def execute (s : Nat) (a : CPU) : Option CPU := do
  guard (a.pc+12 < 2^64 ∧ a.sp%16 = 0)
  let code ← DeployFile.instructions a.mem s a.pc 3
  let body ← code.mapM decode
  let v ← body.foldlM step ⟨a,fun _ => none⟩
  return v.cpu

/-- Both fetch and the next sequential PC have representable,
aligned addresses. The constant bytes are checked at their file offset. -/
theorem fetched {disk : Stack} {a : CPU} {height s : Nat}
    (ok : check disk = true) (img : Image disk a.mem height s) (pos : a.pc = s+entry) :
    DeployFile.instructions a.mem s a.pc 3 = some words ∧
    a.pc+12 = s+DeployAdmission.callerEntry ∧ a.pc+12 < 2^64 ∧ a.pc%4 = 0 := by
  have rd := DeployVerify.readCode img (by decide) (by decide) (by decide)
    (show DeployVerify.contents disk entry words = true from (Bool.and_eq_true_iff.mp ok).2)
  have fit : s+0x118d08000 ≤ 2^64 := img.layout.fits
  have page := img.layout.page
  rw [pos]
  refine ⟨rd,rfl,?_⟩
  unfold entry
  omega

def output (a : CPU) : CPU :=
  {a with pc := a.pc+12, mem := put a.mem (a.sp+112) (get a.mem ((a.reg 22).toNat+49) 32)}

private theorem lanes (m : Stack) (p : Nat) :
    get m (p+49) 16 ++ get m (p+65) 16 = get m (p+49) 32 := by
  rfl

private theorem transferred (a : CPU)
    (src : (a.reg 22).toNat+81 ≤ 2^64) (dst : a.sp+144 ≤ 2^64) :
    (ops.foldlM step ⟨a,fun _ => none⟩).bind (fun v => some v.cpu) = some (output a) := by
  have hi : (a.reg 22).toNat+65+16 ≤ 2^64 := src
  have lo : (a.reg 22).toNat+49+16 ≤ 2^64 := by omega
  have st : a.sp+112+32 ≤ 2^64 := dst
  have len (p : Nat) : (get a.mem p 16).length = 16 := by simp [WideStack.get]
  simp +decide only [ops,List.foldlM_cons,List.foldlM_nil,step,address,hi,lo,st,len,
    guard,↓reduceIte,Option.pure_def,Option.bind_eq_bind,Option.bind_some,
    and_self,lanes]
  rfl

theorem execute_eq {disk : Stack} {a : CPU} {height s : Nat}
    (ok : check disk = true) (img : Image disk a.mem height s) (pos : a.pc = s+entry)
    (align : a.sp%16 = 0) (src : (a.reg 22).toNat+81 ≤ 2^64) (dst : a.sp+144 ≤ 2^64) :
    execute s a = some (output a) := by
  obtain ⟨rd,_,pc,_⟩ := fetched ok img pos
  simp only [execute,pc,align,and_self,guard,↓reduceIte,Option.pure_def,rd,decoded,
    Option.bind_eq_bind,Option.bind_some]
  exact transferred a src dst

#print axioms base
#print axioms decoded
#print axioms fetched
#print axioms execute_eq
end Fastpq.Security.DeployFlow.CopyDigest
