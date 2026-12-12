import Sumeragi.AvailabilityKernelProducts
import Sumeragi.AvailabilityCompactPair

/-! The two byte tables and eight nibble-table rows used by the RS16 row kernel.
All lookups are checked at the native word and byte widths. -/
namespace Sumeragi.Availability.KernelLookup

private def low (w : UInt16) := w.toUInt8
private def high (w : UInt16) := (w >>> 8).toUInt8

/-- The requested bits as a natural table index. -/
def digit (w : UInt16) (offset width : Nat) := (w.toNat >>> offset) % 2 ^ width

private theorem digit_lt (w : UInt16) (offset width : Nat) : digit w offset width < 2 ^ width :=
  Nat.mod_lt _ (Nat.pow_pos (by decide))

private def cells (c : UInt16) (offset width : Nat) :=
  (List.range (2 ^ width)).map (KernelProducts.contribution c offset width)

private theorem cell_read (c w : UInt16) (offset width : Nat) :
    (cells c offset width)[digit w offset width]? =
      some (KernelProducts.contribution c offset width (digit w offset width)) := by
  simp [cells, List.getElem?_range (digit_lt w offset width)]

structure ByteTables where
  lows : List UInt16
  highs : List UInt16

def buildBytes (c : UInt16) : Option ByteTables := do
  let lows ← KernelProducts.products c KernelRules.byteLowOffset 256
  let highs ← KernelProducts.products c KernelRules.byteHighOffset 256
  return ⟨lows, highs⟩

def byteMul (table : ByteTables) (w : UInt16) : Option UInt16 := do
  let l ← table.lows[(low w).toNat]?
  let h ← table.highs[(high w).toNat]?
  return l ^^^ h

abbrev NibbleTables := List (List UInt8)

/-- Each product is split little-endian into the low and high rows of that
position's table. The eight rows start zero-filled, as in NibbleTables::ZERO. -/
def buildNibbles (c : UInt16) : Option NibbleTables :=
  (List.range 4).foldlM (fun rows pos => do
    let words ← KernelProducts.products c (KernelRules.nibbleOffset pos) 16
    return (rows.set pos (words.map low)).set (KernelRules.nibbleHighRow pos) (words.map high))
    (List.replicate 8 (List.replicate 16 0))

private def lookupByte (rows : NibbleTables) (digits : List Nat) (accesses : List (Nat × Nat)) :
    Option UInt8 :=
  accesses.foldlM (fun acc (r,j) => do
    let table ← rows[r]?
    let index ← digits[j]?
    let byte ← table[index]?
    return acc ^^^ byte) 0

def nibbleMul (table : NibbleTables) (w : UInt16) : Option UInt16 := do
  let digits := KernelRules.nibbles w
  let l ← lookupByte table digits KernelRules.lowRows
  let h ← lookupByte table digits KernelRules.highRows
  return Codec.packLE l h

private theorem byte_indices (w : UInt16) :
    (low w).toNat = digit w 0 8 ∧ (high w).toNat = digit w 8 8 := by
  simp [low, high, digit, UInt16.toNat_shiftRight]

private theorem nibble_indices (w : UInt16) : KernelRules.nibbles w =
    [digit w 0 4, digit w 4 4, digit w 8 4, digit w 12 4] := by
  have width := w.toNat_lt
  have mask (a : Nat) : a &&& 15 = a % 16 := Nat.and_two_pow_sub_one_eq_mod a 4
  simp [KernelRules.nibbles, digit, UInt16.toNat_shiftRight, UInt8.toNat_shiftRight,
    UInt8.toNat_and, mask, Nat.shiftRight_eq_div_pow]
  omega

private theorem pack_xors (a b c d : UInt16) :
    Codec.packLE (low a ^^^ low b ^^^ low c ^^^ low d)
        (high a ^^^ high b ^^^ high c ^^^ high d) = a ^^^ b ^^^ c ^^^ d := by
  have packed := CompactPair.packBytes (a ^^^ b ^^^ c ^^^ d)
  simpa only [low, high, UInt16.shiftRight_xor, UInt16.toUInt8_xor] using packed

