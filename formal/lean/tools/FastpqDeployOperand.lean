import FastpqDeployContext
import FastpqDeployPool

/-! Data movement in the ordinary verifier's unit 07. The decoder
and digest functions supply sret objects. The caller supplies the
expected source pointer and 216 independent bytes. None represents
uninitialized padding. TODO: derive the lifetime, alignment, pointer
provenance and aliasing conditions from a linked execution. -/

-- Rust: crates/fastpq_prover/src/backend/compact_artifact/execution_effect.rs::pub(in crate::backend) fn verify(
-- Rust: crates/fastpq_prover/src/gadgets/public_transfer_statement/execution_effect.rs::pub struct ExecutionEffectExpectations
namespace Fastpq.Security.DeployOperand
open DeployResult (Image)
open DeployContext (encode read64)
set_option maxRecDepth 4096
set_option maxHeartbeats 1800000

/-- Target offset, source register, source offset and size. Fields
within one assignment list are disjoint. -/
abbrev Move := Nat × Nat × Nat × Nat
abbrev File := Nat → Image

def read (m : File) (i : Nat) : List Move → Option UInt8
  | [] => none
  | (start,reg,base,size) :: more =>
      if start ≤ i ∧ i < start+size then m reg (base+(i-start)) else read m i more

def build (m : File) (ops : List Move) : Image := fun i => read m i ops

/-- Blocks 56 and 64 stage 96 bytes in %16 and the header in %57. -/
def decoding : List Move := [(104,32,104,552),(8,16,0,96),(0,57,0,8)]

def artifact (returned : Image) :=
  build (fun r => if r = 16 then fun i => returned (8+i) else returned) decoding

theorem decoded (x : Image) (i : Nat) (hi : i < 656) : artifact x i = x i := by
  simp only [artifact,build,decoding,read]
  repeat' first | rfl | omega | split
  all_goals congr 1 <;> omega

/-- Block 141 constructs the 208-byte view. The first 16 bytes are
the transitions slice. Register 149 points into the artifact. -/
def viewing : List Move :=
  [(24,33,176,152),(176,33,328,32),(0,146,0,8),(8,148,0,8),(16,149,0,8)]

def view (decodedBytes : Image) (addr : Nat) :=
  let x := artifact decodedBytes
  build (fun r => if r = 146 then fun i => x (8+i)
    else if r = 148 then fun i => x (16+i)
    else if r = 149 then encode (addr+24) else x) viewing

theorem viewBytes (x : Image) (addr : Nat) :
    (∀ i : Fin 16, view x addr i.val = x (8+i.val)) ∧
    (∀ i : Fin 8, view x addr (16+i.val) = encode (addr+24) i.val) ∧
    (∀ i : Fin 184, view x addr (24+i.val) = x (176+i.val)) := by
  refine ⟨?_,?_,?_⟩
  all_goals intro i; simp only [view,build,viewing,read]
  all_goals repeat' first | rfl | omega | split
  all_goals try rw [decoded _ _ (by omega)]
  all_goals congr 1 <;> omega

/-- Blocks 155 and 159 use the same staged digest for memcmp and
finish_artifact_for_profile. -/
def digestMoves : List Move := [(0,28,0,32)]
def savedDigest (x : Image) := build (fun _ i => x (2+i)) digestMoves

theorem digestBytes (x : Image) (i : Fin 32) :
    savedDigest x i.val = x (2+i.val) := by
  simp [savedDigest,build,digestMoves,read,i.isLt]

/-- %70 is the first word of the expectation. %161 points eight bytes
past it. %30 is the view address. -/
def binding : List Move := [(16,161,0,216),(0,30,0,8),(8,70,0,8)]

def inputs (record : Image) (viewAddr : Nat) : Image :=
  build (fun r => if r = 161 then fun i => record (8+i)
    else if r = 30 then encode viewAddr else record) binding

theorem boundBytes (record : Image) (viewAddr : Nat) :
    (∀ i : Fin 8, inputs record viewAddr i.val = encode viewAddr i.val) ∧
    ∀ i : Fin 224, inputs record viewAddr (8+i.val) = record i.val := by
  constructor
  all_goals intro i; simp only [inputs,build,binding,read]
  all_goals repeat' first | rfl | omega | split
  all_goals congr 1 <;> omega

/-- The checked bundle object is reconstructed at %18 in block 299. -/
def checkedMoves : List Move := [(112,22,112,184),(0,297,0,8),(8,23,0,104)]

def checked (x : Image) := build (fun r => if r = 23 then fun i => x (8+i) else x) checkedMoves

theorem checkedBytes (x : Image) (i : Fin 296) : checked x i.val = x i.val := by
  simp only [checked,build,checkedMoves,read]
  repeat' first | rfl | omega | split
  all_goals congr 1 <;> omega

def closure : List (Nat × Nat) :=
  [(51,0),(53,8),(55,16),(70,24),(161,32),(216,40),(218,48)]

def captured (c : DeployPool.Call) := closure.map fun pair =>
  (pair.1,c.fields[pair.2 / 8]?.getD 0)

theorem atEntry (m : DeployPool.Load) (mem : Image) (a : DeployPool.Inputs) :
    captured (DeployPool.capture m mem a) =
    [(51,a.data),(53,a.count),(55,a.limits),(70,m a.expected),(161,a.expected+8),
     (216,a.budget),(218,a.reservation)] := by
  rw [captured,(DeployPool.arguments m mem a).2.1]
  rfl

def child : List (Nat × Nat) := [(0,188),(8,190),(16,11),(24,12),(32,10),
    (40,21),(48,20),(56,216),(64,218)]

def bundleFrame (x : Image) := (read64 (artifact x) 368,read64 (artifact x) 376)

theorem frame (x : Image) : bundleFrame x = (read64 x 368,read64 x 376) := by
  have aux : ∀ n p : Nat, p+n ≤ 656 →
      DeployContext.read (artifact x) p n = DeployContext.read x p n := by
    intro n
    induction n with
    | zero => intros; rfl
    | succ n ih =>
      intro p h
      rw [DeployContext.read, DeployContext.read, decoded _ _ (by omega),ih _ (by omega)]
  exact Prod.ext (aux 8 368 (by decide)) (aux 8 376 (by decide))

/-- The closure uses the bundle frame, the view and the trusted
expectations. Its implicit captures are addresses of the numbered slots. -/
def dispatch (slots : Nat → Nat) (a : DeployPool.Inputs) (x : Image) :=
  let regs := fun r => if r = 188 then (bundleFrame x).1 else if r = 190 then
    (bundleFrame x).2 else if r = 216 then a.budget else if r = 218 then a.reservation else slots r
  child.map (fun t => (t.1,regs t.2))

theorem childArgs (slots : Nat → Nat) (a : DeployPool.Inputs) (x : Image) :
    dispatch slots a x = [(0,read64 x 368),(8,read64 x 376),(16,slots 11),(24,slots 12),
      (32,slots 10),(40,slots 21),(48,slots 20),(56,a.budget),(64,a.reservation)] := by
  simp only [dispatch,frame]; rfl

#print axioms decoded
#print axioms viewBytes
#print axioms digestBytes
#print axioms boundBytes
#print axioms checkedBytes
#print axioms atEntry
#print axioms frame
#print axioms childArgs
end Fastpq.Security.DeployOperand
