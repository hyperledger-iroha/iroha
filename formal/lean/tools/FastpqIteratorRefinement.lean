import FastpqIteratorFlat
import FastpqIteratorExports

/-! Compare the loaded instruction paths with the captured Rust methods.
The incoming link register comes from the caller's branch. A successful
return restores it and the caller's stack and frame pointers. Only the
defined result registers are observable at the Rust interface. -/
namespace Fastpq.Security.IteratorRefinement
open IteratorFlat
open IteratorMachine (Result)
open IteratorLink (External)
open Native.Abi (Relation)
set_option maxRecDepth 8192
set_option maxHeartbeats 900000

variable {b sp ptr : Nat} {slide : UInt64}

/-- The only unspecified return word is x0 on exhaustion. We also track its
actual value, the previous contents of the unused stack slot. -/
def enumeration (b sp ptr : Nat) (m r : Bank) (entry : Nat) : Result → Prop
  | .returned t .unknown (.word 0) =>
    executes b (fun ret s => restored r sp ret s ∧ s.reg 0 = m (sp+64) ∧
      s.reg 1 = 0 ∧ triple s.mem ptr = t) stopPath entry (enter m r sp ptr)
  | .returned t (.word n) (.word p) =>
    executes b (fun ret s => restored r sp ret s ∧ s.reg 0 = n ∧
      s.reg 1 = p ∧ triple s.mem ptr = t) takePath entry (enter m r sp ptr)
  | .panic t (.word loc) =>
    executes b (fun dest s => dest = b+1744 ∧ s.reg 0 = b+loc ∧
      s.reg 30 = b+1728 ∧ triple s.mem ptr = t) panicPath entry (enter m r sp ptr)
  | _ => False

theorem next (a : Placement b sp ptr) (m r : Bank)
    (w : IteratorSource.Window (triple m ptr)) :
    enumeration b sp ptr m r (pc b 26)
      (IteratorSource.enumABI (IteratorSource.enumerate (triple m ptr))) := by
  by_cases done : m ptr = m (ptr+8)
  · rw [IteratorSource.exhausted _ w done]
    exact IteratorFlat.exhausted a m r done
  by_cases room : m (ptr+16)+1 < 2^64
  · rw [IteratorSource.yielded _ w done room]
    exact IteratorFlat.yielded a m r w done room
  have count : m (ptr+16) < 2^64 := w.count
  have full : m (ptr+16) = 2^64-1 := by omega
  rw [IteratorSource.panic _ w done full]
  exact IteratorFlat.overflow a m r w done full

def borrowed (b sp ptr : Nat) (m r : Bank) (entry : Nat) : Result → Prop
  | .returned t (.word p) (.word n) =>
    executes b (fun ret s => restored r sp ret s ∧ s.reg 0 = p ∧
      s.reg 1 = n ∧ s.mem = m) [68,69,70,71] entry (enter m r sp ptr) ∧
      t = triple m ptr
  | _ => False

theorem deref (a : Placement b sp ptr) (m r : Bank) :
    borrowed b sp ptr m r (pc b 68)
      (IteratorSource.sliceReturn (triple m ptr) (IteratorSource.vec (triple m ptr)).deref) := by
  exact ⟨IteratorFlat.deref a m r,rfl⟩

def run (x : External) (b sp ptr : Nat) (m r : Bank) (entry : Nat) :=
  match x with
  | .next => enumeration b sp ptr m r entry
  | .deref => borrowed b sp ptr m r entry

def source (x : External) (d : IteratorMachine.Triple) :=
  match x with
  | .next => IteratorSource.enumABI (IteratorSource.enumerate d)
  | .deref => IteratorSource.sliceReturn d (IteratorSource.vec d).deref

theorem linked (rel : Relation) (x : External) (hs : Link.NativeLoading.placement slide)
    (a : Placement b sp ptr) (m r : Bank)
    (w : x = .next → IteratorSource.Window (triple m ptr)) :
    ∃ entry lr, IteratorLink.dispatch rel x slide (IteratorExports.resolver b) = some (entry,lr) ∧
      run x b sp ptr m (set r 30 lr.toNat) entry.toNat (source x (triple m ptr)) ∧
      IteratorRoute.invoke rel x slide b (IteratorExports.resolver b) (triple m ptr) =
        some (source x (triple m ptr)) := by
  have room : b+16384+24 ≤ 2^64 := by have := a.room; omega
  refine ⟨_,_,IteratorExports.dispatch rel x hs a.aligned room,?_,?_⟩
  · rw [IteratorRoute.valid x (IteratorExports.linked hs a.aligned room),Nat.add_assoc]
    cases x with
    | next => exact next a m _ (w rfl)
    | deref => exact deref a m _
  · rw [IteratorExports.invoke rel x _ hs a.aligned room]
    cases x with
    | next => exact congrArg some (IteratorSource.next _ (w rfl))
    | deref => exact congrArg some (IteratorSource.deref _)

end Fastpq.Security.IteratorRefinement
