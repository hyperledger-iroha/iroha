import Sumeragi.AvailabilitySimdLane
import Sumeragi.AvailabilityAvx2Rules

/-! AVX2 RS16 block semantics. Each register has 32 byte positions in two
independent 128-bit lanes. The input and output slices below are observed through
their byte reads; the instruction semantics supply unaligned loads and stores. -/
namespace Sumeragi.Availability.Avx2

abbrev Reg := Nat → UInt8

private def word (v : Reg) (j : Nat) := Codec.packLE (v (2*j)) (v (2*j+1))

/-- VPACKUSWB interprets each input as a signed 16-bit integer and saturates. -/
private def saturate (w : UInt16) : UInt8 :=
  if w.toNat ≥ 32768 then 0 else if w.toNat > 255 then 255 else w.toUInt8

private def halfWord (high : Bool) (w : UInt16) : UInt8 :=
  saturate (if high then w >>> UInt16.ofNat Avx2Rules.packShift else w &&& Avx2Rules.lowMask)

private theorem halfWord_correct (high : Bool) (lo hi : UInt8) :
    halfWord high (Codec.packLE lo hi) = if high then hi else lo := by
  have l := lo.toNat_lt
  have h := hi.toNat_lt
  have mask (n : Nat) : n &&& 255 = n % 256 := Nat.and_two_pow_sub_one_eq_mod n 8
  have sat (w : UInt16) (bound : w.toNat < 256) : saturate w = w.toUInt8 := by
    simp [saturate, show ¬w.toNat ≥ 32768 by omega, show ¬w.toNat > 255 by omega]
  cases high <;> simp only [halfWord, Bool.false_eq_true, ↓reduceIte]
  all_goals
    rw [sat]
    · apply UInt8.toNat_inj.mp
      simp [Codec.packLE, Avx2Rules.packShift, Avx2Rules.lowMask,
        UInt16.toNat_shiftRight, Nat.shiftRight_eq_div_pow, mask] <;> omega
    · simp [Codec.packLE, Avx2Rules.packShift, Avx2Rules.lowMask, UInt16.toNat_and,
        UInt16.toNat_shiftRight, Nat.shiftRight_eq_div_pow, mask] <;> omega

/-- Lane-local packing picks eight words from each input register, in that order. -/
def split (high : Bool) (first second : Reg) (j : Nat) : UInt8 :=
  let source := if j % 16 < 8 then first else second
  halfWord high (word source (j / 16 * 8 + j % 8))

private def addr (second : Bool) (w : Nat) := w / 8 * 16 + (if second then 8 else 0) + w % 8

theorem split_at (high second : Bool) (a b : Reg) (w : Nat) :
    split high a b (addr second w) =
      (if second then b else a) (2*w + if high then 1 else 0) := by
  have index : addr second w / 16 * 8 + addr second w % 8 = w := by
    cases second <;> simp [addr] <;> omega
  have picked : (if addr second w % 16 < 8 then a else b) = (if second then b else a) := by
    cases second <;> simp only [addr, Bool.false_eq_true, ↓reduceIte] <;>
      split <;> first | rfl | (exfalso; omega)
  rw [split, index, picked, word, halfWord_correct]
  cases high <;> simp

/-- VPSRLW shifts a pair of adjacent bytes together. Masking the result must
remove any bits brought in from the other byte of that 16-bit word. -/
private def shiftByte (v : Reg) (j : Nat) : UInt8 :=
  let w := word v (j / 2) >>> UInt16.ofNat Avx2Rules.digitShift
  if j % 2 = 0 then w.toUInt8 else (w >>> 8).toUInt8

private theorem shift_nibble (v : Reg) (j : Nat) :
    (shiftByte v j &&& Avx2Rules.nibbleMask).toNat = SimdLane.upper (v j) := by
  have h0 := (v (2 * (j / 2))).toNat_lt
  have h1 := (v (2 * (j / 2) + 1)).toNat_lt
  have mask (n : Nat) : n &&& 15 = n % 16 := Nat.and_two_pow_sub_one_eq_mod n 4
  unfold shiftByte
  split
  · rw [show j = 2 * (j/2) by omega] at ⊢ <;>
      simp [word, Codec.packLE, Avx2Rules.digitShift, Avx2Rules.nibbleMask, SimdLane.upper, mask,
        UInt8.toNat_shiftRight, UInt16.toNat_shiftRight, UInt8.toNat_and, Nat.shiftRight_eq_div_pow] <;> omega
  · conv => rhs; rw [show j = 2 * (j/2) + 1 by omega]
    simp [word, Codec.packLE, Avx2Rules.digitShift, Avx2Rules.nibbleMask, SimdLane.upper, mask,
      UInt8.toNat_shiftRight, UInt16.toNat_shiftRight, UInt8.toNat_and, Nat.shiftRight_eq_div_pow]
    omega

