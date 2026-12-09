import Std

/-!
# Reconstruction of a Reed–Solomon symbol from any threshold set

A column of one stripe is a polynomial evaluated at distinct field points. Coefficient lists
are in ascending order. A list of length at most k represents degree less than k. The decoder
reads only the selected samples. It uses divided differences so that removing one sample
reduces the degree bound by one. All results hold over arbitrary fields, including GF(2¹⁶).

The compact native decoder uses Lagrange weights and field lookup tables. `nativeRowRecovers`
checks the coefficient formula for every missing evaluation point. AvailabilityWeightBasis
derives its weights from the systematic recurrence and erasure update. The native field
tables and byte kernels must realize the modeled field operations.
-/
namespace Sumeragi.Availability.Interpolation

open Lean.Grind
variable {F : Type u} [Field F]

/-- Horner evaluation with constant coefficient first. -/
def evaluate : List F → F → F
  | [], _ => 0
  | c :: cs, x => c + x * evaluate cs x

/-- Synthetic division discards the constant. Each quotient coefficient is a
suffix of the original polynomial evaluated at the removed node. -/
private def quotientTail (a : F) : List F → List F
  | [] => []
  | c :: cs => evaluate (c :: cs) a :: quotientTail a cs

def quotient (p : List F) (a : F) := quotientTail a p.tail

private theorem tailLength (a : F) (cs : List F) :
    (quotientTail a cs).length = cs.length := by
  induction cs <;> simp_all [quotientTail]

private theorem tailIdentity (a x : F) (cs : List F) (c : F) :
    evaluate (c :: cs) x = evaluate (c :: cs) a + (x-a) * evaluate (quotientTail a cs) x := by
  induction cs generalizing c with
  | nil => simp only [evaluate, quotientTail]; grind
  | cons d ds ih =>
    have prev := ih d
    simp only [quotientTail, evaluate] at *
    grind

/-- Polynomial division by a monic linear factor also holds at the removed point. -/
theorem divisionIdentity (p : List F) (a x : F) :
    evaluate p x = evaluate p a + (x-a) * evaluate (quotient p a) x := by
  cases p with
  | nil => simp only [evaluate, quotient, List.tail_nil, quotientTail]; grind
  | cons c cs => exact tailIdentity a x cs c

/-- Newton interpolation using the actual sample at each selected point. At the next
level the data are the divided differences from the removed first point. -/
def interpolate : List F → (F → F) → F → F
  | [], _, _ => 0
  | a :: rest, sample, x =>
    sample a + (x-a) * interpolate rest (fun y => (sample y - sample a) / (y-a)) x

/-- Any k distinct consistent symbols determine every coordinate of the original polynomial. -/
theorem recoversAny (nodes : List F) (unique : nodes.Nodup)
    (p : List F) (degree : p.length ≤ nodes.length) (sample : F → F)
    (consistent : ∀ y ∈ nodes, sample y = evaluate p y) (x : F) :
    interpolate nodes sample x = evaluate p x := by
  induction nodes generalizing p sample with
  | nil =>
    have empty : p = [] := List.length_eq_zero_iff.mp (by simpa using degree)
    simp [empty, interpolate, evaluate]
  | cons a rest ih =>
    obtain ⟨fresh, tailUnique⟩ := List.nodup_cons.mp unique
    have atFirst := consistent a (.head _)
    have smaller : (quotient p a).length ≤ rest.length := by
      simp [quotient, tailLength]
      simp at degree
      omega
    have reduced : ∀ y ∈ rest, (sample y - sample a) / (y - a) = evaluate (quotient p a) y := by
      intro y mem
      have different : y ≠ a := fun eq => fresh (eq ▸ mem)
      have nonzero : y - a ≠ 0 := by grind
      have inv := Field.mul_inv_cancel nonzero
      have division := divisionIdentity p a y
      rw [consistent y (.tail _ mem), atFirst, Field.div_eq_mul_inv]
      grind
    rw [interpolate, ih tailUnique (quotient p a) smaller _ reduced, atFirst,
      ← divisionIdentity]

