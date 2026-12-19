import Sumeragi.AvailabilitySimdLane
import Sumeragi.AvailabilityNeonRules

/-! NEON's 16 unsigned byte lanes, LD2, ST2, and four consecutive register
tables. Byte buffers are views at checked offsets. The interpretation assumes
the documented instruction semantics and live disjoint Rust destination storage. -/
namespace Sumeragi.Availability.Neon

abbrev Reg := Fin 16 → UInt8
abbrev Split := Reg × Reg
abbrev Memory := Nat → UInt8

/-- Two-way byte deinterleave at one valid 32-byte block address. -/
def load2 (mem : Memory) (offset : Nat) : Split :=
  (fun j => mem (offset + 2 * j.val), fun j => mem (offset + 2 * j.val + 1))

/-- Interleave into the actual 32 output byte positions. -/
def store2 (regs : Split) (byte : Fin 32) : UInt8 :=
  let lane : Fin 16 := ⟨byte.val / 2, by have := byte.isLt; omega⟩
  if byte.val % 2 = 0 then regs.1 lane else regs.2 lane

theorem store_lanes (regs : Split) (j : Fin 16) :
    store2 regs ⟨2*j.val, by have := j.isLt; omega⟩ = regs.1 j ∧
    store2 regs ⟨2*j.val+1, by have := j.isLt; omega⟩ = regs.2 j := by
  simp [store2, show (2*j.val+1)/2 = j.val by omega]

/-- TBL returns zero for an index beyond its 16-byte register. LD1x4 loads
four adjacent register rows at the base byte address of each table half. -/
private def tbl (c : UInt16) (base reg digit : Nat) : UInt8 :=
  if digit < 16 then SimdLane.cell c ((base + 16 * reg) / 16) digit else 0

private def half (c : UInt16) (base : Nat) (lo hi : UInt8) : UInt8 :=
  (tbl c base 0 (lo &&& NeonRules.mask).toNat ^^^ tbl c base 1 (lo >>> 4).toNat) ^^^
    (tbl c base 2 (hi &&& NeonRules.mask).toNat ^^^ tbl c base 3 (hi >>> 4).toNat)

private theorem half_eq (c : UInt16) (base : Nat) (lo hi : UInt8) :
    half c (16 * base) lo hi = SimdLane.productByte c base lo hi := by
  have mask : NeonRules.mask = 15 := by decide
  simp only [half, mask, ← show ∀ b : UInt8, SimdLane.lower b = (b &&& 15).toNat from fun _ => rfl,
    ← show ∀ b : UInt8, SimdLane.upper b = (b >>> 4).toNat from fun _ => rfl,
    tbl, if_pos (SimdLane.digits_fit lo).1, if_pos (SimdLane.digits_fit lo).2,
    if_pos (SimdLane.digits_fit hi).1, if_pos (SimdLane.digits_fit hi).2]
  have row (n : Nat) : (16 * base + 16 * n) / 16 = base + n := by omega
  simp only [row, SimdLane.productByte, Nat.add_zero]

private theorem pack_xor (a b x y : UInt8) :
    Codec.packLE (a ^^^ x) (b ^^^ y) = Codec.packLE a b ^^^ Codec.packLE x y := by
  simpa only [UInt16.toUInt8_xor, UInt16.shiftRight_xor,
    (SimdLane.unpack a b).1, (SimdLane.unpack a b).2, (SimdLane.unpack x y).1,
    (SimdLane.unpack x y).2] using CompactPair.packBytes (Codec.packLE a b ^^^ Codec.packLE x y)

/-- XOR the product into the original low and high accumulator registers. -/
def multiplyAdd (acc symbols : Split) (c : UInt16) : Split :=
  (fun j => acc.1 j ^^^ half c 0 (symbols.1 j) (symbols.2 j),
   fun j => acc.2 j ^^^ half c NeonRules.highOffset (symbols.1 j) (symbols.2 j))

def word (r : Split) (lane : Fin 16) := Codec.packLE (r.1 lane) (r.2 lane)

theorem multiplyAdd_lane (acc symbols : Split) (c : UInt16) (lane : Fin 16) :
    word (multiplyAdd acc symbols c) lane = word acc lane ^^^ WordProduct.mul c (word symbols lane) := by
  have high : NeonRules.highOffset = 16 * 4 := by decide
  simp only [word, multiplyAdd, high, pack_xor, half_eq c 4,
    half_eq c 0, SimdLane.product_correct]