/-- VPSHUFB uses the low four bits in the same 128-bit lane and zeroes the
result if bit seven is set. Broadcasting duplicates the same 16 bytes in both lanes. -/
private def shuffle (c : UInt16) (row j key : Nat) : UInt8 :=
  let table := fun p => SimdLane.cell c row (p % 16)
  if key ≥ 128 then 0 else table (j / 16 * 16 + key % 16)

private theorem shuffle_at (c : UInt16) (row j key : Nat) (fits : key < 16) :
    shuffle c row j key = SimdLane.cell c row key := by
  simp [shuffle, show ¬key ≥ 128 by omega, Nat.mod_eq_of_lt fits]

private def multiply (c : UInt16) (base : Nat) (lo hi : Reg) (j : Nat) : UInt8 :=
  let nib := fun b : UInt8 => (b &&& Avx2Rules.nibbleMask).toNat
  ((shuffle c base j (nib (lo j)) ^^^ shuffle c (base+1) j (nib (shiftByte lo j))) ^^^
    shuffle c (base+2) j (nib (hi j))) ^^^ shuffle c (base+3) j (nib (shiftByte hi j))

theorem multiply_at (c : UInt16) (base : Nat) (lo hi : Reg) (j : Nat) :
    multiply c base lo hi j = SimdLane.productByte c base (lo j) (hi j) := by
  simp only [multiply]
  rw [shift_nibble lo j, shift_nibble hi j]
  change (shuffle c base j (SimdLane.lower (lo j)) ^^^ _ ^^^ shuffle _ _ j (SimdLane.lower (hi j)) ^^^ _) = _
  rw [shuffle_at _ _ _ _ (SimdLane.digits_fit (lo j)).1,
      shuffle_at _ _ _ _ (SimdLane.digits_fit (lo j)).2,
      shuffle_at _ _ _ _ (SimdLane.digits_fit (hi j)).1,
      shuffle_at _ _ _ _ (SimdLane.digits_fit (hi j)).2]
  simp [SimdLane.productByte, UInt8.xor_assoc]

/-- The agreed low and high bytes of a product stay together through
the pack, both 128-bit shuffle lanes, and the inverse interleave. -/
private def term (c : UInt16) (src : Bool → Reg) (base j : Nat) :=
  multiply c base (split false (src false) (src true)) (split true (src false) (src true)) j

private theorem high_table_base : Avx2Rules.highBase = 4 := by decide

private theorem term_correct (c : UInt16) (src : Bool → Reg) (second : Bool) (w : Nat) :
    Codec.packLE (term c src 0 (addr second w)) (term c src Avx2Rules.highBase (addr second w)) =
      WordProduct.mul c (word (src second) w) := by
  unfold term
  rw [high_table_base, multiply_at, multiply_at, split_at, split_at]
  cases second <;> exact SimdLane.product_correct _ _ _

private theorem pack_xor (a b c d : UInt8) :
    Codec.packLE (a ^^^ c) (b ^^^ d) = Codec.packLE a b ^^^ Codec.packLE c d := by
  let x := Codec.packLE a b ^^^ Codec.packLE c d
  have ok := CompactPair.packBytes x
  simpa only [x, UInt16.toUInt8_xor, UInt16.shiftRight_xor, (SimdLane.unpack a b).1,
    (SimdLane.unpack c d).1, (SimdLane.unpack a b).2, (SimdLane.unpack c d).2] using ok

private def sumByte (ix : List I) (c : I → UInt16) (src : I → Bool → Reg)
    (base j : Nat) (initial : UInt8) :=
  ix.foldl (fun acc i => acc ^^^ term (c i) (src i) base j) initial

