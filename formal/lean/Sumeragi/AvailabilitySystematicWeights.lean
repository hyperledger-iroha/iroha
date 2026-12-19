import Sumeragi.AvailabilityInterpolation

/-! The native RS16 systematic encoder uses consecutive powers of the field generator.
Shifting the nodes by one place scales their common differences by that generator.
This gives the adjacent-weight ratio used by `rs16::systematic_weights`. -/
namespace Sumeragi.Availability.SystematicWeights

open Lean.Grind Interpolation
variable {F : Type u} [Field F]

/-- The systematic evaluation points, in row order. -/
def nodes (g : F) (k : Nat) : List F := (List.range k).map (fun i => g ^ i)

/-- Product accumulated by the Rust seed loop over exponents 1 through k−1. -/
def seed (g : F) (k : Nat) : F :=
  (List.range (k-1)).foldl (fun acc j => acc * (1 + g ^ (j+1))) 1

private theorem power_mem (g : F) {i k : Nat} (inside : i < k) : g^i ∈ nodes g k :=
  List.mem_map.mpr ⟨i, List.mem_range.mpr inside, rfl⟩

private theorem nodes_last (g : F) (k : Nat) : nodes g (k+1) = nodes g k ++ [g^k] := by
  simp [nodes, List.range_succ]

private theorem nodes_first (g : F) (k : Nat) :
    nodes g (k+1) = 1 :: (nodes g k).map (· * g) := by
  simp [nodes, List.range_succ_eq_map, List.map_map, Function.comp_def, Semiring.pow_succ,
    Semiring.pow_zero]

private theorem sub_eq_add (charTwo : (1 : F) + 1 = 0) (a b : F) : a-b = a+b := by
  have twice : b+b = 0 := by
    calc b+b = (1+1)*b := by grind
         _ = 0 := by rw [charTwo, Semiring.zero_mul]
  grind

private theorem factors_append (xs ys : List F) (x : F) :
    factors (xs ++ ys) x = factors xs x * factors ys x := by
  induction xs with
  | nil => simp [factors, Semiring.one_mul]
  | cons a as ih => simp [factors, ih, Semiring.mul_assoc]

private theorem factors_scaled (g x : F) (xs : List F) :
    factors (xs.map (· * g)) (x*g) = g^xs.length * factors xs x := by
  induction xs with
  | nil => simp [factors, Semiring.pow_zero, Semiring.one_mul]
  | cons a as ih =>
    simp only [List.map_cons, List.length_cons, factors, ih, Semiring.pow_succ]
    grind

variable [DecidableEq F]

private def reciprocal (x : F) : Option F := if x = 0 then none else some x⁻¹

/-- The entry computed at an in-range index by the Rust seed and ratio loops.
A zero argument to either `gf_inv` fails the calculation. -/
def weight (g : F) (k : Nat) : Nat → Option F
  | 0 => reciprocal (seed g k)
  | i+1 => do
    let prev ← weight g k i
    let inverse ← reciprocal (g ^ (k-1-(i+1)) * (1 + g ^ (i+1)))
    return prev * ((1 + g ^ (k-(i+1))) * inverse)

private theorem erase_scaled {g : F} (nonzero : g ≠ 0) (xs : List F) (a : F) :
    (xs.map (· * g)).erase (a*g) = (xs.erase a).map (· * g) := by
  induction xs with
  | nil => rfl
  | cons x xs ih =>
    by_cases same : x = a
    · subst x; simp
    · have different : x*g ≠ a*g := by
        intro eq
        have cancel := Field.mul_inv_cancel nonzero
        have multiplied := congrArg (· * g⁻¹) eq
        simp only [Semiring.mul_assoc, cancel, Semiring.mul_one] at multiplied
        contradiction
      simp only [List.map_cons, List.erase_cons, beq_iff_eq, different, same, if_false, ih]

private def denominator (g : F) (k i : Nat) : F :=
  factors ((nodes g k).erase (g^i)) (g^i)

