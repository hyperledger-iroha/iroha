import FastpqGuardInvoke
import FastpqSignatureExit

/-! Byte footprints for the caller's shared frame. A successful modeled
return from either call preserves every byte outside the 2,848-byte
reservation, including on a rejection. The adapter's scratch and copy
operations stay inside the same reservation. -/
namespace Fastpq.Security.CallerWrites
open IteratorMapping (Process)
open ScalarMachine (Caller)
open WideStack (Stack get)
open GuardBorrow (Unchanged)
open BorrowedKey (base)
open SignatureExit (outer)
set_option maxRecDepth 16384
set_option maxHeartbeats 250000

variable {m : Process} {slide : Nat} {a : Caller} {s t : Stack}
  {e : GuardBuffer.Effects} {r : GuardInvoke.Returned}

private theorem returned (deep : 2848 ≤ a.sp) (key : BorrowedKey.outside a 0 32)
    (h : GuardInvoke.call m slide e a s = some r) : Unchanged a s r.cpu.mem := by
  rw [GuardInvoke.call] at h
  split at h
  · rw [GuardBorrow.called,Option.bind_some] at h
    have ret := GuardInvoke.run e slide (GuardBorrow.frame a) (BorrowedKey.save a s)
      (GuardBorrow.registers a slide) _ (GuardBorrow.address a slide deep key) rfl
    cases Option.some.inj (ret.symm.trans h)
    exact GuardBorrow.joined a s _ deep (GuardInvoke.other e slide _ _ _ _)
  · contradiction

theorem call (h : GuardInvoke.call m slide e outer s = some r)
    (i : Nat) (away : i < 62688 ∨ 65536 ≤ i) : r.cpu.mem i = s i :=
  returned (by decide) (.inl (by decide)) h i away

private theorem scratch (a : Caller) (s t : Stack) (deep : 2848 ≤ a.sp) :
    Unchanged a s (BorrowedKey.prepared a s t) := by
  intro i away
  rw [BorrowedKey.prepared,ReturnSave.scratch]
  split
  · unfold base at *
    omega
  · exact GuardBorrow.saved a s deep i away

theorem prepared (s t : Stack) (i : Nat) (away : i < 62688 ∨ 65536 ≤ i) :
    BorrowedKey.prepared outer s t i = s i :=
  scratch outer s t (by decide) i away

private theorem stored (s : Stack) (dst x y ptr status : Nat)
    (i : Nat) (away : i < dst ∨ dst+104 ≤ i) :
    KeyStore.run s dst x y (get s ptr 32) status i = s i := by
  by_cases ok : status = 0
  · subst status
    exact KeyStore.preserved s dst x y (get s ptr 32) (by simp [WideStack.get]) i (by omega)
  · exact (KeyStore.rejected _ _ _ _ _ _ ok).2.2 i (by omega)

private theorem prepare_store (a : Caller) (s : Stack) (x y ptr status : Nat) :
    let z := KeyMachine.marked a s
    let t := KeyStore.run z (base a+8) x y (get z ptr 32) status
    BorrowedKey.prepared a s t = t := by
  intro z t
  funext i
  rw [BorrowedKey.prepared,ReturnSave.scratch]
  split
  · rfl
  · have same : t i = z i := stored z (base a+8) x y ptr status i (by omega)
    rw [same]
    unfold z KeyMachine.marked BorrowedKey.prepared ReturnSave.scratch
    split <;> first | rfl | contradiction

/-- The constructor changes only the part of the caller's frame used by
the adapter as scratch. Preparing the frame again is the identity. -/
theorem prepared_eq (h : KeyMachine.execute m slide outer s = some t) :
    BorrowedKey.prepared outer s t = t := by
  rw [KeyMachine.execute] at h
  obtain ⟨_,_,done⟩ := Option.bind_eq_some_iff.mp h
  split at done
  · cases Option.some.inj done
    simp only [KeyMachine.construct,↓reduceIte]
    exact prepare_store outer s _ _ _ _
  · contradiction

theorem execute (h : KeyMachine.execute m slide outer s = some t)
    (i : Nat) (away : i < 62688 ∨ 65536 ≤ i) : t i = s i := by
  rw [← prepared_eq h]
  exact prepared s t i away

theorem transferred (s t : Stack) (i : Nat) (away : i < 62688 ∨ 65536 ≤ i) :
    BorrowedKey.transferred outer s t i = s i := by
  rw [BorrowedKey.transferred,BorrowedKey.byte]
  split
  · rename_i hit
    change 65376 ≤ i ∧ i < 65472 at hit
    omega
  · exact prepared s t i away

end Fastpq.Security.CallerWrites