/-- The loop uses one table and real source at a time for all sixteen lanes. -/
def fold (ix : List I) (c : I → UInt16) (src : I → Memory) (offset : Nat) (acc : Split) :=
  ix.foldl (fun r i => multiplyAdd r (load2 (src i) offset) (c i)) acc

private theorem fold_lane (ix : List I) (c : I → UInt16) (src : I → Memory)
    (offset : Nat) (acc : Split) (lane : Fin 16) (nz : ∀ i ∈ ix, c i ≠ 0) :
    KernelRow.accumulate .nibbles ix c (fun i => some (word (load2 (src i) offset) lane)) (word acc lane) =
      some (word (fold ix c src offset acc) lane) := by
  induction ix generalizing acc with
  | nil => rfl
  | cons i rest ih =>
    rw [KernelRow.accumulate_cons_nonzero _ _ _ _ _ _ _ (nz i (.head _)) rfl]
    rw [← multiplyAdd_lane]
    exact ih _ (fun j m => nz j (.tail _ m))

/-- Running the native group at a checked 32-byte offset, then reading either
half of its ST2 result, gives the same little-endian word as the scalar fold.
The destination may contain arbitrary bytes before the first overwrite. -/
theorem block_writes (ix : List I) (c : I → UInt16) (src : I → Memory)
    (dst : Memory) (offset : Nat) (add : Bool) (lane : Fin 16) (nz : ∀ i ∈ ix, c i ≠ 0) :
    let acc := if add then load2 dst offset else ((fun _ => 0), fun _ => 0)
    let written := store2 (fold ix c src offset acc)
    KernelRow.accumulate .nibbles ix c (fun i =>
      some (Codec.packLE (src i (offset + 2*lane.val)) (src i (offset + 2*lane.val + 1))))
      (if add then Codec.packLE (dst (offset + 2*lane.val)) (dst (offset + 2*lane.val+1)) else 0) =
      some (Codec.packLE
        (written ⟨2*lane.val, by have := lane.isLt; omega⟩)
        (written ⟨2*lane.val+1, by have := lane.isLt; omega⟩)) := by
  dsimp only
  rw [(store_lanes _ lane).1, (store_lanes _ lane).2]
  cases add
  · exact fold_lane ix c src offset ((fun _ => 0), fun _ => 0) lane nz
  · exact fold_lane ix c src offset (load2 dst offset) lane nz

/-- Each 64-byte iteration consumes two disjoint 32-byte blocks. The optional
32-byte block and scalar tail cover exactly the residual bytes, including a
full-block boundary with an empty tail. -/
theorem ranges (len : Nat) (even : len % 2 = 0) :
    let after64 := len / 64 * 64
    let tail := if after64 + 32 ≤ len then after64 + 32 else after64
    tail = len / 32 * 32 ∧ tail ≤ len ∧ len - tail < 32 ∧ (len - tail) % 2 = 0 ∧
      (∀ n < len / 64, n*64 + 32 + 32 ≤ len) ∧
      (∀ col < len / 2, 2*col < after64 ∨
        (after64 ≤ 2*col ∧ 2*col < tail) ∨ (tail ≤ 2*col ∧ 2*col+1 < len)) := by
  dsimp only
  split <;> exact ⟨by omega, by omega, by omega, by omega,
    by intro n h; omega, by intro col h; omega⟩

/-- The byte store for each 32-byte half-block at its absolute destination address. -/
def vectorByte (ix : List I) (c : I → UInt16) (src : I → Bytes) (dst : Bytes)
    (add : Bool) (position : Nat) : UInt8 :=
  let address := position / 32 * 32
  let mem (b : Bytes) (n : Nat) := b[n]?.getD 0
  let before := if add then load2 (mem dst) address else ((fun _ => 0), fun _ => 0)
  store2 (fold ix c (fun i => mem (src i)) address before) ⟨position % 32, Nat.mod_lt _ (by decide)⟩

