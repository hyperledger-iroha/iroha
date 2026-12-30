import Sumeragi.AvailabilityCompactPair

/-! Recovery from any pair of distinct rows in the compact two-data, one-parity
layout. The proofs use the native 16-bit reduction and little-endian wire words. -/
namespace Sumeragi.Availability.PairRecovery

private def mulXBits (x : BitVec 16) :=
  (x <<< 1) ^^^ (if x.getLsbD 15 then 0x100B#16 else 0#16)

private theorem mulX_bits (x : UInt16) : (Codec.mulX x).toBitVec = mulXBits x.toBitVec := by
  have high : (x &&& 0x8000 != 0) = x.toBitVec.getLsbD 15 := by
    apply Bool.eq_iff_iff.mpr
    simp only [bne_iff_ne, ne_eq, ← UInt16.toBitVec_inj]
    change (¬ x.toBitVec &&& BitVec.twoPow 16 15 = 0#16) ↔ _
    rw [BitVec.and_twoPow]
    cases x.toBitVec.getLsbD 15 <;> decide
  unfold Codec.mulX mulXBits
  rw [high]
  split <;> rfl

private theorem xor_left_comm (x y z : BitVec 16) :
    x ^^^ (y ^^^ z) = y ^^^ (x ^^^ z) := by ac_rfl

private theorem mulXBits_xor (x y : BitVec 16) :
    mulXBits (x ^^^ y) = mulXBits x ^^^ mulXBits y := by
  unfold mulXBits
  rw [BitVec.shiftLeft_xor_distrib]
  rw [BitVec.getLsbD_xor]
  cases hx : x.getLsbD 15 <;> cases hy : y.getLsbD 15 <;>
    simp [BitVec.xor_assoc, BitVec.xor_comm, xor_left_comm]

/-- Polynomial reduction by one bit is linear on the native word representation. -/
theorem mulX_xor (a b : UInt16) : Codec.mulX (a ^^^ b) = Codec.mulX a ^^^ Codec.mulX b := by
  apply UInt16.toBitVec_inj.mp
  simp only [UInt16.toBitVec_xor, mulX_bits, mulXBits_xor]

private def spread (shift : Nat) (word : BitVec 16) := word ^^^ (word <<< shift)

private theorem spread_xor (n : Nat) (x y : BitVec 16) :
    spread n (x ^^^ y) = spread n x ^^^ spread n y := by
  unfold spread
  rw [BitVec.shiftLeft_xor_distrib]
  ac_rfl

private theorem spread_twice (n : Nat) (w : BitVec 16) :
    spread n (spread n w) = spread (n+n) w := by
  simp [spread, BitVec.shiftLeft_xor_distrib, BitVec.xor_assoc, ← BitVec.shiftLeft_add]
  rw [← BitVec.xor_assoc, BitVec.xor_self, BitVec.zero_xor]

/-- Prefix XOR inverts the unreduced transform w ↦ w XOR (w << 1). -/
private def prefixXor (w : BitVec 16) := spread 8 (spread 4 (spread 2 (spread 1 w)))

private theorem prefixXor_spread (w : BitVec 16) : prefixXor (spread 1 w) = w := by
  unfold prefixXor
  rw [spread_twice, spread_twice, spread_twice, spread_twice]
  simp [spread]

private theorem prefixXor_xor (x y : BitVec 16) :
    prefixXor (x ^^^ y) = prefixXor x ^^^ prefixXor y := by simp [prefixXor, spread_xor]

/-- Invert multiplication by x+1. The prefix XOR of the reduction polynomial
has high bit zero, so the high bit of the candidate recovers the reduction flag. -/
private def divideXPlusOne (w : BitVec 16) : BitVec 16 :=
  let candidate := prefixXor w
  if candidate.getLsbD 15 then candidate ^^^ prefixXor 0x100B else candidate

private theorem divideXPlusOne_mul (x : BitVec 16) : divideXPlusOne (x ^^^ mulXBits x) = x := by
  have top : (prefixXor 0x100B).getLsbD 15 = false := by decide
  unfold mulXBits
  cases h : x.getLsbD 15
  · simp only [Bool.false_eq_true, if_false, BitVec.xor_zero]
    change divideXPlusOne (spread 1 x) = x
    simp only [divideXPlusOne, prefixXor_spread, h, Bool.false_eq_true, if_false]
  · simp only [ite_true, ← BitVec.xor_assoc]
    change (divideXPlusOne (spread 1 x ^^^ 0x100B)) = x
    simp only [divideXPlusOne, prefixXor_xor, prefixXor_spread, BitVec.getLsbD_xor, h, top]
    simp [BitVec.xor_assoc]

private def recoverSecond (first parity : UInt16) : UInt16 :=
  UInt16.ofBitVec (divideXPlusOne (parity ^^^ Codec.mulX first).toBitVec)

private theorem recoverSecond_correct (a b : UInt16) :
    recoverSecond a (Codec.mulX (a ^^^ b) ^^^ b) = b := by
  apply UInt16.toBitVec_inj.mp
  change divideXPlusOne (((Codec.mulX (a ^^^ b)).toBitVec ^^^ b.toBitVec) ^^^
    (Codec.mulX a).toBitVec) = b.toBitVec
  rw [mulX_bits, mulX_bits]
  change divideXPlusOne ((mulXBits (a.toBitVec ^^^ b.toBitVec) ^^^ b.toBitVec) ^^^
    mulXBits a.toBitVec) = _
  rw [mulXBits_xor]
  apply Eq.trans _ (divideXPlusOne_mul b.toBitVec)
  congr 1
  simp [xor_left_comm, BitVec.xor_comm]
  rw [← BitVec.xor_assoc, BitVec.xor_self, BitVec.zero_xor]

private def recoverSecondRow : Bytes → Bytes → Option Bytes
  | [], [] => some []
  | alo :: ahi :: first, plo :: phi :: parity => do
    let tail ← recoverSecondRow first parity
    let b := recoverSecond (Codec.packLE alo ahi) (Codec.packLE plo phi)
    return b.toUInt8 :: (b >>> 8).toUInt8 :: tail
  | _, _ => none

/-- Decode the two surviving rows in increasing coordinate order. The missing
coordinate is 0 or 1 for a data row and 2 for the parity row. Both inputs must
contain the same number of whole little-endian symbols. -/
def recoverData (missing : Fin 3) (low high : Bytes) : Option (Bytes × Bytes) :=
  match missing with
  | 0 => (CompactPair.recoverFirst low high).map (fun first => (first, low))
  | 1 => (recoverSecondRow low high).map (fun second => (low, second))
  | 2 => if low.length = high.length ∧ low.length % 2 = 0 then some (low, high) else none

/-- Serialize one coordinate of an arbitrary sequence of aligned columns. -/
def wireRow (select : UInt16 × UInt16 → UInt16) : List (UInt16 × UInt16) → Bytes
  | [] => []
  | c :: rest =>
    let word := select c
    word.toUInt8 :: (word >>> 8).toUInt8 :: wireRow select rest

/-- Systematic parity at the third evaluation point of a stripe column. -/
def parity (c : UInt16 × UInt16) := Codec.mulX (c.1 ^^^ c.2) ^^^ c.2

/-- Omit one coordinate from the three wire rows of the encoded stripe. -/
def survivingRows (missing : Fin 3) (cs : List (UInt16 × UInt16)) : Bytes × Bytes :=
  match missing with
  | 0 => (wireRow Prod.snd cs, wireRow parity cs)
  | 1 => (wireRow Prod.fst cs, wireRow parity cs)
  | 2 => (wireRow Prod.fst cs, wireRow Prod.snd cs)

private theorem firstRow_correct (cs : List (UInt16 × UInt16)) :
    CompactPair.recoverFirst (wireRow Prod.snd cs) (wireRow parity cs) =
      some (wireRow Prod.fst cs) := by
  induction cs with
  | nil => rfl
  | cons c cs ih =>
    obtain ⟨a, b⟩ := c
    simp only [wireRow, parity, CompactPair.recoverFirst_cons, ih, Option.map_some]

private theorem secondRow_correct (cs : List (UInt16 × UInt16)) :
    recoverSecondRow (wireRow Prod.fst cs) (wireRow parity cs) =
      some (wireRow Prod.snd cs) := by
  induction cs with
  | nil => rfl
  | cons c cs ih =>
    obtain ⟨a, b⟩ := c
    simp only [wireRow, recoverSecondRow, ih, CompactPair.packBytes, parity,
      recoverSecond_correct]
    rfl

private theorem wireRow_length (select : UInt16 × UInt16 → UInt16) (cs : List (UInt16 × UInt16)) :
    (wireRow select cs).length = 2 * cs.length := by
  induction cs with
  | nil => rfl
  | cons c cs ih => simp [wireRow, ih]; omega

/-- For every stripe length and choice of missing coordinate, the two surviving
wire rows recover both original systematic rows byte for byte. -/
theorem recoverData_correct (missing : Fin 3) (cs : List (UInt16 × UInt16)) :
    let rows := survivingRows missing cs
    recoverData missing rows.1 rows.2 = some (wireRow Prod.fst cs, wireRow Prod.snd cs) := by
  match missing with
  | 0 => simp [survivingRows, recoverData, firstRow_correct]
  | 1 => simp [survivingRows, recoverData, secondRow_correct]
  | 2 => simp [survivingRows, recoverData, wireRow_length]

/-- Receivers retaining different pairs of the same stripe agree on both data rows. -/
theorem recoveryAgreement (m n : Fin 3) (cs : List (UInt16 × UInt16)) :
    let left := survivingRows m cs
    let right := survivingRows n cs
    recoverData m left.1 left.2 = recoverData n right.1 right.2 :=
  (recoverData_correct m cs).trans (recoverData_correct n cs).symm

example : recoverData 1 [0, 0] [1] = none ∧ recoverData 2 [0] [1] = none := by decide

end Sumeragi.Availability.PairRecovery
