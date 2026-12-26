import Std

/-!
Algebra shared by the rotated FRI and joint WHIR experiments. These are
identities over a field. They assume the operands are the stated field
elements and do not idealize or model hashing, hiding or extraction.
-/

namespace Terminal
open Lean.Grind
variable {F : Type u} [Field F]

/-- Each public tensor projection is an inner product against a row
extended by zeros outside its designated block. -/
def weighted {ι : Type v} (cols : List ι) (w y : ι → F) :=
  (cols.map (fun i => w i * y i)).sum

def merged {ι : Type v} (rows : List (F × (ι → F))) (i : ι) :=
  (rows.map (fun rw => rw.1 * rw.2 i)).sum

theorem merge_rows {ι : Type v} (cols : List ι) (rows : List (F × (ι → F))) (y : ι → F) :
    weighted cols (merged rows) y =
      (rows.map (fun rw => rw.1 * weighted cols rw.2 y)).sum := by
  have distribute (s : F) (a b : ι → F) :
      weighted cols (fun i => s*a i+b i) y =
        s * weighted cols a y + weighted cols b y := by
    induction cols with
    | nil => simp [weighted]; grind
    | cons i tail ih =>
      simp only [weighted, List.map_cons, List.sum_cons] at ih ⊢
      grind
  induction rows with
  | nil =>
    clear distribute
    simp only [List.map_nil, List.sum_nil]
    induction cols with
    | nil => rfl
    | cons i tail ih =>
      simp only [weighted, merged, List.map_cons, List.sum_cons, List.map_nil, List.sum_nil] at ih ⊢
      grind
  | cons h tail ih =>
    have add : merged (h::tail) = fun i => h.1*h.2 i + merged tail i := by
      funext i
      simp [merged]
    rw [add, distribute, ih, List.map_cons, List.sum_cons]

/-- Fold adjacent entries, starting with the low bit. -/
def lerp (a b r : F) := a + r * (b - a)

/-- A single adjacent pair from each of the two vectors. -/
structure Pair (F : Type u) where
  a : F
  b : F
  u : F
  v : F

/-- A degree-at-most-two polynomial in ascending coefficient order. -/
structure Poly (F : Type u) where
  lo : F
  mid : F
  hi : F

def Poly.atPoint (p : Poly F) (r : F) := p.lo + r * (p.mid + r * p.hi)

def Pair.product (p : Pair F) (r : F) := lerp p.a p.b r * lerp p.u p.v r

/-- The three values accumulated in the 38-wire gate. -/
def Pair.accumulate (p : Pair F) (c : Poly F) : Poly F :=
  let low := p.a * p.u
  let high := (p.b - p.a) * (p.v - p.u)
  ⟨c.lo + low, c.mid + (p.b * p.v - low - high), c.hi + high⟩

theorem paired_row (p : Pair F) (c : Poly F) (r : F) :
    (p.accumulate c).atPoint r = c.atPoint r + p.product r := by
  unfold Pair.accumulate Poly.atPoint Pair.product lerp
  grind

theorem linear_term (a b u v : F) :
    b * v - a * u - (b - a) * (v - u) = a * (v - u) + (b - a) * u := by
  grind

def coefficients (xs : List (Pair F)) : Poly F :=
  xs.foldl (fun c p => p.accumulate c) ⟨0,0,0⟩

def foldedProduct (xs : List (Pair F)) (r : F) : F :=
  (xs.map (fun p => p.product r)).sum

theorem round_eval (xs : List (Pair F)) (r : F) :
    (coefficients xs).atPoint r = foldedProduct xs r := by
  have aux (c : Poly F) :
      (xs.foldl (fun c p => p.accumulate c) c).atPoint r =
        c.atPoint r + foldedProduct xs r := by
    induction xs generalizing c with
    | nil => simp [foldedProduct] <;> grind
    | cons p ps ih =>
      rw [List.foldl_cons, ih, paired_row]
      simp only [foldedProduct, List.map_cons, List.sum_cons]
      grind
  unfold coefficients
  rw [aux]
  simp [Poly.atPoint] <;> grind

/-- Previous sumcheck claim and the two endpoints of the next polynomial. -/
theorem round_endpoints (xs : List (Pair F)) :
    let c := coefficients xs
    c.lo + c.lo + c.mid + c.hi = (xs.map (fun p => p.a*p.u + p.b*p.v)).sum := by
  have h : foldedProduct xs 0 + foldedProduct xs 1 =
      (xs.map (fun p => p.a*p.u + p.b*p.v)).sum := by
    induction xs with
    | nil => simp [foldedProduct] <;> grind
    | cons p ps ih =>
      simp only [foldedProduct, List.map_cons, List.sum_cons, Pair.product, lerp] at ih ⊢
      grind
  rw [← round_eval, ← round_eval] at h
  unfold Poly.atPoint at h
  grind

