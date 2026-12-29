import FastpqFundedOrder

/-! Sort keys for the two passes in funded_preparation.rs. Each effect
contributes two consecutive rows, so breaking ties by original position
is equivalent to breaking ties by ordinal and leg. The first pass uses
constant rank. The second uses the row's operation rank. The executable
reference produces a sorted permutation, and the consumer proofs apply
to all permutations satisfying the key-order contract.
TODO: refine the compiled sort_unstable_by calls to that contract. -/
namespace Fastpq.Security.FundedSort
open NoritoProof (Bytes)
set_option maxHeartbeats 1400000
set_option maxRecDepth 8192

abbrev Row := Nat × Bytes
def rows (ks : List Bytes) : List Row := ks.zipIdx.map Prod.swap

def cmp (rank : Nat → Nat) (x y : Row) : Bool :=
  decide (x.2 ≤ y.2 ∧ (x.2 = y.2 → rank x.1 ≤ rank y.1 ∧
    (rank x.1 = rank y.1 → x.1 ≤ y.1)))

def arrange (ks : List Bytes) (rank : Nat → Nat) := (rows ks).mergeSort (cmp rank)

structure Sorted (ks : List Bytes) (out : List Row) : Prop where
  perm : out.Perm (rows ks)
  keys : (out.map Prod.snd).Pairwise (· ≤ ·)

variable {ks : List Bytes} {out : List Row} {i j : Nat} {k : Bytes}

theorem position (i j : Nat) : i ≤ j ↔
    i / 2 < j / 2 ∨ (i / 2 = j / 2 ∧ i % 2 ≤ j % 2) := by omega

theorem trans (rank : Nat → Nat) (x y z : Row)
    (first : cmp rank x y) (second : cmp rank y z) : cmp rank x z := by
  simp only [cmp,decide_eq_true_eq] at *
  refine ⟨Std.le_trans first.1 second.1,fun eq => ?_⟩
  have same : x.2 = y.2 := Std.le_antisymm first.1 (eq.symm ▸ second.1)
  obtain ⟨a,b⟩ := first.2 same
  obtain ⟨c,d⟩ := second.2 (same.symm.trans eq)
  omega

theorem total (rank : Nat → Nat) (x y : Row) : cmp rank x y || cmp rank y x := by
  simp only [Bool.or_eq_true,cmp,decide_eq_true_eq]
  by_cases eq : x.2 = y.2
  · rw [eq]
    have h := Std.le_refl y.2
    simp only [h,true_implies,true_and]
    omega
  · simpa [eq,Ne.symm eq] using (Std.le_total (a := x.2) (b := y.2))

theorem sorted (ks : List Bytes) (rank : Nat → Nat) : Sorted ks (arrange ks rank) := by
  refine ⟨List.mergeSort_perm _ _,List.pairwise_map.mpr ?_⟩
  have result := List.pairwise_mergeSort (le := cmp rank) (trans rank) (total rank) (rows ks)
  exact result.imp fun h => (of_decide_eq_true h).1

theorem keys (h : Sorted ks out) : (out.map Prod.snd).Perm ks := by
  have p := h.perm.map Prod.snd
  simpa [rows,List.map_map,Function.comp_def,Prod.swap,List.zipIdx_map_fst] using p

theorem indices (h : Sorted ks out) : (out.map Prod.fst).Nodup := by
  apply (h.perm.map Prod.fst).nodup_iff.mpr
  have eq : (rows ks).map Prod.fst = List.range' 0 ks.length := by
    rw [rows,List.map_map]
    exact List.zipIdx_map_snd 0 ks
  rw [eq]
  exact List.nodup_range'

theorem lookup (h : Sorted ks out) : (i,k) ∈ out ↔ ks[i]? = some k := by
  rw [h.perm.mem_iff,rows,List.mem_map]
  constructor
  · rintro ⟨⟨x,n⟩,mem,eq⟩
    change (n,x) = (i,k) at eq
    cases eq
    exact List.mem_zipIdx_iff_getElem?.mp mem
  · exact fun hit => ⟨(k,i),List.mem_zipIdx_iff_getElem?.mpr hit,rfl⟩

end Fastpq.Security.FundedSort