/-- Two candidate codewords of the allowed degree agreeing at the surviving points agree
at every data and parity coordinate. The candidates may use different coefficient lists. -/
theorem uniqueCodeword {nodes p q : List F} (unique : nodes.Nodup)
    (degP : p.length ≤ nodes.length) (degQ : q.length ≤ nodes.length)
    (same : ∀ y ∈ nodes, evaluate p y = evaluate q y) (x : F) : evaluate p x = evaluate q x :=
  (recoversAny nodes unique p degP (evaluate p) (fun _ _ => rfl) x).symm.trans
    (recoversAny nodes unique q degQ (evaluate p) same x)


/-- Product of the differences from every selected point. The Rust numerator accumulates
this product with GF(2¹⁶) subtraction implemented by XOR. -/
def factors : List F → F → F
  | [], _ => 1
  | a :: rest, x => (x-a) * factors rest x

private theorem factors_zero (pts : List F) (x : F) (mem : x ∈ pts) : factors pts x = 0 := by
  induction pts with
  | nil => simp at mem
  | cons a rest ih =>
    rcases List.mem_cons.mp mem with rfl | member
    · simp only [factors]; grind
    · rw [factors, ih member, Semiring.mul_zero]

private theorem factors_nonzero (pts : List F) (x : F) (absent : x ∉ pts) : factors pts x ≠ 0 := by
  induction pts with
  | nil => exact Ne.symm Field.zero_ne_one
  | cons a rest ih =>
    simp only [List.mem_cons, _root_.not_or] at absent
    intro zero
    rcases Field.of_mul_eq_zero (show (x-a) * factors rest x = 0 from zero) with eq | eq
    · grind
    · exact ih absent.2 eq

/-- A bound counts coefficients (so that k means degree strictly below k). -/
private def Bounded (k : Nat) (y : F → F) := ∃ c : List F, c.length ≤ k ∧ ∀ x, evaluate c x = y x

private def addCoeffs : List F → List F → List F
  | [], q => q
  | p, [] => p
  | a :: p, b :: q => (a+b) :: addCoeffs p q

private theorem addLength (p q : List F) :
    (addCoeffs p q).length = max p.length q.length := by
  induction p generalizing q with
  | nil => simp [addCoeffs]
  | cons a ps ih => cases q <;> simp [addCoeffs, ih, Nat.succ_max_succ]

private theorem evalAdd (p q : List F) (x : F) :
    evaluate (addCoeffs p q) x = evaluate p x + evaluate q x := by
  induction p generalizing q with
  | nil => simp [addCoeffs, evaluate, AddCommMonoid.zero_add]
  | cons a ps ih =>
    cases q with
    | nil => simp [addCoeffs, evaluate, AddCommMonoid.add_zero]
    | cons b qs => simp only [addCoeffs, evaluate, ih]; grind

private theorem evalScale (p : List F) (c x : F) :
    evaluate (p.map (c * ·)) x = c * evaluate p x := by
  induction p <;> simp_all only [List.map_nil, List.map_cons, evaluate] <;> grind

private theorem factorsBound (pts : List F) : Bounded (pts.length+1) (factors pts) := by
  induction pts with
  | nil => exact ⟨[1], Nat.le_refl _, fun x => by simp [evaluate, factors, Semiring.mul_zero, AddCommMonoid.add_zero]⟩
  | cons a rest ih =>
    obtain ⟨cs, length, eq⟩ := ih
    refine ⟨addCoeffs (0 :: cs) (cs.map ((-a) * ·)), ?_, ?_⟩
    · simp only [addLength, List.length_cons, List.length_map]; omega
    · intro x
      rw [evalAdd, evalScale, evaluate, eq, factors]
      grind

variable [DecidableEq F]

/-- Lagrange weight times numerator at x, after omitting the distinguished factor. -/
def basis (nodes : List F) (a x : F) := factors (nodes.erase a) x / factors (nodes.erase a) a

private def weightedSum (term : F → F → F) : List F → F → F
  | [], _ => 0
  | a :: rest, x => term a x + weightedSum term rest x

def lagrange (nodes : List F) (sample : F → F) : F → F :=
  weightedSum (fun a x => sample a * basis nodes a x) nodes

