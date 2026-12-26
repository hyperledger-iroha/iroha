import Sumeragi.AvailabilityCodec
import Sumeragi.AvailabilityKernelRules

/-! Bit-serial RS16 multiplication and the basis words used by the native
coefficient tables. A word holds a polynomial of degree below 16, least
significant coefficient first. -/
namespace Sumeragi.Availability.WordProduct

/-- One source-derived multiply-by-x and reduction on a 16-bit word. -/
def xtime (w : UInt16) : UInt16 := UInt16.ofBitVec (KernelRules.xtime w.toBitVec)

theorem xtime_eq_mulX (w : UInt16) : xtime w = Codec.mulX w := by
  have mask : (w &&& 0x8000 != 0) = (w.toBitVec &&& 0x8000 != 0) := by
    apply Bool.eq_iff_iff.mpr
    simp only [bne_iff_ne, ne_eq, ← UInt16.toBitVec_inj]
    rfl
  unfold xtime KernelRules.xtime Codec.mulX
  rw [mask]
  split <;> rfl

/-- The coefficient multiplied by successive powers of x. -/
def basis (coefficient : UInt16) : Nat → UInt16
  | 0 => coefficient
  | i+1 => xtime (basis coefficient i)

/-- XOR the selected basis contributions over a contiguous window. -/
def contributions (coefficient : UInt16) (bits : Nat → Bool) (start : Nat) : Nat → UInt16
  | 0 => 0
  | n+1 => (if bits start then basis coefficient start else 0) ^^^ contributions coefficient bits (start+1) n

private def serial : Nat → UInt16 → UInt16 → UInt16 → UInt16
  | 0, _, _, acc => acc
  | n+1, a, b, acc =>
    serial n (xtime a) (b >>> 1) (acc ^^^ (if b.toBitVec.getLsbD 0 then a else 0))

/-- Shift, conditionally XOR and reduce once for each of the 16 multiplier bits. -/
def mul (coefficient symbol : UInt16) : UInt16 := serial 16 coefficient symbol 0

private theorem serial_window (c : UInt16) (bits : Nat → Bool) (n start : Nat) (b acc : UInt16)
    (window : ∀ j, b.toBitVec.getLsbD j = bits (start+j)) :
    serial n (basis c start) b acc = acc ^^^ contributions c bits start n := by
  induction n generalizing start b acc with
  | zero => simp [serial, contributions]
  | succ n ih =>
    have low := window 0
    simp only [Nat.add_zero] at low
    have shifted (j : Nat) : (b >>> 1).toBitVec.getLsbD j = bits (start+1+j) := by
      change (b.toBitVec >>> (1 : Nat)).getLsbD j = _
      rw [BitVec.getLsbD_ushiftRight, window, Nat.add_assoc]
    rw [serial, ← basis, ih _ _ _ shifted, low, UInt16.xor_assoc, contributions]

/-- The shifted-word implementation accumulates exactly the basis entries
selected by the multiplier's original bits. -/
theorem mul_eq_contributions (c w : UInt16) :
    mul c w = contributions c w.toBitVec.getLsbD 0 16 := by
  simpa [mul, basis] using serial_window c w.toBitVec.getLsbD 16 0 w 0 (by simp)

private def wideX (a : BitVec 32) : BitVec 32 :=
  let next := a <<< 1
  if next &&& 0x10000 != 0 then next ^^^ 0x1100B else next

private theorem highBit (v : BitVec 16) : (v &&& 0x8000 != 0) = v.getLsbD 15 := by
  change (v &&& BitVec.twoPow 16 15 != 0) = _
  rw [BitVec.and_twoPow]
  cases v.getLsbD 15 <;> decide

private theorem wideHigh (v : BitVec 16) : ((v.setWidth 32 <<< 1) &&& 0x10000 != 0) = v.getLsbD 15 := by
  change ((v.setWidth 32 <<< 1) &&& BitVec.twoPow 32 16 != 0) = _
  rw [BitVec.and_twoPow]
  simp only [BitVec.getLsbD_shiftLeft, BitVec.getLsbD_setWidth]
  cases v.getLsbD 15 <;> decide