omit [DecidableEq F] in
private theorem factors_ne_zero (xs : List F) (x : F) (absent : x ∉ xs) : factors xs x ≠ 0 := by
  induction xs with
  | nil => exact Ne.symm Field.zero_ne_one
  | cons a xs ih =>
    simp only [List.mem_cons, _root_.not_or] at absent
    intro zero
    rcases Field.of_mul_eq_zero (show (x-a) * factors xs x = 0 from zero) with eq | eq
    · grind
    · exact ih absent.2 eq

private theorem denom_nonzero {g : F} {k i : Nat} (unique : (nodes g k).Nodup) :
    denominator g k i ≠ 0 :=
  factors_ne_zero _ _ unique.not_mem_erase

omit [DecidableEq F] in
private theorem nontrivial_power {g : F} {k j : Nat} (unique : (nodes g k).Nodup)
    (positive : 0 < j) (inside : j < k) : g^j ≠ 1 := by
  have jlt : j < (nodes g k).length := by simpa [nodes] using inside
  have zlt : 0 < (nodes g k).length := by simp [nodes]; omega
  have inj := List.getElem_inj (h₀ := zlt) (h₁ := jlt) unique
  simp only [nodes, List.getElem_map, List.getElem_range, Semiring.pow_zero] at inj
  intro eq
  exact (Nat.ne_of_lt positive) (inj.mp eq.symm)

private theorem seed_eq {g : F} (charTwo : (1 : F) + 1 = 0) (n : Nat) :
    seed g (n+1) = denominator g (n+1) 0 := by
  have loop (xs : List Nat) (acc : F) :
      xs.foldl (fun acc j => acc * (1 + g^(j+1))) acc =
        acc * factors (xs.map (fun j => g^(j+1))) 1 := by
    induction xs generalizing acc with
    | nil => simp [factors, Semiring.mul_one]
    | cons j js ih =>
      simp only [List.foldl_cons, List.map_cons, factors, ih, sub_eq_add charTwo, Semiring.mul_assoc]
  rw [seed, Nat.add_sub_cancel, loop, Semiring.one_mul, denominator, nodes_first, Semiring.pow_zero,
    List.erase_cons_head]
  simp [nodes, List.map_map, Function.comp_def, Semiring.pow_succ]

private theorem adjacent {g : F} (nonzero : g ≠ 0) (charTwo : (1 : F) + 1 = 0)
    {n i : Nat} (inside : i < n) (unique : (nodes g (n+1)).Nodup) :
    denominator g (n+1) (i+1) * (1 + g^(n-i)) =
      denominator g (n+1) i * (g^(n-1-i) * (1 + g^(i+1))) := by
  have member := power_mem g inside
  have notOne := nontrivial_power unique (Nat.zero_lt_succ i) (Nat.succ_lt_succ inside)
  have last : denominator g (n+1) i = denominator g n i * (g^i - g^n) := by
    simp only [denominator, nodes_last, List.erase_append_left _ member, factors_append, factors,
      Semiring.mul_one]
  have first : denominator g (n+1) (i+1) = (g^(i+1)-1) * (g^(n-1) * denominator g n i) := by
    have count := List.length_erase_of_mem member
    simp only [nodes, List.length_map, List.length_range] at count
    rw [denominator, nodes_first, List.erase_cons_tail (by simpa [beq_iff_eq] using Ne.symm notOne),
      factors, Semiring.pow_succ, erase_scaled nonzero, factors_scaled, ← denominator]
    rw [show ((nodes g n).erase (g^i)).length = n-1 from count]
  have span : g^i * g^(n-i) = g^n := by rw [← Semiring.pow_add, show i+(n-i) = n by omega]
  have common : g^i * g^(n-1-i) = g^(n-1) := by rw [← Semiring.pow_add, show i+(n-1-i) = n-1 by omega]
  rw [first, last, sub_eq_add charTwo, sub_eq_add charTwo, ← span, ← common]
  grind

