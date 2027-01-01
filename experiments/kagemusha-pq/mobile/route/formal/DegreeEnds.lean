import Compose
import LayoutTest

/-!
Degree reduction for the actual masked product residual in Compose.
The coefficient constraints come from the layout on the same input.
The count concerns distinct nonzero sites for one fixed polynomial.
No site distribution, authentication or implementation refinement is assumed.
-/
namespace Gap.LayoutTest.Test
open Lean.Grind
variable {F E K : Type} [Field F] [Field E] [Field K]

private theorem at_word (f : Nat → K) (j n : Nat) (hj : j < n) :
    coeff (words f n) j = f j := by
  induction n with
  | zero => omega
  | succ n ih =>
    rw [words,coeff]
    by_cases h : n = j
    · subst j
      rw [if_pos rfl,coeff_absent (below_words f n)]
      grind
    · rw [if_neg h,ih (by omega)]
      grind

private theorem translated (q : Polynomial K) (k j : Nat) :
    coeff (shift k q) (k+j) = coeff q j := by
  induction q with
  | nil => rfl
  | cons a q ih =>
    simp only [shift,List.map_cons,coeff,Nat.add_left_cancel_iff] at *
    rw [ih]

variable (p : Test F E K)

private theorem large : 4 < p.a.n := by rw [p.a.length]; decide

/-- Exact values before applying the two layout equalities. -/
theorem end_values :
    coeff p.a.residual 0 = p.a.first.L 0 - p.firstU ∧
    coeff p.a.residual (2*p.a.n) = -p.lastV := by
  have n := p.large
  have pos : 0 < p.a.n := by omega
  have body0 : coeff p.a.body 0 = 0 := by
    rw [Late.Input.body,Direct.body,shift_product]
    exact coeff_shift (by decide)
  have bodyEnd : coeff p.a.body (2*p.a.n) = 0 :=
    coeff_absent (Direct.body_degree _ _ _)
  have lo0 : coeff (p.a.vector p.a.U) 0 = p.firstU := at_word _ _ _ pos
  have hiEnd : coeff (p.a.vector p.a.V) (p.a.n-1) = p.lastV :=
    at_word _ _ _ (by omega)
  have le : coeff (words p.a.first.L 4) (2*p.a.n) = 0 :=
    coeff_absent (below_mono (below_words _ 4) (by omega))
  have re : coeff (shift (p.a.n+1) (words p.a.first.R 4)) (2*p.a.n) = 0 :=
    coeff_absent (below_shift (below_words _ 4) (by omega))
  have ue : coeff (p.a.vector p.a.U) (2*p.a.n) = 0 :=
    coeff_absent (below_mono (p.a.vector_bound _) (by omega))
  have ve : coeff (shift (p.a.n+1) (p.a.vector p.a.V)) (2*p.a.n) = p.lastV := by
    rw [show 2*p.a.n = p.a.n+1+(p.a.n-1) by omega,translated,hiEnd]
  change coeff (p.a.body ++ words p.a.first.L 4 ++ shift (p.a.n+1) (words p.a.first.R 4) ++
    neg (assemble (p.a.vector p.a.U) (p.a.vector p.a.V) p.a.n p.a.pivotValue)) 0 = _ ∧
    coeff (p.a.body ++ words p.a.first.L 4 ++ shift (p.a.n+1) (words p.a.first.R 4) ++
    neg (assemble (p.a.vector p.a.U) (p.a.vector p.a.V) p.a.n p.a.pivotValue)) (2*p.a.n) = _
  simp only [assemble,coeff_append,coeff_neg,body0,bodyEnd,lo0,le,re,ue,ve,
    at_word p.a.first.L 0 4 (by decide),coeff_shift (show 0 < p.a.n+1 by omega),coeff,
    if_neg (show p.a.n ≠ 0 by omega),if_neg (show p.a.n ≠ 2*p.a.n by omega)]
  grind

/-- Correct layout makes U₀ equal to L₀ and V at n−1 zero. -/
theorem ends (ok : p.good) :
    coeff p.a.residual 0 = 0 ∧ coeff p.a.residual (2*p.a.n) = 0 := by
  obtain ⟨_,u,v⟩ := ok
  rw [p.pad] at u
  rw [p.end_values.1,p.end_values.2,u,v]
  grind