/-- The wide reference step cancels bit 16 with the monic term of 0x1100B.
All 32 bits equal the zero extension of the narrow kernel step. -/
theorem wideX_eq_xtime (v : BitVec 16) : wideX (v.setWidth 32) = (KernelRules.xtime v).setWidth 32 := by
  simp only [wideX, KernelRules.xtime]
  rw [wideHigh, highBit]
  apply BitVec.eq_of_getLsbD_eq_iff.mpr
  intro i bound
  by_cases low : i < 16
  · have pred : i-1 < 32 := by omega
    have masks : (0x1100B : BitVec 32).getLsbD i = (0x100B : BitVec 16).getLsbD i := by
      change (0x1100B#32).getLsbD i = ((0x1100B#32).setWidth 16).getLsbD i
      rw [BitVec.getLsbD_setWidth, decide_eq_true low, Bool.true_and]
    cases v.getLsbD 15 <;>
      simp only [Bool.false_eq_true, ↓reduceIte, BitVec.getLsbD_xor,
        BitVec.getLsbD_setWidth, BitVec.getLsbD_shiftLeft, decide_eq_true low, decide_eq_true pred,
        decide_eq_true bound, Bool.true_and, masks] <;> simp
  · by_cases edge : i = 16
    · subst i
      cases top : v.getLsbD 15 <;>
        simp only [Bool.false_eq_true, ↓reduceIte, BitVec.getLsbD_xor,
          BitVec.getLsbD_setWidth, BitVec.getLsbD_shiftLeft]
      · change v.getLsbD 15 = false
        exact top
      · change (v.getLsbD 15 ^^ true) = false
        rw [top]; rfl
    · have pred : 16 ≤ i-1 := by omega
      have mask : (0x1100B : BitVec 32).getLsbD i = false := by
        change ((0x1100B#17).setWidth 32).getLsbD i = false
        rw [BitVec.getLsbD_setWidth, BitVec.getLsbD_of_ge _ _ (show 17 ≤ i by omega),
          Bool.and_false]
      cases v.getLsbD 15 <;>
        simp only [Bool.false_eq_true, ↓reduceIte, BitVec.getLsbD_xor,
          BitVec.getLsbD_setWidth, BitVec.getLsbD_shiftLeft, decide_eq_false low,
          BitVec.getLsbD_of_ge _ _ pred, mask, Bool.and_false, Bool.false_and, Bool.false_xor,
          BitVec.getLsbD_of_ge (0x100B : BitVec 16) i (by omega)] <;> simp

private theorem lowBit (v : BitVec 16) : (v &&& 1 == 1) = v.getLsbD 0 := by
  change (v &&& BitVec.twoPow 16 0 == 1) = _
  rw [BitVec.and_twoPow]
  cases v.getLsbD 0 <;> decide

/-- Independent wide reference loop. A multiplier still nonzero at fuel exhaustion
returns failure, so a successful result also verifies the early-exit bound. -/
private def referenceLoop : Nat → BitVec 32 → BitVec 16 → BitVec 32 → Option (BitVec 32)
  | 0, _, b, acc => if b = 0 then some acc else none
  | n+1, a, b, acc =>
    if b = 0 then some acc
    else referenceLoop n (wideX a) (b >>> 1) (if b &&& 1 == 1 then acc ^^^ a else acc)

/-- The reference loop returns a checked 16-bit value after its 32-bit accumulation. -/
def referenceMul (a b : UInt16) : Option UInt16 := do
  let wide ← referenceLoop 16 (a.toBitVec.setWidth 32) b.toBitVec 0
  if wide.toNat < 65536 then some (UInt16.ofBitVec (wide.setWidth 16)) else none

private theorem serial_zero (n : Nat) (a acc : UInt16) : serial n a 0 acc = acc := by
  induction n generalizing a with
  | zero => rfl
  | succ n ih => simpa [serial] using ih (xtime a)

private theorem reference_serial (n : Nat) (a b acc : UInt16) (bound : b.toNat < 2^n) :
    referenceLoop n (a.toBitVec.setWidth 32) b.toBitVec (acc.toBitVec.setWidth 32) =
      some ((serial n a b acc).toBitVec.setWidth 32) := by
  induction n generalizing a b acc with
  | zero =>
    have zero : b = 0 := by apply UInt16.toNat_inj.mp; change b.toNat = 0; omega
    subst b; rfl
  | succ n ih =>
    by_cases zero : b = 0
    · subst b; simp [referenceLoop, serial_zero]
    · have nz : b.toBitVec ≠ 0 := fun eq => zero (UInt16.toBitVec_inj.mp eq)
      have smaller : (b >>> 1).toNat < 2^n := by
        simp only [UInt16.toNat_shiftRight, Nat.shiftRight_eq_div_pow]
        rw [Nat.pow_succ] at bound
        change b.toNat / 2 < 2^n
        omega
      rw [referenceLoop, if_neg nz, wideX_eq_xtime, lowBit, serial]
      rw [← ih (xtime a) (b >>> 1) (acc ^^^ (if b.toBitVec.getLsbD 0 then a else 0)) smaller]
      congr 1
      cases b.toBitVec.getLsbD 0 <;> simp [BitVec.setWidth_xor]

/-- The widened early-exit implementation always terminates within 16 rounds,
fits the checked conversion and agrees with the 16-bit word product. -/
theorem referenceMul_eq (a b : UInt16) : referenceMul a b = some (mul a b) := by
  have ran := reference_serial 16 a b 0 b.toNat_lt
  change referenceLoop 16 (a.toBitVec.setWidth 32) b.toBitVec 0 = some ((mul a b).toBitVec.setWidth 32) at ran
  have inside : ((mul a b).toBitVec.setWidth 32).toNat < 65536 := by
    rw [BitVec.toNat_setWidth_of_le (by decide)]
    exact (mul a b).toNat_lt
  unfold referenceMul
  rw [ran]
  change (if _ then _ else _) = _
  rw [if_pos inside, BitVec.setWidth_setWidth_of_le _ (show 16 ≤ 32 by decide), BitVec.setWidth_eq]

private theorem one_basis (i : Nat) (inside : i < 16) :
    (basis 1 i).toBitVec = BitVec.twoPow 16 i := by
  induction i with
  | zero => rfl
  | succ i ih =>
    change KernelRules.xtime (basis 1 i).toBitVec = _
    rw [ih (by omega), KernelRules.xtime, highBit, BitVec.getLsbD_twoPow]
    have below : i ≠ 15 := by omega
    simp [below, BitVec.twoPow, BitVec.shiftLeft_add]

private theorem one_window (bits : Nat → Bool) (start count j : Nat) (fits : start+count ≤ 16) :
    (contributions 1 bits start count).toBitVec.getLsbD j =
      (decide (start ≤ j ∧ j < start+count) && bits j) := by
  induction count generalizing start with
  | zero =>
    have empty : ¬(start ≤ j ∧ j < start+0) := by omega
    simp only [contributions, decide_eq_false empty, Bool.false_and]
    simp
  | succ n ih =>
    simp only [contributions, UInt16.toBitVec_xor, BitVec.getLsbD_xor, ih (start+1) (by omega)]
    have lt : start < 16 := by omega
    by_cases atStart : start = j
    · subst j
      have after : ¬(start+1 ≤ start ∧ start < start+1+n) := by omega
      have covered : start ≤ start ∧ start < start+(n+1) := by omega
      cases chosen : bits start <;> simp [one_basis start lt, covered, after, lt]
    · have same : (start+1 ≤ j ∧ j < start+1+n) ↔ (start ≤ j ∧ j < start+(n+1)) := by omega
      cases chosen : bits start <;> simp [one_basis start lt, BitVec.getLsbD_twoPow, atStart, same]

/-- The sixteen monomial coefficients of a word reconstruct that same word. -/
theorem one_mul (w : UInt16) : mul 1 w = w := by
  rw [mul_eq_contributions]
  apply UInt16.toBitVec_inj.mp
  apply BitVec.eq_of_getLsbD_eq_iff.mpr
  intro j bound
  rw [one_window _ _ _ _ (by decide)]
  simp [bound]

/-- A representation preserving one, XOR and the single generator step preserves
the complete multiplication of any pair of words. -/
theorem embed_mul {F : Type u} [Lean.Grind.Field F] (embed : UInt16 → F) (x : F)
    (one : embed 1 = 1) (addition : ∀ a b, embed (a ^^^ b) = embed a + embed b)
    (generator : ∀ a, embed (Codec.mulX a) = x * embed a) (a b : UInt16) :
    embed (mul a b) = embed a * embed b := by
  have zero : embed 0 = 0 := by
    have z := addition 0 0
    rw [UInt16.xor_self] at z
    grind
  have scaled (i : Nat) : embed (basis a i) = embed a * embed (basis 1 i) := by
    induction i with
    | zero => simp [basis, one, Lean.Grind.Semiring.mul_one]
    | succ i ih =>
      simp only [basis, xtime_eq_mulX, generator, ih]
      grind
  have window (bits : Nat → Bool) (start n : Nat) :
      embed (contributions a bits start n) = embed a * embed (contributions 1 bits start n) := by
    induction n generalizing start with
    | zero => simp [contributions, zero, Lean.Grind.Semiring.mul_zero]
    | succ n ih =>
      simp only [contributions, addition, ih]
      cases bits start <;> simp only [↓reduceIte, Bool.false_eq_true, zero, scaled] <;> grind
  calc
    embed (mul a b) = embed a * embed (mul 1 b) := by
      simp only [mul_eq_contributions, window]
    _ = embed a * embed b := by rw [one_mul]

/-- The high bit crosses the polynomial boundary on the second multiplier bit. -/
example : mul 0x8000 2 = 0x100B ∧ referenceMul 0x8000 2 = some 0x100B := by decide

end Sumeragi.Availability.WordProduct