omit [DecidableEq F] in
private theorem inverse_step {a b m d : F} (cross : a*m = b*d)
    (ha : a ≠ 0) (hb : b ≠ 0) (hd : d ≠ 0) : b⁻¹ * (m * d⁻¹) = a⁻¹ := by
  calc
    b⁻¹ * (m * d⁻¹) = (b⁻¹ * d⁻¹) * (a*m) * a⁻¹ := by
      have := Field.mul_inv_cancel ha
      grind
    _ = (b⁻¹ * d⁻¹) * (b*d) * a⁻¹ := by rw [cross]
    _ = a⁻¹ := by
      have := Field.mul_inv_cancel hb
      have := Field.mul_inv_cancel hd
      grind

/-- At every systematic coordinate both checked inversions succeed, and the
calculated entry is the inverse product of differences from all other nodes. -/
theorem weight_correct {g : F} (nonzero : g ≠ 0) (charTwo : (1 : F) + 1 = 0)
    {k : Nat} (unique : (nodes g k).Nodup) {i : Nat} (inside : i < k) :
    weight g k i = some (factors ((nodes g k).erase (g^i)) (g^i))⁻¹ := by
  change weight g k i = some (denominator g k i)⁻¹
  cases k with
  | zero => contradiction
  | succ n =>
    induction i with
    | zero => simp only [weight, seed_eq charTwo n, reciprocal, if_neg (denom_nonzero unique)]
    | succ i ih =>
      have prior : i < n := Nat.lt_of_succ_lt_succ inside
      have diff := nontrivial_power unique (Nat.zero_lt_succ i) inside
      have nzPlus : 1 + g^(i+1) ≠ 0 := by
        have := sub_eq_add charTwo 1 (g^(i+1))
        grind
      have divisor : g^(n-1-i) * (1 + g^(i+1)) ≠ 0 := by
        intro zero
        rcases Field.of_mul_eq_zero zero with power | plus
        · exact nonzero (Field.of_pow_eq_zero _ _ power)
        · exact nzPlus plus
      have ex : n+1-1-(i+1) = n-1-i := by omega
      have ey : n+1-(i+1) = n-i := by omega
      simp only [weight, ih (by omega), ex, ey, reciprocal, if_neg divisor]
      exact congrArg some (inverse_step (adjacent nonzero charTwo prior unique)
        (denom_nonzero unique) (denom_nonzero unique) divisor)

/-- Look up the calculated weight by its geometric point for use by `nativeRow`. -/
def weightAt (g : F) (k : Nat) (x : F) : F :=
  (((nodes g k).idxOf? x).bind (weight g k)).getD 0

/-- Looking up any systematic node supplies the exact inverse product needed
by the native interpolation formula. -/
theorem weightAt_correct {g : F} (nonzero : g ≠ 0) (charTwo : (1 : F) + 1 = 0)
    {k : Nat} (unique : (nodes g k).Nodup) {a : F} (member : a ∈ nodes g k) :
    weightAt g k a = (factors ((nodes g k).erase a) a)⁻¹ := by
  cases found : (nodes g k).idxOf? a with
  | none => exact False.elim ((List.idxOf?_eq_none_iff.mp found) member)
  | some i =>
    obtain ⟨bound, atNode, _⟩ := List.idxOf?_eq_some_iff.mp found
    have inside : i < k := by simpa [nodes] using bound
    have power : g^i = a := by simpa [nodes] using atNode
    simp [weightAt, found, weight_correct nonzero charTwo unique inside, power]

/-- The native parity-row formula with the seed/ratio weights recovers each
missing polynomial evaluation directly from the systematic samples. -/
theorem systematicRowRecovers {g : F} (nonzero : g ≠ 0) (charTwo : (1 : F) + 1 = 0)
    {k : Nat} (unique : (nodes g k).Nodup) (p : List F) (degree : p.length ≤ k)
    (sample : F → F) (consistent : ∀ a ∈ nodes g k, sample a = evaluate p a)
    (x : F) (missing : x ∉ nodes g k) :
    nativeRow (nodes g k) (weightAt g k) sample x = evaluate p x := by
  exact nativeRowRecovers unique p (by simpa [nodes] using degree) _ sample
    (fun _ member => weightAt_correct nonzero charTwo unique member) consistent x missing

end Sumeragi.Availability.SystematicWeights
