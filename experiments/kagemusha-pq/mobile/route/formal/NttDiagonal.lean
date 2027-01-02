import StackDiagonal

/-!
Algebraic model of the radix-two DIF/DIT transforms in single.rs. A block of
length 2h is represented recursively as two blocks of length h. The child
root is the square of the parent root, doubling the exponent stride. Forward
and inverse use exactly the same frequency index with the parity branch
chosen by its highest bit. The inverse scale and root order are explicit
field hypotheses. No assumption on authentication enters these identities.
-/
namespace Gap.NttDiagonal
open Lean.Grind StackDiagonal
variable {K : Type} [Field K]

def root : Nat → K → Prop
  | 0, _ => True
  | k+1, r => r^(2^k : Nat) = -1 ∧ root k (r*r)

def site : Nat → K → Nat → K
  | 0, _, _ => 1
  | k+1, r, j =>
    if j < 2^k then site k (r*r) j else r * site k (r*r) (j-2^k)

def scale : Nat → K
  | 0 => 1
  | k+1 => 2*scale k

def front (x : Nat → K) (h i : Nat) := x i + x (h+i)
def back (x : Nat → K) (r : K) (h i : Nat) := (x i - x (h+i))*r^i

def forward : Nat → K → (Nat → K) → Nat → K
  | 0, _, x, _ => x 0
  | k+1, r, x, j =>
    if j < 2^k then forward k (r*r) (front x (2^k)) j
    else forward k (r*r) (back x r (2^k)) (j-2^k)

def undo (r : K) (h i : Nat) := if i = 0 then 1 else -r^(h-i)

def join (u v : Nat → K) (r : K) (h i : Nat) :=
  if i < h then u i + v i * undo r h i
  else u (i-h) - v (i-h) * undo r h (i-h)

def inverse : Nat → K → (Nat → K) → Nat → K
  | 0, _, y, _ => y 0
  | k+1, r, y, i =>
    join (inverse k (r*r) y) (inverse k (r*r) (fun j => y (2^k+j))) r (2^k) i

theorem stride (r : K) (i s : Nat) : (r^s * r^s)^i = r^(i*(s+s)) := by
  induction i with
  | zero => rw [Nat.zero_mul,Semiring.pow_zero,Semiring.pow_zero]
  | succ i ih =>
    rw [Semiring.pow_succ,ih,Nat.succ_mul,Semiring.pow_add,Semiring.pow_add]

theorem twiddle (r : K) (h i : Nat) (rh : r^h = -1) (hi : i < h) :
    undo r h i * r^i = 1 := by
  rw [undo]
  split
  · subst i; rw [Semiring.pow_zero]; grind
  · have eq : r^(h-i)*r^i = -1 := by
      rw [←Semiring.pow_add,Nat.sub_add_cancel (Nat.le_of_lt hi),rh]
    grind

theorem site_order (k : Nat) (r : K) (hr : root k r) (j : Nat) :
    (site k r j)^(2^k : Nat) = 1 := by
  induction k generalizing r j with
  | zero => rw [site,Nat.pow_zero,Semiring.pow_one]
  | succ k ih =>
    obtain ⟨top,sub⟩ := hr
    rw [site,Nat.pow_succ,Nat.mul_two,Semiring.pow_add]
    split
    · rw [ih _ sub]; grind
    · rw [CommSemiring.mul_pow,top,ih _ sub]; grind

private theorem sum_eval (x : Nat → K) (n : Nat) (z : K) :
    ev (words x n) z = total (fun i => x i * z^i) n := by
  induction n with
  | zero => rfl
  | succ n ih => rw [words,ev,ih,total]

private theorem plus (x y : Nat → K) (n : Nat) :
    total x n + total y n = total (fun i => x i + y i) n := by
  induction n with
  | zero => simp only [total]; grind
  | succ n ih => rw [total,total,total,← ih]; grind

private theorem block (x : Nat → K) (n : Nat) (z : K) :
    ev (words x (n+n)) z = total (fun i => x i*z^i + x (n+i)*z^(n+i)) n := by
  rw [sum_eval,total_split,plus]

private theorem even (x : Nat → K) (n : Nat) (z : K) (hz : z^n = 1) :
    ev (words x (n+n)) z = ev (words (front x n) n) z := by
  rw [block,sum_eval]
  apply total_congr
  intro i _
  rw [Semiring.pow_add,hz,front]
  grind

