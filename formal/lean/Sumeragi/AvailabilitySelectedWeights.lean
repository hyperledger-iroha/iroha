import Sumeragi.AvailabilityInterpolation

/-! The compact decoder updates systematic barycentric weights when some data
nodes are replaced by parity nodes. Products below use field subtraction, which
is XOR for RS16. The initial systematic weights are inputs to the correction. -/
namespace Sumeragi.Availability.SelectedWeights

open Lean.Grind Interpolation
variable {F : Type u} [Field F]

private theorem product_append (xs ys : List F) (x : F) :
    factors (xs ++ ys) x = factors xs x * factors ys x := by
  induction xs with
  | nil => simp [factors, Semiring.one_mul]
  | cons a xs ih => simp only [List.cons_append, factors, ih, Semiring.mul_assoc]

private theorem product_perm {xs ys : List F} (h : xs.Perm ys) (x : F) :
    factors xs x = factors ys x := by
  induction h with
  | nil => rfl
  | cons _ _ ih => simp only [factors, ih]
  | swap => simp only [factors]; grind
  | trans _ _ ih₁ ih₂ => exact ih₁.trans ih₂

private theorem product_nonzero (xs : List F) (x : F) (absent : x ∉ xs) : factors xs x ≠ 0 := by
  induction xs with
  | nil => exact Ne.symm Field.zero_ne_one
  | cons a xs ih =>
    simp only [List.mem_cons, _root_.not_or] at absent
    intro eq
    rcases Field.of_mul_eq_zero (show (x - a) * factors xs x = 0 from eq) with eq | eq
    · grind
    · exact ih absent.2 eq

variable [DecidableEq F]

/-- A retained data node uses its old systematic weight times the product of the
removed factors, divided by the product of the added factors. A selected parity
node uses the inverse of the product over all selected nodes distinct from it. -/
def corrected (kept removed added nodes : List F) (original : F → F) (x : F) : F :=
  if x ∈ kept then original x * (factors removed x * (factors added x)⁻¹)
  else (factors (nodes.filter (· != x)) x)⁻¹

private theorem split_denominator {xs kept rest : List F} {x : F}
    (order : xs.Perm (kept ++ rest)) (retained : x ∈ kept) :
    factors (xs.erase x) x = factors (kept.erase x) x * factors rest x := by
  rw [product_perm (order.erase x) x, List.erase_append_left rest retained, product_append]

/-- The retained branch reads a systematic weight from the mutable workspace. -/
def checkedRetained (removed added : List F) (seed x : F) : Option F :=
  let product := fun (points : List F) => points.foldl (fun acc node => acc * (x + node)) 1
  let divisor := product added
  if divisor = 0 then none else some (seed * (product removed * divisor⁻¹))

/-- The parity branch recomputes its denominator from the selected nodes. -/
def checkedParity (nodes : List F) (x : F) : Option F :=
  let divisor := (nodes.filter (· != x)).foldl (fun acc node => acc * (x + node)) 1
  if divisor = 0 then none else some divisor⁻¹

/-- The left-to-right Rust accumulators and checked inversions. Addition models
the native XOR of the evaluation point and each row coordinate. -/
def checkedCorrection (kept removed added nodes : List F) (original : F → F) (x : F) : Option F :=
  if x ∈ kept then checkedRetained removed added (original x) x else checkedParity nodes x

omit [DecidableEq F] in
private theorem xorFold (charTwo : (1 : F) + 1 = 0) (xs : List F) (x acc : F) :
    xs.foldl (fun product node => product * (x + node)) acc = acc * factors xs x := by
  induction xs generalizing acc with
  | nil => simp [factors, Semiring.mul_one]
  | cons a xs ih =>
    have twice : a + a = 0 := by
      calc a + a = (1+1)*a := by grind
           _ = 0 := by rw [charTwo, Semiring.zero_mul]
    have sub : x - a = x + a := by grind
    simp only [List.foldl_cons, ih, factors, sub, Semiring.mul_assoc]