private theorem sum_correct (ix : List I) (c : I → UInt16) (src : I → Bool → Reg)
    (second : Bool) (w : Nat) (a b : UInt8) :
    Codec.packLE (sumByte ix c src 0 (addr second w) a)
        (sumByte ix c src Avx2Rules.highBase (addr second w) b) =
      ix.foldl (fun acc i => acc ^^^ WordProduct.mul (c i) (word (src i second) w)) (Codec.packLE a b) := by
  induction ix generalizing a b with
  | nil => rfl
  | cons i rest ih =>
    simp only [sumByte, List.foldl_cons]
    change Codec.packLE (sumByte rest c src 0 _ (a ^^^ _))
      (sumByte rest c src Avx2Rules.highBase _ (b ^^^ _)) = _
    rw [ih, pack_xor, term_correct]

/-- VPUNPCKLBW and VPUNPCKHBW each interleave eight bytes per 128-bit lane,
selecting the first or second half of the original input pair. -/
private def unpack (second : Bool) (lo hi : Reg) (j : Nat) : UInt8 :=
  (if j % 2 = 0 then lo else hi) (j / 16 * 16 + (if second then 8 else 0) + (j % 16) / 2)

/-- Per-register outputs of the AVX2 block, including destination XOR on later groups. -/
def block (ix : List I) (c : I → UInt16) (src : I → Bool → Reg)
    (add : Bool) (old : Bool → Reg) (second : Bool) (j : Nat) : UInt8 :=
  let v := unpack second (fun pos => sumByte ix c src 0 pos 0)
    (fun pos => sumByte ix c src Avx2Rules.highBase pos 0) j
  if add then v ^^^ old second j else v

/-- A 64-byte iteration computes all sixteen words in each of the two
output registers. Both overwriting and XORing previous destination bytes are covered. -/
theorem block_word (ix : List I) (c : I → UInt16) (src : I → Bool → Reg)
    (add : Bool) (old : Bool → Reg) (second : Bool) (w : Nat) (_inside : w < 16) :
    word (block ix c src add old second) w =
      let products := ix.foldl (fun acc i => acc ^^^ WordProduct.mul (c i) (word (src i second) w)) 0
      if add then products ^^^ word (old second) w else products := by
  have even : (2*w) / 16 * 16 + (if second then 8 else 0) + (2*w % 16)/2 = addr second w := by
    cases second <;> simp [addr] <;> omega
  have odd : (2*w+1) / 16 * 16 + (if second then 8 else 0) + ((2*w+1) % 16)/2 = addr second w := by
    cases second <;> simp [addr] <;> omega
  have result := sum_correct ix c src second w 0 0
  cases add <;> simp only [word, block, unpack, even, odd, Nat.mul_mod_right,
    show (2*w+1)%2 ≠ 0 by omega, ↓reduceIte, Bool.false_eq_true]
  · exact result
  · rw [pack_xor, result]
    rfl

/-- With only 32 bytes left the second input is zero and only the first
register is stored. No second-register source can affect this output. -/
theorem partial_word (ix : List I) (c : I → UInt16) (src : I → Reg)
    (add : Bool) (old : Reg) (w : Nat) (inside : w < 16) :
    word (block ix c (fun i b => if b then fun _ => 0 else src i) add
      (fun _ => old) false) w =
      let products := ix.foldl (fun acc i => acc ^^^ WordProduct.mul (c i) (word (src i) w)) 0
      if add then products ^^^ word old w else products :=
  block_word ix c _ add _ false w inside

/-- The full 64-byte loop, optional 32-byte pass and scalar tail partition the
entire destination; both vector loads lie inside the corresponding source slice. -/
theorem partition (len : Nat) :
    let full := len / Avx2Rules.largeBytes * Avx2Rules.largeBytes
    let tail := if full + Avx2Rules.smallBytes ≤ len then full + Avx2Rules.smallBytes else full
    (∀ i < len / Avx2Rules.largeBytes, i * 64 + 64 ≤ len) ∧ tail ≤ len ∧ len - tail < 32 := by
  simp only [Avx2Rules.largeBytes, Avx2Rules.smallBytes]
  split <;> exact ⟨by intros; omega, by omega, by omega⟩

