import Payload

/-! Exact polynomial division for every group, followed by a weighted
sum of all original and shifted quotient contributions. -/
namespace FourLane
open Lean.Grind Coverage Interleave
open UniformMask (Conjugation)
variable {E : Type u} [Field E]

def divide (n : Nat) (p : Coeff E) (z : E) :=
  pack 4 (quotients (n+1) (slice 4 p) z)

theorem divide_bound (n : Nat) (p : Coeff E) (z : E) : Bound (4*n) (divide n p z) := by
  exact quotient_packed_bound 4 (n+1) (by decide) (slice 4 p) z

theorem exact_division (n : Nat) (p : Coeff E) (z : E)
    (bp : Bound (4*(n+1)) p) (hz : Lanes (n+1) p z) :
    times 4 z (divide n p z) = p := by
  have h : Equation 4 (pack 4 (slice 4 p)) (fun _ => 0) z (divide n p z) := by
    apply (packing_iff 4 (n+1) (by decide) _ _ _ _ (fun j _ => slice_bound 4 _ p bp j)
      (divide_bound n p z)).mpr
    exact ⟨fun j hj => (hz j hj).symm,rfl⟩
  rw [pack_slice] at h
  funext i
  rw [← h i,remainder]
  split <;> grind

theorem slice_times (j : Nat) (hj : j < 4) (p : Coeff E) (z : E) :
    slice 4 (times 4 z p) j = times 1 z (slice 4 p j) := by
  funext k
  unfold slice times
  cases k with
  | zero => rw [if_neg (by omega),if_neg (by omega)]
  | succ k =>
    rw [if_pos (by omega),if_pos (by omega),Nat.add_sub_cancel,
      show 4*(k+1)+j-4=4*k+j by omega]

theorem lane_product (n j : Nat) (hj : j < 4) (p : Coeff E) (bp : Bound (4*n) p)
    (z x : E) :
    eval (n+1) (slice 4 (times 4 z p) j) x = (x-z)*eval n (slice 4 p j) x := by
  rw [slice_times _ hj, eval_linear _ _ _ _ (slice_bound 4 n p bp j)]

theorem row_product (n : Nat) (p : Coeff E) (bp : Bound (4*n) p) (z y : E) :
    eval (4*(n+1)) (times 4 z p) y = (y^4-z)*eval (4*n) p y := by
  have e (m : Nat) (a : Coeff E) :
      eval (4*m) a y = eval 4 (values m (slice 4 a) (y^4)) y := by
    rw [← packed_eval,pack_slice]
  rw [e,e,← eval_scale]
  apply eval_congr
  intro j hj
  exact lane_product _ _ hj _ bp _ _

/-- A term is the contribution of one group at one opening point. Use
the same table twice with points z and w for the rotated product group. -/
structure Term (s : Conjugation E) (rs : List E) (n : Nat) (z : E) where
  weight : E
  point : E
  table : Coeff E
  bound : Bound (4*(n+1)) table
  base : Base s table
  rows : Rows (n+1) table rs
  original : Lanes (n+1) table z
  opened : Lanes (n+1) table point
  outside : s.σ point ≠ point
  disjoint : point ≠ s.σ z

def Vanish (rs : List E) (n : Nat) (t : E) (q : Coeff E) :=
  Bound (4*n) q ∧ Rows n q rs ∧ Lanes n q t

theorem term_vanish (s : Conjugation E) (rs : List E) (n : Nat) (z : E)
    (base : ∀ y, y ∈ rs → s.σ y = y) (u : Term s rs n z) :
    Vanish rs n (s.σ z) (divide n u.table u.point) := by
  have bd := divide_bound n u.table u.point
  have e := exact_division n u.table u.point u.bound u.opened
  refine ⟨bd,?_,?_⟩
  · intro y hy
    have h := u.rows y hy
    rw [← e,row_product n _ bd] at h
    have ne : y^4 ≠ u.point := by
      intro he
      have hp : s.σ (y^4) = y^4 := by rw [power,base y hy]
      rw [he] at hp
      exact u.outside hp
    grind
  · intro j hj
    have h := conjugate_lanes s u.table _ u.base z u.original j hj
    rw [← e,lane_product n j hj _ bd] at h
    have ne := u.disjoint
    grind

def combine (a b : E) (p q : Coeff E) : Coeff E := fun i => a*p i + b*q i

theorem vanish_mix (rs : List E) (n : Nat) (t a b : E) (p q : Coeff E)
    (hp : Vanish rs n t p) (hq : Vanish rs n t q) :
    Vanish rs n t (combine a b p q) := by
  refine ⟨?_,?_,?_⟩
  · intro i hi
    rw [combine,hp.1 i hi,hq.1 i hi]
    grind
  · intro y hy
    rw [eval_mix _ (combine a b p q) p q a b (fun _ => rfl),hp.2.1 y hy,hq.2.1 y hy]
    grind
  · intro j hj
    rw [eval_mix _ (slice 4 (combine a b p q) j) (slice 4 p j) (slice 4 q j) a b (fun _ => rfl),
      hp.2.2 j hj,hq.2.2 j hj]
    grind

def aggregate {s : Conjugation E} {rs : List E} {n : Nat} {z : E} :
    List (Term s rs n z) → Coeff E
  | [] => fun _ => 0
  | u::us => combine u.weight 1 (divide n u.table u.point) (aggregate us)

theorem aggregate_vanish (s : Conjugation E) (rs : List E) (n : Nat) (z : E)
    (base : ∀ y, y ∈ rs → s.σ y = y) (ts : List (Term s rs n z)) :
    Vanish rs n (s.σ z) (aggregate ts) := by
  induction ts with
  | nil => exact ⟨fun _ _ => rfl,fun _ _ => eval_zero _ _,fun _ _ => eval_zero _ _⟩
  | cons t ts ih => exact vanish_mix _ _ _ _ _ _ _ (term_vanish _ _ _ _ base t) ih

end FourLane
