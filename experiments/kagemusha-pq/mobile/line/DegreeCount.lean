import FullDomain

/-!
A finite counting argument for fixed multilinear functions. The sample
space lists all independent ordered tuples from a finite field, once each.
All counts precede rejection of any challenges. There is no assumption
about a transcript, hash function or adaptive choice of coefficients.
-/
namespace RankTwo.Transpose.DegreeCount
open Setup Lean.Grind FullDomain
open scoped Classical

/-- The uniform alphabet contains each element exactly once. -/
structure Alphabet (K : Type u) where
  elems : List K
  once : elems.Nodup
  all : ∀ x : K, x ∈ elems

variable {K : Type u} (d : Alphabet K)

def q : Nat := d.elems.length

/-- Enumerate the Cartesian product, drawing the head independently. -/
def grid : (n : Nat) → List (Vec K n)
  | 0 => [PUnit.unit]
  | n+1 => (grid n).flatMap (fun t => d.elems.map (fun x => (x,t)))

theorem grid_size (n : Nat) : (grid d n).length = q d ^ n := by
  induction n with
  | zero => rfl
  | succ n ih =>
    have card (l : List (Vec K n)) :
        (l.flatMap (fun t => d.elems.map (fun x => (x,t)))).length = l.length * q d := by
      induction l with
      | nil => simp
      | cons t ts rec =>
        rw [List.flatMap_cons,List.length_append,List.length_map,rec,List.length_cons,
          Nat.succ_mul,Nat.add_comm]
        rfl
    rw [Nat.pow_succ,← ih]
    exact card (grid d n)

theorem grid_all (n : Nat) (t : Vec K n) : t ∈ grid d n := by
  induction n with
  | zero => cases t; exact List.mem_cons_self
  | succ n ih =>
    obtain ⟨x,t⟩ := t
    rw [grid,List.mem_flatMap]
    exact ⟨t,ih t,List.mem_map.mpr ⟨x,d.all x,rfl⟩⟩

theorem grid_once (n : Nat) : (grid d n).Nodup := by
  induction n with
  | zero => simp [grid]
  | succ n ih =>
    rw [grid,List.Nodup,List.pairwise_flatMap]
    constructor
    · intro t _
      rw [List.pairwise_map]
      exact List.Pairwise.imp (fun ne eq => ne (congrArg Prod.fst eq)) d.once
    · apply List.Pairwise.imp _ ih
      intro a b ne x hx y hy eq
      obtain ⟨u,_,rfl⟩ := List.mem_map.mp hx
      obtain ⟨v,_,rfl⟩ := List.mem_map.mp hy
      exact ne (congrArg Prod.snd eq)

private theorem atMostOne (s : List K) (nd : s.Nodup) (p : K → Bool)
    (single : ∀ x y, p x → p y → x=y) : s.countP p ≤ 1 := by
  induction s with
  | nil => simp
  | cons x s ih =>
    obtain ⟨hx,tail⟩ := List.nodup_cons.mp nd
    rw [List.countP_cons]
    by_cases h : p x
    · have z : s.countP p = 0 := List.countP_eq_zero.mpr (by
        intro y hy py
        exact hx ((single y x py h) ▸ hy))
      rw [z,if_pos h]; decide
    · rw [if_neg h,Nat.add_zero]
      exact ih tail

variable [Field K]

theorem positive (n : Nat) : 0 < q d ^ n :=
  Nat.pow_pos (List.length_pos_of_mem (d.all 0))

/-- If one Boolean endpoint is nonzero, an affine line has at most one root. -/
private theorem affine (x y a b : K) (nz : a ≠ 0 ∨ b ≠ 0)
    (hx : (1-x)*a + x*b = 0) (hy : (1-y)*a + y*b = 0) : x = y := by
  by_cases h : x=y
  · exact h
  · have inv := Field.mul_inv_cancel (show x-y ≠ 0 by grind)
    grind

/-- Number of zero evaluations. This definition also handles n=0. -/
noncomputable def zerosOn (n : Nat) (f : Table K n) : Nat :=
  (grid d n).countP (fun t => decide (mle n f t = 0))