private theorem odd (x : Nat → K) (r : K) (n : Nat) (z : K)
    (hr : r^n = -1) (hz : z^n = 1) :
    ev (words x (n+n)) (r*z) = ev (words (back x r n) n) z := by
  rw [block,sum_eval]
  apply total_congr
  intro i _
  rw [Semiring.pow_add,CommSemiring.mul_pow,CommSemiring.mul_pow,hr,hz,back]
  grind

theorem forward_evaluation (k : Nat) (r : K) (hr : root k r) (x : Nat → K) (j : Nat) :
    forward k r x j = ev (words x (2^k)) (site k r j) := by
  induction k generalizing r x j with
  | zero => simp only [forward,site,words,ev,Semiring.pow_zero]; grind
  | succ k ih =>
    obtain ⟨top,sub⟩ := hr
    rw [forward,site,Nat.pow_succ,Nat.mul_two]
    split
    · rw [even _ _ _ (site_order _ _ sub _),ih _ sub]
    · rw [odd _ _ _ _ top (site_order _ _ sub _),ih _ sub]

private theorem scaled (x y : Nat → K) (n : Nat) (z c : K)
    (h : ∀ i, i < n → x i = c*y i) :
    ev (words x n) z = c * ev (words y n) z := by
  rw [sum_eval,sum_eval,←total_scaled]
  apply total_congr
  intro i hi
  rw [h _ hi]
  grind

theorem inverse_evaluation (k : Nat) (r : K) (hr : root k r) (y : Nat → K)
    (j : Nat) (hj : j < 2^k) :
    ev (words (inverse k r y) (2^k)) (site k r j) = scale k * y j := by
  induction k generalizing r y j with
  | zero =>
    rw [Nat.pow_zero] at hj
    rw [show j = 0 by omega]
    simp only [inverse,site,scale,words,ev,Semiring.pow_zero]
    grind
  | succ k ih =>
    obtain ⟨top,sub⟩ := hr
    rw [Nat.pow_succ,Nat.mul_two] at hj
    let h := 2^k
    let l := inverse k (r*r) y
    let v := inverse k (r*r) (fun i => y (2^k+i))
    have lo (i : Nat) (hi : i < h) : front (join l v r h) h i = 2*l i := by
      rw [front,join,if_pos hi,join,if_neg (by omega),Nat.add_sub_cancel_left]
      grind
    have up (i : Nat) (hi : i < h) : back (join l v r h) r h i = 2*v i := by
      rw [back,join,if_pos hi,join,if_neg (by omega),Nat.add_sub_cancel_left]
      have t : undo r h i * r^i = 1 := twiddle r h i top hi
      grind
    rw [site,Nat.pow_succ,Nat.mul_two,scale]
    change ev (words (join l v r h) (h+h)) _ = _
    split
    · rename_i lt
      rw [even _ _ _ (site_order _ _ sub _),scaled _ _ _ _ _ lo]
      unfold l h
      rw [ih _ sub _ _ lt]
      grind
    · rename_i ge
      rw [odd _ _ _ _ top (site_order _ _ sub _),scaled _ _ _ _ _ up]
      unfold v h
      rw [ih _ sub _ _ (by omega),Nat.add_sub_of_le (by omega)]
      grind

def output (k : Nat) (r : K) (y : Nat → K) (i : Nat) :=
  (scale k : K)⁻¹ * inverse k r y i

theorem recovery (k : Nat) (r : K) (hr : root k r) (hn : (scale k : K) ≠ 0)
    (y : Nat → K) (j : Nat) (hj : j < 2^k) :
    ev (words (output k r y) (2^k)) (site k r j) = y j := by
  rw [scaled (output k r y) (inverse k r y) _ _ (scale k : K)⁻¹ (fun _ _ => rfl),
    inverse_evaluation _ _ hr _ _ hj]
  have := Field.mul_inv_cancel hn
  grind

def sites (k : Nat) (r : K) := (List.range (2^k)).map (site k r)