/-- The vectors are stored in zipped order. No padding is used at a
nonterminal round on the wallet's power-of-two input. -/
def pairs : List (F × F) → List (Pair F)
  | [] => []
  | [(a,u)] => [⟨a,0,u,0⟩]
  | (a,u) :: (b,v) :: xs => ⟨a,b,u,v⟩ :: pairs xs

def dot (xs : List (F × F)) := (xs.map (fun z => z.1*z.2)).sum

def next (xs : List (F × F)) (r : F) :=
  (pairs xs).map fun p => (lerp p.a p.b r, lerp p.u p.v r)

theorem pairing_sum (xs : List (F × F)) :
    ((pairs xs).map (fun p => p.a*p.u + p.b*p.v)).sum = dot xs := by
  match xs with
  | [] => rfl
  | [(a,u)] => simp [pairs, dot]; grind
  | (a,u) :: (b,v) :: rest =>
    rw [pairs, List.map_cons, List.sum_cons, pairing_sum rest]
    simp only [dot, List.map_cons, List.sum_cons]
    grind

theorem count_pairs (xs : List (F × F)) :
    (pairs xs).length = (xs.length + 1) / 2 := by
  match xs with
  | [] => simp [pairs]
  | [(a,u)] => simp [pairs]
  | (a,u) :: (b,v) :: rest =>
    rw [pairs, List.length_cons, count_pairs rest]
    simp only [List.length_cons]
    omega

/-- A transcript with all round polynomials derived from the public
vectors, checked for the given sequence of field challenges. -/
def rounds (xs : List (F × F)) (claim : F) : List F → Prop
  | [] => claim = dot xs
  | r :: rs =>
    let c := coefficients (pairs xs)
    claim = c.lo + c.lo + c.mid + c.hi ∧
      rounds (next xs r) (c.atPoint r) rs

theorem all_rounds (xs : List (F × F)) (claim : F) (rs : List F) :
    rounds xs claim rs ↔ claim = dot xs := by
  induction rs generalizing xs claim with
  | nil => rfl
  | cons r rs ih =>
    have hv : foldedProduct (pairs xs) r = dot (next xs r) := by
      simp [dot, next, foldedProduct, Pair.product, Function.comp_def]
    have he := round_endpoints (pairs xs)
    rw [pairing_sum] at he
    simp only [rounds, ih, round_eval, hv, he, and_true]

theorem terminal_size (xs : List (F × F)) (rs : List F) (size : xs.length = 2^rs.length) :
    (rs.foldl next xs).length = 1 := by
  induction rs generalizing xs with
  | nil => simpa using size
  | cons r rs ih =>
    simp only [List.foldl_cons]
    apply ih
    simp only [next, List.length_map, count_pairs, size, List.length_cons, Nat.pow_succ]
    omega

theorem seven_bits (xs : List (F × F)) (rs : List F)
    (width : xs.length = 128) (steps : rs.length = 7) :
    (rs.foldl next xs).length = 1 := by
  apply terminal_size
  rw [steps, width]

/-- Low-axis-first Boolean equality weight for a column number. -/
def eqWeight : List F → Nat → F
  | [], _ => 1
  | r :: rs, j => (if j % 2 = 0 then 1-r else r) * eqWeight rs (j / 2)

/-- The contribution of the second vector to the explicit multilinear sum. -/
def expanded (rs : List F) (j : Nat) : List (F × F) → F
  | [] => 0
  | (_, y) :: rest => eqWeight rs j * y + expanded rs (j+1) rest

theorem one_axis (xs : List (F × F)) (rs : List F) (r : F) (j : Nat) :
    expanded (r::rs) (2*j) xs = expanded rs j (next xs r) := by
  have even : eqWeight (r::rs) (2*j) = (1-r) * eqWeight rs j := by
    rw [eqWeight, if_pos (by omega), show 2*j/2 = j by omega]
  have odd : eqWeight (r::rs) (2*j+1) = r * eqWeight rs j := by
    rw [eqWeight, if_neg (by omega), show (2*j+1)/2 = j by omega]
  match xs with
  | [] => simp [next, pairs, expanded]
  | [(a,u)] => simp [next, pairs, expanded, even, lerp]; grind
  | (a,u) :: (b,v) :: tail =>
    have ih := one_axis tail rs r (j+1)
    simp only [next, pairs, List.map_cons, expanded, even, odd, lerp]
    rw [show 2*j+1+1 = 2*(j+1) by omega, ih]
    unfold next lerp
    grind

