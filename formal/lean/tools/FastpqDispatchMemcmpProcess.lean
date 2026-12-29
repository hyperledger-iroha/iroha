import FastpqDispatchMemcmp
import FastpqDispatchMemcmpLink
import FastpqPlatformProcess
import FastpqContextLink

/-! Read both digest operands and the selected platform entry from
one process. Preflight requires the entire code block, its literal and
both 32-byte inputs. The equal path itself never loads the literal.
The failure result concerns this preflight, not the order of hardware
faults or the host's exception handling.

TODO: derive the process map and the live source borrows from the
loaded node, including the effects of all intervening writes. -/

-- Rust: crates/iroha_crypto/src/hash.rs::impl<T> PartialEq for HashOf<T>
-- Rust: crates/iroha_core/src/state/trigger_lifecycle.rs::pub(crate) fn direct_trigger_lifecycle_origin(
namespace Fastpq.Security.DispatchMemcmpProcess
open IteratorMapping (Process fetch readR readRange readable)
open PlatformProcess (allow allow_iff bytes bytes_at)
open DispatchMemcmpWords (code literal)
open DispatchMemcmpLink (Mapped entry instruction lane)
open DispatchMemcmp (Result Correct run)
open DispatchCopy (Bytes)
open ContextLink (words)
set_option maxRecDepth 16384
set_option maxHeartbeats 450000

theorem assemble {read : Nat → Option Nat} {xs : List Nat}
    (hit : ∀ i, i < xs.length → read i = xs[i]?) :
    (List.range xs.length).mapM read = some xs := by
  let f := fun i : Nat => xs[i]?.getD 0
  have scan (is : List Nat) (ok : ∀ i ∈ is, i < xs.length) :
      is.mapM read = some (is.map f) := by
    induction is with
    | nil => rfl
    | cons i is ih =>
      have ix := ok i (.head _)
      rw [List.mapM_cons,hit i ix,ih (fun j h => ok j (.tail _ h)),List.map_cons]
      simp only [f,List.getElem?_eq_getElem ix]
      rfl
  have all : (List.range xs.length).map f = xs := by
    apply List.ext_getElem
    · simp
    · intro i _ hi
      simp [List.getElem_range,f,List.getElem?_eq_getElem hi]
  rw [scan _ (fun _ h => List.mem_range.mp h),all]

private theorem absent {read : Nat → Option Nat} {i n : Nat} (bound : i < n)
    (miss : read i = none) : (List.range n).mapM read = none := by
  suffices ∀ xs : List Nat, i ∈ xs → xs.mapM read = none from
    this _ (List.mem_range.mpr bound)
  intro xs
  induction xs with
  | nil => simp
  | cons j xs ih =>
    intro inside
    rw [List.mapM_cons]
    rcases List.mem_cons.mp inside with rfl | h
    · rw [miss]
      rfl
    · rw [ih h]
      cases read j <;> rfl

/-- The pair of borrowed projections may overlap. On any shared byte,
both must agree with the unique value in the process map. -/
def Ready (m : Process) (s : Bytes) (p : Nat) : Prop :=
  p+32 ≤ 2^64 ∧ ∀ i, i < 32 →
    ∃ c, m (p+i) = some c ∧ readable c.perm = true ∧ c.value = s (p+i)

def checked (m : Process) (cache p q : Nat) : Option Result := do
  let ws ← words m (entry cache) 35
  let lit ← readRange m (entry cache-16) 16
  if allow m false p 32 && allow m false q 32 then
    run ws lit (bytes m) p (bytes m) q 32
  else none

variable {m : Process} {cache p q : Nat} {a b : Bytes}

theorem image (h : Mapped m cache) :
    words m (entry cache) 35 = some code ∧ readRange m (entry cache-16) 16 = some literal :=
  ⟨assemble (read := fun i => fetch m (entry cache+4*i)) (xs := code) (instruction h),
   assemble (read := fun i => readR m (entry cache-16+i)) (xs := literal) (lane h)⟩

theorem ready_iff : Ready m a p ↔
    allow m false p 32 = true ∧ ∀ i, i < 32 → bytes m (p+i) = a (p+i) := by
  rw [allow_iff]
  constructor
  · rintro ⟨fit,h⟩
    refine ⟨⟨fit,?_⟩,?_⟩
    · intro i hi
      obtain ⟨c,hit,read,_⟩ := h i hi
      exact ⟨c,hit,read⟩
    · intro i hi
      obtain ⟨_,hit,_,val⟩ := h i hi
      exact (bytes_at hit).trans val
  · rintro ⟨⟨fit,h⟩,same⟩
    refine ⟨fit,?_⟩
    intro i hi
    obtain ⟨c,hit,read⟩ := h i hi
    exact ⟨c,hit,read,(bytes_at hit).symm.trans (same i hi)⟩

theorem projected {r : Result} (left : Ready m a p) (right : Ready m b q)
    (ok : Correct (bytes m) p (bytes m) q r) : Correct a p b q r := by
  have l := (ready_iff.mp left).2
  have t := (ready_iff.mp right).2
  rcases ok with ⟨out,h⟩ | ⟨i,hi,ne,early,out⟩
  · exact .inl ⟨out,fun j hj => (l j hj).symm.trans ((h j hj).trans (t j hj))⟩
  · rw [l i hi,t i hi] at ne out
    refine .inr ⟨i,hi,ne,?_,out⟩
    intro j hj
    have lt := Nat.lt_trans hj hi
    exact (l j lt).symm.trans ((early j hj).trans (t j lt))

/-- The concrete X0, its caller-visible W0 and the first differing
index are all derived from the same execution. -/
theorem receipt (h : Mapped m cache) (left : Ready m a p) (right : Ready m b q) :
    ∃ r, checked m cache p q = some r ∧
      UInt32.ofNat r.x0 = DispatchMemcmp.compare a p b q 32 ∧ Correct a p b q r := by
  obtain ⟨body,lit⟩ := image h
  obtain ⟨r,step,correct⟩ := DispatchMemcmp.executed (bytes m) p (bytes m) q left.1 right.1
  obtain ⟨t,cmp,other⟩ := DispatchMemcmp.presented a p b q
  have valid := projected left right correct
  refine ⟨r,?_,(DispatchMemcmp.unique other valid) ▸ cmp,valid⟩
  simp only [checked,body,lit,Option.bind_eq_bind,Option.bind_some,(ready_iff.mp left).1,
    (ready_iff.mp right).1,Bool.and_self,↓reduceIte,step]

theorem unavailable (missing :
    (∃ i, i < 35 ∧ fetch m (entry cache+4*i) = none) ∨
    (∃ i, i < 16 ∧ readR m (entry cache-16+i) = none) ∨
    allow m false p 32 = false ∨ allow m false q 32 = false) :
    checked m cache p q = none := by
  rcases missing with ⟨i,hi,miss⟩ | ⟨i,hi,miss⟩ | l | r
  · have no : words m (entry cache) 35 = none :=
      absent (read := fun j => fetch m (entry cache+4*j)) hi miss
    rw [checked,no]
    rfl
  · have no : readRange m (entry cache-16) 16 = none :=
      absent (read := fun j => readR m (entry cache-16+j)) hi miss
    rw [checked,no]
    cases words m (entry cache) 35 <;> rfl
  · simp [checked,l]
  · simp [checked,r]

theorem denied_iff (h : Mapped m cache) :
    checked m cache p q = none ↔ allow m false p 32 = false ∨ allow m false q 32 = false := by
  constructor
  · intro no
    cases l : allow m false p 32 with
    | false => exact .inl rfl
    | true =>
      cases r : allow m false q 32 with
      | false => exact .inr rfl
      | true =>
        obtain ⟨_,hit,_⟩ := receipt h
          (ready_iff.mpr ⟨l,fun _ _ => rfl⟩) (ready_iff.mpr ⟨r,fun _ _ => rfl⟩)
        rw [no] at hit
        contradiction
  · exact fun bad => unavailable (.inr (.inr bad))

#print axioms assemble
#print axioms image
#print axioms ready_iff
#print axioms projected
#print axioms receipt
#print axioms unavailable
#print axioms denied_iff
end Fastpq.Security.DispatchMemcmpProcess