/-- Inverse interpolation of a unit vector separates two frequencies. -/
theorem distinct (k : Nat) (r : K) (hr : root k r) (hn : (scale k : K) ≠ 0) :
    (0 :: sites k r).Nodup := by
  have ne : (1 : K) ≠ 0 := by
    intro e
    have := congrArg (fun t => t * scale k) e
    grind
  rw [List.nodup_cons]
  constructor
  · intro mem
    obtain ⟨j,_,e⟩ := List.mem_map.mp mem
    have h := site_order k r hr j
    have pos : 0 < 2^k := Nat.pow_pos (by decide)
    rw [e,show 2^k = 2^k-1+1 by omega,Semiring.pow_succ] at h
    grind
  · rw [sites,List.nodup_iff_pairwise_ne,List.pairwise_map]
    apply List.Pairwise.imp_of_mem _ (List.nodup_iff_pairwise_ne.mp List.nodup_range)
    intro i j hi hj diff eq
    let y := fun t => if i = t then (1:K) else 0
    have a := recovery k r hr hn y i (List.mem_range.mp hi)
    have b := recovery k r hr hn y j (List.mem_range.mp hj)
    rw [eq,b] at a
    simp only [y,if_neg diff,if_true] at a
    exact ne a.symm

def pad (x : Nat → K) (n i : Nat) := if i < n then x i else 0
def rev (w : Nat → K) (n i : Nat) := w (n-1-i)

private theorem padded (x : Nat → K) (n : Nat) (z : K) :
    ev (words (pad x n) (n+n)) z = ev (words x n) z := by
  rw [block,sum_eval]
  apply total_congr
  intro i hi
  rw [pad,if_pos hi,pad,if_neg (by omega)]
  grind

private theorem reverse_sum (f : Nat → K) (n : Nat) :
    total (fun i => f (n-1-i)) n = total f n := by
  induction n generalizing f with
  | zero => rfl
  | succ n ih =>
    rw [total, Nat.add_sub_cancel, Nat.sub_self]
    have h : total (fun i => f (n-i)) n = total (fun i => f (1+i)) n := by
      rw [← ih]
      apply total_congr
      intro i hi
      rw [show n-(n-1-i) = 1+i by omega]
    rw [h,show n+1 = 1+n by omega,total_split f 1 n,total,total]
    grind

theorem reversed (w : Nat → K) (n : Nat) (z : K) :
    ev (words (rev w n) n) z = ev (weights w n) z := by
  rw [sum_eval,StackDiagonal.reverse,←reverse_sum (fun i => w i*z^(n-1-i))]
  apply total_congr
  intro i hi
  rw [rev,show n-1-(n-1-i) = i by omega]

/-- A single channel of Convolution.accumulate with both high halves zero. -/
def channel (k n : Nat) (r : K) (x w : Nat → K) (j : Nat) :=
  forward k r (pad x n) j * forward k r (pad (rev w n) n) j

def spectrum (k n : Nat) (r : K) (b : Batch K) (j : Nat) :=
  channel k n r b.Y b.W0 j + channel k n r b.U b.W2 j + channel k n r b.V b.W3 j

def productBuffer (k n : Nat) (r : K) (b : Batch K) := output k r (spectrum k n r b)

/-- The inverse returns C/X, hence the extra site multiplier here. -/
theorem product_evaluation (k n : Nat) (size : 2^k = n+n) (r : K) (hr : root k r)
    (hn : (scale k : K) ≠ 0) (b : Batch K) (j : Nat) (hj : j < 2^k) :
    site k r j * ev (words (productBuffer k n r b) (n+n)) (site k r j) =
      b.read n (site k r j) := by
  have h := recovery k r hr hn (spectrum k n r b) j hj
  rw [size] at h
  rw [productBuffer,h]
  simp only [spectrum,channel,forward_evaluation _ _ hr,size,padded,reversed,Batch.read]
  grind

/-- Model the implicit zero before Rust poly[..n-1] and poly[n..2*n]. -/
def P (x : Nat → K) (i : Nat) := if i = 0 then 0 else x (i-1)
def Q (x : Nat → K) (n i : Nat) := x (n+i)

private theorem implicit_zero (x : Nat → K) (n : Nat) (z : K) :
    ev (words (P x) (n+1)) z = z * ev (words x n) z := by
  induction n with
  | zero => simp only [words,ev,P,if_true]; grind
  | succ n ih =>
    rw [words,ev,ih,words,ev,P,if_neg (Nat.succ_ne_zero _),Nat.add_sub_cancel,
      Semiring.pow_succ]
    grind

