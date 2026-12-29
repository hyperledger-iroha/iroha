import FastpqDispatchAtomicWords
import FastpqDispatchMemoWords
import FastpqDispatchCapture

/-! Modification steps for the queue implementation of Once used by the
two transaction hash writers. The word contains a queue pointer and two
state bits. A CAS compares the entire word. A callback owns initialization
until it or its cleanup exchanges the word, even if waiters arrive.

The model projects out parking and allocation. The swap consumes the
waiter list before any notification. TODO: prove the lifetime, allocation,
wakeup and exception delivery contracts for the full linked runtime. -/

-- Rust: crates/iroha_data_model/src/transaction/signed.rs::fn get_or_try_compute(
-- Rust: crates/iroha_data_model/src/transaction/signed.rs::pub fn install(self) {
namespace Fastpq.Security.DispatchAtomic
open DispatchAtomicWords
open DispatchCapture (target)
set_option maxHeartbeats 600000
set_option maxRecDepth 8192

private def imm (w : Nat) := w / 1024 % 4096
private def b19 (pc w : Nat) :=
  let delta := (w / 32 % 2^19)*4
  if delta < 2^20 then pc+delta else pc+delta-2^21

/-- Only W1 bit zero is tested. The force edge enters slot 40. The
load of the FnMut method at slot 62 skips the first four vtable words. -/
def Edges : Prop :=
  onceEntry[8]! = 0xf8bfc008 ∧ onceEntry[9]! = 0x370003e1 ∧
  onceEntryPC+36+4*(onceEntry[9]! / 32 % 2^14) = onceForcePC+28 ∧
  b19 (onceForcePC+24) onceForce[6]! = onceForcePC+92 ∧
  b19 (onceForcePC+40) onceForce[10]! = onceForcePC ∧
  b19 (onceForcePC+48) onceForce[12]! = onceReturnPC ∧
  b19 (onceForcePC+84) onceForce[21]! = onceForcePC ∧
  target onceForcePC onceForce 16 onceWaitPC = some onceWaitPC ∧
  onceForce[29]! = 0xf94012a8 ∧ imm onceForce[29]! * 8 = 32 ∧
  onceForce[32]! = 0xd63f0100 ∧ onceForce[35]! = 0xf8e88268 ∧
  b19 (onceForcePC+164) onceForce[41]! = onceReturnPC ∧
  onceForcePC+168 = onceWakePC ∧ onceWake[10]! = 0x089ffd13 ∧
  target onceUnwindPC onceUnwind 2 oncePoisonPC = some oncePoisonPC ∧
  oncePoison[6]! = 0xf8e98108 ∧ oncePoison[23]! = 0x089ffd13 ∧
  onceWait[57]! = 0xc8eafe69 ∧ b19 (onceWaitPC+240) onceWait[60]! = onceWaitPC+192 ∧
  onceWait[61]! = 0x194183e8 ∧ onceWait[63]! = 0xf8bfc274 ∧
  DispatchMemoWords.atomicRead[1]! = 0xf8bfc108

theorem edges : Edges := by unfold Edges; decide +kernel

def tag (v : Nat) := v % 4
def queue (v : Nat) := v - tag v

/-- Unsigned B.LO follows a wrapping 64-bit subtraction in slots
41–43. This selects poisoned and incomplete states, including a queue. -/
def attempt (x8 : Nat) :=
  ((tag x8 + 2^64 - imm onceForce[8]!) % 2^64) < imm onceForce[9]!

theorem attempt_iff (x : Nat) : attempt x ↔ tag x = 2 ∨ tag x = 3 := by
  change (x%4 + 2^64 - 2) % 2^64 < 2 ↔ x%4 = 2 ∨ x%4 = 3
  have small : x%4 < 4 := Nat.mod_lt x (by decide)
  have cases : x%4 = 0 ∨ x%4 = 1 ∨ x%4 = 2 ∨ x%4 = 3 := by omega
  rcases cases with h | h | h | h <;> rw [h] <;> decide

/-- An exclusive claim uses CASA. `seen` is the value read on entry
or returned by the previous CAS, `live` is the current word. -/
def claim (seen live : Nat) : Option Nat :=
  let guardCode := onceForce.take 6 == [0x927ef50a,0xb240014a,0xaa0803eb,0xc8eb7e6a,0xeb08017f,0xaa0b03e8]
  if guardCode && decide (((tag seen + 2^64 - imm onceForce[8]!) % 2^64) < imm onceForce[9]!) &&
    live == seen then some (queue seen + 1) else none

theorem claim_iff {seen live next : Nat} :
    claim seen live = some next ↔
      (tag live = 2 ∨ tag live = 3) ∧ live = seen ∧ queue live + 1 = next := by
  have ok : (onceForce.take 6 == [0x927ef50a,0xb240014a,0xaa0803eb,0xc8eb7e6a,0xeb08017f,0xaa0b03e8]) = true := rfl
  unfold claim
  simp only [ok, Bool.true_and, Bool.and_eq_true, decide_eq_true_eq, beq_iff_eq]
  rw [← attempt_iff]
  by_cases h : live = seen
  · subst seen; simp [attempt]
  · simp [h]

/-- The force caller passes true to wait. A zero or poisoned tag
returns to the outer loop. Otherwise CASAL installs a stack node at
SP + 8, preserving the low two bits. The next pointer is the old queue. -/
private def waitCode := onceWait[48]! == 0x92400689 && onceWait[53]! == 0x927ef68a &&
    onceWait[55]! == 0xaa090109 && onceWait[57]! == 0xc8eafe69

def enqueue (seen live sp : Nat) : Option (Nat × Nat) :=
  let node := sp + imm onceWait[46]!
  if waitCode && tag seen != 0 && tag seen != imm onceWait[49]! && live == seen then
    some (node+tag seen,queue seen) else none

theorem enqueue_iff {seen live sp new prev : Nat} :
    enqueue seen live sp = some (new,prev) ↔
      (tag live = 1 ∨ tag live = 3) ∧ live = seen ∧
      sp+8+tag live = new ∧ queue live = prev := by
  unfold enqueue
  rw [show waitCode = true from rfl, show imm onceWait[46]! = 8 from rfl,
    show imm onceWait[49]! = 2 from rfl]
  by_cases eq : live = seen
  · subst seen
    have lim : tag live < 4 := Nat.mod_lt _ (by decide)
    by_cases yes : tag live = 1 ∨ tag live = 3
    · have nz : tag live ≠ 0 := by omega
      have np : tag live ≠ 2 := by omega
      simp [nz,np,yes]
    · have no : tag live = 0 ∨ tag live = 2 := by omega
      rcases no with no | no <;> simp [no]
  · simp [eq]

theorem low (x : Nat) : tag (queue x + 1) = 1 ∧ queue (queue x + 1) = queue x := by
  unfold queue tag
  omega

theorem preserved {seen live sp new prev : Nat} (align : sp % 16 = 0)
    (ok : enqueue seen live sp = some (new,prev)) :
    tag new = tag live ∧ queue new = sp+8 ∧ prev = queue live := by
  obtain ⟨_,_,rfl,rfl⟩ := enqueue_iff.mp ok
  unfold queue tag
  omega

/-- STP initializes the cleanup slot to POISONED. STR XZR initializes
the normal callback slot to COMPLETE. A successful hash callback leaves
that slot alone. The unwind arm instead drops the queue with the original
cleanup slot. Both arms detach the list with an AcqRel SWPAL. -/
def exchange (unwind : Bool) (live : Nat) : Option (Nat × Nat) := do
  guard (onceForce[26]! == 0xa90023f3 && onceForce[27]! == 0xf9000bff)
  let initial := onceForce[25]! / 32 % 65536
  let value ← if unwind then do
      guard (oncePoison[5]! == 0xa9402408 && oncePoison[6]! == 0xf8e98108)
      pure initial
    else do
      guard (onceForce[33]! == 0xf9400be8 && onceForce[34]! == 0xf90007e8 &&
        onceForce[35]! == 0xf8e88268)
      pure 0
  guard (tag live == imm onceForce[38]!)
  return (value,queue live)

theorem release (v : Nat) (running : tag v = 1) :
    exchange false v = some (0,queue v) ∧ exchange true v = some (2,queue v) := by
  have keep : imm onceForce[38]! = 1 := rfl
  unfold exchange
  rw [running,keep]
  constructor <;> rfl

#print axioms edges
#print axioms attempt_iff
#print axioms claim_iff
#print axioms enqueue_iff
#print axioms low
#print axioms preserved
#print axioms release
end Fastpq.Security.DispatchAtomic
