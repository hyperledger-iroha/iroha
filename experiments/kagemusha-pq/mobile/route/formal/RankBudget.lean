import Roots

/-!
Conditional count for the combined mask L(T) + T^(n+1) R(T).
Fix the two allowed quadratic endpoints before the quartic draw. The
endpoint cubic map is bijective over the base field. Thus a nonzero
kernel pair has R nonzero. After normalizing R to be monic, its lower
coefficients determine one L, independent of the quartic point.

The formal interface assumes this normalized cover of rank rejections.
It counts the monic choices, proves that each resulting polynomial is
nonzero of degree at most n+4, and counts the union of its roots.
The final inequalities are finite counts. Interpreting them as rates
requires a uniform draw over the indicated population. They give no
Fiat–Shamir bound or authentication of the fixed polynomials.
-/
namespace Gap.RankBudget
open Lean.Grind

/-- All possible lists of at most d free coefficients of a monic polynomial. -/
def choices {A : Type} (base : List A) : Nat → List (List A)
  | 0 => [[]]
  | d+1 => [] :: (choices base d).flatMap fun xs => base.map fun x => x :: xs

theorem choice_count {A : Type} (base : List A) :
    (choices base 3).length = base.length^3 + base.length^2 + base.length + 1 := by
  simp only [choices, List.length_cons, List.length_nil, List.length_flatMap,
    List.length_map, List.map_const', List.sum_replicate_nat]
  grind

private theorem size {A : Type} {base xs : List A} {d : Nat}
    (h : xs ∈ choices base d) : xs.length ≤ d := by
  induction d generalizing xs with
  | zero => simp [choices] at h; simp [h]
  | succ d ih =>
    rcases List.mem_cons.mp h with rfl | ht
    · simp
    obtain ⟨ys,hy,hh⟩ := List.mem_flatMap.mp ht
    obtain ⟨a,_,rfl⟩ := List.mem_map.mp hh
    exact Nat.succ_le_succ (ih hy)

private theorem split_length {A : Type} (xs : List A) (f : A → Bool) :
    (xs.filter f).length + (xs.filter fun x => !f x).length = xs.length := by
  induction xs with
  | nil => rfl
  | cons x xs ih => cases h : f x <;> simp [h] <;> omega

variable {K : Type} [Field K]

/-- Overlap between root sets is allowed. -/
private theorem union_count {A : Type} (H : A → Polynomial K)
    {labels : List A} {zs : List K} {d : Nat}
    (bounds : ∀ a ∈ labels, below (H a) (d+1) ∧ ∃ i, coeff (H a) i ≠ 0)
    (nd : zs.Nodup) (cover : ∀ z ∈ zs, ∃ a ∈ labels, ev (H a) z = 0) :
    zs.length ≤ labels.length * d := by
  classical
  induction labels generalizing zs with
  | nil =>
    cases zs with
    | nil => simp
    | cons z zs => simpa using cover z (by simp)
  | cons a labels ih =>
    let f := fun z => decide (ev (H a) z = 0)
    obtain ⟨bd,j,nz⟩ := bounds a (by simp)
    have first : (zs.filter f).length ≤ d :=
      roots_bound bd nz (nd.sublist List.filter_sublist)
        (fun _ h => of_decide_eq_true (List.mem_filter.mp h).2)
    have rest : (zs.filter fun z => !f z).length ≤ labels.length * d := by
      apply ih (fun b hb => bounds b (List.mem_cons_of_mem _ hb)) (nd.sublist List.filter_sublist)
      intro z hz
      obtain ⟨hz,hf⟩ := List.mem_filter.mp hz
      obtain ⟨b,hb,zero⟩ := cover z hz
      rcases List.mem_cons.mp hb with rfl | mem
      · simp [f,zero] at hf
      · exact ⟨b,mem,zero⟩
    rw [List.length_cons,Nat.succ_mul,←split_length zs f]
    omega

def monic (xs : List K) : Polynomial K :=
  (xs.length,1) :: words (fun i => xs[i]?.getD 0) xs.length

def combined (n : Nat) (L : List K → Polynomial K) (xs : List K) :=
  L xs ++ shift (n+1) (monic xs)

theorem rank_count {n : Nat} (hn : 4 ≤ n) (base : List K) (L : List K → Polynomial K)
    (left : ∀ xs ∈ choices base 3, below (L xs) 4)
    (zs : List K) (nd : zs.Nodup)
    (cover : ∀ z ∈ zs, ∃ xs ∈ choices base 3,
      ev (L xs) z + z^(n+1) * ev (monic xs) z = 0) :
    zs.length ≤ (base.length^3 + base.length^2 + base.length + 1) * (n+4) := by
  rw [←choice_count]
  apply union_count (combined n L) _ nd
  · simpa only [combined, ev_append, ev_shift] using cover
  intro xs hx
  have hl := left xs hx
  have hd := size hx
  let lower := words (fun i => xs[i]?.getD (0 : K)) xs.length
  have lo : below (shift (n+1) lower) (n+1+xs.length) :=
    below_shift (below_words _ _) (Nat.le_refl _)
  change below (L xs ++ ((n+1+xs.length,1) :: shift (n+1) lower)) _ ∧
    ∃ j, coeff (L xs ++ ((n+1+xs.length,1) :: shift (n+1) lower)) j ≠ 0
  constructor
  · apply below_append (below_mono hl (by omega))
    intro t ht
    rcases List.mem_cons.mp ht with rfl | ht
    · dsimp; omega
    · exact below_mono lo (by omega) t ht
  · refine ⟨n+1+xs.length, ?_⟩
    rw [coeff_append,coeff_absent (below_mono hl (by omega)),coeff,if_pos rfl,coeff_absent lo]
    have h : (0 : K) ≠ 1 := Field.zero_ne_one
    grind

def p : Nat := 18446744069414584321
def n : Nat := 2^20
def beforeRank : Nat := p^4 - p^2 - (n-1)
def rankLoss : Nat := (p^3 + p^2 + p + 1) * (n+4)

/-- The three counts partition K outside E, first removing roots of G,
then rank rejections among the rest. Success counts accepted points
where one fixed nonzero residual P vanishes. -/
theorem budget {base : List K} (hbase : base.length = p) (L : List K → Polynomial K)
    (left : ∀ xs ∈ choices base 3, below (L xs) 4)
    {G P : Polynomial K} {i j : Nat}
    (gb : below G n) (gn : coeff G i ≠ 0)
    (pb : below P (2*n+1)) (pn : coeff P j ≠ 0)
    (excluded rejected success : List K) (accepted : Nat)
    (partition : excluded.length + rejected.length + accepted = p^4 - p^2)
    (ge : excluded.Nodup) (gz : ∀ z ∈ excluded, ev G z = 0)
    (rd : rejected.Nodup)
    (cover : ∀ z ∈ rejected, ∃ xs ∈ choices base 3,
      ev (L xs) z + z^(n+1) * ev (monic xs) z = 0)
    (sd : success.Nodup) (sz : ∀ z ∈ success, ev P z = 0) :
    beforeRank - rankLoss ≤ accepted ∧
    rejected.length * 2^43 < rejected.length + accepted ∧
    success.length * 2^234 < accepted := by
  have gr : excluded.length ≤ n-1 := roots_bound (d := n-1) gb gn ge gz
  have rr : rejected.length ≤ rankLoss := by
    have h := rank_count (n := n) (by decide) base L left rejected rd cover
    rw [hbase] at h
    exact h
  have sr := roots_bound pb pn sd sz
  have before : beforeRank ≤ rejected.length + accepted := by unfold beforeRank; omega
  have after : beforeRank - rankLoss ≤ accepted := by omega
  have h₁ : rankLoss * 2^43 < beforeRank := by decide
  have h₂ : 2*n * 2^234 < beforeRank - rankLoss := by decide
  exact ⟨after, Nat.lt_of_le_of_lt (Nat.mul_le_mul_right _ rr) (Nat.lt_of_lt_of_le h₁ before),
    Nat.lt_of_le_of_lt (Nat.mul_le_mul_right _ sr) (Nat.lt_of_lt_of_le h₂ after)⟩
end Gap.RankBudget

#print axioms Gap.RankBudget.choice_count
#print axioms Gap.RankBudget.rank_count
#print axioms Gap.RankBudget.budget
