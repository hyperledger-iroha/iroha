import Std

/-!
The word-level behavior of canonical_words. A tape contains the entire fixed
number of unsigned little-endian words supplied on one call. A successful
output is the first k words strictly below the field order p. Exhaustion is
a distinct result, including when all output digits would have been zero.

For any two canonical output vectors of equal length, change only the accepted
digits used by the sampler. This preserves the entire accept/reject pattern
and is reversible on the two successful fibers. Enumerating the finite tapes
then gives equal positive preimage counts at the wallet parameters.

The probability interpretation requires equiprobable input tapes. Independence
between calls additionally requires independent tapes. This file does not
model entropy sources, byte decoding, memory erasure, Rust execution or
conditioning on a later cryptographic transcript.
-/
namespace Sampling

abbrev Words := List Nat

def Below (b : Nat) (xs : Words) : Prop := ∀ x ∈ xs, x < b

private theorem below_cons {b x : Nat} {xs : Words} :
    Below b (x :: xs) ↔ x < b ∧ Below b xs := by
  simp [Below]

/-- Once k digits have been emitted, scanning the suffix cannot change the result. -/
def draw (p : Nat) : Nat → Words → Option Words
  | 0, _ => some []
  | _+1, [] => none
  | k+1, x :: xs =>
    if x < p then (draw p k xs).map (x :: ·) else draw p (k+1) xs

/-- Keep the first k canonical candidates or report exhaustion. -/
theorem draw_spec (p k : Nat) (xs : Words) :
    draw p k xs =
      let ok := xs.filter (fun x => decide (x < p))
      if k ≤ ok.length then some (ok.take k) else none := by
  induction xs generalizing k with
  | nil => cases k <;> simp [draw]
  | cons x xs ih =>
    cases k with
    | zero => simp [draw]
    | succ k =>
      by_cases h : x < p
      · simp only [draw, h, if_true, List.filter_cons, decide_true, List.length_cons,
          Nat.succ_le_succ_iff, List.take_succ_cons, ih]
        split <;> rfl
      · simp [draw, h, ih]

theorem output_valid {p k : Nat} {xs u : Words} (hit : draw p k xs = some u) :
    u.length = k ∧ Below p u := by
  rw [draw_spec] at hit
  dsimp only at hit
  split at hit
  · rename_i h
    cases hit
    refine ⟨List.length_take_of_le h, ?_⟩
    intro x hx
    exact of_decide_eq_true (List.mem_filter.mp (List.mem_of_mem_take hx)).2
  · contradiction

/-- Replace the first accepted positions, stopping when the replacement runs out. -/
def write (p : Nat) : Words → Words → Words
  | [], xs => xs
  | _ :: _, [] => []
  | a :: as, x :: xs =>
    if x < p then a :: write p as xs else x :: write p (a :: as) xs

def pattern (p : Nat) (xs : Words) := xs.map (fun x => decide (x < p))

theorem preserve {p b : Nat} {v xs : Words} (pb : p ≤ b) (hv : Below p v)
    (hx : Below b xs) :
    (write p v xs).length = xs.length ∧ Below b (write p v xs) ∧
    pattern p (write p v xs) = pattern p xs := by
  induction xs generalizing v with
  | nil => cases v <;> simp [write, Below]
  | cons x xs ih =>
    obtain ⟨xb, hb⟩ := below_cons.mp hx
    cases v with
    | nil => exact ⟨rfl, hx, rfl⟩
    | cons a as =>
      obtain ⟨ap, ha⟩ := below_cons.mp hv
      by_cases h : x < p
      · obtain ⟨len, ok, pat⟩ := ih ha hb
        simp only [write, if_pos h, List.length_cons]
        refine ⟨congrArg Nat.succ len, below_cons.mpr ⟨Nat.lt_of_lt_of_le ap pb, ok⟩, ?_⟩
        simp [pattern] at pat ⊢
        simp [ap, h, pat]
      · obtain ⟨len, ok, pat⟩ := ih hv hb
        simp only [write, if_neg h, List.length_cons]
        refine ⟨congrArg Nat.succ len, below_cons.mpr ⟨xb, ok⟩, ?_⟩
        exact congrArg (List.cons (decide (x < p))) pat

