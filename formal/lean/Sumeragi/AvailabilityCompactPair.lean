import Sumeragi.AvailabilityCodec

/-! An executable systematic encoder for the replay's two-data, one-parity
layout. It computes the parity formula directly in little-endian field words.
The native encoder instead derives weights and applies its scalar or SIMD kernel. -/
namespace Sumeragi.Availability.CompactPair

/-- A stripe column is a linear polynomial P. At the first three native points
1, x, x², its redundant evaluation is x·(P(1) + P(x)) + P(x). -/
theorem thirdEvaluation {F : Type u} [Lean.Grind.Field F] (charTwo : (1 : F) + 1 = 0)
    (a b x : F) :
    x * ((a + b * 1) + (a + b * x)) + (a + b * x) = a + b * (x*x) := by
  have twice (y : F) : y + y = 0 := by
    calc
      y + y = (1 + 1) * y := by grind
      _ = 0 := by rw [charTwo]; grind
  have := twice (x*a + x*b)
  grind

/-- Systematic and parity rows for one complete or terminal stripe, in wire order.
The final zero fill covers exactly the unused suffix of the systematic data. -/
private def stripe (data : Bytes) : List Bytes :=
  let width := 2 * ((data.length + 3) / 4)
  let byteAt := fun i => data[i]?.getD 0
  let parity := (List.range (width / 2)).flatMap fun j =>
    let i := 2*j
    let a := Codec.packLE (byteAt i) (byteAt (i+1))
    let b := Codec.packLE (byteAt (width+i)) (byteAt (width+i+1))
    let word := Codec.mulX (a ^^^ b) ^^^ b
    [word.toUInt8, (word >>> 8).toUInt8]
  [(List.range width).map byteAt, (List.range width).map (fun i => byteAt (width+i)), parity]

/-- Derive every row from the requested original payload, using eight-byte full
rows. The replay separately checks the authenticated shape and original payload. -/
def expectedRows (payload : Bytes) : List Bytes :=
  (List.range ((payload.length + 15) / 16)).flatMap fun s =>
    stripe ((payload.drop (16*s)).take 16)

/-- A high input bit exercises reduction by the field polynomial as well as endianness. -/
example : expectedRows [0, 128, 0, 0] = [[0, 128], [0, 0], [11, 16]] := by decide

/-- A one-byte tail still carries a full symbol per row and zero padding. -/
example : expectedRows [1] = [[1, 0], [0, 0], [2, 0]] := by decide

/-- Undo a multiplication by x. The low bit records whether reduction occurred. -/
private def divX (word : UInt16) : UInt16 :=
  if word.toBitVec.getLsbD 0 then
    ((word ^^^ 0x100B) >>> 1) ||| 0x8000
  else word >>> 1

/-- Polynomial reduction preserves the dropped high bit in the new low bit. -/
private theorem divX_mulX (x : UInt16) : divX (Codec.mulX x) = x := by
  have high : (x &&& 0x8000 != 0) = x.toBitVec.getLsbD 15 := by
    apply Bool.eq_iff_iff.mpr
    simp only [bne_iff_ne, ne_eq, ← UInt16.toBitVec_inj]
    change (¬ x.toBitVec &&& BitVec.twoPow 16 15 = 0#16) ↔ _
    rw [BitVec.and_twoPow]
    cases x.toBitVec.getLsbD 15 <;> decide
  unfold divX Codec.mulX
  rw [high]
  apply UInt16.toBitVec_inj.mp
  split <;> rename_i h
  · change UInt16.toBitVec (if ((x.toBitVec <<< 1) ^^^ 0x100B#16).getLsbD 0 then _ else _) = _
    have low : ((x.toBitVec <<< 1) ^^^ 0x100B#16).getLsbD 0 = true := by simp
    rw [low, if_pos rfl]
    change (((x.toBitVec <<< 1) ^^^ 0x100B#16 ^^^ 0x100B#16) >>> 1 ||| BitVec.twoPow 16 15) = _
    simp only [BitVec.xor_assoc, BitVec.xor_self, BitVec.xor_zero]
    apply BitVec.eq_of_getLsbD_eq_iff.mpr
    intro i hi
    simp [BitVec.getLsbD_twoPow]
    by_cases top : i = 15
    · subst i
      simp [h]
    · have below : 1 + i < 16 := by omega
      simp [below, Ne.symm top]
  · change UInt16.toBitVec (if ((x.toBitVec <<< 1) ^^^ 0#16).getLsbD 0 then _ else _) = _
    have low : ((x.toBitVec <<< 1) ^^^ 0#16).getLsbD 0 = false := by simp
    rw [low, if_neg (by decide)]
    change (((x.toBitVec <<< 1) ^^^ 0#16) >>> 1) = _
    apply BitVec.eq_of_getLsbD_eq_iff.mpr
    intro i hi
    simp
    intro bit
    have belowTop : i ≠ 15 := fun atTop => h (atTop ▸ bit)
    omega
/-- Recover the first systematic symbol at a column from the other two symbols. -/
def recoverWord (second parity : UInt16) :=
  divX (parity ^^^ second) ^^^ second

/-- The decoder inverts the executable parity formula at every 16-bit word. -/
theorem recoverWord_correct (first second : UInt16) :
    recoverWord second (Codec.mulX (first ^^^ second) ^^^ second) = first := by
  simp [recoverWord, UInt16.xor_assoc, divX_mulX]

/-- Recover a missing first row by reading complete little-endian symbol pairs.
Partial symbols and unequal row lengths invalidate the input. -/
def recoverFirst : Bytes → Bytes → Option Bytes
  | [], [] => some []
  | blo :: bhi :: second, plo :: phi :: parity => do
      let tail ← recoverFirst second parity
      let a := recoverWord (Codec.packLE blo bhi) (Codec.packLE plo phi)
      return a.toUInt8 :: (a >>> 8).toUInt8 :: tail
  | _, _ => none

/-- Packing the two little-endian bytes of a native word recovers the word. -/
theorem packBytes (w : UInt16) : Codec.packLE w.toUInt8 (w >>> 8).toUInt8 = w := by
  apply UInt16.toNat_inj.mp
  have bound := w.toNat_lt
  unfold Codec.packLE
  simp only [UInt16.toNat_ofNat', UInt16.toNat_toUInt8, UInt16.toNat_shiftRight,
    Nat.shiftRight_eq_div_pow]
  change (w.toNat % 256 + 256 * (w.toNat / 256 % 256)) % 65536 = w.toNat
  omega

/-- At every complete column, wire serialization and the row decoder recover the
original two bytes and preserve the result on the remaining columns. -/
theorem recoverFirst_cons (a b : UInt16) (seconds parities : Bytes) :
    let p := Codec.mulX (a ^^^ b) ^^^ b
    recoverFirst (b.toUInt8 :: (b >>> 8).toUInt8 :: seconds)
      (p.toUInt8 :: (p >>> 8).toUInt8 :: parities) =
        (recoverFirst seconds parities).map (a.toUInt8 :: (a >>> 8).toUInt8 :: ·) := by
  dsimp only
  rw [recoverFirst]
  cases h : recoverFirst seconds parities <;>
    simp only [packBytes, recoverWord_correct] <;> rfl

example : recoverFirst [0, 0] [11, 16] = some [0, 128] := by decide
example : recoverFirst [0] [0] = none ∧ recoverFirst [0, 0] [] = none := by decide

end Sumeragi.Availability.CompactPair
