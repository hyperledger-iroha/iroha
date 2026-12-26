import RoundCount

/-!
Exact finite sample space after the guard rejection in fold.rs.
An ordered tuple is counted once if the scalar is nonzero and all
thirty other coordinates are neither zero nor one. The next two
draws range independently over the entire alphabet. Plans select their
messages before each next draw. Acceptance is terminal equality.
-/
namespace Conditioned
open Setup Lean.Grind RankTwo.Transpose.DegreeCount RoundCount PadRounds
open scoped Classical

variable {K : Type} [Field K]

/-- The product passed to the inverse operation in prepare. -/
def denominator : (n : Nat) → K → Vec K n → K
  | 0, w, _ => w
  | n+1, w, (x,t) => denominator n (w * (x * (1-x))) t

noncomputable def scalar (w : K) := decide (w ≠ 0)
noncomputable def coordinate (x : K) := decide (x ≠ 0 ∧ x ≠ 1)
noncomputable def coords : (n : Nat) → Vec K n → Bool
  | 0, _ => true
  | n+1, (x,t) => coordinate x && coords n t

noncomputable def keep (n : Nat) (v : Vec K (n+1)) : Bool :=
  scalar v.1 && coords n v.2

theorem exact_product (n : Nat) (w : K) (x : Vec K n) :
    denominator n w x ≠ 0 ↔ w ≠ 0 ∧ coords n x = true := by
  induction n generalizing w with
  | zero => simp [denominator,coords]
  | succ n ih =>
    obtain ⟨r,t⟩ := x
    rw [denominator,ih,coords]
    simp only [Bool.and_eq_true,coordinate,decide_eq_true_eq]
    grind

theorem coords_plus (m n : Nat) (x : Vec K n) (y : Vec K m) :
    coords (m+n) (plus m n x y) = (coords n x && coords m y) := by
  induction n with
  | zero => simp [plus,coords]
  | succ n ih =>
    obtain ⟨r,x⟩ := x
    change coords ((m+n)+1) (r,plus m n x y) = (coords (n+1) (r,x) && coords m y)
    rw [coords,coords,ih,Bool.and_assoc]

/-- DegreeCount places the scalar and group coordinates first. The Rust
    stream puts the 23 degree coordinates first and the scalar last. -/
theorem fold_order (w : K) (r : Vec K 7) (x : Vec K 23) :
    keep 30 (w,plus 23 7 r x) = true ↔
    denominator 30 w (plus 7 23 x r) ≠ 0 := by
  rw [exact_product]
  change (scalar w && coords (23+7) (plus 23 7 r x)) = true ↔
    w ≠ 0 ∧ coords (7+23) (plus 7 23 x r) = true
  rw [coords_plus,coords_plus,Bool.and_comm (coords 7 r)]
  simp only [Bool.and_eq_true,scalar,decide_eq_true_eq]

variable (d : Alphabet K)

private theorem count_letters (xs : List K) :
    xs.countP scalar + xs.count 0 = xs.length ∧
    xs.countP coordinate + xs.count 0 + xs.count 1 = xs.length := by
  induction xs with
  | nil => simp
  | cons x xs ih =>
    rw [List.countP_cons,List.countP_cons,List.count_cons,List.count_cons,List.length_cons]
    simp only [scalar,coordinate,decide_eq_true_eq,beq_iff_eq]
    have ne : (0:K) ≠ 1 := Field.zero_ne_one
    by_cases a : x=0 <;> by_cases b : x=1 <;> grind

theorem letters :
    d.elems.countP scalar = q d - 1 ∧ d.elems.countP coordinate = q d - 2 := by
  have h := count_letters d.elems
  rw [d.once.count,d.once.count,if_pos (d.all 0),if_pos (d.all 1)] at h
  unfold q
  omega

omit [Field K] in
private theorem cartesian (n : Nat) (p : K → Bool) (v : Vec K n → Bool) :
    (grid d (n+1)).countP (fun x => p x.1 && v x.2) =
      d.elems.countP p * (grid d n).countP v := by
  have pairs (xs : List (Vec K n)) :
      (xs.flatMap (fun t => d.elems.map (fun x => (x,t)))).countP
        (fun x : K × Vec K n => p x.1 && v x.2) =
      d.elems.countP p * xs.countP v := by
    induction xs with
    | nil => simp
    | cons t ts ih =>
      rw [List.flatMap_cons,List.countP_append,List.countP_map,ih,List.countP_cons,Nat.mul_add]
      cases h : v t <;> simp [Function.comp_def,h,Nat.add_comm]
  exact pairs (grid d n)