private theorem window_congr (c : UInt16) (left right : Nat → Bool) (start width : Nat)
    (agree : ∀ j, start ≤ j → j < start+width → left j = right j) :
    WordProduct.contributions c left start width = WordProduct.contributions c right start width := by
  induction width generalizing start with
  | zero => rfl
  | succ width ih =>
    simp only [WordProduct.contributions, agree start (by omega) (by omega),
      ih (start+1) (fun j a b => agree j (by omega) (by omega))]

private theorem cell_window (c w : UInt16) (start width : Nat) :
    KernelProducts.contribution c start width (digit w start width) =
      WordProduct.contributions c w.toBitVec.getLsbD start width := by
  rw [KernelProducts.contribution_eq]
  apply window_congr
  intro j lowBound highBound
  change ((w.toNat >>> start) % 2^width).testBit (j-start) = w.toNat.testBit j
  simp [Nat.testBit_mod_two_pow, show j-start < width by omega, Nat.add_sub_of_le lowBound]

private theorem split_window (c : UInt16) (bits : Nat → Bool) (start a b : Nat) :
    WordProduct.contributions c bits start (a+b) = WordProduct.contributions c bits start a ^^^
      WordProduct.contributions c bits (start+a) b := by
  induction a generalizing start with
  | zero => simp [WordProduct.contributions]
  | succ a ih =>
    rw [Nat.succ_add, WordProduct.contributions, WordProduct.contributions, ih, UInt16.xor_assoc]
    rw [show start + 1 + a = start + (a + 1) by omega]

private theorem two_bytes (c w : UInt16) :
    KernelProducts.contribution c 0 8 (digit w 0 8) ^^^
      KernelProducts.contribution c 8 8 (digit w 8 8) = WordProduct.mul c w := by
  simp only [cell_window, WordProduct.mul_eq_contributions]
  exact (split_window c w.toBitVec.getLsbD 0 8 8).symm

private theorem four_nibbles (c w : UInt16) :
    KernelProducts.contribution c 0 4 (digit w 0 4) ^^^
      KernelProducts.contribution c 4 4 (digit w 4 4) ^^^
      KernelProducts.contribution c 8 4 (digit w 8 4) ^^^
      KernelProducts.contribution c 12 4 (digit w 12 4) = WordProduct.mul c w := by
  let bits := w.toBitVec.getLsbD
  simp only [cell_window, WordProduct.mul_eq_contributions, UInt16.xor_assoc]
  rw [split_window c bits 0 4 12, split_window c bits 4 4 8, split_window c bits 8 4 4]

/-- All four billion coefficient/symbol pairs are covered by this equality. -/
theorem byteMul_correct (c w : UInt16) :
    (buildBytes c).bind (fun table => byteMul table w) = some (WordProduct.mul c w) := by
  have lowOffset : KernelRules.byteLowOffset = 0 := rfl
  have highOffset : KernelRules.byteHighOffset = 8 := rfl
  have lower : KernelProducts.products c 0 256 = some (cells c 0 8) :=
    KernelProducts.products_correct c (offset := 0) (width := 8) (Or.inr rfl) (by decide)
  have upper : KernelProducts.products c 8 256 = some (cells c 8 8) :=
    KernelProducts.products_correct c (offset := 8) (width := 8) (Or.inr rfl) (by decide)
  simp [buildBytes, lowOffset, highOffset, lower, upper, byteMul, (byte_indices w).1,
    (byte_indices w).2, cell_read, two_bytes]

private def projected (c : UInt16) (off : Nat) (byte : UInt16 → UInt8) :=
  (cells c off 4).map byte

private def rows (c : UInt16) : NibbleTables :=
  [projected c 0 low, projected c 4 low, projected c 8 low, projected c 12 low,
   projected c 0 high, projected c 4 high, projected c 8 high, projected c 12 high]

