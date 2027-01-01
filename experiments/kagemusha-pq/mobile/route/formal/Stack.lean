import Merged

/-!
Multilinear extension of a public table with four consecutive blocks.
The two selector coordinates have indices 20 and 21. Inside each block
the bits of the physical index are consumed in little-endian order.

All coefficients, sites and coordinates are arbitrary elements of one
field. The formulas evaluate public weights. They assume no commitment
or transcript properties and do not authenticate the associated values.
-/
namespace Gap.Stack
open Lean.Grind
open LowRank (Channel kernel)
variable {K : Type} [Field K]

/-- Concatenate two tables of width 2^n. -/
def join (n : Nat) (lo hi : Nat → K) (j : Nat) :=
  if j < 2^n then lo j else hi (j-2^n)

/-- Four blocks in physical order. Bit n is the low selector. -/
def four (n : Nat) (y z u v : Nat → K) :=
  join (n+1) (join n y z) (join n u v)

private theorem mle_congr (b : Nat → K) (n : Nat) (p q : Nat → K)
    (eq : ∀ j, j < 2^n → p j = q j) : mle b n p = mle b n q := by
  rw [←mle_eq,←mle_eq,dot_total,dot_total]
  apply total_congr
  intro j hj
  rw [eq j hj]

theorem join_mle (b : Nat → K) (n : Nat) (lo hi : Nat → K) :
    mle b (n+1) (join n lo hi) = (1-b n)*mle b n lo + b n*mle b n hi := by
  rw [mle]
  have l : mle b n (join n lo hi) = mle b n lo := by
    apply mle_congr
    intro j hj
    rw [join,if_pos hj]
  have h : (fun j => join n lo hi (2^n+j)) = hi := by
    funext j
    rw [join,if_neg (by omega),Nat.add_sub_cancel_left]
  rw [l,h]

theorem four_mle (b : Nat → K) (n : Nat) (y z u v : Nat → K) :
    mle b (n+2) (four n y z u v) =
      (1-b (n+1))*((1-b n)*mle b n y + b n*mle b n z) +
      b (n+1)*((1-b n)*mle b n u + b n*mle b n v) := by
  rw [four,join_mle,join_mle,join_mle]

private theorem scale (b : Nat → K) (n : Nat) (x : Nat → K) (d : K) :
    mle b n (fun j => d*x j) = d*mle b n x := by
  rw [←mle_eq,←mle_eq,dot_total,dot_total,←total_scaled]
  apply total_congr
  intro j _
  grind

private theorem plus (b : Nat → K) (n : Nat) (x y : Nat → K) :
    mle b n (fun j => x j + y j) = mle b n x + mle b n y := by
  induction n generalizing x y with
  | zero => rfl
  | succ n ih =>
    simp only [mle]
    rw [ih]
    rw [ih (fun j => x (2^n+j)) (fun j => y (2^n+j))]
    grind

private theorem zero (b : Nat → K) (n : Nat) : mle b n (fun _ => 0) = 0 := by
  induction n with
  | zero => rfl
  | succ n ih => rw [mle,ih]; grind

/-- Product from i=0 through n-1 of 1 + b_i (z^(2^i)-1). -/
def factors (b : Nat → K) (z : K) : Nat → K
  | 0 => 1
  | n+1 => factors b z n * (1 + b n * (z^(2^n : Nat) - 1))

/-- This form uses neither inversion nor a restriction to Boolean points. -/
theorem geometric (b : Nat → K) (z : K) (n : Nat) :
    mle b n (fun j => z^j) = factors b z n := by
  induction n with
  | zero => rw [mle,factors,Semiring.pow_zero]
  | succ n ih =>
    have h : (fun j : Nat => z^(2^n+j : Nat)) = (fun j : Nat => z^(2^n : Nat)*z^j) := by
      funext j
      rw [Semiring.pow_add]
    rw [mle,h,scale,ih,factors]
    grind

/-- For each of the three sites z, the first coefficient z.a is α_z.
    The strict-high component z.b is used only in the separate Y evaluator. -/
def U (σ : K) (u v t : Channel K) (j : Nat) :=
  σ*(u.a*u.t^j + v.a*v.t^j + t.a*t.t^j)

def V (σ ρ : K) (u v t : Channel K) (j : Nat) := ρ*U σ u v t j