/-- Polynomial lists can retain zero terms at the leading exponent.
Trim the entire cancelled degree before using the support bound. -/
def trimmed : Polynomial K := low p.a.residual (2*p.a.n)

private theorem trim_coeff (q : Polynomial K) (n j : Nat) (lt : j < n) :
    coeff (low q n) j = coeff q j := by
  induction q with
  | nil => rfl
  | cons a q ih =>
    by_cases e : a.1 < n
    · simp [low,coeff,e] at ih ⊢
      rw [ih]
    · have ne : a.1 ≠ j := by omega
      simp [low,coeff,e,ne] at ih ⊢
      grind

theorem trimmed_coeff (ok : p.good) (j : Nat) :
    coeff p.trimmed j = coeff p.a.residual j := by
  rcases Nat.lt_trichotomy j (2*p.a.n) with lt|eq|gt
  · exact trim_coeff _ _ _ lt
  · subst j
    rw [p.ends ok |>.2]
    exact coeff_absent (below_low _ _)
  · exact (coeff_absent (below_mono (below_low _ _) (Nat.le_of_lt gt))).trans
      (coeff_absent (below_mono p.a.degree gt)).symm

theorem trimmed_eval (ok : p.good) (z : K) : ev p.trimmed z = ev p.a.residual z := by
  have tail : high p.a.residual (2*p.a.n) = [] := by
    have e : p.a.residual.filter (fun t => decide (2*p.a.n < t.1)) = [] := by
      apply List.filter_eq_nil_iff.mpr
      intro t ht
      have ht' := p.a.degree t ht
      rw [decide_eq_true_eq]
      omega
    rw [high,e,List.map_nil]
  have h := split_eval p.a.residual (2*p.a.n) z
  rw [(p.ends ok).2,tail,ev] at h
  unfold trimmed
  grind

/-- Quotient by T after dropping the cancelled leading term. -/
def quotient : Polynomial K := divided p.trimmed 0

theorem quotient_degree : below p.quotient ((2*p.a.n-2)+1) := by
  have n := p.large
  apply below_divided
  exact below_mono (below_low _ _) (by omega)

/-- This equality also holds at zero. -/
theorem factor (ok : p.good) (z : K) : ev p.a.residual z = z * ev p.quotient z := by
  have e := divided_coeff p.trimmed 0 0
  rw [p.trimmed_coeff ok,(p.ends ok).1,if_pos rfl] at e
  have f := divided_ev p.trimmed 0 z
  rw [← p.trimmed_eval ok]
  unfold quotient
  grind

theorem quotient_coeff (ok : p.good) (j : Nat) :
    coeff p.quotient j = coeff p.a.residual (j+1) := by
  have e := divided_coeff p.trimmed 0 (j+1)
  rw [p.trimmed_coeff ok,if_neg (Nat.succ_ne_zero j),Nat.add_sub_cancel] at e
  unfold quotient
  grind

theorem quotient_nonzero (ok : p.good) (bad : ¬p.a.full) :
    ∃ j, coeff p.quotient j ≠ 0 := by
  obtain ⟨j,hj⟩ := p.a.nonzero bad
  cases j with
  | zero => exact False.elim (hj (p.ends ok).1)
  | succ i => exact ⟨i,by rw [p.quotient_coeff ok]; exact hj⟩

private theorem quotient_root (ok : p.good) (z : K) (nz : z ≠ 0)
    (hz : ev p.a.residual z = 0) : ev p.quotient z = 0 :=
  cancel_product nz ((p.factor ok z).symm.trans hz)

/-- Distinct nonzero sites at which the fixed residual vanishes. -/
theorem nonzero_sites (ok : p.good) (bad : ¬p.a.full) (xs : List K) (nd : xs.Nodup)
    (roots : ∀ z ∈ xs, z ≠ 0 ∧ ev p.a.residual z = 0) :
    xs.length ≤ 2*p.a.n-2 := by
  obtain ⟨j,hj⟩ := p.quotient_nonzero ok bad
  exact roots_bound p.quotient_degree hj nd
    (fun z hz => p.quotient_root ok z (roots z hz).1 (roots z hz).2)

/-- Any determining set here would have to consist of distinct nonzero
sites. A single three-site packet does not provide such a set. -/
theorem determine (ok : p.good) (xs : List K) (nd : xs.Nodup)
    (size : 2*p.a.n-2 < xs.length)
    (roots : ∀ z ∈ xs, z ≠ 0 ∧ ev p.a.residual z = 0) : p.a.full := by
  apply Classical.byContradiction
  intro bad
  exact Nat.not_le_of_lt size (p.nonzero_sites ok bad xs nd roots)