theorem count_coords (n : Nat) :
    (grid d n).countP (coords n) = (q d-2)^n := by
  induction n with
  | zero => simp [grid,coords]
  | succ n ih =>
    change (grid d (n+1)).countP (fun v => coordinate v.1 && coords n v.2) = _
    rw [cartesian,ih,(letters d).2,Nat.pow_succ,Nat.mul_comm]

/-- Exactly the tuples retained by the inverse operation. -/
noncomputable def accepted := (grid d 31).filter (keep 30)

/-- Cardinality of the conditioned guard alphabet. -/
def A (q : Nat) := (q-1) * (q-2)^30

theorem accepted_size : (accepted d).length = A (q d) := by
  unfold accepted
  rw [← List.countP_eq_length_filter]
  exact (cartesian d 30 scalar (coords 30)).trans (by
    rw [count_coords,(letters d).1]; rfl)

theorem accepted_once : (accepted d).Nodup := (grid_once d 31).filter _

theorem accepted_iff (v : Vec K 31) :
    v ∈ accepted d ↔ denominator 30 v.1 v.2 ≠ 0 := by
  rw [accepted,List.mem_filter,exact_product]
  simp only [grid_all,true_and,keep,Bool.and_eq_true,scalar,decide_eq_true_eq]

/-- Size of the complete finite experiment, including both projection rounds. -/
def samples (q : Nat) := A q * q^2

/-- One retained guard tuple and two independent, unrestricted coordinates. -/
theorem sample_size : (accepted d).length * (grid d 2).length = samples (q d) := by
  rw [accepted_size,grid_size]
  rfl

theorem positive_samples {q : Nat} (hq : 2 < q) : 0 < samples q :=
  Nat.mul_pos (Nat.mul_pos (Nat.sub_pos_of_lt (by omega))
    (Nat.pow_pos (Nat.sub_pos_of_lt hq))) (Nat.pow_pos (by omega))

/-- At each history the next two quadratic messages are fixed before the
    common independent challenge. Their continuations may use that draw. -/
def residual : (n : Nat) → Plan K n → Plan K n → Plan K n
  | 0, _, _ => .done
  | n+1, .ask p f, .ask r g =>
    .ask (p.1-r.1,p.2-r.2) (fun x => residual n (f x) (g x))

/-- Count only exact equality of the two terminal field values. Every
    entry of the full alphabet is visited at each of the two projection draws. -/
noncomputable def compareAt :
    (n : Nat) → Plan K n → Plan K n → K → K → Nat
  | 0, _, _, s, t => if s=t then 1 else 0
  | n+1, .ask p f, .ask r g, s, t =>
      over (fun x => compareAt n (f x) (g x) (foldAt s p x) (foldAt t r x)) d.elems

theorem compare_residual (n : Nat) (p r : Plan K n) (s t : K) :
    compareAt d n p r s t = matchesAt d n (residual n p r) (s-t) := by
  induction n generalizing s t with
  | zero =>
    cases p
    cases r
    rw [compareAt,residual,matchesAt]
    split <;> split <;> grind
  | succ n ih =>
    cases p with
    | ask a f =>
      cases r with
      | ask b g =>
        rw [compareAt,residual,matchesAt]
        congr 1
        funext x
        rw [ih,difference]

/-- Either side may adapt to the entire retained guard tuple. -/
structure Experiment (K : Type) where
  left : Vec K 31 → K
  right : Vec K 31 → K
  first : Vec K 31 → Plan K 2
  second : Vec K 31 → Plan K 2

variable (e : Experiment K)

noncomputable def hits (v : Vec K 31) : Nat :=
  compareAt d 2 (e.first v) (e.second v) (e.left v) (e.right v)

noncomputable def equalCount : Nat :=
  over (hits d e) (accepted d)

/-- A fixed Boolean table determines the initial discrepancy on every
    retained tuple. Only the later messages may be chosen adaptively. -/
def fixed (f : Table K 31) : Prop :=
  ∀ v ∈ accepted d, e.left v - e.right v = mle 31 f v