private def secondHalf (col : Nat) := decide (col % 32 ≥ 16)

private def groupOffset (col : Nat) := col / 32 * 64

private def load (row : Bytes) (col : Nat) (second : Bool) (j : Nat) : UInt8 :=
  row[groupOffset col + (if second then 32 else 0) + j]?.getD 0

/-- A complete iteration loads both registers. The 32-byte pass supplies a zero
register as the second operand, matching its guarded final load. -/
private def sourceReg (row : Bytes) (len col : Nat) (second : Bool) : Reg :=
  if groupOffset col + Avx2Rules.largeBytes ≤ len ∨ second = false then load row col second
  else fun _ => 0

/-- The complete loop and optional half-block end at this absolute symbol index. -/
def tailStart (len : Nat) : Nat :=
  let full := len / Avx2Rules.largeBytes * Avx2Rules.largeBytes
  (full + if full + Avx2Rules.smallBytes ≤ len then Avx2Rules.smallBytes else 0) / 2

private theorem tailStart_eq (len : Nat) : tailStart len = len / 32 * 16 := by
  simp only [tailStart, Avx2Rules.largeBytes, Avx2Rules.smallBytes]
  split <;> omega

private theorem loaded_word (row : Bytes) (len col : Nat)
    (inside : col < row.length / 2) (vector : col < tailStart len) :
    KernelRow.readWord row col = some (word (sourceReg row len col (secondHalf col)) (col % 16)) := by
  rw [tailStart_eq] at vector
  have valid : groupOffset col + Avx2Rules.largeBytes ≤ len ∨ secondHalf col = false := by
    simp [groupOffset, Avx2Rules.largeBytes, secondHalf]; omega
  have idx : groupOffset col + (if secondHalf col then 32 else 0) + 2*(col%16) = 2*col := by
    simp only [groupOffset, secondHalf, decide_eq_true_eq]; split <;> omega
  have idx' : groupOffset col + (if secondHalf col then 32 else 0) + (2*(col%16)+1) = 2*col+1 := by omega
  have l : 2*col < row.length := by omega
  have h : 2*col+1 < row.length := by omega
  simp [KernelRow.readWord, word, sourceReg, valid, load, idx, idx', List.getElem?_eq_getElem l,
    List.getElem?_eq_getElem h]

/-- Read a destination byte in the register stored by the full or partial vector pass. -/
def vectorByte (ix : List I) (c : I → UInt16) (src : I → Bytes) (add : Bool) (dst : Bytes)
    (j : Nat) : UInt8 :=
  let col := j/2
  block ix c (fun i => sourceReg (src i) dst.length col) add (load dst col)
    (secondHalf col) (j % 32)

private theorem fold_xor (ix : List I) (val : I → UInt16) (a b : UInt16) :
    ix.foldl (fun x i => x ^^^ val i) (a ^^^ b) =
      ix.foldl (fun x i => x ^^^ val i) a ^^^ b := by
  induction ix generalizing a with
  | nil => rfl
  | cons i rest ih =>
    simp only [List.foldl_cons]
    rw [show a ^^^ b ^^^ val i = (a ^^^ val i) ^^^ b by
      rw [UInt16.xor_assoc, UInt16.xor_comm b, ← UInt16.xor_assoc], ih]

private theorem fold_read (ix : List I) (c val : I → UInt16) (sample : I → Option UInt16)
    (nz : ∀ i ∈ ix, c i ≠ 0) (seen : ∀ i ∈ ix, sample i = some (val i)) (acc : UInt16) :
    KernelRow.accumulate .nibbles ix c sample acc =
      some (ix.foldl (fun a i => a ^^^ WordProduct.mul (c i) (val i)) acc) := by
  induction ix generalizing acc with
  | nil => rfl
  | cons i rest ih =>
    rw [KernelRow.accumulate_cons_nonzero _ _ _ _ _ _ (val i) (nz _ (.head _)) (seen _ (.head _))]
    exact ih (fun j h => nz j (.tail _ h)) (fun j h => seen j (.tail _ h)) _

