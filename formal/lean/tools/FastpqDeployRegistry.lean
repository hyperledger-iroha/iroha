import FastpqDeployPolicy

/-! Core unit 32, Registry::in_worker for RealProofEngine::verify.
The TLS load chooses between the no-worker path, a direct call on the
current registry, and a cross-registry job. The 224-byte expected object
is passed by value. Its embedded digest and statement pointers keep
their representations when the aggregate moves to the callee's stack.

TODO: derive TLS identity, provenance and live disjoint stack areas
from the linked process. The two queued routes additionally require the
scheduler and synchronization properties of their respective jobs. -/

-- Rust: crates/iroha_core/src/fastpq/lane.rs::impl FastpqProofEngine for RealProofEngine
-- Rayon Core 1.13.0: src/registry.rs::Registry::in_worker
namespace Fastpq.Security.DeployRegistry
open DeployResult (Image)
open DeployPool (Load Inputs)
open DeployWorker (Call)
open DeployContext (read64)
set_option maxHeartbeats 350000
set_option maxRecDepth 4096

structure Plan where
  registryField : Nat
  dataOffset : Nat
  cold : Nat
  test : Nat
  direct : Nat
  cross : Nat
  fieldOffsets : List Nat
  copySize : Nat
  arguments : List Nat
  finish : Nat

def code : Plan :=
  ⟨272,128,13,8,14,26,[0,8,16,24,32,40],224,[0,15,17,4,21,23,25],27⟩

/-- Path up to the selected call. Only a normal return reaches %27. -/
def route (m : Load) (thread : Nat) (c : Call) : List Nat :=
  if thread = 0 then [3,code.cold]
  else if m (thread + code.registryField) + code.dataOffset = c.registry then
    [3,code.test,code.direct]
  else [3,code.test,code.cross]

theorem choice (m : Load) (a : Inputs) (out thread : Nat) :
    route m thread (DeployWorker.enter m a out) =
      if thread = 0 then [3,13] else
      if m (thread+272) = m (a.limits+264) then [3,8,14] else [3,8,26] := by
  unfold route
  rw [(DeployWorker.arguments ..).2.1]
  simp [code]

theorem selected (m : Load) (a : Inputs) (out thread : Nat) :
    route m thread (DeployWorker.enter m a out) = [3,8,14] ↔
      thread ≠ 0 ∧ m (thread+272) = m (a.limits+264) := by
  rw [choice]
  split <;> simp_all <;> split <;> simp_all

/-- The argument registers after the loads in block 14. Register 19
names the source of the copy. Register 4 names the destination. -/
def load (c : Call) (slot : Nat) (i : Nat) : Option Nat :=
  if i = 0 then some c.out else if i = 4 then some slot else do
    let off ← code.fieldOffsets[(i-15)/2]?
    c.fields[off/8]?

def operands (c : Call) (slot : Nat) : Option (Nat × Inputs) := do
  match ← code.arguments.mapM (load c slot) with
  | [out,data,count,expected,limits,budget,reservation] =>
    some (out,⟨data,count,expected,limits,budget,reservation⟩)
  | _ => none

theorem invoked (m : Load) (a : Inputs) (out slot : Nat) :
    let c := DeployWorker.enter m a out
    load c slot 19 = some a.expected ∧
    operands c slot = some (out, {a with expected := slot}) := by
  exact ⟨rfl,rfl⟩

def moved (x : Image) (src dst : Nat) : Image :=
  DeployContext.write x dst code.copySize (fun i => x (src+i))

def apart (dst first n : Nat) := first+n ≤ dst ∨ dst+224 ≤ first

theorem copied (x : Image) (src dst i : Nat) (lt : i < 224) :
    moved x src dst (dst+i) = x (src+i) := by
  simp [moved, DeployContext.write, code, lt]