private theorem single (f : Table K 31) (h : fixed d e f)
    (v : Vec K 31) (hv : v ∈ accepted d) :
    hits d e v * q d ≤ 4 * q d ^ 2 +
      (if decide (mle 31 f v = 0) then 1 else 0) * q d ^ 3 := by
  rw [hits,compare_residual,h v hv]
  by_cases hz : mle 31 f v = 0
  · rw [if_pos (decide_eq_true hz),Nat.one_mul,Nat.pow_succ (q d) 2]
    exact Nat.le_trans (Nat.mul_le_mul_right _ (RoundCount.all d 2 _ _))
      (Nat.le_add_left _ _)
  · rw [if_neg (by simp [hz]),Nat.zero_mul,Nat.add_zero]
    exact two_rounds d _ _ hz

private theorem total_bound (f : Table K 31) (h : fixed d e f)
    (xs : List (Vec K 31)) (subset : ∀ v ∈ xs, v ∈ accepted d) :
    over (hits d e) xs * q d ≤ xs.length * (4 * q d ^ 2) +
      xs.countP (fun v => decide (mle 31 f v = 0)) * q d ^ 3 := by
  induction xs with
  | nil => simp [over]
  | cons v xs ih =>
    have step := single d e f h v (subset v List.mem_cons_self)
    have tail := ih (fun w hw => subset w (List.mem_cons_of_mem v hw))
    rw [over,List.length_cons,List.countP_cons,Nat.add_mul,Nat.succ_mul,Nat.add_mul]
    omega

/-- The accepted sample space has A(q)·q^2 elements. The numerator of
    the initial exceptional fraction can only shrink under filtering. -/
theorem conditioned (f : Table K 31) (h : fixed d e f)
    (nonzero : ∃ i, f i ≠ 0) :
    equalCount d e * q d ≤ (4 * A (q d) + 31 * q d ^ 31) * q d ^ 2 := by
  obtain ⟨i,hi⟩ := nonzero
  let p := fun v => decide (mle 31 f v = 0)
  have before : (accepted d).countP p ≤ zerosOn d 31 f :=
    List.Sublist.countP_le List.filter_sublist
  have after := Nat.le_trans (Nat.mul_le_mul_right (q d) before) (multilinear d 31 f i hi)
  have res := total_bound d e f h (accepted d) (fun _ hy => hy)
  rw [accepted_size] at res
  apply Nat.le_trans res
  rw [Nat.add_mul,Nat.mul_comm 4 (A (q d)),Nat.mul_assoc (A (q d)) 4]
  apply Nat.add_le_add_left
  rw [Nat.pow_succ (q d) 2,Nat.mul_comm (q d ^ 2),← Nat.mul_assoc]
  exact Nat.mul_le_mul_right _ after

/-- The sampled shape used in fold.rs, with seven group coordinates,
    twenty-three degree coordinates and an independent mixing scalar. -/
theorem wallet (z : K) (f : Bits 7 → Table K 23)
    (initial : fixed d e (combined 6 17 7 z f))
    (bad : z ≠ 0 ∨ ∃ j i, 2^17 ≤ number 23 i ∧ f j i ≠ 0) :
    equalCount d e * q d ≤ (4 * A (q d) + 31 * q d ^ 31) * q d ^ 2 :=
  conditioned d e _ initial (combined_nonzero 6 17 7 z f bad)

/-- Numerical specialization of the cardinality only. -/
def order : Nat := (0xffffffff00000001)^2

theorem order_arithmetic : 2 < order ∧ 31 * order^31 ≤ 32 * A order := by
  decide +kernel

theorem extension (z : K) (f : Bits 7 → Table K 23)
    (size : q d = order) (initial : fixed d e (combined 6 17 7 z f))
    (bad : z ≠ 0 ∨ ∃ j i, 2^17 ≤ number 23 i ∧ f j i ≠ 0) :
    0 < samples (q d) ∧ equalCount d e * q d ≤ 36 * samples (q d) := by
  have bound := wallet d e z f initial bad
  rw [size] at bound ⊢
  refine ⟨positive_samples order_arithmetic.1,Nat.le_trans bound ?_⟩
  rw [samples,← Nat.mul_assoc]
  apply Nat.mul_le_mul_right
  have := order_arithmetic.2
  omega

#print axioms compare_residual
#print axioms conditioned
#print axioms wallet
#print axioms order_arithmetic
#print axioms extension
#print axioms fold_order
#print axioms accepted_size
#print axioms accepted_once
#print axioms accepted_iff
#print axioms sample_size
#print axioms positive_samples
end Conditioned