private theorem read_at (bs : Bytes) (col : Nat) (fits : col < bs.length / 2) :
    KernelRow.readWord bs col = some (Codec.packLE (bs[2*col]?.getD 0) (bs[2*col+1]?.getD 0)) := by
  have lo : 2*col < bs.length := by omega
  have hi : 2*col+1 < bs.length := by omega
  simp [KernelRow.readWord, List.getElem?_eq_getElem lo, List.getElem?_eq_getElem hi]

private theorem vector_writes (ix : List I) (c : I → UInt16) (src : I → Bytes) (dst : Bytes)
    (add : Bool) (nz : ∀ i ∈ ix, c i ≠ 0) (width : ∀ i ∈ ix, (src i).length = dst.length)
    (col : Nat) (inside : col < dst.length / 2) :
    KernelRow.accumulate .nibbles ix c (fun i => KernelRow.readWord (src i) col)
        (if add then (KernelRow.readWord dst col).getD 0 else 0) =
      some (Codec.packLE (vectorByte ix c src dst add (2*col))
        (vectorByte ix c src dst add (2*col+1))) := by
  let mem (bs : Bytes) (n : Nat) := bs[n]?.getD 0
  let j : Fin 16 := ⟨col % 16, Nat.mod_lt _ (by decide)⟩
  let offset := col / 16 * 32
  have lo : offset + 2*j.val = 2*col := by dsimp [offset, j]; omega
  have h := block_writes ix c (fun i => mem (src i)) (mem dst) offset add j nz
  dsimp only at h
  have buf : KernelRow.accumulate .nibbles ix c (fun i => KernelRow.readWord (src i) col)
        (if add then (KernelRow.readWord dst col).getD 0 else 0) =
      KernelRow.accumulate .nibbles ix c (fun i => some (Codec.packLE (mem (src i) (2*col))
        (mem (src i) (2*col+1)))) (if add then Codec.packLE (mem dst (2*col)) (mem dst (2*col+1)) else 0) := by
    rw [read_at dst col inside, Option.getD_some]
    apply KernelRow.accumulate_congr
    intro i m
    exact read_at _ _ (by rwa [width i m])
  rw [buf]
  unfold vectorByte
  have offsets : (2*col)/32*32 = offset ∧ (2*col+1)/32*32 = offset := by dsimp [offset]; omega
  have lanes : (2*col)%32 = 2*j.val ∧ (2*col+1)%32 = 2*j.val+1 := by dsimp [j]; omega
  simpa only [offsets.1, offsets.2, lanes.1, lanes.2, lo] using h

/-- The paired 64-byte loops, the optional 32-byte final vector and the
scalar tail produce the exact original single-group word sum at every column. -/
theorem whole_group (ix : List I) (c : I → UInt16) (src : I → Bytes) (dst : Bytes)
    (add : Bool) (even : dst.length % 2 = 0) (nz : ∀ i ∈ ix, c i ≠ 0)
    (width : ∀ i ∈ ix, (src i).length = dst.length) :
    let start := dst.length / 32 * 16
    let row := SimdLane.finishRow ix c src add start dst (vectorByte ix c src dst add)
    row.length = dst.length ∧ ∀ col < dst.length / 2,
      KernelRow.accumulate .nibbles ix c (fun i => KernelRow.readWord (src i) col)
        (if add then (KernelRow.readWord dst col).getD 0 else 0) = KernelRow.readWord row col := by
  dsimp only
  have coverage := ranges dst.length even
  have cut : 2 * (dst.length / 32 * 16) ≤ dst.length := by omega
  exact SimdLane.finish_writes ix c src add _ dst _ cut nz width
    (fun col h => vector_writes ix c src dst add nz width col (by omega))

/-- The complete NEON dispatch and scalar dispatch agree on every returned byte,
including empty/all-zero coefficients, partial final vector blocks and prior data. -/
theorem combine_eq_scalar (ix : List I) (c : I → UInt16) (src : I → Bytes) (dst : Bytes)
    (even : dst.length % 2 = 0) (width : ∀ i ∈ ix, c i ≠ 0 → (src i).length = dst.length) :
    ScalarWrites.dispatch ix c src dst (fun group => SimdLane.finishRow group c src false
      (dst.length / 32 * 16) dst (vectorByte group c src dst false)) = ScalarWrites.combine ix c src dst := by
  apply SimdLane.dispatch_eq ix c src dst _ even width
  intro group _ nz widths
  exact whole_group group c src dst false even nz widths

end Sumeragi.Availability.Neon
