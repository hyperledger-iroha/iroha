import Fastpq.QuerySampler

/-! Count raw round-ten tapes. A canonical quota failure is a rejection even
when the eligible prefix would otherwise suffice. The proof therefore bounds
the actual decoder from above by a process which may stop at discovery 77. -/

-- Rust: crates/fastpq_isi/src/compact_challenge.rs::fn decode(&self)
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::const QUERY_COUNT:
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::const QUERY_CANDIDATES:
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::const QUERY_RAW_WORDS:
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::const LDE_ROWS:

namespace Fastpq.Security.Sampling
open Fastpq.QuerySampler

/-- Raw words are sampled independently, with one history for every tape. -/
def tapes (alphabet : List Nat) : Nat → List (List Nat)
  | 0 => [[]]
  | n+1 => alphabet.flatMap fun x => (tapes alphabet n).map (x :: ·)

private theorem copies (p : Nat → Bool) (d r : Nat) :
    (List.range (r*d)).countP (fun x => p (x % d)) =
      r * (List.range d).countP p := by
  induction r with
  | zero => simp
  | succ r ih =>
    rw [Nat.succ_mul, List.range_add, List.countP_append, ih, List.countP_map, Nat.succ_mul]
    congr 1
    apply List.countP_congr
    intro i mem
    simp [Nat.mul_add_mod_self_right, Nat.mod_eq_of_lt (List.mem_range.mp mem)]

private def eligible (p : Nat → Bool) (x : Nat) : Bool :=
  decide (x < limit) && p (x % domain)

private theorem multiplicity (p : Nat → Bool) :
    (List.range (2^64)).countP (eligible p) =
      2199023255040 * (List.range domain).countP p := by
  have cutoff : limit = 2199023255040 * domain := by decide
  have extent : (2:Nat)^64 = limit + 4294967296 := by decide
  rw [extent, List.range_add, List.countP_append, List.countP_map]
  have h : (List.range 4294967296).countP (eligible p ∘ (limit + ·)) = 0 := by
    apply List.countP_eq_zero.mpr
    intro x _
    simp [eligible]; omega
  rw [h, Nat.add_zero, ← copies, ← cutoff]
  apply List.countP_congr
  intro x mem
  simp [eligible, List.mem_range.mp mem]

/-- Each new eligible discovery removes one surviving position. Its weight
is six. A repeat costs one and a new non-survivor costs zero. -/
private theorem head_bound (xs : List Nat) (live good : Nat → Bool) (z : Nat → Nat)
    (a : Nat) (ratio : 6 * xs.countP good ≤ xs.countP live)
    (step : ∀ x, z x + (if live x then a else 0) ≤ a + (if good x then 6*a else 0)) :
    (xs.map z).sum ≤ xs.length * a := by
  have aux (ys : List Nat) :
      (ys.map z).sum + ys.countP live * a ≤ ys.length * a + 6 * ys.countP good * a := by
    induction ys with
    | nil => simp
    | cons x ys ih =>
      simp only [List.map_cons, List.sum_cons, List.countP_cons, List.length_cons,
        Nat.mul_add, Nat.add_mul, Nat.succ_mul]
      rw [Nat.mul_assoc 6] at ih
      have hx := step x
      cases h : live x <;> cases g : good x <;> simp [h,g] at hx ⊢ <;> omega
  have b := Nat.mul_le_mul_right a ratio
  have c := aux xs
  omega

private def picks (n m : Nat) (live : Nat → Bool) (raw : List Nat) :=
  choose n (((((candidates raw).take m).filter (· < limit)).map
    (· % domain)).filter live)

private def win (p : Nat → Bool) (n m : Nat) (live : Nat → Bool) (raw : List Nat) :=
  ((picks n m live raw).map (·.all p)).getD false

private def remove (live : Nat → Bool) (i j : Nat) : Bool :=
  !(j == i) && live j

private theorem next (p live : Nat → Bool) (n m x : Nat) (raw : List Nat) :
    win p (n+1) (m+1) live (x :: raw) =
    if eligible live x then
      p (x % domain) && win p n m (remove live (x % domain)) raw
    else win p (n+1) (if x < modulus then m else m+1) live raw := by
  have le : limit ≤ modulus := Nat.sub_le _ _
  by_cases l : x < limit
  · have lt : x < modulus := by omega
    cases a : live (x % domain)
    · simp [win, picks, eligible, candidates, l, lt, a]
    · simp only [win, picks, eligible, candidates, l, lt, decide_true, List.filter_cons_of_pos,
        List.take_succ_cons, List.map_cons, a, Bool.true_and, if_true, choose,
        List.filter_filter]
      unfold remove
      generalize choose n _ = v
      cases v <;> simp
  · by_cases lt : x < modulus <;> simp [win, picks, eligible, candidates, l, lt]

private theorem ratio_remove (xs : List Nat) (p live : Nat → Bool) (i : Nat)
    (h : 6 * xs.countP (fun j => live j && p j) ≤ xs.countP live) (hi : p i = true) :
    6 * xs.countP (fun j => remove live i j && p j) ≤ xs.countP (remove live i) := by
  have aux (ys : List Nat) :
      ys.countP (fun j => remove live i j && p j) + ys.countP live =
      ys.countP (fun j => live j && p j) + ys.countP (remove live i) := by
    induction ys with
    | nil => simp
    | cons j ys ih =>
      simp only [List.countP_cons]
      by_cases eq : j = i
      · subst j
        simp only [remove, hi, beq_self_eq_true, Bool.not_true, Bool.false_and,
          Bool.and_true, Bool.false_eq_true, ↓reduceIte] at ih ⊢
        omega
      · simp only [remove, beq_eq_false_iff_ne.mpr eq, Bool.not_false, Bool.true_and] at ih ⊢
        omega
  have sub (ys : List Nat) : ys.countP (remove live i) ≤ ys.countP live := by
    induction ys with
    | nil => simp
    | cons j ys ih =>
      simp only [List.countP_cons]
      cases e : live j <;> simp [remove,e] <;> first | omega | split <;> omega
  have := aux xs
  have := sub xs
  omega

