import Sumeragi.AvailabilityFieldPowers

/-! The orbit of the native RS16 generator contains all 65,535 nonzero words.
Binary exponentiation certifies the full return and the four prime-factor tests
using the verified word product. Euclid's algorithm then excludes every earlier
return, and counting gives coverage of the nonzero 16-bit words. -/
namespace Sumeragi.Availability.FieldCycle

open Codec (nativePoint)

private def bits (n : Nat) := (List.range 16).reverse.map n.testBit

private def exponent : List Bool → Nat → Nat
  | [], i => i
  | bit :: rest, i => exponent rest (if bit then i+i+1 else i+i)

private def power : List Bool → UInt16 → UInt16
  | [], w => w
  | bit :: rest, w =>
    let squared := WordProduct.mul w w
    power rest (if bit then Codec.mulX squared else squared)

private theorem binary_power (bs : List Bool) (i : Nat) :
    power bs (nativePoint i) = nativePoint (exponent bs i) := by
  induction bs generalizing i with
  | nil => rfl
  | cons bit rest ih =>
    cases bit <;> simp only [power, exponent, Bool.false_eq_true, ↓reduceIte, FieldPowers.mul_points]
    · exact ih (i+i)
    · exact ih (i+i+1)

private theorem checked (i : Nat) (fits : exponent (bits i) 0 = i) :
    nativePoint i = power (bits i) 1 := by
  rw [← fits, ← binary_power]
  rw [fits]; rfl

private theorem full_return : nativePoint 65535 = 1 := by
  rw [checked 65535 (by decide +kernel)]
  decide +kernel

private theorem factor_tests :
    nativePoint 21845 ≠ 1 ∧ nativePoint 13107 ≠ 1 ∧ nativePoint 3855 ≠ 1 ∧ nativePoint 255 ≠ 1 := by
  rw [checked 21845 (by decide +kernel), checked 13107 (by decide +kernel),
    checked 3855 (by decide +kernel), checked 255 (by decide +kernel)]
  decide +kernel

private theorem add_return {d : Nat} (ret : nativePoint d = 1) (n : Nat) :
    nativePoint (n+d) = nativePoint n := by
  rw [Nat.add_comm, ← FieldPowers.mul_points, ret, WordProduct.one_mul]

private theorem mod_return {d : Nat} (ret : nativePoint d = 1) (positive : 0 < d) (n : Nat) :
    nativePoint (n % d) = nativePoint n := by
  induction n using Nat.strongRecOn with
  | ind n ih =>
    by_cases small : n < d
    · rw [Nat.mod_eq_of_lt small]
    · rw [Nat.mod_eq_sub_mod (by omega), ih (n-d) (by omega)]
      simpa only [Nat.sub_add_cancel (Nat.le_of_not_gt small)] using (add_return ret (n-d)).symm

/-- Advancing by the whole field period returns to the same word. -/
theorem periodic (n : Nat) : nativePoint (n+65535) = nativePoint n := add_return full_return n

/-- Exponent reduction used by the Rust power lookup. -/
theorem periodic_mod (n : Nat) : nativePoint (n % 65535) = nativePoint n :=
  mod_return full_return (by decide) n

private theorem gcd_return (a b : Nat) :
    nativePoint a = 1 → nativePoint b = 1 → nativePoint (a.gcd b) = 1 := by
  induction a, b using Nat.gcd.induction with
  | H0 n => simp only [Nat.gcd_zero_left]; exact fun _ h => h
  | H1 m n pos ih =>
    intro hm hn
    rw [Nat.gcd_rec]
    exact ih ((mod_return hm pos n).trans hn) hm

private theorem multiple_return {d : Nat} (ret : nativePoint d = 1) {n : Nat} (dvd : d ∣ n) :
    nativePoint n = 1 := by
  obtain ⟨q, rfl⟩ := dvd
  induction q with
  | zero => rfl
  | succ q ih => rw [Nat.mul_succ, add_return ret, ih]

/-- If a divisor omits the prime p, it must divide the complementary factor. -/
private theorem prime_splits {p d q : Nat} (positive : 0 < p)
    (prime : ∀ r : Fin p, r.val ≠ 0 → r.val.Coprime p)
    (divides : d ∣ p*q) (outside : ¬d ∣ q) : p ∣ d := by
  by_cases included : p ∣ d
  · exact included
  · have rem : d%p ≠ 0 := fun z => included (Nat.dvd_of_mod_eq_zero z)
    have cop := prime ⟨d%p, Nat.mod_lt _ positive⟩ rem
    have cancel : d.Coprime p := by
      change d.gcd p = 1
      rw [Nat.gcd_comm, Nat.gcd_rec]
      exact cop
    exact False.elim (outside (cancel.dvd_of_dvd_mul_left divides))