private theorem build_rows (c : UInt16) : buildNibbles c = some (rows c) := by
  have filled (off : Nat) (fits : off+4 ≤ 16) :
      KernelProducts.products c off 16 = some (cells c off 4) :=
    KernelProducts.products_correct c (offset := off) (width := 4) (Or.inl rfl) fits
  simp only [buildNibbles, show List.range 4 = [0,1,2,3] by decide,
    List.foldlM_cons, List.foldlM_nil, KernelRules.nibbleOffset, Nat.reduceMul,
    filled 0 (by decide), filled 4 (by decide), filled 8 (by decide), filled 12 (by decide)]
  rfl

private theorem projected_read (c w : UInt16) (off : Nat) (byte : UInt16 → UInt8) :
    (projected c off byte)[digit w off 4]? =
      some (byte (KernelProducts.contribution c off 4 (digit w off 4))) := by
  simp [projected, cell_read]

private theorem low_result (c w : UInt16) :
    lookupByte (rows c) (KernelRules.nibbles w) KernelRules.lowRows =
      some (low (KernelProducts.contribution c 0 4 (digit w 0 4)) ^^^
        low (KernelProducts.contribution c 4 4 (digit w 4 4)) ^^^
        low (KernelProducts.contribution c 8 4 (digit w 8 4)) ^^^
        low (KernelProducts.contribution c 12 4 (digit w 12 4))) := by
  rw [nibble_indices]
  simp [lookupByte, rows, KernelRules.lowRows, List.foldlM, projected_read]

private theorem high_result (c w : UInt16) :
    lookupByte (rows c) (KernelRules.nibbles w) KernelRules.highRows =
      some (high (KernelProducts.contribution c 0 4 (digit w 0 4)) ^^^
        high (KernelProducts.contribution c 4 4 (digit w 4 4)) ^^^
        high (KernelProducts.contribution c 8 4 (digit w 8 4)) ^^^
        high (KernelProducts.contribution c 12 4 (digit w 12 4))) := by
  rw [nibble_indices]
  simp [lookupByte, rows, KernelRules.highRows, List.foldlM, projected_read]

/-- Every constructed coefficient has eight complete 16-byte register tables. -/
theorem nibble_shape (c : UInt16) :
    ∃ t, buildNibbles c = some t ∧ t.length = 8 ∧ ∀ row ∈ t, row.length = 16 := by
  refine ⟨rows c, build_rows c, rfl, ?_⟩
  simp [rows, projected, cells]

/-- Concrete row/column reads enabling comparison with vector lookup instructions. -/
theorem nibble_coordinates (t : NibbleTables) (lo hi : UInt8) :
    nibbleMul t (Codec.packLE lo hi) =
      (do
        let w := Codec.packLE lo hi
        let l := w.toUInt8
        let h := (w >>> 8).toUInt8
        let a := (l &&& 15).toNat
        let b := (l >>> 4).toNat
        let d := (h &&& 15).toNat
        let e := (h >>> 4).toNat
        let cell (r i : Nat) := t[r]?.bind fun line => line[i]?
        let l₀ ← cell 0 a
        let l₁ ← cell 1 b
        let l₂ ← cell 2 d
        let l₃ ← cell 3 e
        let h₀ ← cell 4 a
        let h₁ ← cell 5 b
        let h₂ ← cell 6 d
        let h₃ ← cell 7 e
        return Codec.packLE (((l₀ ^^^ l₁) ^^^ l₂) ^^^ l₃) (((h₀ ^^^ h₁) ^^^ h₂) ^^^ h₃)) := by
  simp [nibbleMul, lookupByte, KernelRules.nibbles, KernelRules.lowRows, KernelRules.highRows,
    List.foldlM, Option.bind_assoc]

/-- Checked construction of the eight rows, selection of the four input
nibbles, and little-endian reassembly give the same reduced word product. -/
theorem nibbleMul_correct (c w : UInt16) :
    (buildNibbles c).bind (fun table => nibbleMul table w) = some (WordProduct.mul c w) := by
  simp [build_rows, nibbleMul, low_result, high_result, pack_xors, four_nibbles]

end Sumeragi.Availability.KernelLookup