private theorem sum_scale (xs : List Nat) (c : Nat) (f : Nat → Nat) :
    c * (xs.map f).sum = (xs.map (fun x => c * f x)).sum := by
  induction xs with
  | nil => simp
  | cons x xs ih => simp [Nat.mul_add, ih]

private theorem sum_const (xs : List Nat) (c : Nat) :
    (xs.map (fun _ => c)).sum = xs.length*c := by
  induction xs with
  | nil => simp
  | cons x xs ih => simp [ih, Nat.succ_mul, Nat.add_comm]

abbrev rawTapes (n : Nat) := tapes (List.range (2^64)) n

theorem size (n : Nat) : (rawTapes n).length = (2^64)^n := by
  induction n with
  | zero => rfl
  | succ n ih =>
    change ((List.range (2^64)).flatMap (fun x => (rawTapes n).map (x :: ·))).length = _
    rw [List.length_flatMap]
    simp only [List.length_map, sum_const, List.length_range, ih, Nat.pow_succ]
    exact Nat.mul_comm _ _

theorem positive : 0 < (rawTapes 93).length := by
  rw [size]
  exact Nat.pow_pos (by decide)

private theorem tail_bound (p : Nat → Bool) (r n m : Nat) (live : Nat → Bool)
    (ratio : 6 * (List.range domain).countP (fun j => live j && p j) ≤
      (List.range domain).countP live) :
    6^n * (rawTapes r).countP (win p n m live) ≤ (rawTapes r).length := by
  induction r generalizing n m live with
  | zero =>
    cases n <;> simp [rawTapes, tapes, win, picks, candidates, choose]
  | succ r ih =>
    cases n with
    | zero => simp [List.countP_le_length]
    | succ n =>
      cases m with
      | zero =>
        have nil : (rawTapes (r+1)).countP (win p (n+1) 0 live) = 0 :=
          List.countP_eq_zero.mpr (by intro x _; simp [win, picks, choose])
        rw [nil, Nat.mul_zero]
        exact Nat.zero_le _
      | succ m =>
        change 6^(n+1) * (((List.range (2^64)).flatMap
          (fun x => (rawTapes r).map (x :: ·))).countP _) ≤
          ((List.range (2^64)).flatMap (fun x => (rawTapes r).map (x :: ·))).length
        rw [List.countP_flatMap, sum_scale, List.length_flatMap]
        simp only [Function.comp_apply, List.length_map, sum_const, List.countP_map]
        apply head_bound _ (eligible live) (eligible (fun j => live j && p j))
        · rw [multiplicity, multiplicity, Nat.mul_left_comm]
          exact Nat.mul_le_mul_left _ ratio
        intro x
        have eq : (win p (n+1) (m+1) live ∘ (x :: ·)) =
            fun t => if eligible live x then
              p (x % domain) && win p n m (remove live (x % domain)) t
            else win p (n+1) (if x < modulus then m else m+1) live t :=
          funext (next p live n m x)
        rw [eq]
        have test : eligible (fun j => live j && p j) x =
            (eligible live x && p (x % domain)) := by simp [eligible, Bool.and_assoc]
        rw [test]
        cases e : eligible live x with
        | false =>
          simp only [Bool.false_and, Bool.false_eq_true, ↓reduceIte, Nat.add_zero]
          exact ih _ _ _ ratio
        | true =>
          cases g : p (x % domain) with
          | false => simp
          | true =>
            have b := ih n m _ (ratio_remove _ p live _ ratio g)
            simp only [Bool.true_and, ↓reduceIte]
            rw [Nat.pow_succ, Nat.mul_right_comm (6^n) 6]
            rw [Nat.add_comm _ (6 * _), Nat.mul_comm 6 (rawTapes r).length]
            exact Nat.add_le_add_right (Nat.mul_le_mul_right 6 b) _

/-- Rejection contributes no successes. Every raw 744-byte tape with a
successful q77 draw entirely in the survivor set counts exactly once. -/
def accepts (p : Nat → Bool) (raw : List Nat) : Bool :=
  ((decode raw).map (·.all p)).getD false

theorem raw_soundness (p : Nat → Bool)
    (sparse : 6 * (List.range domain).countP p ≤ domain) :
    6^77 * (rawTapes 93).countP (accepts p) ≤ (rawTapes 93).length := by
  have b := tail_bound p 93 77 87 (fun _ => true) (by simpa using sparse)
  apply Nat.le_trans _ b
  apply Nat.mul_le_mul_left
  have mono (xs : List (List Nat)) :
      xs.countP (accepts p) ≤ xs.countP (win p 77 87 (fun _ => true)) := by
    induction xs with
    | nil => simp
    | cons raw xs ih =>
      simp only [List.countP_cons]
      apply Nat.add_le_add ih
      unfold accepts decode
      split
      · have filt (l : List Nat) : l.filter (fun _ => true) = l := List.filter_eq_self.mpr (by simp)
        simp only [win, picks, positions, filt]
        have sort (o : Option (List Nat)) :
            ((o.map (fun xs => xs.mergeSort)).map (·.all p)).getD false =
              (o.map (·.all p)).getD false := by
          cases o <;> simp
          apply Bool.eq_iff_iff.mpr
          simp [List.all_eq_true]
        simp only [sort, Nat.le_refl]
      · simp
  exact mono _

end Fastpq.Security.Sampling