theorem halves (x : Nat → K) (n : Nat) (pos : 0 < n) (z : K) :
    z * ev (words x (n+n)) z = ev (words (P x) n) z +
      z^n*x (n-1) + z^(n+1)*ev (words (Q x n) n) z := by
  have h : ev (words x (n+n)) z =
      ev (words x n) z + z^n*ev (words (Q x n) n) z := by
    rw [block,sum_eval,sum_eval,←total_scaled,plus]
    apply total_congr
    intro i _
    rw [Q,Semiring.pow_add]
    grind
  rw [h,Semiring.pow_succ]
  cases n with
  | zero => omega
  | succ m =>
    rw [implicit_zero,words,ev,Nat.add_sub_cancel,Semiring.pow_succ]
    grind

theorem exact (k n : Nat) (size : 2^k = n+n) (r : K) (hr : root k r)
    (hn : (scale k : K) ≠ 0) (b : Batch K) :
    let x := productBuffer k n r b
    b.exactSplit n (P x) (Q x n) (x (n-1)) := by
  have pos : 0 < n := by
    have : 0 < 2^k := Nat.pow_pos (by decide)
    omega
  let x := productBuffer k n r b
  apply b.unrestricted n (distinct k r hr hn)
  · rw [sites,List.length_cons,List.length_map,List.length_range]
    omega
  · intro z hz
    rcases List.mem_cons.mp hz with rfl|mem
    · exact b.at_zero n pos (by rfl)
    obtain ⟨j,hj,rfl⟩ := List.mem_map.mp mem
    have got := product_evaluation k n size r hr hn b j (List.mem_range.mp hj)
    rw [Batch.pass,←got,halves _ n pos]
    grind

/-- One checked half-order identity for the top root suffices for every
    nested block, since the twiddle exponent stride doubles at each split. -/
theorem recursive_root (l : Nat) (r : K) (e : r^(2^l : Nat) = -1) :
    root (l+1) r := by
  induction l generalizing r with
  | zero => exact ⟨e,trivial⟩
  | succ l ih =>
    refine ⟨e,ih (r*r) ?_⟩
    rw [CommSemiring.mul_pow,←Semiring.pow_add,←Nat.mul_two,←Nat.pow_succ,e]

/-- The exact entries read by halves(), including the spare terminal word
    and the omitted low zero. This does not require any target check. -/
theorem layout (l : Nat) (r : K) (halfOrder : r^(2^l : Nat) = -1)
    (unit : (scale (l+1) : K) ≠ 0) (b : Batch K) :
    let n := 2^l
    let x := productBuffer (l+1) n r b
    x (n-1) = b.dots n ∧ x (2*n-1) = 0 ∧
    (∀ j, j < n-1 → x j = b.lower n (j+1)) ∧
    (∀ j, j < n → x (n+j) = b.upper n j) := by
  let n := 2^l
  let x := productBuffer (l+1) n r b
  have pos : 0 < n := Nat.pow_pos (by decide)
  have size : 2^(l+1) = n+n := by unfold n; rw [Nat.pow_succ,Nat.mul_two]
  obtain ⟨a,d,f⟩ := exact (l+1) n size r (recursive_root l r halfOrder) unit b
  change x (n-1) = b.dots n ∧ x (2*n-1) = 0 ∧ _
  refine ⟨a,?_,?_,f⟩
  · rw [show 2*n-1 = n+(n-1) by omega]
    exact (f (n-1) (by omega)).trans (b.ends n pos).2
  · intro j hj
    have low := d (j+1) (by omega)
    rw [P,if_neg (Nat.succ_ne_zero _),Nat.add_sub_cancel] at low
    exact low

/-- The normalization denominator is precisely the transform length
    interpreted in the field. -/
theorem normalization (k : Nat) : (scale k : K) = (2:K)^k := by
  induction k with
  | zero => rw [scale,Semiring.pow_zero]
  | succ k ih => rw [scale,ih,Semiring.pow_succ]; grind

private theorem twiddle_index (r : K) (s i : Nat) : (r^s)^i = r^(i*s) := by
  induction i with
  | zero => rw [Nat.zero_mul,Semiring.pow_zero,Semiring.pow_zero]
  | succ i ih => rw [Semiring.pow_succ,ih,Nat.succ_mul,Semiring.pow_add]

/-- At stage half-width h, step s and table length d=h*s, the
    global table indices in transform() match the local root r^s. -/