def table (y : Nat → K) (σ ρ : K) (u v t : Channel K) :=
  four 20 y (fun _ => 0) (U σ u v t) (V σ ρ u v t)

def sum (b : Nat → K) (n : Nat) (u v t : Channel K) :=
  u.a*factors b u.t n + v.a*factors b v.t n + t.a*factors b t.t n

theorem upper (b : Nat → K) (n : Nat) (σ : K) (u v t : Channel K) :
    mle b n (U σ u v t) = σ*sum b n u v t := by
  unfold U sum
  rw [scale,plus,plus,scale,scale,scale,geometric,geometric,geometric]

/-- Bit 21 selects the two upper blocks. The low selector either
    suppresses the Y block or interpolates between U and ρU. -/
theorem extension (b y : Nat → K) (σ ρ : K) (u v t : Channel K) :
    mle b 22 (table y σ ρ u v t) =
      (1-b 21)*(1-b 20)*mle b 20 y +
      b 21 * σ * (1 + (ρ-1)*b 20) * sum b 20 u v t := by
  have hv : mle b 20 (V σ ρ u v t) = ρ*mle b 20 (U σ u v t) :=
    scale b 20 (U σ u v t) ρ
  rw [table,four_mle b 20,zero,hv,upper]
  grind

/-- Splitting the public and private arrays uses the same block boundaries. -/
theorem join_dot (n : Nat) (p q x y : Nat → K) :
    dot (join n p q) (join n x y) (2^(n+1)) =
      dot p x (2^n) + dot q y (2^n) := by
  rw [Nat.pow_succ,Nat.mul_two,dot_total,dot_total p,dot_total q,total_split]
  congr 1
  · apply total_congr
    intro j hj
    rw [join,join,if_pos hj,if_pos hj]
  · apply total_congr
    intro j _
    rw [join,join,if_neg (by omega),if_neg (by omega),Nat.add_sub_cancel_left]

theorem four_dot (n : Nat) (x0 x1 x2 x3 a0 a1 a2 a3 : Nat → K) :
    dot (four n x0 x1 x2 x3) (four n a0 a1 a2 a3) (2^(n+2)) =
      (dot x0 a0 (2^n) + dot x1 a1 (2^n)) +
      (dot x2 a2 (2^n) + dot x3 a3 (2^n)) := by
  rw [four,four,join_dot,join_dot,join_dot]

/-- Weighted sum of three evaluations of the coefficient vector x. -/
def reads (x : Nat → K) (m : Nat) (u v t : Channel K) :=
  u.a*ev (words x m) u.t + v.a*ev (words x m) v.t + t.a*ev (words x m) t.t

theorem upper_dot (x : Nat → K) (m : Nat) (σ : K) (u v t : Channel K) :
    dot x (U σ u v t) m = σ * reads x m u v t := by
  induction m with
  | zero => simp only [dot,reads,words,ev]; grind
  | succ m ih =>
    rw [dot,ih]
    simp only [U,reads,words,ev]
    grind

private theorem rest_dot (x p : Nat → K) (m : Nat) (d : K) :
    dot x (fun j => d*p j) m = d*dot x p m := by
  induction m with
  | zero => simp only [dot]; grind
  | succ m ih => rw [dot,dot,ih]; grind

private theorem zero_dot (x : Nat → K) (m : Nat) : dot x (fun _ => 0) m = 0 := by
  induction m with
  | zero => rfl
  | succ m ih => rw [dot,ih]; grind

/-- The second block has zero public weights. Consequently this identity
    is valid for any filler there and cannot enforce a required filler value. -/
theorem packing (y filler x z w : Nat → K) (σ ρ : K) (u v t : Channel K) :
    dot (four 20 y filler x z) (table w σ ρ u v t) (2^22) =
      dot y w (2^20) + σ*(reads x (2^20) u v t + ρ*reads z (2^20) u v t) := by
  have h : dot z (V σ ρ u v t) (2^20) = ρ*dot z (U σ u v t) (2^20) :=
    rest_dot z (U σ u v t) (2^20) ρ
  rw [table,four_dot 20,zero_dot,h,upper_dot,upper_dot]
  grind

/-- In the 64-entry local panel the lower half has the 29 arbitrary
    weights followed by three zeros. Offsets 32..35 and 36..39 hold
    the negative first four U and V weights. The remaining 24 are zero. -/