theorem change_output {p : Nat} {u v xs : Words} (len : u.length = v.length)
    (hv : Below p v) (hit : draw p u.length xs = some u) :
    draw p v.length (write p v xs) = some v ∧ write p u (write p v xs) = xs := by
  induction xs generalizing u v with
  | nil =>
    cases u <;> cases v <;> simp [draw, write] at len hit ⊢
  | cons x xs ih =>
    cases u with
    | nil => cases v <;> simp [draw, write] at len ⊢
    | cons a as =>
      cases v with
      | nil => simp at len
      | cons b bs =>
        obtain ⟨bp, hb⟩ := below_cons.mp hv
        by_cases h : x < p
        · simp only [draw, if_pos h, Option.map_eq_some_iff] at hit
          obtain ⟨ws, hit, eq⟩ := hit
          cases eq
          obtain ⟨ok, back⟩ := ih (Nat.succ.inj len) hb hit
          simp [write, h, draw, bp, ok, back]
        · simp only [draw, if_neg h] at hit
          obtain ⟨ok, back⟩ := ih len hv hit
          simp only [write, if_neg h, List.length_cons, draw]
          exact ⟨ok, congrArg (List.cons x) back⟩

/-- All tapes of a fixed length over {0,...,b-1}, enumerated without duplicates. -/
def tapes (b : Nat) : Nat → List Words
  | 0 => [[]]
  | n+1 => (List.range b).flatMap (fun x => (tapes b n).map (x :: ·))

theorem mem_tapes {b n : Nat} {xs : Words} :
    xs ∈ tapes b n ↔ xs.length = n ∧ Below b xs := by
  induction n generalizing xs with
  | zero => cases xs <;> simp [tapes, Below]
  | succ n ih =>
    cases xs with
    | nil => simp [tapes]
    | cons x xs => simp [tapes, ih, below_cons, and_comm, and_left_comm, and_assoc]

theorem distinct_tapes (b n : Nat) : (tapes b n).Nodup := by
  induction n with
  | zero => simp [tapes]
  | succ n ih =>
    rw [tapes]
    apply List.pairwise_flatMap.mpr
    constructor
    · intro x _
      exact List.Pairwise.map (List.cons x) (fun a b h eq => h (List.cons.inj eq).2) ih
    · refine List.Pairwise.imp ?_ List.nodup_range
      intro x y ne s hs t ht eq
      obtain ⟨a, _, rfl⟩ := List.mem_map.mp hs
      obtain ⟨b, _, rfl⟩ := List.mem_map.mp ht
      exact ne (List.cons.inj eq).1

/-- Exactly the tapes that produce u on a request for u.length digits. -/
def fiber (b p n : Nat) (u : Words) :=
  (tapes b n).filter (fun xs => draw p u.length xs == some u)

theorem mem_fiber {b p n : Nat} {u xs : Words} :
    xs ∈ fiber b p n u ↔ (xs.length = n ∧ Below b xs) ∧ draw p u.length xs = some u := by
  simp [fiber, mem_tapes]

theorem distinct_fiber (b p n : Nat) (u : Words) : (fiber b p n u).Nodup :=
  List.Pairwise.filter _ (distinct_tapes b n)

theorem exchange {b p n : Nat} {u v xs : Words} (pb : p ≤ b) (len : u.length = v.length)
    (hv : Below p v) (hx : xs ∈ fiber b p n u) :
    write p v xs ∈ fiber b p n v ∧ write p u (write p v xs) = xs := by
  obtain ⟨⟨size, bound⟩, hit⟩ := mem_fiber.mp hx
  obtain ⟨ok, back⟩ := change_output len hv hit
  obtain ⟨sz, bd, _⟩ := preserve pb hv bound
  exact ⟨mem_fiber.mpr ⟨⟨sz.trans size, bd⟩, ok⟩, back⟩

private theorem count_once {l : List Words} {x : Words} (nd : l.Nodup) (hx : x ∈ l) :
    l.count x = 1 := by
  induction l with
  | nil => simp at hx
  | cons y ys ih =>
    obtain ⟨absent, dist⟩ := List.nodup_cons.mp nd
    by_cases h : y = x
    · subst y
      simp [List.count_eq_zero.mpr absent]
    · have hm : x ∈ ys := (List.mem_cons.mp hx).resolve_left (Ne.symm h)
      simp [h, ih dist hm]

