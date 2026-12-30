import Fastpq.Security.PrivacyOrbits

/-! The 39/|K| joined-leaf bound in Appendix C.4, in integer event counts.
The winning predicate may depend on the batching scalar, with one fixed
conditional row fiber for all batching scalars. -/

-- Rust: crates/fastpq_prover/src/backend/deep_composition.rs::fn for_challenge(&self, lambda:
-- Rust: crates/fastpq_prover/src/backend/deep_composition.rs::fn base_value_at(&self, point:
-- Rust: crates/fastpq_prover/src/backend/deep_polynomial.rs::fn compose(&self, lambda:

namespace Fastpq.Security
open Lean.Grind Fastpq.OpeningPrivacy Fastpq.QuerySampler
variable {B K A : Type} [Field B] [Field K]
noncomputable section
open scoped Classical

omit [Field K] in
private theorem splitWins (xs : List K) (unique : xs.Nodup) (f : K → Nat) (test : K → Prop) :
    ∃ left right : List K, left.Nodup ∧ right.Nodup ∧
      (∀ x ∈ left, x ∈ xs ∧ test x) ∧ (∀ x ∈ right, x ∈ xs ∧ ¬ test x) ∧
      (xs.map f).sum = (left.map f).sum + (right.map f).sum := by
  induction xs with
  | nil => exact ⟨[],[],by simp⟩
  | cons x xs ih =>
    obtain ⟨fresh, unique⟩ := List.nodup_cons.mp unique
    obtain ⟨l,r,hl,hr,pl,pr,eq⟩ := ih unique
    by_cases h : test x
    · refine ⟨x :: l, r, List.nodup_cons.mpr ⟨fun e => fresh (pl x e).1, hl⟩, hr, ?_, ?_, ?_⟩
      · intro y hy
        rcases List.mem_cons.mp hy with rfl | hy
        · exact ⟨.head _,h⟩
        · exact ⟨.tail _ (pl _ hy).1,(pl _ hy).2⟩
      · exact fun y hy => ⟨.tail _ (pr _ hy).1,(pr _ hy).2⟩
      · simp only [List.map_cons, List.sum_cons, eq, Nat.add_assoc]
    · refine ⟨l, x :: r, hl, List.nodup_cons.mpr ⟨fun e => fresh (pr x e).1,hr⟩, ?_, ?_, ?_⟩
      · exact fun y hy => ⟨.tail _ (pl _ hy).1,(pl _ hy).2⟩
      · intro y hy
        rcases List.mem_cons.mp hy with rfl | hy
        · exact ⟨.head _,h⟩
        · exact ⟨.tail _ (pr _ hy).1,(pr _ hy).2⟩
      · simp only [List.map_cons, List.sum_cons, eq]; omega

omit [Field K] in
private theorem bucket (xs : List K) (f : K → Nat) {a n b : Nat} (pos : 0 < a)
    (size : xs.length ≤ b*a) (rate : ∀ x ∈ xs, a*f x ≤ n) : (xs.map f).sum ≤ b*n := by
  have aux (ys : List K) (h : ∀ x ∈ ys, a*f x ≤ n) : a*(ys.map f).sum ≤ ys.length*n := by
    induction ys with
    | nil => simp
    | cons x ys ih =>
      rw [List.map_cons, List.sum_cons, Nat.mul_add, List.length_cons, Nat.succ_mul, Nat.add_comm]
      exact Nat.add_le_add (ih (fun y hy => h _ (.tail _ hy))) (h x (.head _))
  apply Nat.le_of_mul_le_mul_left _ pos
  rw [← Nat.mul_assoc, Nat.mul_comm a b]
  exact Nat.le_trans (aux _ rate) (Nat.mul_le_mul_right _ size)

/-- A degree-two point gives coordinates for every element fixed by Frobenius
squared. Interpolate its two conjugate values in the basis 1,x. -/
theorem quadraticScalars (m : Map B K) (σ : Map K K) (sizes : FieldSizes B K)
    (fixed : ∀ x, σ.apply x = x ↔ ∃ b, m.apply b = x)
    (xs : List K) (unique : xs.Nodup)
    (degree : ∀ x ∈ xs, σ.apply (x*x) ≠ x*x ∧ σ.apply (σ.apply (x*x)) = x*x) :
    xs.length ≤ 2 * modulus^2 := by
  cases xs with
  | nil => simp
  | cons a xs =>
    let t := a*a
    have dim := degree a (.head _)
    let image := fun u : B × B => m.apply u.1 + m.apply u.2 * t
    let ys := (pairs sizes.base sizes.base).map image
    have width : ys.length = modulus^2 := by
      simp only [ys, List.length_map, pairCount, sizes.baseCount, Nat.pow_two]
    rw [← width]
    apply squarePreimages _ _ unique
    intro x hx
    have hx2 := (degree x hx).2
    let slope := (σ.apply (x*x)-x*x)/(σ.apply t-t)
    have nz : σ.apply t - t ≠ 0 := fun h => dim.1 (AddCommGroup.sub_eq_zero_iff.mp h)
    have ht : σ.apply (σ.apply t) = t := dim.2
    have line : slope * (σ.apply t-t) = σ.apply (x*x)-x*x := by
      unfold slope
      rw [Field.div_eq_mul_inv]
      have inv := Field.mul_inv_cancel nz
      grind only
    have invariant : σ.apply slope = slope := by
      have step := congrArg σ.apply line
      rw [σ.mul, mapSub, mapSub, ht, hx2] at step
      have zero : (σ.apply slope - slope) * (σ.apply t - t) = 0 := by grind only
      exact AddCommGroup.sub_eq_zero_iff.mp ((Field.of_mul_eq_zero zero).resolve_right nz)
    have const : σ.apply (x*x-slope*t) = x*x-slope*t := by
      rw [mapSub, σ.mul slope, invariant]
      grind only
    obtain ⟨b,hb⟩ := (fixed _).mp invariant
    obtain ⟨c,hc⟩ := (fixed _).mp const
    refine List.mem_map.mpr ⟨(c,b), inPairs.mpr ⟨sizes.allBase _,sizes.allBase _⟩,?_⟩
    simp only [image,hb,hc]
    grind only

/-- Summing over all extension scalars, including zero, costs at most 39
copies of the conditional coin population. Divide by |K| times that population
to obtain the average guessing probability. -/
theorem joinedGuess {m : Map B K} {c : RowCheck m} (sizes : FieldSizes B K)
    (f : Fiber m c A) (σ : Map K K)
    (fixed : ∀ x, σ.apply x = x ↔ ∃ b, m.apply b = x)
    (period : ∀ x, σ.apply (σ.apply (σ.apply (σ.apply x))) = x)
    (xs : List K) (unique : xs.Nodup) (x : K) (win : K → A → Bool)
    (guess : ∀ t, t ≠ 0 → 1 + t*(x*x) ≠ 0 → ∀ a ∈ f.coins, ∀ b ∈ f.coins,
      win t a → win t b → padEval m (f.row a) (t*t) = padEval m (f.row b) (t*t)) :
    (xs.map (fun t => f.coins.countP (win t))).sum ≤ 39 * f.coins.length := by
  let score := fun t => f.coins.countP (win t)
  obtain ⟨zeros,l1,uz,u1,pz,p1,s0⟩ := splitWins xs unique score
    (fun t => t = 0 ∨ 1 + t*(x*x) = 0)
  obtain ⟨bad,l2,ub,u2,pb,p2,s1⟩ := splitWins l1 u1 score (fun t => BadPoint m c (t*t))
  obtain ⟨base,l3,ua,u3,pa,p3,s2⟩ := splitWins l2 u2 score (fun t => σ.apply (t*t) = t*t)
  obtain ⟨quad,full,uq,uf,pq,pf,s3⟩ := splitWins l3 u3 score
    (fun t => σ.apply (σ.apply (t*t)) = t*t)
  have zeroCount : zeros.length ≤ 2 := by
    apply countInjection (ys := [0, -(x*x)⁻¹]) uz id (fun _ _ _ _ e => e)
    intro t ht
    rcases (pz t ht).2 with e | e
    · exact List.mem_cons.mpr (.inl e)
    · have nz : x*x ≠ 0 := by
        intro h
        rw [h, Semiring.mul_zero, Semiring.add_zero] at e
        exact Field.zero_ne_one e.symm
      have inv := Field.mul_inv_cancel nz
      have eq : t = -(x*x)⁻¹ := by grind only
      exact List.mem_cons.mpr (.inr (List.mem_singleton.mpr eq))
  have badCount := badScalarCount m σ sizes fixed period c bad ub (fun t h => (pb t h).2)
  have baseCount : base.length ≤ 2 * modulus^1 := by
    have count : (sizes.base.map m.apply).length = modulus^1 := by simp [sizes.baseCount]
    rw [← count]
    apply squarePreimages _ _ ua
    intro t ht
    obtain ⟨b,hb⟩ := (fixed _).mp (pa t ht).2
    exact List.mem_map.mpr ⟨b,sizes.allBase _,hb⟩
  have quadCount := quadraticScalars m σ sizes fixed quad uq
    (fun t ht => ⟨(p3 t (pq t ht).1).2,(pq t ht).2⟩)
  have fullCount : full.length ≤ 1 * modulus^4 := by
    rw [Nat.one_mul, ← sizes.baseCount, ← sizes.quartic]
    exact countInjection uf id (fun _ _ _ _ e => e) (fun _ _ => sizes.allExtension _)
  have rate (t : K) (ht : t ∈ l2) :
      modulus^(orbitList σ (t*t)).length * score t ≤ f.coins.length := by
    have factors := (p1 t (p2 t ht).1).2
    let block := frobeniusBlock σ period (t*t)
    exact evalGuess sizes f σ fixed _ (p2 t ht).2 _ block.unique
      (Nat.le_trans block.bound (by decide)) (orbitConjugates σ (t*t)) _
      (guess t (fun e => factors (.inl e)) (fun e => factors (.inr e)))
  have rz := bucket zeros score (by decide : 0 < 1)
    (b := 2) (n := f.coins.length) zeroCount
    (fun _ _ => by rw [Nat.one_mul]; exact List.countP_le_length)
  have rb := bucket bad score (by decide : 0 < 1)
    (b := 32) (n := f.coins.length) badCount
    (fun _ _ => by rw [Nat.one_mul]; exact List.countP_le_length)
  have ra := bucket base score (by decide) baseCount (n := f.coins.length) (by
    intro t ht
    simpa only [orbitList, if_pos (pa t ht).2, List.length_cons, List.length_nil] using
      rate t (pa t ht).1)
  have rq := bucket quad score (by decide) quadCount (n := f.coins.length) (by
    intro t ht
    have h := p3 t (pq t ht).1
    simpa only [orbitList, if_neg h.2, if_pos (pq t ht).2, List.length_cons, List.length_nil]
      using rate t h.1)
  have rf := bucket full score (by decide) fullCount (n := f.coins.length) (by
    intro t ht
    have h := p3 t (pf t ht).1
    simpa only [orbitList, if_neg h.2, if_neg (pf t ht).2, List.length_cons, List.length_nil]
      using rate t h.1)
  change (xs.map score).sum ≤ _
  omega


open Fastpq.CompositionEvaluation Fastpq.FixedView
open Sumeragi.Availability.Interpolation (evaluate)

private theorem weightedRow (m : Map B K) (t : K) (row : PrivateRow B) :
    weighted t (fun i => m.apply (row i)) = padEval m row (t*t) := by
  have series (p : List K) :
      p.foldr (fun a rest => a + (t*t)*rest) 0 = evaluate p (t*t) := by
    induction p with
    | nil => rfl
    | cons a p ih => rw [List.foldr_cons, ih, evaluate]
  rw [weighted, padEval, List.map_ofFn]
  exact series _

private theorem isolateRow (t shift denom u v i q : K)
    (nz : t ≠ 0) (nonzero : shift ≠ 0) (inv : denom ≠ 0)
    (eq : t * (((u-i)*shift + q) * denom) = t * (((v-i)*shift + q) * denom)) :
    u = v := by
  have zero : t * (((u-v)*shift)*denom) = 0 := by grind only
  have d := (Field.of_mul_eq_zero zero).resolve_left nz
  have s := (Field.of_mul_eq_zero d).resolve_right inv
  exact AddCommGroup.sub_eq_zero_iff.mp ((Field.of_mul_eq_zero s).resolve_right nonzero)

/-- The disclosed composition and equality of a proposed whole joined triple
force equality of weighted rows. This does not condition on either hidden chunk. -/
theorem joinedDeterminesRow (m : Map B K) (z zNext t x : K)
    (first : x ≠ z) (second : x ≠ zNext) (nz : t ≠ 0) (factor : 1+t*(x*x) ≠ 0)
    (a b : PrivateRow B) (q : K × K) (ood : OodAnswers K)
    (same : CompositionView.batched z zNext t x (fun j => m.apply (a j)) q ood =
      CompositionView.batched z zNext t x (fun j => m.apply (b j)) q ood) :
    padEval m a (t*t) = padEval m b (t*t) := by
  have inv : ((x-z)*(x-zNext))⁻¹ ≠ 0 := by
    intro zero
    have h := (query_denominators z zNext x first second).1
    rw [zero, Semiring.mul_zero] at h
    exact Field.zero_ne_one h
  simp only [CompositionView.batched, optimized_formula, weightedRow] at same
  exact isolateRow _ _ _ _ _ _ _ nz factor inv same

/-- The exact joined-leaf statement. A proposed triple can be an arbitrary
function of the challenge. The full polynomial and OOD claims belong to the
fixed retained data. Every successful guess must satisfy the DEEP identity
with that proposed triple. Count every challenge of the extension once. -/
theorem joinedLeafBound {m : Map B K} {c : RowCheck m} (sizes : FieldSizes B K)
    (f : Fiber m c A) (σ : Map K K)
    (fixed : ∀ x, σ.apply x = x ↔ ∃ b, m.apply b = x)
    (period : ∀ x, σ.apply (σ.apply (σ.apply (σ.apply x))) = x)
    (unique : sizes.extension.Nodup) (x z zNext : K) (first : x ≠ z) (second : x ≠ zNext)
    (ood : OodAnswers K) (composition : CompositionPad K) (guess : K → (K × K) × K)
    (win : K → A → Bool)
    (consistent : ∀ t a, a ∈ f.coins → win t a →
      (guess t).2 + CompositionView.batched z zNext t x (fun j => m.apply (f.row a j))
        (guess t).1 ood = padEval identityMap composition x) :
    (sizes.extension.map (fun t => f.coins.countP (win t))).sum ≤ 39 * f.coins.length := by
  apply joinedGuess sizes f σ fixed period _ unique x
  intro t nz factor a ha b hb wa wb
  apply joinedDeterminesRow m z zNext t x first second nz factor _ _ (guess t).1 ood
  have eq := (consistent t a ha wa).trans (consistent t b hb wb).symm
  have cancel (a b c : K) (h : a + b = a + c) : b = c := by grind only
  exact cancel _ _ _ eq

end
end Fastpq.Security