private theorem all_factors {d : Nat} (divides : d ∣ 65535)
    (m3 : ¬ d ∣ 21845) (m5 : ¬ d ∣ 13107) (m17 : ¬ d ∣ 3855) (m257 : ¬ d ∣ 255) :
    65535 ∣ d := by
  have d3 : 3 ∣ d := prime_splits (p := 3) (q := 21845) (by decide) (by decide +kernel) divides m3
  have d5 : 5 ∣ d := prime_splits (p := 5) (q := 13107) (by decide) (by decide +kernel) divides m5
  have d17 : 17 ∣ d := prime_splits (p := 17) (q := 3855) (by decide) (by decide +kernel) divides m17
  have d257 : 257 ∣ d := prime_splits (p := 257) (q := 255) (by decide) (by decide +kernel) divides m257
  have d15 := Nat.Coprime.mul_dvd_of_dvd_of_dvd (by decide : Nat.Coprime 3 5) d3 d5
  have d255 := Nat.Coprime.mul_dvd_of_dvd_of_dvd (by decide : Nat.Coprime 15 17) d15 d17
  exact Nat.Coprime.mul_dvd_of_dvd_of_dvd (by decide : Nat.Coprime 255 257) d255 d257

private theorem no_early_return {n : Nat} (positive : 0 < n) (early : n < 65535) :
    nativePoint n ≠ 1 := by
  intro hit
  let d := n.gcd 65535
  have returns : nativePoint d = 1 := gcd_return n 65535 hit full_return
  have divides : d ∣ 65535 := Nat.gcd_dvd_right _ _
  obtain ⟨t3, t5, t17, t257⟩ := factor_tests
  have maximal : 65535 ∣ d := all_factors divides
    (fun h => t3 (multiple_return (n := 21845) returns h))
    (fun h => t5 (multiple_return (n := 13107) returns h))
    (fun h => t17 (multiple_return (n := 3855) returns h))
    (fun h => t257 (multiple_return (n := 255) returns h))
  have smaller : d ≤ n := Nat.le_of_dvd positive (Nat.gcd_dvd_left n 65535)
  have big : 65535 ≤ d := Nat.le_of_dvd (Nat.pos_of_dvd_of_pos divides (by decide)) maximal
  exact (Nat.not_le.mpr early) (Nat.le_trans big smaller)

private theorem distinct_before {i j : Nat} (lt : i < j) (bound : j < 65535) :
    nativePoint i ≠ nativePoint j := by
  intro equal
  let k := 65535-j
  have hit : nativePoint (i+k) = 1 := by
    rw [← FieldPowers.mul_points, equal, FieldPowers.mul_points,
      show j+k = 65535 by dsimp [k]; omega, full_return]
  exact no_early_return (by dsimp [k]; omega) (by dsimp [k]; omega) hit

/-- Distinct exponents in one field period label distinct words. -/
theorem injective {i j : Nat} (hi : i < 65535) (hj : j < 65535)
    (same : nativePoint i = nativePoint j) : i = j := by
  rcases Nat.lt_trichotomy i j with lt | eq | gt
  · exact False.elim (distinct_before lt hj same)
  · exact eq
  · exact False.elim (distinct_before gt hi same.symm)

/-- Every generator power is nonzero, including after the first period. -/
theorem nonzero (i : Nat) : nativePoint i ≠ 0 := by
  intro zero
  let j := i % 65535
  have bounded : j < 65535 := Nat.mod_lt _ (by decide)
  have lost : nativePoint j = 0 := (periodic_mod i).trans zero
  have product := FieldPowers.mul_points j (65535-j)
  rw [lost, FieldPowers.zero_mul, show j+(65535-j) = 65535 by omega, full_return] at product
  contradiction

/-- The complete nonzero word space is covered by one traversal of the orbit. -/
theorem covers {w : UInt16} (hw : w ≠ 0) : ∃ i < 65535, nativePoint i = w := by
  let words := (List.range 65535).map fun i => (nativePoint i).toNat
  have unique : words.Nodup := by
    apply List.pairwise_iff_getElem.mpr
    intro i j hi hj lt
    simp only [words, List.length_map, List.length_range] at hi hj
    simp only [words, List.getElem_map, List.getElem_range]
    exact fun eq => Nat.ne_of_lt lt (injective hi hj (UInt16.toNat_inj.mp eq))
  have noZero : 0 ∉ words := by
    intro mem
    obtain ⟨i, _, eq⟩ := List.mem_map.mp mem
    exact nonzero i (UInt16.toNat_inj.mp eq)
  by_cases found : w.toNat ∈ words
  · obtain ⟨i, bound, eq⟩ := List.mem_map.mp found
    exact ⟨i, List.mem_range.mp bound, UInt16.toNat_inj.mp eq⟩
  · have wpos : w.toNat ≠ 0 := fun eq => hw (UInt16.toNat_inj.mp eq)
    have crowded : (0 :: w.toNat :: words).Nodup :=
      List.nodup_cons.mpr ⟨by simp [Ne.symm wpos, noZero], List.nodup_cons.mpr ⟨found, unique⟩⟩
    have size := Frontier.length_le_of_distinct_subset (ys := List.range 65536) crowded (by
      intro n member
      apply List.mem_range.mpr
      rcases List.mem_cons.mp member with rfl | member
      · decide
      rcases List.mem_cons.mp member with rfl | member
      · exact w.toNat_lt
      obtain ⟨i, _, rfl⟩ := List.mem_map.mp member
      exact (nativePoint i).toNat_lt)
    simp [words] at size

end Sumeragi.Availability.FieldCycle
