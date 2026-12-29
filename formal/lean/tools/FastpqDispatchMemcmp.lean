import FastpqDispatchCompare
import FastpqDispatchMemcmpCPU

/-! Instantiate the selector's 32-byte comparison contract with the
platform return word. The abstract contract has no address bounds.
Rebasing the two views at zero gives a total mathematical operation.
For each pair of bounded physical pointers the arm64e execution returns
that same W0 and first differing index at the original addresses. -/

-- Rust: crates/iroha_crypto/src/hash.rs::impl<T> PartialEq for HashOf<T>
-- Rust: crates/iroha_core/src/state/trigger_lifecycle.rs::pub(crate) fn direct_trigger_lifecycle_origin(
namespace Fastpq.Security.DispatchMemcmp
open DispatchCopy (Bytes)
open DispatchMemcmpWords (code literal)
set_option maxHeartbeats 300000
set_option maxRecDepth 8192

def compare : DispatchCompare.Memcmp := fun m p s q n =>
  let x := run code literal (fun i => m (p+i)) 0 (fun i => s (q+i)) 0 n
  UInt32.ofNat (x.getD ⟨0,none⟩).x0

theorem presented (m : Bytes) (p : Nat) (s : Bytes) (q : Nat) :
    ∃ r, UInt32.ofNat r.x0 = compare m p s q 32 ∧ Correct m p s q r := by
  obtain ⟨r,out,h⟩ := executed (fun i => m (p+i)) 0 (fun i => s (q+i)) 0 (by decide) (by decide)
  refine ⟨r,?_,?_⟩
  · unfold compare
    rw [out]
    rfl
  · simpa only [Correct,Nat.zero_add] using h

theorem actual (m : Bytes) (p : Nat) (s : Bytes) (q : Nat)
    (left : p+32 ≤ 2^64) (right : q+32 ≤ 2^64) :
    ∃ r, run code literal m p s q 32 = some r ∧
      UInt32.ofNat r.x0 = compare m p s q 32 ∧ Correct m p s q r := by
  obtain ⟨r,out,h⟩ := executed m p s q left right
  obtain ⟨u,e,v⟩ := presented m p s q
  exact ⟨r,out,(unique v h) ▸ e,h⟩

theorem contract : DispatchCompare.Contract compare := by
  intro m p s q
  obtain ⟨r,e,h⟩ := presented m p s q
  rw [← e]
  rcases h with ⟨rfl,all⟩ | ⟨i,hi,ne,_,rfl⟩
  · exact iff_of_true rfl all
  · exact iff_of_false (fun eq => ne ((DispatchLanes.low ..).mp eq)) (fun all => ne (all i hi))

theorem signed (m : Bytes) (p : Nat) (s : Bytes) (q : Nat) :
    let out := (compare m p s q 32).toInt32.toInt
    (out = 0 ∧ ∀ i, i < 32 → m (p+i) = s (q+i)) ∨
    ∃ i, i < 32 ∧ m (p+i) ≠ s (q+i) ∧ (∀ j, j < i → m (p+j) = s (q+j)) ∧
      out = ((m (p+i)).toNat : Int) - (s (q+i)).toNat := by
  obtain ⟨r,e,h⟩ := presented m p s q
  rw [← e]
  rcases h with ⟨rfl,all⟩ | ⟨i,hi,ne,earlier,rfl⟩
  · exact .inl ⟨rfl,all⟩
  · exact .inr ⟨i,hi,ne,earlier,DispatchLanes.signed ..⟩

#print axioms presented
#print axioms actual
#print axioms contract
#print axioms signed
end Fastpq.Security.DispatchMemcmp