omit [DecidableEq F] in
private theorem weightedBound (k : Nat) (term : F → F → F) (terms : List F)
    (bound : ∀ a ∈ terms, Bounded k (term a)) : Bounded k (weightedSum term terms) := by
  induction terms with
  | nil => exact ⟨[], Nat.zero_le _, fun _ => rfl⟩
  | cons a more ih =>
    obtain ⟨cs, clen, ceq⟩ := bound a (.head _)
    obtain ⟨ds, dlen, deq⟩ := ih (fun y hy => bound y (.tail _ hy))
    exact ⟨addCoeffs cs ds, by rw [addLength]; omega, fun x => by rw [evalAdd, ceq, deq, weightedSum]⟩

private theorem lagrangeBound (nodes : List F) (sample : F → F) :
    Bounded nodes.length (lagrange nodes sample) := by
  unfold lagrange
  apply weightedBound
  intro a member
  obtain ⟨cs, len, eq⟩ := factorsBound (nodes.erase a)
  rw [List.length_erase_of_mem member] at len
  have positive := List.length_pos_of_mem member
  refine ⟨cs.map ((sample a / factors (nodes.erase a) a) * ·), ?_, ?_⟩
  · simp only [List.length_map]; omega
  · intro x
    change evaluate _ x = sample a * basis nodes a x
    simp only [evalScale, eq, basis, Field.div_eq_mul_inv]
    grind

private theorem basis_at {nodes : List F} (unique : nodes.Nodup) {x a : F} (mem : x ∈ nodes) :
    basis nodes a x = if a = x then 1 else 0 := by
  split
  · rename_i eq
    subst x
    exact (Field.div_eq_mul_inv ..).trans (Field.mul_inv_cancel (factors_nonzero _ _ unique.not_mem_erase))
  · rename_i different
    rw [basis, factors_zero _ _ ((List.mem_erase_of_ne (Ne.symm different)).mpr mem),
      Field.div_eq_mul_inv, Semiring.zero_mul]

private theorem sumCardinal (terms : List F) (unique : terms.Nodup) (x : F) (sample : F → F) :
    weightedSum (fun a t => sample a * (if a = t then 1 else 0)) terms x =
      (if x ∈ terms then sample x else 0) := by
  induction terms with
  | nil => simp [weightedSum]
  | cons a rest ih =>
    obtain ⟨fresh, tailUnique⟩ := List.nodup_cons.mp unique
    rw [weightedSum, ih tailUnique]
    by_cases eq : a = x
    · subst a; simp [fresh, Semiring.mul_one, AddCommMonoid.add_zero]
    · simp [eq, Ne.symm eq, Semiring.mul_zero, AddCommMonoid.zero_add]

omit [DecidableEq F] in
private theorem weightedCongr (left right : F → F → F) (nodes : List F) (x : F)
    (eq : ∀ a ∈ nodes, left a x = right a x) :
    weightedSum left nodes x = weightedSum right nodes x := by
  induction nodes with
  | nil => rfl
  | cons a rest ih => rw [weightedSum, weightedSum, eq a (.head _), ih (fun y hy => eq y (.tail _ hy))]

private theorem lagrangeAt (nodes : List F) (unique : nodes.Nodup) (sample : F → F)
    (y : F) (hy : y ∈ nodes) : lagrange nodes sample y = sample y := by
  rw [lagrange, weightedCongr (fun a t => sample a * basis nodes a t)
    (fun a t => sample a * if a = t then 1 else 0) _ y
    (fun a _ => congrArg (sample a * ·) (basis_at unique hy))]
  rw [sumCardinal nodes unique, if_pos hy]

/-- The Lagrange polynomial passes through every chosen sample, including samples from a
faulty sender. Distinctness suffices for existence and the coefficient bound. -/
theorem interpolatingPolynomial (nodes : List F) (unique : nodes.Nodup) (sample : F → F) :
    ∃ cs : List F, cs.length ≤ nodes.length ∧ ∀ y ∈ nodes, sample y = evaluate cs y := by
  obtain ⟨cs, size, eval⟩ := lagrangeBound nodes sample
  exact ⟨cs, size, fun y hy => ((eval y).trans (lagrangeAt nodes unique sample y hy)).symm⟩