def patch (c : Nat → K) (σ ρ : K) (u v t : Channel K) :=
  join 5 (Panel.padded c)
    (join 4 (join 3 (join 2 (fun j => -U σ u v t j) (fun j => -V σ ρ u v t j))
      (fun _ => 0)) (fun _ => 0))

theorem patch_layout (c : Nat → K) (σ ρ : K) (u v t : Channel K)
    (j : Nat) (hj : j < 64) :
    patch c σ ρ u v t j =
      if j < 29 then c j else
      if 32 ≤ j ∧ j < 36 then -U σ u v t (j-32) else
      if 36 ≤ j ∧ j < 40 then -V σ ρ u v t (j-36) else 0 := by
  simp only [patch,join,Panel.padded,Nat.sub_sub]
  repeat' first | rfl | omega | split

private theorem opposite (b : Nat → K) (n : Nat) (x : Nat → K) :
    mle b n (fun j => -x j) = -mle b n x := by
  have eq : (fun j => -x j) = fun j => (-1)*x j := by funext j; grind
  rw [eq,scale]
  grind

def panelValue (b c : Nat → K) (σ ρ : K) (u v t : Channel K) :=
  (1-b 5)*mle b 5 (Panel.padded c) -
    b 5*(1-b 4)*(1-b 3)*σ*(1+(ρ-1)*b 2)*sum b 2 u v t

theorem patch_mle (b c : Nat → K) (σ ρ : K) (u v t : Channel K) :
    mle b 6 (patch c σ ρ u v t) = panelValue b c σ ρ u v t := by
  have hv : mle b 2 (V σ ρ u v t) = ρ*mle b 2 (U σ u v t) :=
    scale b 2 (U σ u v t) ρ
  rw [patch,join_mle,join_mle,join_mle,join_mle,zero,zero,
    opposite,opposite,hv,upper,panelValue]
  grind

/-- Only the arbitrary-panel projection is used. The lower 29 weights
    need not have any head or shifted-head factorization. -/
theorem merged (r b c : Nat → K) (σ ρ : K) (u v t : Channel K) :
    mle b 22 (table (Panel.put (kernel (chi r 20) 1 u v t) (patch c σ ρ u v t))
      σ ρ u v t) =
      (1-b 21)*(1-b 20)*Merged.project r b u v t (panelValue b c σ ρ u v t) +
      b 21 * σ * (1 + (ρ-1)*b 20) * sum b 20 u v t := by
  rw [extension,← Merged.replacement,patch_mle]

/-- Reduce a change on a contiguous subarray to the dot product of the
    local differences. The upper and lower untouched regions cancel. -/
private theorem interval (y old new : Nat → K) (m d n : Nat)
    (h : ∀ i, i < m ∨ m+d ≤ i → new i = old i) :
    dot y new (m+d+n) = dot y old (m+d+n) -
      dot (fun j => y (m+j)) (fun j => old (m+j) - new (m+j)) d := by
  let f := fun i => y i * old i
  let g := fun i => y i * new i
  have same : ∀ i, i < m ∨ m+d ≤ i → g i = f i := by
    intro i hi
    dsimp only [g,f]
    rw [h i hi]
  have left : total g m = total f m := total_congr m (fun i hi => same i (.inl hi))
  have right : total (fun j => g (m+d+j)) n = total (fun j => f (m+d+j)) n :=
    total_congr n (fun j _ => same _ (.inr (by omega)))
  have diff (k : Nat) :
      dot (fun j => y (m+j)) (fun j => old (m+j) - new (m+j)) k =
        total (fun j => f (m+j)) k - total (fun j => g (m+j)) k := by
    induction k with
    | zero => simp only [dot,total]; grind
    | succ k ih =>
      rw [dot,ih,total,total]
      dsimp only [f,g]
      grind
  rw [diff,dot_total,dot_total]
  change total g _ = total f _ - _
  rw [total_split g (m+d),total_split f (m+d),total_split g m,total_split f m,left,right]
  grind

/-- On the eight pad entries, remove exactly the first four U and V
    coefficients. No vacancy premise is needed to compare the two panels. -/
