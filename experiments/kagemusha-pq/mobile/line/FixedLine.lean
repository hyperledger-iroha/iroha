import NormalizedLine

/-!
Fixed-data uniqueness. Matching a fixed coefficient table at n+1
distinct admissible points determines the only possible degree at most
n line polynomial. This statement concerns exact equality over a field.
-/
namespace RankTwo.Rows
open Setup Lean.Grind
variable {K : Type u} [Field K]

/-- Horner values at all nonempty suffixes. For a polynomial c::p,
    the quotient after removing its value at r has this coefficient list. -/
def suffixes (r : K) : List K → List K
  | [] => []
  | c::p => horner r (c::p) :: suffixes r p

theorem suffixes_length (r : K) (p : List K) :
    (suffixes r p).length = p.length := by
  induction p with
  | nil => rfl
  | cons c p ih => rw [suffixes,List.length_cons,List.length_cons,ih]

theorem suffixes_injective (r : K) (p q : List K) (eq : suffixes r p = suffixes r q) :
    p = q := by
  induction p generalizing q with
  | nil => cases q <;> simp [suffixes] at *
  | cons c p ih =>
    cases q with
    | nil => simp [suffixes] at eq
    | cons d q =>
      rw [suffixes,suffixes] at eq
      obtain ⟨e,h⟩ := List.cons.inj eq
      rw [horner,horner,ih q h] at e
      rw [ih q h,show c=d from by grind]

theorem divide_once (c r t : K) (p : List K) :
    horner t (c::p) = horner r (c::p) + (t-r)*horner t (suffixes r p) := by
  induction p generalizing c with
  | nil => simp only [suffixes,horner]; grind
  | cons d p ih =>
    rw [horner,ih d,suffixes]
    simp only [horner]
    grind

/-- A degree at most n polynomial is uniquely determined by n+1 values. -/
theorem fixed_points (points p q : List K)
    (hp : p.length = points.length) (hq : q.length = points.length)
    (nd : points.Nodup) (eq : ∀ t ∈ points, horner t p = horner t q) : p = q := by
  induction points generalizing p q with
  | nil =>
    have ep := List.length_eq_zero_iff.mp hp
    have eq' := List.length_eq_zero_iff.mp hq
    rw [ep,eq']
  | cons r points ih =>
    obtain ⟨nr,rest⟩ := List.nodup_cons.mp nd
    cases p with
    | nil => simp at hp
    | cons c p =>
      cases q with
      | nil => simp at hq
      | cons d q =>
        have e := eq r (List.mem_cons_self)
        have hs : suffixes r p = suffixes r q := by
          refine ih _ _ ?_ ?_ rest ?_
          · rw [suffixes_length]; exact Nat.succ.inj hp
          · rw [suffixes_length]; exact Nat.succ.inj hq
          · intro t ht
            have ne : t ≠ r := by intro he; rw [he] at ht; exact nr ht
            have et := eq t (List.mem_cons_of_mem _ ht)
            rw [divide_once c r t p, divide_once d r t q, e] at et
            grind
        have tail := suffixes_injective r p q hs
        rw [horner,horner,tail] at e
        rw [tail,show c=d from by grind]

/-- A single candidate tape does not depend on the challenge.
    If its normalized values agree with one fixed coefficient table on
    n+1 distinct admissible points, both the tape and the answer agree. -/
theorem fixed_line (n : Nat) (a : Table K n) (z b u v y : K)
    (points high : List K) (len : points.length = n+1) (nd : points.Nodup)
    (size : high.length = n) (nz : u+v ≠ 0)
    (ok : ∀ t ∈ points, normal n z b t ≠ 0)
    (check : ∀ t ∈ points, horner t (restore u v y high :: high) / normal n z b t =
      mle n a (coords n z b t)) :
    high = (lineCoeffs n a z b).tail ∧ y = dot n a (weight n z b u v) := by
  have same : restore u v y high :: high = lineCoeffs n a z b := by
    refine fixed_points points _ _ ?_ ?_ nd ?_
    · rw [List.length_cons,size,len]
    · rw [length_line,len]
    · intro t ht
      have val := check t ht
      have adm := ok t ht
      have inv : normal n z b t * (normal n z b t)⁻¹ = 1 := by grind
      rw [normalized_eval _ _ _ _ _ adm]
      grind
  rw [line_endpoints,← same]
  exact ⟨rfl,((unique_constant u v y (restore u v y high) high nz).mp rfl).symm⟩

#print axioms suffixes_length
#print axioms suffixes_injective
#print axioms divide_once
#print axioms fixed_points
#print axioms fixed_line
end RankTwo.Rows