/-- Correctness of the Lagrange sum used by the native decoder, for arbitrary field
symbols, coordinate order and erasure pattern. At received coordinates it returns their
original value, and at missing coordinates the result equals the original evaluation. -/
theorem lagrangeRecovers {nodes : List F} (unique : nodes.Nodup) (p : List F)
    (degree : p.length ≤ nodes.length) (sample : F → F)
    (consistent : ∀ y ∈ nodes, sample y = evaluate p y) (x : F) :
    lagrange nodes sample x = evaluate p x := by
  obtain ⟨cs, size, eval⟩ := lagrangeBound nodes sample
  rw [← eval]
  apply uniqueCodeword unique size degree
  exact fun y hy => (eval y).trans ((lagrangeAt nodes unique sample y hy).trans (consistent y hy))

private theorem removeFactor (nodes : List F) (a x : F) (member : a ∈ nodes) :
    factors nodes x = (x-a) * factors (nodes.erase a) x := by
  induction nodes with
  | nil => simp at member
  | cons b rest ih =>
    by_cases same : b = a
    · subst b
      simp [factors]
    · have tail : a ∈ rest := (List.mem_cons.mp member).resolve_left (Ne.symm same)
      simp only [factors, List.erase_cons, beq_iff_eq, same, if_false]
      rw [ih tail]
      grind

/-- The optimized numerator-times-reciprocal formula used by interpolation_row. Input
weights are the inverse node-difference products at each selected evaluation point. -/
def nativeRow (nodes : List F) (weight sample : F → F) (x : F) : F :=
  weightedSum (fun a t => sample a * ((factors nodes t * (t-a)⁻¹) * weight a)) nodes x

omit [DecidableEq F] in
/-- Each native interpolation term uses the complete basis for its coefficient,
while the sum visits its samples in basis order. -/
theorem nativeRow_eq_foldr (nodes : List F) (weight sample : F → F) (x : F) :
    nativeRow nodes weight sample x = nodes.foldr (fun a sum =>
      sample a * ((factors nodes x * (x-a)⁻¹) * weight a) + sum) 0 := by
  let term := fun a t => sample a * ((factors nodes t * (t-a)⁻¹) * weight a)
  have fold (xs : List F) : weightedSum term xs x = xs.foldr (fun a sum => term a x + sum) 0 := by
    induction xs with
    | nil => rfl
    | cons a xs ih => rw [weightedSum, List.foldr_cons, ih]
  exact fold nodes

omit [DecidableEq F] in
/-- Only entries paired with a selected node can affect the computed symbol. -/
theorem nativeRow_congr_weights (nodes : List F) (left right sample : F → F) (x : F)
    (agree : ∀ a ∈ nodes, left a = right a) :
    nativeRow nodes left sample x = nativeRow nodes right sample x := by
  unfold nativeRow
  exact weightedCongr _ _ _ _ (fun a ha => by rw [agree a ha])

/-- A missing row's point is outside the selected basis. The native coefficient formula
then recovers each original symbol, provided the supplied weights have the specified value. -/
theorem nativeRowRecovers {nodes : List F} (unique : nodes.Nodup)
    (p : List F) (degree : p.length ≤ nodes.length) (weight sample : F → F)
    (weights : ∀ a ∈ nodes, weight a = (factors (nodes.erase a) a)⁻¹)
    (consistent : ∀ y ∈ nodes, sample y = evaluate p y) (x : F) (missing : x ∉ nodes) :
    nativeRow nodes weight sample x = evaluate p x := by
  apply Eq.trans _ (lagrangeRecovers unique p degree sample consistent x)
  apply weightedCongr
  intro a member
  have nonzero : x-a ≠ 0 := by
    have different : x ≠ a := fun eq => missing (eq ▸ member)
    grind
  have cancels := Field.mul_inv_cancel nonzero
  change sample a * ((factors nodes x * (x-a)⁻¹) * weight a) = sample a * basis nodes a x
  rw [weights a member, basis, Field.div_eq_mul_inv, removeFactor nodes a x member]
  grind

end Sumeragi.Availability.Interpolation