/-- Freeze precisely the inputs of Compose. The two sites and the
third tower site must be nonzero. The exceptional polynomial is the
same for every packet with those frozen inputs. -/
theorem site_alternatives (ok : p.good) (space : Scalar.Quartic K) (bad : ¬p.a.full) :
    ∃ zs : List K, zs.Nodup ∧ zs.length ≤ 2*p.a.n-2 ∧
      ∀ b : Late.Input F E K, p.a.Same b →
        PackedImage.sites b.first.p.e b.first.p.data (fun z => z ≠ 0) →
        PackedImage.sites b.first.p.e b.first.p.data (fun z => z ∈ zs) ∨
        (∃ rs : List K, rs.Nodup ∧ rs.length ≤ 6 ∧ b.thin rs) := by
  let zs := space.successes (fun z => z ≠ 0 ∧ ev p.a.residual z = 0)
  have nd : zs.Nodup := List.Pairwise.filter _ space.distinct
  have mem (z : K) : z ∈ zs ↔ z ≠ 0 ∧ ev p.a.residual z = 0 := space.success_iff _ z
  refine ⟨zs,nd,p.nonzero_sites ok bad zs nd (fun z hz => (mem z).mp hz),?_⟩
  intro b fixed nz
  by_cases wrong : b.wrong
  · obtain ⟨rs,nodup,len,_,thin⟩ := b.bound wrong
    exact Or.inr ⟨rs,nodup,len,thin⟩
  · have transfer (z : K) (h : ev b.residual z = 0) (ne : z ≠ 0) : z ∈ zs :=
      (mem z).mpr ⟨ne,by rw [p.a.same_residual b fixed,h]⟩
    obtain ⟨u,v,t⟩ := (b.composition wrong).2
    exact Or.inl ⟨transfer _ u nz.1,transfer _ v nz.2.1,transfer _ t nz.2.2⟩

/-- Ordered pairs of distinct nonzero represented endpoints. The second
row can depend on the first endpoint, as in Compose. -/
theorem endpoint_pairs (ok : p.good) (bad : ¬p.a.full) (xs : List K) (ys : K → List K)
    (nd : xs.Nodup) (rows : ∀ u ∈ xs, ys u ≠ [] ∧ u ∉ ys u ∧ (ys u).Nodup)
    (pass : ∀ u ∈ xs, ∀ v ∈ ys u, u ≠ 0 ∧ v ≠ 0 ∧ p.a.represented u v) :
    (pairs xs ys).length ≤ (2*p.a.n-2)*(2*p.a.n-3) := by
  obtain ⟨j,hj⟩ := p.quotient_nonzero ok bad
  rw [show 2*p.a.n-3 = (2*p.a.n-2)-1 by omega]
  apply two_tests p.quotient_degree hj nd
  · intro u hu
    obtain ⟨v,hv⟩ := List.exists_mem_of_ne_nil _ (rows u hu).1
    obtain ⟨nz,_,rep⟩ := pass u hu v hv
    exact p.quotient_root ok u nz (p.a.represented_roots u v rep).1
  · intro u hu
    refine ⟨(rows u hu).2.1,(rows u hu).2.2,?_⟩
    intro v hv
    obtain ⟨_,nz,rep⟩ := pass u hu v hv
    exact p.quotient_root ok v nz (p.a.represented_roots u v rep).2

end Gap.LayoutTest.Test
#print axioms Gap.LayoutTest.Test.end_values
#print axioms Gap.LayoutTest.Test.ends
#print axioms Gap.LayoutTest.Test.trimmed_coeff
#print axioms Gap.LayoutTest.Test.trimmed_eval
#print axioms Gap.LayoutTest.Test.quotient_degree
#print axioms Gap.LayoutTest.Test.factor
#print axioms Gap.LayoutTest.Test.quotient_coeff
#print axioms Gap.LayoutTest.Test.quotient_nonzero
#print axioms Gap.LayoutTest.Test.nonzero_sites
#print axioms Gap.LayoutTest.Test.determine
#print axioms Gap.LayoutTest.Test.site_alternatives
#print axioms Gap.LayoutTest.Test.endpoint_pairs
