import Sumeragi.AvailabilityWordProduct

/-! Table construction for the compact RS16 kernel. A table cell contains the XOR
of the coefficient powers indexed by the set bits in that cell's digit. -/
namespace Sumeragi.Availability.KernelProducts

/-- Successive reduced powers of x times a fixed coefficient. -/
abbrev power := WordProduct.basis

private def basisFrom (c : UInt16) : Nat → List UInt16
  | 0 => []
  | n+1 => c :: basisFrom (WordProduct.xtime c) n

/-- The sixteen slots successively filled with the current coefficient power. -/
def basis (c : UInt16) : List UInt16 := basisFrom c 16

private theorem power_next (c : UInt16) (i : Nat) :
    power (WordProduct.xtime c) i = power c (i+1) := by
  induction i with
  | zero => rfl
  | succ i ih => simp only [power, WordProduct.basis, ih]

private theorem basisFrom_get (c : UInt16) (n i : Nat) (bound : i < n) :
    (basisFrom c n)[i]? = some (power c i) := by
  induction n generalizing i c with
  | zero => omega
  | succ n ih =>
    cases i with
    | zero => rfl
    | succ i => simpa [basisFrom, power_next] using ih (WordProduct.xtime c) i (by omega)

/-- Indices of set bits in a bounded digit, from least to most significant. -/
def bits (width value : Nat) : List Nat := (List.range width).filter value.testBit

private def xorPowers (c : UInt16) (offset : Nat) : List Nat → UInt16
  | [] => 0
  | i :: rest => power c (offset + i) ^^^ xorPowers c offset rest

/-- Field-word contribution of a digit at its offset in a 16-bit symbol. -/
def contribution (c : UInt16) (offset width value : Nat) : UInt16 :=
  xorPowers c offset (bits width value)

private theorem contributions_window (c : UInt16) (offset value : Nat) (count start : Nat) :
    xorPowers c offset ((List.range' start count).filter value.testBit) =
      WordProduct.contributions c (fun i => value.testBit (i-offset)) (offset+start) count := by
  induction count generalizing start with
  | zero => rfl
  | succ count ih =>
    simp only [List.range'_succ, List.filter_cons, WordProduct.contributions]
    cases h : value.testBit start <;>
      simp [xorPowers, ih, h, Nat.add_assoc, Nat.add_sub_cancel_left]

/-- The table's set-bit list denotes exactly the corresponding window of
the bit-serial multiplier. -/
theorem contribution_eq (c : UInt16) (offset width value : Nat) :
    contribution c offset width value =
      WordProduct.contributions c (fun j => value.testBit (j-offset)) offset width := by
  simpa only [contribution, bits, List.range_eq_range', Nat.add_zero] using
    contributions_window c offset value width 0

/-- All nonzero loop indices fit in eight bits. Their trailing zero count is
the position of the lowest set bit, independent of wider leading zero bits. -/
def trailing (value : Nat) : Nat := (BitVec.ofNat 8 value).ctz.toNat

open KernelRules (previous basisIndex)

private def splits (width v : Nat) : Prop :=
  0 < v → previous v < v ∧ trailing v < width ∧
    bits width v = trailing v :: bits width (previous v)

-- Only the index arithmetic is finite. No coefficient or product is enumerated.
set_option maxRecDepth 16384 in
set_option maxHeartbeats 4000000 in
private theorem byteSplits : ∀ v : Fin 256, splits 8 v := by
  unfold splits
  decide +kernel

set_option maxRecDepth 4096 in
private theorem nibbleSplits : ∀ v : Fin 16, splits 4 v := by
  unfold splits
  decide +kernel

private theorem split_value {width v : Nat} (size : width = 4 ∨ width = 8)
    (bound : v < 2^width) (positive : 0 < v) :
    previous v < v ∧ trailing v < width ∧
      bits width v = trailing v :: bits width (previous v) := by
  rcases size with rfl | rfl
  · exact nibbleSplits ⟨v, bound⟩ positive
  · exact byteSplits ⟨v, bound⟩ positive

private def fill (b : List UInt16) (offset : Nat) :
    Nat → Nat → List UInt16 → Option (List UInt16)
  | 0, _, table => some table
  | count+1, v, table =>
    if v < table.length then do
      let earlier ← table[previous v]?
      let term ← b[basisIndex offset (trailing v)]?
      fill b offset count (v+1) (table.set v (earlier ^^^ term))
    else none

/-- The Rust zero-initialized product table, with checked reads and writes. -/
def products (c : UInt16) (offset size : Nat) : Option (List UInt16) :=
  fill (basis c) offset (size - 1) 1 (List.replicate size 0)

private theorem fill_correct (c : UInt16) {offset width : Nat} (size : width = 4 ∨ width = 8)
    (fits : offset + width ≤ 16) (count v : Nat) (table : List UInt16)
    (len : table.length = 2^width) (bound : v + count = table.length) (positive : 0 < v)
    (valid : ∀ i < v, table[i]? = some (contribution c offset width i)) :
    fill (basis c) offset count v table =
      some ((List.range (2^width)).map (contribution c offset width)) := by
  induction count generalizing v table with
  | zero =>
    simp only [fill, Option.some.injEq]
    apply List.ext_getElem?
    intro i
    by_cases hi : i < v
    · rw [valid i hi]
      simp [show i < 2^width by omega]
    · have out : table.length ≤ i := by omega
      rw [List.getElem?_eq_none out, List.getElem?_eq_none (by simp; omega)]
  | succ n ih =>
    have hv : v < table.length := by omega
    obtain ⟨earlier, bit, split⟩ := split_value size (len ▸ hv) positive
    have pb : (basis c)[basisIndex offset (trailing v)]? = some (power c (offset+trailing v)) :=
      basisFrom_get c 16 _ (by unfold basisIndex; omega)
    have step : contribution c offset width (previous v) ^^^ power c (offset+trailing v) =
        contribution c offset width v := by
      unfold contribution
      rw [split]
      exact UInt16.xor_comm _ _
    rw [fill]
    simp only [hv, if_true, valid _ earlier, pb]
    apply ih (v+1) _ (by simp [len]) (by simp; omega) (by omega)
    intro i hi
    by_cases same : i = v
    · subst i; simp only [List.getElem?_set_self hv, step]
    · rw [List.getElem?_set_ne (by omega)]
      exact valid i (by omega)

/-- Every physical entry of each table is filled by an earlier computed entry
and one bounded basis lookup. All coefficients and admissible offsets are covered. -/
theorem products_correct (c : UInt16) {offset width : Nat} (size : width = 4 ∨ width = 8)
    (fits : offset + width ≤ 16) :
    products c offset (2^width) = some ((List.range (2^width)).map (contribution c offset width)) := by
  have positive : 0 < 2^width := Nat.two_pow_pos _
  apply fill_correct c size fits
  · simp
  · simp; omega
  · decide
  · intro i hi
    have : i = 0 := by omega
    subst i
    have empty : bits width 0 = [] := List.filter_eq_nil_iff.mpr (by intro i _; simp)
    simp [positive, contribution, empty, xorPowers]

/-- Checked lookup in a freshly populated byte or nibble table. -/
theorem lookup_correct (c : UInt16) {offset width value : Nat} (size : width = 4 ∨ width = 8)
    (fits : offset + width ≤ 16) (bound : value < 2^width) :
    (products c offset (2^width)).bind (fun t => t[value]?) =
      some (contribution c offset width value) := by
  rw [products_correct c size fits]
  change ((List.range (2^width)).map (contribution c offset width))[value]? = _
  simp [bound]

end Sumeragi.Availability.KernelProducts
