import FastpqDeployResult

/-! The nested deploy call, code generation unit 13. Model the four
pointer reads, the comparison, and the arguments supplied to Norito's
decode scope. A mismatch writes the Rust foreign-pool branch into a
fresh return buffer. The unit 6 caller then moves that result.

TODO: derive live Arc addresses, disjoint storage and defined, in-bounds
loads from Rust allocation traces. Derive the scope result from the
decoder and prove lowering through link-time optimization. This model
uses normal returns and addresses in bytes without overflow. -/

-- Rust: crates/fastpq_prover/src/backend/compact_artifact/execution_effect.rs::pub(in crate::backend) fn verify(
-- Rust: crates/iroha_allocation/src/lib.rs::pub fn belongs_to(
namespace Fastpq.Security.DeployPool
open DeployResult (Image)
set_option maxHeartbeats 750000

structure Inputs where
  data : Nat
  count : Nat
  expected : Nat
  limits : Nat
  budget : Nat
  reservation : Nat

abbrev Load := Nat → Nat
abbrev Reg := Nat → Nat

/-- Register values below are byte addresses except the length in %2. -/
def args (a : Inputs) : Reg
  | 1 => a.data
  | 2 => a.count
  | 3 => a.expected
  | 4 => a.limits
  | 5 => a.budget
  | 6 => a.reservation
  | _ => 0

inductive Op where
  | read (dst src : Nat)
  | offset (dst base delta : Nat)
  deriving DecidableEq

def applyOp (m : Load) (r : Reg) : Op → Reg
  | .read dst src => fun i => if i = dst then m (r src) else r i
  | .offset dst base delta => fun i => if i = dst then r base + delta else r i

def reads : List Op := [.read 10 6, .offset 11 10 8, .read 12 5, .offset 13 12 8,
    .read 14 11, .read 15 13]

def regs (m : Load) (a : Inputs) := reads.foldl (applyOp m) (args a)
def same (m : Load) (a : Inputs) := regs m a 14 = regs m a 15

/-- Pool identity belongs to the Arc field in the refund route.
Separate reservation and budget handles may retain the same pool. -/
def pool (m : Load) (handle : Nat) := m (m handle + 8)

theorem comparison (m : Load) (a : Inputs) :
    same m a ↔ pool m a.reservation = pool m a.budget := by rfl

structure Call where
  policy : Fin 40 → Option UInt8
  fields : List Nat

def setup : List Op := [.offset 20 4 224, .read 21 3, .offset 22 3 8]
def stores : List (Nat × Nat) := [(0,1),(8,2),(16,4),(24,21),(32,22),(40,5),(48,6)]

def capture (m : Load) (bytes : Image) (a : Inputs) : Call :=
  let r := setup.foldl (applyOp m) (regs m a)
  ⟨fun i => bytes (r 20 + i.val), stores.map (fun p => r p.2)⟩

theorem arguments (m : Load) (bytes : Image) (a : Inputs) :
    (∀ i, (capture m bytes a).policy i = bytes (a.limits + 224 + i.val)) ∧
    (capture m bytes a).fields =
      [a.data,a.count,a.limits,m a.expected,a.expected+8,a.budget,a.reservation] ∧
    stores.map Prod.fst = (List.range 7).map (8 * ·) := by
  exact ⟨fun _ => rfl,rfl,by decide⟩

/-- Little-endian stores into the just-allocated slot %10 of unit 6.
The uninitialized tail has no implied value. -/
def denied : Image := fun i =>
  if i < 8 then some 255 else if i = 8 then some 8 else if i = 9 then some 0 else none

theorem rejected (old : Image) :
    (DeployResult.run old denied).1 = [7,13,18,22,33] ∧
    ∀ i, (DeployResult.run old denied).2 0 i = if i < 112 then denied i else old i := by
  apply DeployResult.ordinary
  · intro j
    simp [denied,j.isLt]
  · intro h
    have impossible := h ⟨0,by decide⟩
    contradiction

def enter (m : Load) (bytes : Image) (a : Inputs) : Option Call :=
  if decide (regs m a 14 = regs m a 15) then some (capture m bytes a) else none

def result (m : Load) (bytes old : Image) (a : Inputs) (scope : Call → Image) :=
  DeployResult.run old ((enter m bytes a).map scope |>.getD denied)

theorem called (m : Load) (bytes : Image) (a : Inputs) :
    (enter m bytes a).isSome = true ↔ pool m a.reservation = pool m a.budget := by
  rw [← comparison]
  unfold enter same
  split <;> simp_all

theorem foreign (m : Load) (bytes old : Image) (a : Inputs) (scope : Call → Image)
    (different : pool m a.reservation ≠ pool m a.budget) :
    enter m bytes a = none ∧
    (result m bytes old a scope).1 = [7,13,18,22,33] ∧
    ∀ i, (result m bytes old a scope).2 0 i = if i < 112 then denied i else old i := by
  have ne : regs m a 14 ≠ regs m a 15 := fun h => different ((comparison ..).mp h)
  have stop : enter m bytes a = none := by simp [enter,ne]
  exact ⟨stop,by simpa [result,stop] using rejected old⟩

theorem funded (m : Load) (bytes old : Image) (a : Inputs) (scope : Call → Image)
    (matchPool : pool m a.reservation = pool m a.budget) :
    let frame : Call :=
      ⟨fun i => bytes (a.limits+224+i.val),
       [a.data,a.count,a.limits,m a.expected,a.expected+8,a.budget,a.reservation]⟩
    enter m bytes a = some frame ∧
    (∀ i, i < 10 → (result m bytes old a scope).2 0 i = scope frame i) ∧
    (DeployResult.defined ((result m bytes old a scope).2 0) ↔
      DeployResult.defined (scope frame)) := by
  intro frame
  have equal : regs m a 14 = regs m a 15 := (comparison ..).mpr matchPool
  have call : enter m bytes a = some frame := by
    simp only [enter,equal,decide_true,ite_true]
    rfl
  refine ⟨call,?_⟩
  rw [result,call]
  exact ⟨DeployResult.header old (scope frame), (DeployResult.preserved old (scope frame)).2.2⟩

#print axioms comparison
#print axioms arguments
#print axioms rejected
#print axioms called
#print axioms foreign
#print axioms funded
end Fastpq.Security.DeployPool