theorem multilinear_decision (xs : List (F × F)) (rs : List F) (size : xs.length = 2^rs.length) :
    ∃ w, rs.foldl next xs = [(w, expanded rs 0 xs)] := by
  have shift (ys : List (F × F)) : expanded rs 0 ys = expanded [] 0 (rs.foldl next ys) := by
    clear size xs
    induction rs generalizing ys with
    | nil => rfl
    | cons r rs ih =>
      have h := one_axis ys rs r 0
      simpa only [Nat.mul_zero, List.foldl_cons] using h.trans (ih (next ys r))
  have k := terminal_size xs rs size
  rw [shift xs]
  cases h : rs.foldl next xs with
  | nil => simp [h] at k
  | cons p ps =>
    cases p with
    | mk a b =>
      have empty : ps = [] := by simpa [h] using k
      subst ps
      refine ⟨a, ?_⟩
      simp [expanded, eqWeight]
      grind

/-- Explicit even/odd split at the lowest coefficient bit. -/
inductive Columns (F : Type u) : Nat → Type u where
  | leaf (a : F) : Columns F 0
  | node {n : Nat} (even odd : Columns F n) : Columns F (n+1)

namespace Columns
variable {n : Nat}

def eval (x : F) : {n : Nat} → Columns F n → F
  | _, .leaf a => a
  | _, .node l r => eval (x*x) l + x * eval (x*x) r

/-- Coefficient k is multiplied by c times g to the power k. -/
def twist (c g : F) : {n : Nat} → Columns F n → Columns F n
  | _, .leaf a => .leaf (c*a)
  | _, .node l r => .node (twist c (g*g) l) (twist (c*g) (g*g) r)

theorem rotation (p : Columns F n) (c g x : F) :
    eval x (twist c g p) = c * eval (g*x) p := by
  induction p generalizing c g x with
  | leaf a => rfl
  | node l r ihl ihr =>
    simp only [twist, eval, ihl, ihr]
    rw [show g*g*(x*x) = g*x*(g*x) by grind]
    grind

def scale (x : F) : Nat → F
  | 0 => 1
  | k+1 => (1+x) * scale (x*x) k

def squarePow (x : F) : Nat → F
  | 0 => x
  | k+1 => squarePow (x*x) k

theorem geometric (x : F) (k : Nat) :
    (x-1)*scale x k = squarePow x k - 1 := by
  induction k generalizing x with
  | zero => simp [squarePow, scale] <;> grind
  | succ k ih =>
    simp only [squarePow, scale]
    rw [← ih]
    grind

def multilinear (x : F) : {n : Nat} → Columns F n → F
  | _, .leaf a => a
  | _, .node l r => lerp (multilinear (x*x) l) (multilinear (x*x) r) (x/(1+x))

theorem normalize (p : Columns F n) (x : F) (valid : squarePow x n ≠ 1) :
    scale x n * multilinear x p = eval x p := by
  induction p generalizing x with
  | leaf a => simp [scale, multilinear, eval] <;> grind
  | @node k l r ihl ihr =>
    have h : 1+x ≠ 0 := by
      have hs := geometric x (k+1)
      simp only [scale] at hs
      grind
    have hv : squarePow (x*x) k ≠ 1 := valid
    simp only [scale, multilinear, eval, lerp]
    rw [← ihl (x*x) hv, ← ihr (x*x) hv]
    have cancel : x/(1+x)*(1+x) = x := by grind
    grind

theorem shifted_normalization (p : Columns F n) (g x : F) (valid : squarePow x n ≠ 1) :
    scale x n * multilinear x (twist 1 g p) = eval (g*x) p := by
  rw [normalize _ x valid, rotation]
  grind
end Columns

/-- The two appended forms share the same inverse scale. -/
theorem split (u v s : F) : (u+v)*s - v*s = u*s := by grind

/-- The dual accumulators are exactly the value of the augmented
linear form on every row, including the shifted pair. -/
theorem transpose_row {ι : Type v} (cols : List ι) (p w y : ι → F) (t : F) :
    weighted cols (fun i => p i + t*w i) y =
      weighted cols p y + t * weighted cols w y := by
  induction cols with
  | nil => simp [weighted]; grind
  | cons i tail ih =>
    simp only [weighted, List.map_cons, List.sum_cons] at ih ⊢
    grind

/-- FRI combines the shifted batch after adding one claim to each batch. -/
theorem transpose (a p q u v : F) :
    ((p + a^126 * u) * a^3 + (q + a^2 * v)) =
      a^3*p + q + a^129*u + a^2*v := by
  grind

def bit (x : Bool) : F := if x then 1 else 0
def orient (x : Bool) (a b : F) := if x then (b,a) else (a,b)

/-- Both children are connected. The ordered hash inputs agree in all
four combinations of the two constrained direction bits. -/
theorem shared_root (a b : F) (s t : Bool) :
    let d := (bit t : F) - bit s
    let f := d*d
    orient t (a + f*(b-a)) (b - f*(b-a)) = orient s a b := by
  cases s <;> cases t <;> simp [orient,bit] <;> grind

end Terminal
