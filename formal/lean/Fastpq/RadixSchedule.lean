import Fastpq.RadixTransform

/-! The CPU transform swaps bit-reversed positions, finishes the small stages
inside each 4096-word cache block, then performs the wider stages on the whole
slice. Words and field values share the same indexing and update schedule. -/

-- Rust: crates/fastpq_prover/src/cyclotomic.rs::pub fn size(&self)
-- Rust: crates/fastpq_prover/src/cyclotomic.rs::pub fn fft(values:
-- Rust: crates/fastpq_prover/src/cyclotomic.rs::const BLOCK_ROWS:
-- Rust: crates/fastpq_prover/src/cyclotomic.rs::fn bit_reverse(
-- Rust: crates/fastpq_prover/src/cyclotomic.rs::fn transform(
-- Rust: crates/fastpq_prover/src/cyclotomic.rs::fn normalizing_stage(
-- Rust: crates/fastpq_prover/src/cyclotomic.rs::fn stage(

namespace Fastpq.RadixSchedule

variable {A : Type u} {B : Type v}

def reverseIndex (bits i : Nat) := (BitVec.ofNat bits i).reverse.toNat

theorem reverseIndex_lt (bits i : Nat) : reverseIndex bits i < 2^bits :=
  BitVec.isLt _

theorem reverseIndex_involutive {bits i : Nat} (hi : i < 2^bits) :
    reverseIndex bits (reverseIndex bits i) = i := by
  simp [reverseIndex, BitVec.ofNat_toNat, Nat.mod_eq_of_lt hi]

private theorem reverse_halves (k j : Nat) (hj : j < 2^k) :
    reverseIndex (k+1) j = 2 * reverseIndex k j ∧
    reverseIndex (k+1) (2^k+j) = 2 * reverseIndex k j + 1 := by
  have low : j < 2^(k+1) := by rw [Nat.pow_succ]; omega
  have high : 2^k+j < 2^(k+1) := by rw [Nat.pow_succ]; omega
  have trunc : BitVec.ofNat k (2^k+j) = BitVec.ofNat k j := by
    apply BitVec.eq_of_toNat_eq
    simp
  simp only [reverseIndex]
  conv => lhs; lhs; rw [← BitVec.concat_reverse_setWidth_msb_eq_reverse]
  conv => rhs; lhs; rw [← BitVec.concat_reverse_setWidth_msb_eq_reverse]
  simp [BitVec.toNat_concat, BitVec.msb_eq_decide, Nat.mod_eq_of_lt low,
    Nat.mod_eq_of_lt high, Nat.not_le_of_lt hj, trunc, Nat.mul_comm]

/-- On a valid index, `usize::reverse_bits() >> (usize::BITS-log_size)`
returns exactly the reversal of the low domain bits. -/
theorem native_partner (word bits i : Nat) (hw : bits ≤ word) (hi : i < 2^bits) :
    ((BitVec.ofNat word i).reverse >>> (word-bits)).toNat = reverseIndex bits i := by
  have pad (n : Nat) : reverseIndex (bits+n) i = reverseIndex bits i * 2^n := by
    induction n with
    | zero => simp
    | succ n ih =>
      have small := Nat.lt_of_lt_of_le hi
        (Nat.pow_le_pow_right Nat.zero_lt_two (Nat.le_add_right bits n))
      rw [← Nat.add_assoc, (reverse_halves (bits+n) i small).1, ih, Nat.pow_succ]
      ac_rfl
  have padded := pad (word-bits)
  rw [Nat.add_sub_of_le hw] at padded
  change ((BitVec.ofNat word i).reverse >>> (word-bits)).toNat = _
  rw [BitVec.toNat_ushiftRight, Nat.shiftRight_eq_div_pow]
  change reverseIndex word i / 2^(word-bits) = _
  rw [padded, Nat.mul_div_cancel _ (Nat.two_pow_pos _)]

/-- Each loop iteration swaps precisely the smaller member of a reversal pair. -/
def swapLoop (p : Nat → Nat) (v : Nat → A) : Nat → Nat → A
  | 0 => v
  | n+1 => fun i =>
    let prev := swapLoop p v n
    if n < p n then
      if i = n then prev (p n) else if i = p n then prev n else prev i
    else prev i

private theorem swap_prefix (p : Nat → Nat) (v : Nat → A) (size : Nat)
    (closed : ∀ i < size, p i < size) (inv : ∀ i < size, p (p i) = i)
    (n : Nat) (hn : n ≤ size) (i : Nat) (hi : i < size) :
    swapLoop p v n i =
      if (i<n ∧ i<p i) ∨ (p i<n ∧ p i<i) then v (p i) else v i := by
  induction n generalizing i with
  | zero => simp [swapLoop]
  | succ n ih =>
    have h := ih (by omega) i hi
    have hn' : n < size := by omega
    have h1 := ih (by omega) n hn'
    have h2 := ih (by omega) (p n) (closed n hn')
    have hi' := inv i hi
    have hn'' := inv n hn'
    simp only [swapLoop]
    split <;> repeat' split
    all_goals grind

theorem bit_reverse_read (bits : Nat) (v : Nat → A) {i : Nat} (hi : i < 2^bits) :
    swapLoop (reverseIndex bits) v (2^bits) i = v (reverseIndex bits i) := by
  rw [swap_prefix _ _ _ (fun j _ => reverseIndex_lt bits j)
    (fun _ hj => reverseIndex_involutive hj) _ (Nat.le_refl _) _ hi]
  have := reverseIndex_lt bits i
  split <;> grind

/-- The first stage accepts arbitrary representatives; later stages index the root table. -/
structure Ops (A : Type u) where
  first : A → A → A × A
  pair : Nat → A → A → A × A

/-- Execute the first `count` writes of the Rust zip of the two disjoint halves. -/
def zipLoop (half : Nat) (op : Nat → A → A → A × A) (v : Nat → A) : Nat → Nat → A
  | 0 => v
  | n+1 => fun i =>
    let prev := zipLoop half op v n
    let pair := op n (prev n) (prev (half+n))
    if i=n then pair.1 else if i=half+n then pair.2 else prev i

private theorem zip_prefix (half : Nat) (op : Nat → A → A → A × A) (v : Nat → A)
    (n : Nat) (hn : n ≤ half) (j : Nat) (hj : j < half) :
    zipLoop half op v n j = (if j<n then (op j (v j) (v (half+j))).1 else v j) ∧
    zipLoop half op v n (half+j) =
      (if j<n then (op j (v j) (v (half+j))).2 else v (half+j)) := by
  induction n generalizing j with
  | zero => simp [zipLoop]
  | succ n ih =>
    have hn' : n < half := by omega
    have h := ih (by omega) j hj
    have h' := ih (by omega) n hn'
    by_cases eq : j = n
    · subst j
      simp [zipLoop, h', show half≠0 by omega]
    · simp [zipLoop, eq, show j ≠ half+n by omega, show half+j ≠ n by omega,
        h, show (j<n+1) ↔ (j<n) by omega]

def combine (ops : Ops A) (total k j : Nat) : A → A → A × A :=
  if k = 0 then ops.first else ops.pair (j * 2^(total-(k+1)))

/-- The power-form stride equals the integer quotient in the Rust stage. -/
theorem stage_stride (total k : Nat) (h : k+1 ≤ total) :
    2^total / 2^(k+1) = 2^(total-(k+1)) := Nat.pow_div h Nat.zero_lt_two

theorem root_index_lt (total k j : Nat) (h : k+1 ≤ total) (hj : j < 2^k) :
    j * 2^(total-(k+1)) < 2^(total-1) := by
  have bound := Nat.mul_lt_mul_of_pos_right hj (Nat.two_pow_pos (total-(k+1)))
  rwa [← Nat.pow_add, show k+(total-(k+1))=total-1 by omega] at bound

theorem cache_block_rows (bits : Nat) : 2^(min bits 12) = min (2^bits) 4096 := by
  by_cases h : bits ≤ 12
  · rw [Nat.min_eq_left h, Nat.min_eq_left]
    exact Nat.pow_le_pow_right Nat.zero_lt_two h
  · have h' : 12 ≤ bits := by omega
    rw [Nat.min_eq_right h', Nat.min_eq_right]
    exact Nat.pow_le_pow_right Nat.zero_lt_two h'

/-- At a given index, `chunks_exact_mut(width)` selects this disjoint slice.
The local loop performs every ordered pair write in that slice. -/
def stage (ops : Ops A) (total k : Nat) (v : Nat → A) (i : Nat) : A :=
  let width := 2^(k+1)
  zipLoop (2^k) (combine ops total k)
    (fun j => v (i / width * width + j)) (2^k) (i % width)

private theorem aligned (w q i : Nat) (hi : i<w) :
    (q*w+i)/w = q ∧ (q*w+i)%w = i := by
  rw [Nat.add_comm]
  simp [Nat.add_mul_div_right, show 0<w by omega, Nat.div_eq_of_lt hi, Nat.mod_eq_of_lt hi]

private theorem stage_read (ops : Ops A) (total k q j : Nat) (v : Nat → A)
    (hj : j < 2^k) :
    let base := q*2^(k+1)
    let p := combine ops total k j (v (base+j)) (v (base+(2^k+j)))
    stage ops total k v (base+j) = p.1 ∧
      stage ops total k v (base+(2^k+j)) = p.2 := by
  have lo : j < 2^(k+1) := by rw [Nat.pow_succ]; omega
  have hi : 2^k+j < 2^(k+1) := by rw [Nat.pow_succ]; omega
  simp only [stage, (aligned _ q _ lo).1, (aligned _ q _ lo).2,
    (aligned _ q _ hi).1, (aligned _ q _ hi).2]
  simpa [hj] using zip_prefix (2^k) (combine ops total k)
    (fun t => v (q*2^(k+1)+t)) (2^k) (Nat.le_refl _) j hj

/-- Consecutive doubling widths starting at `2^(start+1)`. -/
def levels (ops : Ops A) (total start : Nat) : Nat → (Nat → A) → Nat → A
  | 0, v => v
  | n+1, v => stage ops total (start+n) (levels ops total start n v)

/-- Functional reading of one contiguous transform block after its first k stages. -/
def tree (ops : Ops A) (total : Nat) : Nat → (Nat → A) → Nat → Nat → A
  | 0, v, base, _ => v base
  | k+1, v, base, i =>
    let j := i % 2^k
    let p := combine ops total k j (tree ops total k v base j)
      (tree ops total k v (base+2^k) j)
    if i < 2^k then p.1 else p.2

private theorem levels_read (ops : Ops A) (total k : Nat) (v : Nat → A)
    (q i : Nat) (hi : i < 2^k) :
    levels ops total 0 k v (q*2^k+i) = tree ops total k v (q*2^k) i := by
  induction k generalizing q i with
  | zero => have : i = 0 := by simpa using hi
            simp [levels, tree, this]
  | succ k ih =>
    let h := 2^k
    have hp : 0 < h := Nat.two_pow_pos _
    have hw : 2^(k+1) = 2*h := by simp [h, Nat.pow_succ, Nat.mul_comm]
    have base : q*2^(k+1) = (2*q)*h := by rw [hw]; simp [Nat.mul_assoc, Nat.mul_comm]
    have next : q*2^(k+1)+h = (2*q+1)*h := by rw [base, Nat.add_mul, Nat.one_mul]
    have halves (j : Nat) (hj : j<h) := stage_read ops total k q j (levels ops total 0 k v) hj
    have lo (j : Nat) (hj : j<h) :
        levels ops total 0 k v (q*2^(k+1)+j) = tree ops total k v (q*2^(k+1)) j := by
      rw [base]; exact ih _ _ hj
    have up (j : Nat) (hj : j<h) :
        levels ops total 0 k v (q*2^(k+1)+(h+j)) = tree ops total k v (q*2^(k+1)+h) j := by
      rw [← Nat.add_assoc, next]; exact ih _ _ hj
    by_cases hl : i < h
    · simpa [levels, tree, hl, Nat.mod_eq_of_lt hl, lo _ hl, up _ hl, h] using (halves i hl).1
    · let j := i-h
      have hj : j<h := by dsimp [j]; rw [hw] at hi; omega
      have ij : i=h+j := by dsimp [j]; omega
      have md : i%h=j := by rw [ij]; simp [Nat.mod_eq_of_lt hj]
      simp only [levels, Nat.zero_add]
      rw [show q*2^(k+1)+i = q*2^(k+1)+(h+j) by rw [← ij], (halves j hj).2]
      simp only [tree, show ¬i<2^k from hl, if_false, show i%2^k=j from md]
      rw [lo _ hj, up _ hj]


private theorem tree_shift (ops : Ops A) (total k base off i : Nat) (v : Nat → A) :
    tree ops total k (fun j => v (base+j)) off i = tree ops total k v (base+off) i := by
  induction k generalizing off i with
  | zero => rfl
  | succ k ih => simp only [tree, ih, Nat.add_assoc]

/-- Early stages run to completion separately on each cache block. -/
def blocked (ops : Ops A) (total bits : Nat) (v : Nat → A) (i : Nat) : A :=
  let width := 2^bits
  levels ops total 0 bits (fun j => v (i/width*width+j)) (i%width)

private theorem blocked_eq (ops : Ops A) (total bits : Nat) (v : Nat → A) :
    blocked ops total bits v = levels ops total 0 bits v := by
  funext i
  let w := 2^bits
  let q := i/w
  let j := i%w
  have hj : j<w := Nat.mod_lt _ (Nat.two_pow_pos _)
  have eq : q*w+j=i := Nat.div_add_mod' _ _
  have localRead := levels_read ops total bits (fun t => v (q*w+t)) 0 j hj
  have globalRead := levels_read ops total bits v q j hj
  simp only [Nat.zero_mul, Nat.zero_add, tree_shift, Nat.add_zero] at localRead
  exact localRead.trans (eq ▸ globalRead.symm)

private theorem levels_append (ops : Ops A) (total start a b : Nat) (v : Nat → A) :
    levels ops total (start+a) b (levels ops total start a v) =
      levels ops total start (a+b) v := by
  induction b with
  | zero => rfl
  | succ b ih => simp only [levels, ih, Nat.add_assoc]; rfl

/-- The Rust cache-block split and the subsequent whole-slice sweeps. -/
def run (bits : Nat) (ops : Ops A) (v : Nat → A) : Nat → A :=
  let small := min bits 12
  let permuted := swapLoop (reverseIndex bits) v (2^bits)
  levels ops bits small (bits-small) (blocked ops bits small permuted)

private theorem run_tree (bits : Nat) (ops : Ops A) (v : Nat → A)
    {i : Nat} (hi : i<2^bits) :
    run bits ops v i = tree ops bits bits (swapLoop (reverseIndex bits) v (2^bits)) 0 i := by
  let small := min bits 12
  have hs : small ≤ bits := Nat.min_le_left _ _
  unfold run
  rw [blocked_eq]
  have eq := levels_append ops bits 0 small (bits-small)
    (swapLoop (reverseIndex bits) v (2^bits))
  simp only [Nat.zero_add, Nat.add_sub_of_le hs] at eq
  rw [eq]
  simpa using levels_read ops bits bits (swapLoop (reverseIndex bits) v (2^bits)) 0 i hi

/-- A compatible pair of word/field kernels transports across every Rust stage. -/
theorem run_map (bits : Nat) (ops : Ops A) (dest : Ops B) (f : A → B)
    (first : ∀ a b, Prod.map f f (ops.first a b) = dest.first (f a) (f b))
    (pair : ∀ t a b, Prod.map f f (ops.pair t a b) = dest.pair t (f a) (f b))
    (v : Nat → A) (i : Nat) (hi : i<2^bits) :
    f (run bits ops v i) = run bits dest (fun j => f (v j)) i := by
  rw [run_tree _ _ _ hi, run_tree _ _ _ hi]
  let s := swapLoop (reverseIndex bits) v (2^bits)
  let t := swapLoop (reverseIndex bits) (fun j => f (v j)) (2^bits)
  have trans (k base j : Nat) (bound : base+2^k ≤ 2^bits) :
      f (tree ops bits k s base j) = tree dest bits k t base j := by
    induction k generalizing base j with
    | zero =>
      have hb : base<2^bits := by simpa using bound
      simp [tree, s, t, bit_reverse_read _ _ hb]
    | succ k ih =>
      rw [Nat.pow_succ] at bound
      have low := ih base (j%2^k) (by omega)
      have high := ih (base+2^k) (j%2^k) (by omega)
      have inter (a b : A) : Prod.map f f (combine ops bits k (j%2^k) a b) =
          combine dest bits k (j%2^k) (f a) (f b) := by
        by_cases hk : k=0 <;> simp [combine, hk, first, pair]
      simp only [tree]
      rw [← low, ← high, ← inter]
      split <;> rfl
  exact trans bits 0 i (by simp)

open Lean.Grind
variable {F : Type u} [Field F]

def fieldOps (root : F) : Ops F where
  first a b := (a+b, a-b)
  pair t a b := (a + b*root^t, a - b*root^t)

def transform (bits : Nat) (root : F) := run bits (fieldOps root)

private theorem power_power (x : F) (m n : Nat) : (x^m)^n = x^(m*n) := by
  induction n with
  | zero => simp [Semiring.pow_zero]
  | succ n ih => rw [Semiring.pow_succ, Nat.mul_succ, Semiring.pow_add, ih]

private theorem tree_field (total k : Nat) (hk : k≤total) (root : F) (v w : Nat → F)
    (base i : Nat) (source : ∀ j<2^k, w (base+j) = v (reverseIndex k j))
    (hi : i<2^k) :
    tree (fieldOps root) total k w base i =
      RadixTransform.radix k (root^(2^(total-k))) v i := by
  induction k generalizing base i v with
  | zero =>
    have eq := source 0 (by decide)
    simpa [tree, RadixTransform.radix, reverseIndex] using eq
  | succ k ih =>
    let j := i % 2^k
    have hj : j<2^k := Nat.mod_lt _ (Nat.two_pow_pos _)
    have lo := ih (by omega) (fun t => v (2*t)) base j (by
      intro a ha
      have lt : a<2^(k+1) := by rw [Nat.pow_succ]; omega
      rw [source a lt, (reverse_halves k a ha).1]) hj
    have up := ih (by omega) (fun t => v (2*t+1)) (base+2^k) j (by
      intro a ha
      have lt : 2^k+a<2^(k+1) := by rw [Nat.pow_succ]; omega
      rw [Nat.add_assoc, source _ lt, (reverse_halves k a ha).2]) hj
    have square : (root^(2^(total-(k+1))))^2 = root^(2^(total-k)) := by
      rw [power_power, ← Nat.pow_succ, show (total-(k+1)).succ=total-k by omega]
    have twiddle : (root^(2^(total-(k+1))))^j = root^(j*2^(total-(k+1))) := by
      rw [power_power, Nat.mul_comm]
    simp only [tree, RadixTransform.radix, square]
    change (if i<2^k then _ else _) = (if i<2^k then _ else _)
    dsimp only [j] at lo up twiddle
    rw [lo, up]
    by_cases hz : k=0
    · subst k
      simp [combine, fieldOps, Nat.mod_one, Semiring.pow_zero, Semiring.mul_one]
    · simp only [combine, hz, if_false, fieldOps, twiddle]

/-- At every output the tiled, in-place schedule implements the recursive radix-two transform. -/
theorem transform_eq_radix (bits : Nat) (root : F) (v : Nat → F) (i : Nat)
    (hi : i < 2^bits) :
    transform bits root v i = RadixTransform.radix bits root v i := by
  unfold transform
  rw [run_tree _ _ _ hi]
  simpa [Semiring.pow_one] using tree_field bits bits (Nat.le_refl _) root v
    (swapLoop (reverseIndex bits) v (2^bits)) 0 i
    (fun j hj => by simpa using bit_reverse_read bits v hj) hi

/-- Exact execution of `while len <= limit { stage(...); len <<= 1; }`.
The step records that the native unsigned shift produces the full doubled width. -/
inductive WidthLoop (wordBits limit : Nat) : Nat → Nat → Nat → Prop where
  | done {width} (exitGuard : limit < width) (fits : width < 2^wordBits) :
      WidthLoop wordBits limit width 0 width
  | step {width steps final} (guard : width ≤ limit)
      (shift : ((BitVec.ofNat wordBits width) <<< (1 : Nat)).toNat = 2*width)
      (tail : WidthLoop wordBits limit (2*width) steps final) :
      WidthLoop wordBits limit width (steps+1) final

private theorem native_double (wordBits n : Nat) (fits : 2*n < 2^wordBits) :
    ((BitVec.ofNat wordBits n) <<< (1 : Nat)).toNat = 2*n := by
  have bound : n < 2^wordBits := by omega
  simp [BitVec.toNat_shiftLeft, Nat.shiftLeft_eq, Nat.mod_eq_of_lt bound,
    Nat.mul_comm n 2, Nat.mod_eq_of_lt fits]

private theorem width_loop (wordBits stop start count : Nat) (ends : start+count=stop+1)
    (fits : 2^(stop+1) < 2^wordBits) :
    WidthLoop wordBits (2^stop) (2^start) count (2^(stop+1)) := by
  induction count generalizing start with
  | zero =>
    have hs : start = stop+1 := by omega
    subst start
    exact .done (Nat.pow_lt_pow_right (by decide) (by omega)) fits
  | succ count ih =>
    have here : start ≤ stop := by omega
    have next := Nat.lt_of_le_of_lt (Nat.pow_le_pow_right Nat.zero_lt_two
      (show start+1 ≤ stop+1 by omega)) fits
    have double : 2^(start+1) = 2*2^start := Nat.pow_add_one'
    apply WidthLoop.step (Nat.pow_le_pow_right Nat.zero_lt_two here)
    · apply native_double
      rwa [← double]
    · rw [← double]
      exact ih (start+1) (by omega)

/-- A valid native slice contains eight bytes per u64 and at most isize::MAX
bytes. For a nontrivial transform this bounds every width including the first
failed guard after the final shift. `levels` runs one normalizing stage, the
remaining local stages, and exactly the indicated whole-slice stages. -/
theorem transform_terminates (wordBits bits : Nat) (nontrivial : 1 ≤ bits)
    (bytes : 8 * 2^bits ≤ 2^(wordBits-1)-1) :
    let small := min bits 12
    bits < wordBits ∧
    ((BitVec.ofNat wordBits 1) <<< bits).toNat = 2^bits ∧
    WidthLoop wordBits (2^small) 4 (small-1) (2^(small+1)) ∧
    ((BitVec.ofNat wordBits (2^small)) <<< (1 : Nat)).toNat = 2^(small+1) ∧
    WidthLoop wordBits (2^bits) (2^(small+1)) (bits-small) (2^(bits+1)) ∧
    1 + (small-1) + (bits-small) = bits := by
  let small := min bits 12
  have hs : small ≤ bits := Nat.min_le_left _ _
  have hs1 : 1 ≤ small := Nat.le_min.mpr ⟨nontrivial, by decide⟩
  have top := Nat.pow_le_pow_right Nat.zero_lt_two (show wordBits-1 ≤ wordBits by omega)
  have pos := Nat.two_pow_pos (wordBits-1)
  have fits : 2^(bits+1) < 2^wordBits := by rw [Nat.pow_succ]; omega
  have rowFits : 2^bits < 2^wordBits := by rw [Nat.pow_succ] at fits; omega
  have hb : bits < wordBits := Nat.lt_of_not_ge (fun le =>
    Nat.not_le_of_lt rowFits (Nat.pow_le_pow_right Nat.zero_lt_two le))
  have firstFits : 2^(small+1) < 2^wordBits :=
    Nat.lt_of_le_of_lt (Nat.pow_le_pow_right Nat.zero_lt_two (by omega : small+1 ≤ bits+1)) fits
  refine ⟨hb, ?_, width_loop wordBits small 2 (small-1) (by omega) firstFits, ?_,
    width_loop wordBits bits (small+1) (bits-small) (by omega) fits, by omega⟩
  · have one : 1 < 2^wordBits := Nat.lt_of_le_of_lt (Nat.two_pow_pos bits) rowFits
    simp [BitVec.toNat_shiftLeft, Nat.shiftLeft_eq, Nat.mod_eq_of_lt one, Nat.mod_eq_of_lt rowFits]
  · rw [Nat.pow_add_one']
    exact native_double _ _ (by rwa [← Nat.pow_add_one'])

/-- A one-word FFT returns before the first swap or stage. -/
theorem one_word (ops : Ops A) (v : Nat → A) : run 0 ops v 0 = v 0 := rfl

end Fastpq.RadixSchedule