theorem untouched (x : Image) (src dst i : Nat) (sep : apart dst i 1) :
    moved x src dst i = x i := by
  unfold apart at sep
  simp [moved, DeployContext.write, code, show ¬(dst ≤ i ∧ i < dst+224) by omega]

theorem head (x : Image) (src dst : Nat) :
    read64 (moved x src dst) dst = read64 x src := by
  suffices aux : ∀ k j, j + k ≤ 224 →
      DeployContext.read (moved x src dst) (dst+j) k =
      DeployContext.read x (src+j) k from aux 8 0 (by decide)
  intro k
  induction k with
  | zero => intros; rfl
  | succ k ih =>
    intro j hj
    rw [DeployContext.read, DeployContext.read, copied x src dst j (by omega),
        Nat.add_assoc dst j 1, Nat.add_assoc src j 1, ih (j+1) (by omega)]

theorem tail (x : Image) (src dst : Nat) (i : Fin 216) :
    moved x src dst (dst+8+i.val) = x (src+8+i.val) := by
  rw [Nat.add_assoc, Nat.add_assoc src, copied _ _ _ _ (by omega)]

theorem otherWord (x : Image) (src dst addr : Nat) (safe : apart dst addr 8) :
    read64 (moved x src dst) addr = read64 x addr := by
  unfold apart at safe
  suffices aux : ∀ k j, j + k ≤ 8 →
      DeployContext.read (moved x src dst) (addr+j) k =
      DeployContext.read x (addr+j) k from aux 8 0 (by decide)
  intro k
  induction k with
  | zero => intros; rfl
  | succ k ih =>
    intro j hj
    rw [DeployContext.read, DeployContext.read,
      untouched x src dst _ (by unfold apart; omega), Nat.add_assoc, ih (j+1) (by omega)]

def separate (x : Image) (dst handle : Nat) :=
  apart dst handle 8 ∧ apart dst (read64 x handle + 8) 8

theorem refundRoute (x : Image) (src dst handle : Nat) (safe : separate x dst handle) :
    DeployPool.pool (read64 (moved x src dst)) handle = DeployPool.pool (read64 x) handle := by
  unfold DeployPool.pool
  rw [otherWord x src dst handle safe.1, otherWord x src dst _ safe.2]

/-- The copied statement is re-based, while the policy, byte slice and
both allocation handles stay in place. Only the second statement pointer
changes. The caller supplied a valid, initialized source pointer word. -/
theorem funded (x : Image) (a : Inputs) (slot : Nat)
    (funds : DeployPool.pool (read64 x) a.reservation = DeployPool.pool (read64 x) a.budget)
    (res : separate x slot a.reservation) (budget : separate x slot a.budget)
    (policy : apart slot (a.limits+224) 40) :
    let y := moved x a.expected slot
    DeployPool.enter (read64 y) y {a with expected := slot} =
      some ⟨fun i => x (a.limits+224+i.val), [a.data,a.count,a.limits,
        read64 x a.expected,slot+8,a.budget,a.reservation]⟩ := by
  intro y
  have same : DeployPool.pool (read64 y) a.reservation = DeployPool.pool (read64 y) a.budget :=
    (refundRoute x a.expected slot _ res).trans
      (funds.trans (refundRoute x a.expected slot _ budget).symm)
  rw [(DeployPool.funded (read64 y) y x {a with expected := slot} (fun _ => x) same).1]
  have eq : (fun i : Fin 40 => y (a.limits+224+i.val)) =
      (fun i : Fin 40 => x (a.limits+224+i.val)) := by
    funext i
    exact untouched x a.expected slot _ (by unfold apart at *; omega)
  dsimp only
  rw [eq, show read64 y slot = read64 x a.expected from head ..]

#print axioms choice
#print axioms selected
#print axioms invoked
#print axioms copied
#print axioms untouched
#print axioms head
#print axioms tail
#print axioms otherWord
#print axioms refundRoute
#print axioms funded
end Fastpq.Security.DeployRegistry