/-- Evaluating and storing any pair in the native vector prefix implements the
scalar recurrence at that absolute column of every real source and destination. -/
theorem vector_writes (ix : List I) (c : I → UInt16) (src : I → Bytes) (add : Bool) (dst : Bytes)
    (nz : ∀ i ∈ ix, c i ≠ 0) (width : ∀ i ∈ ix, (src i).length = dst.length)
    (col : Nat) (vector : col < tailStart dst.length) :
    KernelRow.accumulate .nibbles ix c (fun i => KernelRow.readWord (src i) col)
      (if add then (KernelRow.readWord dst col).getD 0 else 0) =
      some (Codec.packLE (vectorByte ix c src add dst (2*col))
        (vectorByte ix c src add dst (2*col+1))) := by
  have inside : col < dst.length / 2 := by rw [tailStart_eq] at vector; omega
  let xs := fun i => sourceReg (src i) dst.length col
  let side := secondHalf col
  let w := col % 16
  have bounds : w < 16 := Nat.mod_lt _ (by decide)
  have pair :
      Codec.packLE (vectorByte ix c src add dst (2*col)) (vectorByte ix c src add dst (2*col+1)) =
      word (block ix c xs add (load dst col) side) w := by
    simp only [vectorByte, show (2*col)/2 = col by omega, show (2*col+1)/2 = col by omega,
      show (2*col)%32 = 2*(col%16) by omega, show (2*col+1)%32 = 2*(col%16)+1 by omega]
    rfl
  have dstSource : sourceReg dst dst.length col side = load dst col side := by
    have ok : groupOffset col + Avx2Rules.largeBytes ≤ dst.length ∨ side = false := by
      rw [tailStart_eq] at vector
      simp [groupOffset, Avx2Rules.largeBytes, side, secondHalf]; omega
    simp [sourceReg, ok]
  have dw := loaded_word dst dst.length col inside vector
  change KernelRow.readWord dst col = some (word (sourceReg dst dst.length col side) w) at dw
  rw [dstSource] at dw
  rw [pair, block_word ix c xs add (load dst col) side w bounds, dw, Option.getD_some]
  have seen (i) (m : i ∈ ix) := loaded_word (src i) dst.length col (width i m ▸ inside) vector
  rw [fold_read ix c (fun i => word (xs i side) w) _ nz seen]
  cases add <;> simp only [Bool.false_eq_true, ↓reduceIte]
  have shift := fold_xor ix (fun i => WordProduct.mul (c i) (word (xs i side) w)) 0
    (word (load dst col side) w)
  simpa using shift

/-- The output of the AVX2 vector loops followed by the absolute-offset portable tail. -/
def applyRow (ix : List I) (c : I → UInt16) (src : I → Bytes) (add : Bool) (dst : Bytes) :=
  SimdLane.finishRow ix c src add (tailStart dst.length) dst (vectorByte ix c src add dst)

/-- For every in-range word of every destination size, the complete AVX2 group
returns the same column accumulator as the native codeword reconstruction. -/
theorem apply_writes (ix : List I) (c : I → UInt16) (src : I → Bytes) (add : Bool) (dst : Bytes)
    (nz : ∀ i ∈ ix, c i ≠ 0) (width : ∀ i ∈ ix, (src i).length = dst.length) :
    (applyRow ix c src add dst).length = dst.length ∧
      ∀ col < dst.length / 2, KernelRow.accumulate .nibbles ix c (fun i => KernelRow.readWord (src i) col)
        (if add then (KernelRow.readWord dst col).getD 0 else 0) =
        KernelRow.readWord (applyRow ix c src add dst) col :=
  SimdLane.finish_writes ix c src add _ dst _ (by rw [tailStart_eq]; omega) nz width
    (vector_writes ix c src add dst nz width)

/-- The native filter/zero/group dispatch gives exactly the same bytes as the
portable backend, starting with any even-sized destination. -/
theorem combine_eq_scalar (ix : List I) (c : I → UInt16) (src : I → Bytes) (dst : Bytes)
    (even : dst.length % 2 = 0) (width : ∀ i ∈ ix, c i ≠ 0 → (src i).length = dst.length) :
    ScalarWrites.dispatch ix c src dst (fun group => applyRow group c src false dst) =
      ScalarWrites.combine ix c src dst := by
  apply SimdLane.dispatch_eq ix c src dst _ even width
  intro group _ nz sizes
  exact apply_writes group c src false dst nz sizes

end Sumeragi.Availability.Avx2