theorem lookup (r : K) (d h s i : Nat) (strideSize : h*s = d) (pos : 0 < s)
    (hi : i < h) :
    i*s < d ∧ (i*s ≠ 0 → d-i*s < d) ∧
    (r^s)^i = r^(i*s) ∧
    undo (r^s) h i = (if i*s = 0 then 1 else -r^(d-i*s)) := by
  have lt := Nat.mul_lt_mul_of_pos_right hi pos
  refine ⟨by omega, by omega, twiddle_index r s i, ?_⟩
  by_cases zero : i = 0
  · subst i; rw [undo,Nat.zero_mul,if_pos rfl,if_pos rfl]
  · have gt : 0 < i*s := Nat.mul_pos (by omega) pos
    rw [undo,if_neg zero,if_neg (by omega),twiddle_index,Nat.sub_mul,strideSize]

/-- The chunked reverse fill uses n=2^20, a 1024-word chunk and a
    reversed local index. -/
theorem chunk (i j : Nat) (hi : i < 1024) (hj : j < 1024) :
    let start := 1048576-(i+1)*1024
    let index := i*1024+(1023-j)
    index < 1048576 ∧ start+j < 1048576 ∧ start+j = 1048576-1-index := by
  dsimp only
  omega

/-- Fold the descending coefficient indices with an arbitrary starting
    accumulator. -/
def horner (x : Nat → K) (z : K) : Nat → K → K
  | 0, a => a
  | i+1, a => horner x z i (a*z+x i)

theorem horner_eval (x : Nat → K) (z : K) (n : Nat) (a : K) :
    horner x z n a = a*z^n + ev (words x n) z := by
  induction n generalizing a with
  | zero => rw [horner,Semiring.pow_zero,words,ev]; grind
  | succ n ih => rw [horner,ih,Semiring.pow_succ,words,ev]; grind

omit [Field K] in
private theorem word_eq (x y : Nat → K) (n : Nat) (e : ∀ j, j < n → x j = y j) :
    words x n = words y n := by
  induction n with
  | zero => rfl
  | succ n ih => rw [words,words,ih (by intros; apply e; omega),e n (by omega)]

/-- The independent Horner pass on the output slices returns the
    correct linear identity at every point, including zero. -/
theorem check (l : Nat) (r : K) (halfOrder : r^(2^l : Nat) = -1)
    (unit : (2:K)^(l+1) ≠ 0) (b : Batch K) (z : K) :
    let n := 2^l
    let x := productBuffer (l+1) n r b
    z * ev (weights b.W0 n) z * horner b.Y z n 0 +
    z * ev (weights b.W2 n) z * horner b.U z n 0 +
    z * ev (weights b.W3 n) z * horner b.V z n 0 -
    z * horner x z (n-1) 0 + (-z*z^n) * horner (Q x n) z n 0 = z^n * b.dots n := by
  let n := 2^l
  let x := productBuffer (l+1) n r b
  have pos : 0 < n := Nat.pow_pos (by decide)
  have size : 2^(l+1) = n+n := by unfold n; rw [Nat.pow_succ,Nat.mul_two]
  have norm : (scale (l+1) : K) ≠ 0 := by rw [normalization]; exact unit
  obtain ⟨_,lo,hi⟩ := exact (l+1) n size r (recursive_root l r halfOrder) norm b
  have good := b.honest n z
  have zero : ev (words (P x) n) z = z * ev (words x (n-1)) z := by
    have imp := implicit_zero x (n-1) z
    rw [Nat.sub_add_cancel (by omega)] at imp
    exact imp
  rw [Batch.pass,Batch.read,←word_eq (P x) _ _ lo,←word_eq (Q x n) _ _ hi,
    zero,Semiring.pow_succ] at good
  dsimp only
  simp only [horner_eval]
  unfold x n at good
  grind

end Gap.NttDiagonal
#print axioms Gap.NttDiagonal.stride
#print axioms Gap.NttDiagonal.twiddle
#print axioms Gap.NttDiagonal.site_order
#print axioms Gap.NttDiagonal.forward_evaluation
#print axioms Gap.NttDiagonal.inverse_evaluation
#print axioms Gap.NttDiagonal.recovery
#print axioms Gap.NttDiagonal.distinct
#print axioms Gap.NttDiagonal.reversed
#print axioms Gap.NttDiagonal.product_evaluation
#print axioms Gap.NttDiagonal.halves
#print axioms Gap.NttDiagonal.exact
#print axioms Gap.NttDiagonal.recursive_root
#print axioms Gap.NttDiagonal.layout
#print axioms Gap.NttDiagonal.normalization
#print axioms Gap.NttDiagonal.lookup
#print axioms Gap.NttDiagonal.chunk
#print axioms Gap.NttDiagonal.horner_eval
#print axioms Gap.NttDiagonal.check
