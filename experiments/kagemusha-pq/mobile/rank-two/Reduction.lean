import Assembly

/-! Exact coefficient-level reduction, including the two-point residue
and the special shift supported at columns 100 and 101. -/
namespace RankTwo.Packed
open Lean.Grind Setup
variable {K : Type u} [Field K]

/-- Horner reduction by X^8 − (a+b)X^4 + ab. A high coefficient
    contributes −ab to the low bucket and a+b to the middle bucket. -/
def rem8 (a b : K) : List K → Four K × Four K
  | [] => (⟨0,0,0,0⟩, ⟨0,0,0,0⟩)
  | x::p =>
    let z := rem8 a b p
    let r := z.1
    let s := z.2
    (⟨x-a*b*s.c3,r.c0,r.c1,r.c2⟩, ⟨r.c3+(a+b)*s.c3,s.c0,s.c1,s.c2⟩)

theorem rem_both (a b t : K) (p : List K) (ht : t = a ∨ t = b) :
    rem4 t p = plus (rem8 a b p).1 (scale t (rem8 a b p).2) := by
  induction p with
  | nil => simp only [rem4,rem8,plus,scale]; congr 1 <;> grind
  | cons x p ih =>
    simp only [rem4,rem8,ih,plus,scale]
    congr 1 <;> grind

theorem cubic (a b t : K) (p : List K) (ht : t = a ∨ t = b) :
    (rem4 t p).c3 = (rem8 a b p).1.c3 + t*(rem8 a b p).2.c3 := by
  rw [rem_both a b t p ht]
  rfl

/-- Seven-bit indices in least significant coordinate first order. -/
def i100 : Bits 7 := (false,false,true,false,false,true,true,PUnit.unit)
def i101 : Bits 7 := (true,false,true,false,false,true,true,PUnit.unit)

def basis : (n : Nat) → Bits n → Table K n
  | 0, _, _ => 1
  | n+1, (b,i), (c,j) => if b = c then basis n i j else 0

theorem total_zero (n : Nat) : total n (fun _ => (0:K)) = 0 := by
  induction n with
  | zero => rfl
  | succ n ih => rw [total,ih]; grind

theorem select (n : Nat) (i : Bits n) (Z : Table K n) : dot n (basis n i) Z = Z i := by
  induction n with
  | zero =>
    cases i
    simp only [dot,total,basis]
    grind
  | succ n ih =>
    obtain ⟨b,i⟩ := i
    have empty (f : Table K n) :
        total n (fun j => (0:K)*f j) = 0 := by
      have z : (fun j => (0:K)*f j) = (fun _ => (0:K)) := by funext j; grind
      rw [z,total_zero]
    unfold dot at ih ⊢
    cases b <;> simp only [total,basis,Bool.false_eq_true,Bool.true_eq_false,
      if_true,if_false,empty,ih] <;> grind

def shifts (h k : K) : Table K 7 :=
  fun i => h*basis 7 i100 i + k*basis 7 i101 i

theorem two_shifts (h k : K) (Z : Table K 7) :
    dot 7 (shifts h k) Z = h*Z i100 + k*Z i101 := by
  rw [← select 7 i100 Z,← select 7 i101 Z]
  unfold dot shifts
  rw [← total_scale,← total_scale,← total_add]
  congr 1
  funext i
  grind

/-- Exact reduction over a column cube. W and V are the two row weights,
    a and b are the two evaluation points. Omitted lanes must have zero
    evaluations at both points. All seven other coefficients stay explicit. -/
theorem assembled (n : Nat) (Y M : Columns K n) (τ : K) (rs : Vec K n) (a b : K)
    (gs : List (Group K n)) (omitted : List (Index n))
    (cover : (entries n gs ++ omitted).Perm (all n))
    (zero : ∀ i ∈ omitted, eval a (faces Y M i) = 0 ∧ eval b (faces Y M i) = 0)
    (W V : Table K n) (s d : K)
    (data : s = joint n W V (atPoint n Y a) (atPoint n Y b))
    (mask : d = joint n W V (atPoint n M a) (atPoint n M b))
    (nz : mle n W rs + mle n V rs ≠ 0) :
    let u := mle n W rs
    let v := mle n V rs
    let m := tape n W V (mix τ (atPoint n Y a) (atPoint n M a))
                         (mix τ (atPoint n Y b) (atPoint n M b)) rs
    let e := replay n (blend τ s d) m rs
    let r := rem8 a b (assemble n Y M τ rs gs)
    recover u v a b e r.2.c3 = r.1.c3 := by
  dsimp only
  apply (reconstruct_iff _ _ _ _ _ _ _ nz).mpr
  rw [masked n _ _ _ _ _ _ rs τ _ _ data mask,
    ← cubic a b a _ (Or.inl rfl),← cubic a b b _ (Or.inr rfl),
    column_projection n Y M τ rs a gs omitted cover (fun i hi => (zero i hi).1),
    column_projection n Y M τ rs b gs omitted cover (fun i hi => (zero i hi).2)]

/-- Instantiate seven rounds and the two original shifted columns.
    Every entry of W is allowed, including any number of fixed zeros. -/
theorem seven (Y M : Columns K 7) (τ : K) (rs : Vec K 7) (a b : K)
    (gs : List (Group K 7)) (omitted : List (Index 7))
    (cover : (entries 7 gs ++ omitted).Perm (all 7))
    (zero : ∀ i ∈ omitted, eval a (faces Y M i) = 0 ∧ eval b (faces Y M i) = 0)
    (W : Table K 7) (h k s d : K)
    (data : s = dot 7 W (atPoint 7 Y a) + h * eval b (Y i100) + k * eval b (Y i101))
    (mask : d = joint 7 W (shifts h k) (atPoint 7 M a) (atPoint 7 M b))
    (nz : mle 7 W rs + mle 7 (shifts h k) rs ≠ 0) :
    let V := shifts h k
    let u := mle 7 W rs
    let v := mle 7 V rs
    let m := tape 7 W V (mix τ (atPoint 7 Y a) (atPoint 7 M a))
                         (mix τ (atPoint 7 Y b) (atPoint 7 M b)) rs
    let e := replay 7 (blend τ s d) m rs
    let r := rem8 a b (assemble 7 Y M τ rs gs)
    recover u v a b e r.2.c3 = r.1.c3 := by
  have eq : s = joint 7 W (shifts h k) (atPoint 7 Y a) (atPoint 7 Y b) := by
    rw [joint,two_shifts,data]
    unfold atPoint
    grind
  exact assembled 7 Y M τ rs a b gs omitted cover zero W (shifts h k) s d eq mask nz

#print axioms rem_both
#print axioms cubic
#print axioms total_zero
#print axioms select
#print axioms two_shifts
#print axioms assembled
#print axioms seven
end RankTwo.Packed