private theorem divisor_nonzero {kept added nodes : List F}
    (order : nodes.Perm (kept ++ added)) (unique : nodes.Nodup) (x : F) :
    (if x ∈ kept then factors added x else factors (nodes.filter (· != x)) x) ≠ 0 := by
  by_cases retained : x ∈ kept
  · rw [if_pos retained]
    have disjoint := (List.nodup_append.mp (order.nodup unique)).2.2
    exact product_nonzero added x (fun hx => disjoint x retained x hx rfl)
  · rw [if_neg retained, ← unique.erase_eq_filter x]
    exact product_nonzero (nodes.erase x) x unique.not_mem_erase

/-- The checked branch succeeds independently of the value of the systematic
seed. Only distinctness of the selected nodes is required for a nonzero divisor. -/
theorem checkedCorrection_eq {kept removed added nodes : List F} (charTwo : (1 : F) + 1 = 0)
    (newOrder : nodes.Perm (kept ++ added)) (newUnique : nodes.Nodup) (original : F → F) (x : F) :
    checkedCorrection kept removed added nodes original x =
      some (corrected kept removed added nodes original x) := by
  have nonzero := divisor_nonzero newOrder newUnique x
  by_cases retained : x ∈ kept <;>
    simp only [retained, if_true, if_false] at nonzero <;>
    simp [checkedCorrection, checkedRetained, checkedParity, corrected, retained, xorFold charTwo,
      Semiring.one_mul, nonzero]

/-- Any order of the original and selected bases gives the inverse denominator
required by the decoder. For every selected node the divisor actually inverted by
that Rust branch is nonzero. -/
theorem corrected_spec {systematic kept removed added nodes : List F}
    (oldOrder : systematic.Perm (kept ++ removed)) (newOrder : nodes.Perm (kept ++ added))
    (oldUnique : systematic.Nodup) (newUnique : nodes.Nodup)
    (original : F → F) (seeds : ∀ x ∈ kept, original x = (factors (systematic.erase x) x)⁻¹)
    (x : F) :
    (if x ∈ kept then factors added x else factors (nodes.filter (· != x)) x) ≠ 0 ∧
    corrected kept removed added nodes original x = (factors (nodes.erase x) x)⁻¹ := by
  have denominator := product_nonzero (nodes.erase x) x newUnique.not_mem_erase
  refine ⟨divisor_nonzero newOrder newUnique x, ?_⟩
  by_cases retained : x ∈ kept
  · have addedNonzero : factors added x ≠ 0 := by
      simpa only [retained, if_true] using divisor_nonzero newOrder newUnique x
    have oldDen := product_nonzero (systematic.erase x) x oldUnique.not_mem_erase
    have oldInv := Field.mul_inv_cancel oldDen
    have newInv := Field.mul_inv_cancel denominator
    have addedInv := Field.mul_inv_cancel addedNonzero
    have oldSplit := split_denominator oldOrder retained
    have newSplit := split_denominator newOrder retained
    simp only [retained, if_true, corrected, seeds x retained]
    grind
  · simp only [corrected, retained, if_false, ← newUnique.erase_eq_filter x]

/-- Once the seed weights and selected points are fixed, the corrected weights
recover any missing value from a degree-bounded polynomial and consistent samples. -/
theorem correctedRecovers {systematic kept removed added nodes : List F}
    (oldOrder : systematic.Perm (kept ++ removed)) (newOrder : nodes.Perm (kept ++ added))
    (oldUnique : systematic.Nodup) (newUnique : nodes.Nodup)
    (original : F → F) (seeds : ∀ x ∈ kept, original x = (factors (systematic.erase x) x)⁻¹)
    (polynomial : List F) (degree : polynomial.length ≤ nodes.length) (sample : F → F)
    (consistent : ∀ y ∈ nodes, sample y = evaluate polynomial y) (x : F) (missing : x ∉ nodes) :
    nativeRow nodes (corrected kept removed added nodes original) sample x = evaluate polynomial x :=
  nativeRowRecovers newUnique polynomial degree _ sample
    (fun y _ => (corrected_spec oldOrder newOrder oldUnique newUnique original seeds y).2)
    consistent x missing

end Sumeragi.Availability.SelectedWeights
