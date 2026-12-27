import PowerRows

/-!
A degree-at-most-n polynomial relating the two power vectors without
dividing by any geometric factor. The list carries coefficients in
ascending order and includes zeros, even when the degree drops.
-/
namespace RankTwo.Rows
open Setup Lean.Grind
variable {K : Type u} [Field K]

def sectionWeight : (n : Nat) → K → K → K → Table K n
  | 0, _, _, _, _ => 1
  | n+1, z, b, t, (d,x) =>
    (if d then z+t*(b-z) else 1) * sectionWeight n (z*z) (b*b) t x

theorem section_zero (n : Nat) (z b : K) : sectionWeight n z b 0 = powers n z := by
  rw [← factors_pow]
  induction n generalizing z b with
  | zero => rfl
  | succ n ih =>
    funext ⟨d,x⟩
    rw [sectionWeight, factors, ih, show z+0*(b-z)=z from by grind]

theorem section_one (n : Nat) (z b : K) : sectionWeight n z b 1 = powers n b := by
  rw [← factors_pow]
  induction n generalizing z b with
  | zero => rfl
  | succ n ih =>
    funext ⟨d,x⟩
    rw [sectionWeight, factors, ih, show z+1*(b-z)=b from by grind]

def addPoly : List K → List K → List K
  | [], q => q
  | p::ps, [] => p::ps
  | p::ps, q::qs => (p+q) :: addPoly ps qs

def scalePoly (a : K) (p : List K) := p.map (fun x => a*x)

theorem length_add (p q : List K) : (addPoly p q).length = max p.length q.length := by
  induction p generalizing q with
  | nil => simp [addPoly]
  | cons p ps ih =>
    cases q with
    | nil => simp [addPoly]
    | cons q qs => simp only [addPoly, List.length_cons, ih]; omega

theorem horner_add (t : K) (p q : List K) :
    horner t (addPoly p q) = horner t p + horner t q := by
  induction p generalizing q with
  | nil => simp only [addPoly,horner]; grind
  | cons p ps ih =>
    cases q with
    | nil => simp only [addPoly,horner]; grind
    | cons q qs => simp only [addPoly,horner,ih]; grind

theorem horner_scale (t s : K) (p : List K) :
    horner t (scalePoly s p) = s * horner t p := by
  unfold scalePoly
  induction p with
  | nil => simp only [List.map_nil,horner]; grind
  | cons p ps ih => simp only [List.map_cons,horner,ih]; grind

/-- Split into even and odd coefficients. On the odd side multiply by
    z + T·(b−z). The remaining digits use z² and b² on both sides. -/
def lineCoeffs : (n : Nat) → Table K n → K → K → List K
  | 0, a, _, _ => [a PUnit.unit]
  | n+1, a, z, b =>
    let lo := lineCoeffs n (fun x => a (false,x)) (z*z) (b*b)
    let hi := lineCoeffs n (fun x => a (true,x)) (z*z) (b*b)
    addPoly (addPoly lo (scalePoly z hi)) (0 :: scalePoly (b-z) hi)

theorem length_line (n : Nat) (a : Table K n) (z b : K) :
    (lineCoeffs n a z b).length = n+1 := by
  induction n generalizing z b with
  | zero => rfl
  | succ n ih =>
    simp only [lineCoeffs,length_add,scalePoly,List.length_map,List.length_cons,ih]
    omega

theorem section_step (n : Nat) (a : Table K (n+1)) (z b t : K) :
    dot (n+1) a (sectionWeight (n+1) z b t) =
    dot n (fun x => a (false,x)) (sectionWeight n (z*z) (b*b) t) +
    (z+t*(b-z))*dot n (fun x => a (true,x)) (sectionWeight n (z*z) (b*b) t) := by
  simp only [dot,total,sectionWeight,Bool.false_eq_true,if_false,if_true]
  rw [← total_scale,← total_add,← total_add]
  congr 1
  funext x
  grind

theorem line_eval (n : Nat) (a : Table K n) (z b t : K) :
    horner t (lineCoeffs n a z b) = dot n a (sectionWeight n z b t) := by
  induction n generalizing z b with
  | zero => simp only [horner,lineCoeffs,dot,total,sectionWeight]; grind
  | succ n ih =>
    simp only [lineCoeffs,horner_add,horner_scale,horner,ih]
    rw [section_step]
    grind

theorem line_endpoints (n : Nat) (a : Table K n) (z b u v : K) :
    dot n a (weight n z b u v) =
    u * horner 0 (lineCoeffs n a z b) + v * horner 1 (lineCoeffs n a z b) := by
  rw [dot_weight,line_eval,line_eval,section_zero,section_one]

/-- Recover the omitted constant from the weighted answer and H₁ through Hₙ. -/
def restore (u v y : K) (tail : List K) := (y - v * horner 1 tail) / (u+v)

theorem unique_constant (u v y c : K) (tail : List K) (nz : u+v ≠ 0) :
    restore u v y tail = c ↔
    u * horner 0 (c::tail) + v * horner 1 (c::tail) = y := by
  have inv : (u+v)*(u+v)⁻¹ = 1 := by grind
  unfold restore
  rw [horner,horner]
  constructor <;> intro h <;> grind

/-- The fixed-length high tape suffices to evaluate the reconstructed
    polynomial at any challenge. No assumption on that challenge is used. -/
theorem line_open (n : Nat) (a : Table K n) (z b u v y : K)
    (eq : y = dot n a (weight n z b u v)) (nz : u+v ≠ 0) :
    let tail := (lineCoeffs n a z b).tail
    tail.length = n ∧ restore u v y tail :: tail = lineCoeffs n a z b ∧
    ∀ t, horner t (restore u v y tail :: tail) = dot n a (sectionWeight n z b t) := by
  have h := length_line n a z b
  rw [line_endpoints] at eq
  have ev : ∀ t, horner t (lineCoeffs n a z b) = dot n a (sectionWeight n z b t) :=
    line_eval n a z b
  cases e : lineCoeffs n a z b with
  | nil => rw [e,List.length_nil] at h; omega
  | cons c tail =>
    rw [e] at h eq ev
    have recovered := (unique_constant u v y c tail nz).mpr eq.symm
    simp only [List.tail_cons,recovered]
    exact ⟨Nat.succ.inj h,True.intro,ev⟩

#print axioms section_zero
#print axioms section_one
#print axioms length_add
#print axioms horner_add
#print axioms horner_scale
#print axioms length_line
#print axioms section_step
#print axioms line_eval
#print axioms line_endpoints
#print axioms unique_constant
#print axioms line_open
end RankTwo.Rows