theorem perm_fibers {b p : Nat} (n : Nat) {u v : Words} (pb : p ≤ b)
    (len : u.length = v.length) (hu : Below p u) (hv : Below p v) :
    ((fiber b p n u).map (write p v)).Perm (fiber b p n v) := by
  have nd : ((fiber b p n u).map (write p v)).Nodup := by
    apply List.pairwise_map.mpr
    refine List.Pairwise.imp_of_mem ?_ (distinct_fiber b p n u)
    intro x y hx hy ne eq
    have rev := congrArg (write p u) eq
    rw [(exchange pb len hv hx).2, (exchange pb len hv hy).2] at rev
    exact ne rev
  apply List.perm_iff_count.mpr
  intro t
  by_cases ht : t ∈ fiber b p n v
  · obtain ⟨ok, back⟩ := exchange pb len.symm hu ht
    have mem : t ∈ (fiber b p n u).map (write p v) := List.mem_map.mpr ⟨write p u t, ok, back⟩
    rw [count_once nd mem, count_once (distinct_fiber b p n v) ht]
  · have neg : t ∉ (fiber b p n u).map (write p v) := by
      intro mem
      obtain ⟨s, hs, rfl⟩ := List.mem_map.mp mem
      exact ht (exchange pb len hv hs).1
    rw [List.count_eq_zero.mpr neg, List.count_eq_zero.mpr ht]

/-- No restriction on the number of excess candidates is needed for equality. -/
theorem equal_preimages {b p : Nat} (n : Nat) {u v : Words} (pb : p ≤ b)
    (len : u.length = v.length) (hu : Below p u) (hv : Below p v) :
    (fiber b p n u).length = (fiber b p n v).length := by
  simpa only [List.length_map] using (perm_fibers n pb len hu hv).length_eq

theorem draw_prefix {p : Nat} {u : Words} (hu : Below p u) (tail : Words) :
    draw p u.length (u ++ tail) = some u := by
  induction u with
  | nil => simp [draw]
  | cons x xs ih =>
    obtain ⟨xp, ok⟩ := below_cons.mp hu
    simp [draw, xp, ih ok]

theorem positive_preimages {b p : Nat} (extra : Nat) {u : Words}
    (pb : p ≤ b) (pos : 0 < b) (hu : Below p u) :
    0 < (fiber b p (u.length + extra) u).length := by
  apply List.length_pos_of_mem (a := u ++ List.replicate extra 0)
  refine mem_fiber.mpr ⟨⟨by simp, ?_⟩, draw_prefix hu _⟩
  intro x hx
  rcases List.mem_append.mp hx with h | h
  · exact Nat.lt_of_lt_of_le (hu x h) pb
  · rw [(List.mem_replicate.mp h).2]
    exact pos

def modulus : Nat := 2^64 - 2^32 + 1

/-- Each legal vector has the same positive number of preimages at the
wallet's 12-word slack, including k = 346, 110, 41, 29, 28 and 8. -/
theorem canonical_words {k : Nat} {u v : Words} (lu : u.length = k) (lv : v.length = k)
    (hu : Below modulus u) (hv : Below modulus v) :
    0 < (fiber (2^64) modulus (k+12) u).length ∧
    (fiber (2^64) modulus (k+12) u).length = (fiber (2^64) modulus (k+12) v).length := by
  have pb : modulus ≤ 2^64 := by decide
  subst k
  exact ⟨positive_preimages 12 pb (by decide) hu, equal_preimages _ pb lv.symm hu hv⟩

/- The success and exhaustion sequences in finite_uniform_field_sampling. -/
example : draw modulus 3 [modulus, 0, 2^64-1, modulus-1, 1, 2] =
    some [0, modulus-1, 1] := by decide
example : draw modulus 3 [modulus, 0, 2^64-1, modulus-1] = none := by decide

end Sampling

#print axioms Sampling.draw_spec
#print axioms Sampling.output_valid
#print axioms Sampling.preserve
#print axioms Sampling.exchange
#print axioms Sampling.perm_fibers
#print axioms Sampling.canonical_words