private theorem fibers (n : Nat) (f : Table K (n+1)) (b : Bool) (l : List (Vec K n)) :
    (l.flatMap (fun t => d.elems.map (fun x => (x,t)))).countP
      (fun w : K × Vec K n => decide (mle (n+1) f w = 0)) ≤
    l.length + q d * l.countP (fun t => decide (mle n (fun j => f (b,j)) t = 0)) := by
  induction l with
  | nil => simp
  | cons t ts ih =>
    let p := fun x => decide (mle (n+1) f (x,t) = 0)
    let v := mle n (fun j => f (b,j)) t
    have col : d.elems.countP p ≤ 1 + q d * (if decide (v=0) then 1 else 0) := by
      by_cases hv : v=0
      · rw [if_pos (decide_eq_true hv),Nat.mul_one]
        exact Nat.le_trans (List.countP_le_length (p:=p) (l:=d.elems)) (Nat.le_add_left _ _)
      · rw [if_neg (by simp [hv]),Nat.mul_zero,Nat.add_zero]
        apply atMostOne _ d.once
        intro x y hx hy
        have hx' := _root_.of_decide_eq_true hx
        have hy' := _root_.of_decide_eq_true hy
        rw [mle_next] at hx' hy'
        apply affine _ _ _ _ _ hx' hy'
        cases b
        · exact Or.inl hv
        · exact Or.inr hv
    rw [List.flatMap_cons,List.countP_append,List.countP_map,List.length_cons,List.countP_cons,
      Nat.mul_add]
    have both := Nat.add_le_add col ih
    unfold v p at both
    simp only [Function.comp_def] at *
    omega

/-- A nonzero Boolean table defines a nonzero multilinear extension.
    The count bound is written with the denominators cleared. -/
theorem multilinear (n : Nat) (f : Table K n) (i : Bits n) (hi : f i ≠ 0) :
    zerosOn d n f * q d ≤ n * q d ^ n := by
  induction n with
  | zero =>
    cases i
    have nz : mle 0 f PUnit.unit ≠ 0 := by
      change f () * 1 ≠ 0
      grind
    simp [zerosOn,grid,nz]
  | succ n ih =>
    obtain ⟨b,i⟩ := i
    let g := fun j => f (b,j)
    have inductiveStep : zerosOn d n g * q d ≤ n * q d ^ n := ih g i hi
    have count : zerosOn d (n+1) f ≤ q d ^ n + zerosOn d n g * q d := by
      rw [← grid_size,Nat.mul_comm (zerosOn d n g)]
      exact fibers d n f b (grid d n)
    calc
      _ ≤ (q d^n + n*q d^n)*q d :=
        Nat.mul_le_mul_right _ (Nat.le_trans count (Nat.add_le_add_left inductiveStep _))
      _ = _ := by rw [Nat.pow_succ,Nat.succ_mul,Nat.add_mul,Nat.mul_assoc,Nat.add_comm]

private theorem mle_const (n : Nat) (z : K) (x : Vec K n) :
    mle n (fun _ => z) x = z := by
  induction n with
  | zero =>
    cases x
    change z * 1 = z
    grind
  | succ n ih =>
    obtain ⟨r,x⟩ := x
    rw [mle_next,ih]
    grind

/-- The Boolean table for one degree guard. -/
def guardTable (h m : Nat) (f : Table K (h+m)) : Table K (h+m) :=
  block h m (fun j => exceptZero h (fun k => f (plus h m j k)))

theorem guard_value (h m : Nat) (f : Table K (h+m)) (a : Vec K m) (b : Vec K h) :
    mle (h+m) (guardTable h m f) (plus h m a b) = high h m a b f :=
  mle_block h m _ a b

theorem guard_nonzero (h m : Nat) (f : Table K (h+m))
    (bad : ∃ i, 2^m ≤ number (h+m) i ∧ f i ≠ 0) :
    ∃ i, guardTable h m f i ≠ 0 := by
  apply Classical.byContradiction
  intro none
  have hz : guardTable h m f = (fun _ => 0) := by
    funext i
    exact Classical.byContradiction (fun ne => none ⟨i,ne⟩)
  obtain ⟨i,hi,nz⟩ := bad
  apply nz
  apply (degree h m f).mp _ i hi
  intro a b
  rw [← guard_value,hz,mle_const]