theorem pad_delta (x A L R w c : Nat → K) (σ ρ : K) (u v t : Channel K) :
    dot (Panel.Y x A L R) (Panel.put w (patch c σ ρ u v t)) (2^20) =
      dot (Panel.Y x A L R) (Panel.W w c) (2^20) -
        σ*(reads L 4 u v t + ρ*reads R 4 u v t) := by
  let m := Panel.base + 32
  let y := Panel.Y x A L R
  let old := Panel.W w c
  let new := Panel.put w (patch c σ ρ u v t)
  let diff := fun j => old (m+j) - new (m+j)
  have equal : ∀ i, i < m ∨ m+8 ≤ i → new i = old i := by
    intro i hi
    dsimp only [m] at hi
    dsimp only [old,new,Panel.W,Panel.put]
    split
    · rw [patch_layout _ _ _ _ _ _ _ (by omega),Panel.padded,
        if_neg (show ¬ (32 ≤ i-Panel.base ∧ i-Panel.base < 36) by omega),
        if_neg (show ¬ (36 ≤ i-Panel.base ∧ i-Panel.base < 40) by omega)]
    · rfl
  have row : ∀ j, j < 8 →
      y (m+j) * diff j = join 2 L R j * join 2 (U σ u v t) (V σ ρ u v t) j := by
    intro j hj
    dsimp only [y,diff,old,new,m,Panel.Y,Panel.W]
    rw [Nat.add_assoc,Panel.inside _ _ _ (by omega),Panel.inside _ _ _ (by omega),
      Panel.inside _ _ _ (by omega),patch_layout _ _ _ _ _ _ _ (by omega),
      Panel.data,Panel.padded,join,join]
    have nhead : ¬ (32+j < 29) := by omega
    by_cases lo : j < 4
    · have ls : 32 ≤ 32+j ∧ 32+j < 36 := by omega
      simp only [if_neg nhead,if_pos ls,if_pos lo,Nat.add_sub_cancel_left]
      grind
    · have ls : ¬ (32 ≤ 32+j ∧ 32+j < 36) := by omega
      have rs : 36 ≤ 32+j ∧ 32+j < 40 := by omega
      simp only [if_neg nhead,if_neg ls,if_pos rs,if_neg lo,show 32+j-36 = j-4 by omega]
      grind
  have restrict : dot (fun j => y (m+j)) diff 8 =
      dot (join 2 L R) (join 2 (U σ u v t) (V σ ρ u v t)) (2^(2+1)) := by
    rw [dot_total,dot_total]
    exact total_congr 8 row
  have right : dot R (V σ ρ u v t) (2^2) = ρ*dot R (U σ u v t) (2^2) :=
    rest_dot R (U σ u v t) (2^2) ρ
  rw [join_dot,right,upper_dot,upper_dot] at restrict
  have full : m+8+88 = 2^20 := by unfold m Panel.base; decide
  have e := interval y old new m 8 88 equal
  rw [full] at e
  change dot y new (2^20) = dot y old (2^20) - dot (fun j => y (m+j)) diff 8 at e
  change dot y new (2^20) = dot y old (2^20) - _
  rw [e,restrict]
  grind

/-- Pair all four blocks, preserving the original early read and
    subtracting the two pad polynomials in the late read. -/
theorem corrected (x A L R filler p q w c : Nat → K) (σ ρ : K)
    (u v t : Channel K) (blank : Panel.vacant x) :
    dot (four 20 (Panel.Y x A L R) filler p q)
      (table (Panel.put w (patch c σ ρ u v t)) σ ρ u v t) (2^22) =
      dot x w (2^20) + dot A c 29 +
      σ*((reads p (2^20) u v t - reads L 4 u v t) +
        ρ*(reads q (2^20) u v t - reads R 4 u v t)) := by
  rw [packing,pad_delta,Panel.packing _ _ _ _ _ _ blank]
  grind

end Gap.Stack
#print axioms Gap.Stack.join_mle
#print axioms Gap.Stack.four_mle
#print axioms Gap.Stack.geometric
#print axioms Gap.Stack.upper
#print axioms Gap.Stack.extension
#print axioms Gap.Stack.join_dot
#print axioms Gap.Stack.four_dot
#print axioms Gap.Stack.upper_dot
#print axioms Gap.Stack.packing
#print axioms Gap.Stack.patch_layout
#print axioms Gap.Stack.patch_mle
#print axioms Gap.Stack.merged
#print axioms Gap.Stack.pad_delta
#print axioms Gap.Stack.corrected