/-- One full-domain column with a nonzero coefficient at or beyond D. -/
theorem column (c : Coset K 23) (y : Table K 23)
    (bad : ∃ i, 2^17 ≤ number 23 i ∧ recover c y i ≠ 0) :
    zerosOn d 23 (guardTable 6 17 (recover c y)) * q d ≤ 23 * q d ^ 23 := by
  obtain ⟨i,hi⟩ := guard_nonzero 6 17 (recover c y) bad
  exact multilinear d 23 _ i hi

omit [Field K] in
private theorem block_at (m n : Nat) (f : Bits n → Table K m)
    (j : Bits n) (k : Bits m) : block m n f (plus m n j k) = f j k := by
  induction n with
  | zero => cases j; rfl
  | succ n ih =>
    obtain ⟨b,t⟩ := j
    exact ih (fun i => f (b,i)) t

/-- One more independent scalar combines a fixed value discrepancy with
    the multilinear group evaluation. -/
def mix (n : Nat) (z : K) (p : Table K n) : Table K (n+1)
  | (false,_) => z
  | (true,i) => z + p i

theorem mix_value (n : Nat) (z : K) (p : Table K n) (x : Vec K n) (w : K) :
    mle (n+1) (mix n z p) (w,x) = z + w * mle n p x := by
  rw [mle_next]
  change (1-w) * mle n (fun _ => z) x + w * mle n (fun i => z + p i) x = _
  rw [mle_add,mle_const]
  grind

/-- A fixed 7-bit table may have zero entries at unused group addresses. -/
def combined (h m g : Nat) (z : K) (f : Bits g → Table K (h+m)) :
    Table K ((h+m)+g+1) :=
  mix ((h+m)+g) z (block (h+m) g (fun j => guardTable h m (f j)))

theorem combined_value (h m g : Nat) (z : K) (f : Bits g → Table K (h+m))
    (a : Vec K m) (b : Vec K h) (r : Vec K g) (w : K) :
    mle ((h+m)+g+1) (combined h m g z f) (w,plus (h+m) g r (plus h m a b)) =
    z + w * mle g (fun j => high h m a b (f j)) r := by
  rw [combined,mix_value,mle_block]
  simp only [guard_value]

theorem combined_nonzero (h m g : Nat) (z : K) (f : Bits g → Table K (h+m))
    (bad : z ≠ 0 ∨ ∃ j i, 2^m ≤ number (h+m) i ∧ f j i ≠ 0) :
    ∃ i, combined h m g z f i ≠ 0 := by
  by_cases hz : z=0
  · obtain ⟨j,i,hi,ne⟩ := bad.resolve_left (fun nonzero => nonzero hz)
    obtain ⟨k,hk⟩ := guard_nonzero h m (f j) ⟨i,hi,ne⟩
    refine ⟨(true,plus (h+m) g j k),?_⟩
    rw [combined,mix,block_at,hz]
    grind
  · exact ⟨(false,zeros ((h+m)+g)),hz⟩

/-- Thirty independent MLE coordinates and one independent scalar.
    The fixed 7-bit group table can be zero-padded from 72 to 128 slots. -/
theorem wallet_combined (z : K) (f : Bits 7 → Table K 23)
    (bad : z ≠ 0 ∨ ∃ j i, 2^17 ≤ number 23 i ∧ f j i ≠ 0) :
    zerosOn d 31 (combined 6 17 7 z f) * q d ≤ 31 * q d ^ 31 := by
  obtain ⟨i,hi⟩ := combined_nonzero 6 17 7 z f bad
  exact multilinear d 31 _ i hi

#print axioms positive
#print axioms guard_value
#print axioms column
#print axioms combined_value
#print axioms wallet_combined
#print axioms grid_size
#print axioms grid_all
#print axioms grid_once
#print axioms multilinear
end RankTwo.Transpose.DegreeCount
