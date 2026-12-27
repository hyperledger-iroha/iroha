import Sumeragi.AvailabilityScalarWrites

/-! Nibble table lookup and byte ranges shared by the NEON and AVX2 vector kernels. -/
namespace Sumeragi.Availability.SimdLane

/-- A byte in the coefficient's eight adjacent 16-byte table rows. -/
def cell (c : UInt16) (row index : Nat) : UInt8 :=
  let table := (KernelLookup.buildNibbles c).getD []
  ((table[row]?.getD [])[index]?).getD 0

def lower (b : UInt8) := (b &&& 0x0f).toNat
def upper (b : UInt8) := (b >>> 4).toNat

/-- The low (base 0) or high (base 4) product byte from four table lookups. -/
def productByte (c : UInt16) (base : Nat) (lo hi : UInt8) : UInt8 :=
  (cell c base (lower lo) ^^^ cell c (base+1) (upper lo)) ^^^
    (cell c (base+2) (lower hi) ^^^ cell c (base+3) (upper hi))

theorem unpack (lo hi : UInt8) :
    (Codec.packLE lo hi).toUInt8 = lo ∧ ((Codec.packLE lo hi) >>> 8).toUInt8 = hi := by
  constructor <;> apply UInt8.toNat_inj.mp
  all_goals
    have l := lo.toNat_lt
    have h := hi.toNat_lt
    simp [Codec.packLE, UInt16.toNat_shiftRight, Nat.shiftRight_eq_div_pow] <;> omega

theorem digits_fit (b : UInt8) : lower b < 16 ∧ upper b < 16 := by
  have h := b.toNat_lt
  have mask : b.toNat &&& 15 = b.toNat % 16 := Nat.and_two_pow_sub_one_eq_mod _ 4
  simp [lower, upper, UInt8.toNat_shiftRight, Nat.shiftRight_eq_div_pow, UInt8.toNat_and, mask]
  omega

/-- All modeled table accesses hit constructed cells, including indices 0 and 15. -/
theorem cell_defined (c : UInt16) {row index : Nat} (r : row < 8) (i : index < 16) :
    ∃ t line, KernelLookup.buildNibbles c = some t ∧ t[row]? = some line ∧
      line[index]? = some (cell c row index) := by
  obtain ⟨t, built, rows, sizes⟩ := KernelLookup.nibble_shape c
  have hr : row < t.length := by omega
  have hi : index < t[row].length := by rw [sizes _ (List.getElem_mem _)]; exact i
  exact ⟨t, t[row], built, List.getElem?_eq_getElem hr, by simp [cell, built, List.getElem?_eq_getElem hr, List.getElem?_eq_getElem hi]⟩

/-- Two vector lookup trees reduce to the scalar kernel's finite-field product. -/
theorem product_correct (c : UInt16) (lo hi : UInt8) :
    Codec.packLE (productByte c 0 lo hi) (productByte c 4 lo hi) =
      WordProduct.mul c (Codec.packLE lo hi) := by
  obtain ⟨t, built, _, _⟩ := KernelLookup.nibble_shape c
  have refs (row index : Nat) (r : row < 8) (i : index < 16) :
      t[row]?.bind (fun line => line[index]?) = some (cell c row index) := by
    obtain ⟨t', line, h, got, read⟩ := cell_defined c r i
    obtain rfl := Option.some.inj (h.symm.trans built)
    simp [got, read]
  have correct := KernelLookup.nibbleMul_correct c (Codec.packLE lo hi)
  rw [built] at correct
  have read := KernelLookup.nibble_coordinates t lo hi
  change KernelLookup.nibbleMul t (Codec.packLE lo hi) = some _ at correct
  simp only [read, (unpack lo hi).1, (unpack lo hi).2] at correct
  have dl (v : UInt8) : (v &&& 15).toNat = lower v := rfl
  have dh (v : UInt8) : (v >>> 4).toNat = upper v := rfl
  simp only [dl, dh] at correct
  simp only [refs 0 _ (by decide) (digits_fit lo).1, refs 1 _ (by decide) (digits_fit lo).2,
    refs 2 _ (by decide) (digits_fit hi).1, refs 3 _ (by decide) (digits_fit hi).2,
    refs 4 _ (by decide) (digits_fit lo).1, refs 5 _ (by decide) (digits_fit lo).2,
    refs 6 _ (by decide) (digits_fit hi).1, refs 7 _ (by decide) (digits_fit hi).2,
    bind, Option.bind_some, pure, Option.some.injEq] at correct
  simpa [productByte, UInt8.xor_assoc] using correct

/-- After consuming every full vector block, the exact residual byte interval
is used by the portable tail. Arithmetic is over checked slice lengths. -/
theorem partition (len step : Nat) (positive : 0 < step) :
    len / step * step ≤ len ∧ len - len / step * step = len % step ∧ len % step < step := by
  have eq := Nat.mod_add_div len step
  rw [Nat.mul_comm step (len / step)] at eq
  exact ⟨by omega, by omega, Nat.mod_lt _ positive⟩

/-- Materialize all vector stores in the prefix before the scalar tail. -/
def prefixStores (start : Nat) (dst : Bytes) (vectorByte : Nat → UInt8) : Bytes :=
  (List.range (2*start)).map vectorByte ++ dst.drop (2*start)

def finishRow (ix : List I) (c : I → UInt16) (src : I → Bytes) (add : Bool) (start : Nat)
    (dst : Bytes) (vectorByte : Nat → UInt8) : Bytes :=
  ScalarWrites.tail ix c src add start (prefixStores start dst vectorByte)

theorem finish_writes (ix : List I) (c : I → UInt16) (src : I → Bytes) (add : Bool) (start : Nat)
    (dst : Bytes) (vectorByte : Nat → UInt8) (cut : 2*start ≤ dst.length)
    (nz : ∀ i ∈ ix, c i ≠ 0) (width : ∀ i ∈ ix, (src i).length = dst.length)
    (front : ∀ col < start, KernelRow.accumulate .nibbles ix c (fun i => KernelRow.readWord (src i) col)
        (if add then (KernelRow.readWord dst col).getD 0 else 0) =
      some (Codec.packLE (vectorByte (2*col)) (vectorByte (2*col+1)))) :
    (finishRow ix c src add start dst vectorByte).length = dst.length ∧
      ∀ col < dst.length / 2, KernelRow.accumulate .nibbles ix c (fun i => KernelRow.readWord (src i) col)
        (if add then (KernelRow.readWord dst col).getD 0 else 0) =
        KernelRow.readWord (finishRow ix c src add start dst vectorByte) col := by
  let frontBytes := (List.range (2*start)).map vectorByte
  let stores := prefixStores start dst vectorByte
  have length : stores.length = dst.length := by
    simp only [stores, prefixStores, List.length_append, List.length_map, List.length_range, List.length_drop]
    omega
  have psize : frontBytes.length = 2*start := by simp [frontBytes]
  have tail := ScalarWrites.tail_writes ix c src add start stores (length.symm ▸ cut) nz
    (fun i m => (width i m).trans length.symm)
  have prefixReads (xs : Bytes) (k : Nat) (hk : k < 2*start) (same : xs.take (2*start) = stores.take (2*start)) :
      xs[k]? = some (vectorByte k) := by
    rw [← List.getElem?_take_of_lt hk, same, List.getElem?_take_of_lt hk]
    change (frontBytes ++ dst.drop (2*start))[k]? = _
    rw [List.getElem?_append_left (psize.symm ▸ hk)]
    simp [frontBytes, List.getElem?_range hk]
  have suffixReads (k : Nat) (hk : 2*start ≤ k) : stores[k]? = dst[k]? := by
    change (frontBytes ++ dst.drop (2*start))[k]? = _
    rw [List.getElem?_append_right (psize.symm ▸ hk), psize, List.getElem?_drop,
      Nat.add_sub_of_le hk]
  constructor
  · simp only [finishRow, ScalarWrites.tail, List.length_append, List.length_take, ScalarWrites.pairs_length,
      List.length_drop, ← show stores = prefixStores start dst vectorByte from rfl, length]
    omega
  · intro col inside
    by_cases early : col < start
    · have low := prefixReads _ (2*col) (by omega) tail.1
      have high := prefixReads _ (2*col+1) (by omega) tail.1
      rw [front col early]
      change _ = KernelRow.readWord (ScalarWrites.tail ix c src add start stores) col
      simp [KernelRow.readWord, low, high]
    · have same : KernelRow.readWord stores col = KernelRow.readWord dst col := by
        simp only [KernelRow.readWord, suffixReads (2*col) (by omega), suffixReads (2*col+1) (by omega)]
      simpa only [same] using tail.2 col (length.symm ▸ inside) (by omega)

private theorem row_ext (a b : Bytes) (size : a.length = b.length) (even : a.length % 2 = 0)
    (words : ∀ col < a.length/2, KernelRow.readWord a col = KernelRow.readWord b col) : a = b := by
  apply List.ext_getElem size
  intro i ai bi
  have fits : i/2 < a.length/2 := by omega
  have al : 2*(i/2) < a.length := by omega
  have ah : 2*(i/2)+1 < a.length := by omega
  have bl := size ▸ al
  have bh := size ▸ ah
  have paired := words (i/2) fits
  simp only [KernelRow.readWord, List.getElem?_eq_getElem al, List.getElem?_eq_getElem ah,
    List.getElem?_eq_getElem bl, List.getElem?_eq_getElem bh, bind, Option.bind_some, pure,
    Option.some.injEq] at paired
  by_cases low : i % 2 = 0
  · have eq := congrArg UInt16.toUInt8 paired
    simpa only [(unpack _ _).1, show 2*(i/2) = i by omega] using eq
  · have eq := congrArg (fun w : UInt16 => (w >>> 8).toUInt8) paired
    simpa only [(unpack _ _).2, show 2*(i/2)+1 = i by omega] using eq

/-- Feeding any verified SIMD group into the original zero filter and dispatch
returns exactly the portable row for each admissible protocol input. -/
theorem dispatch_eq (ix : List I) (c : I → UInt16) (src : I → Bytes) (dst : Bytes)
    (write : List I → Bytes) (even : dst.length % 2 = 0)
    (width : ∀ i ∈ ix, c i ≠ 0 → (src i).length = dst.length)
    (correct : ∀ group, group ≠ [] → (∀ i ∈ group, c i ≠ 0) →
      (∀ i ∈ group, (src i).length = dst.length) →
      (write group).length = dst.length ∧ ∀ col < dst.length / 2,
        KernelRow.accumulate .nibbles group c (fun i => KernelRow.readWord (src i) col) 0 =
          KernelRow.readWord (write group) col) :
    ScalarWrites.dispatch ix c src dst write = ScalarWrites.combine ix c src dst := by
  let active := ix.filter (fun i => c i != 0)
  have nz (i) (member : i ∈ active) := bne_iff_ne.mp (List.mem_filter.mp member).2
  have widths (i) (member : i ∈ active) := width i (List.mem_filter.mp member).1 (nz i member)
  by_cases empty : active = []
  · simp [ScalarWrites.dispatch, ScalarWrites.combine, ← show active = ix.filter (fun i => c i != 0) from rfl, empty]
  · have ⟨size, words⟩ := correct active empty nz widths
    have eq : write active = ScalarWrites.scalar active c src false dst := by
      refine row_ext _ _ (size.trans (ScalarWrites.scalar_length ..).symm) (by simpa only [size] using even) ?_
      intro col inside
      have here := size ▸ inside
      rw [← words col here, KernelRow.accumulate_tables .nibbles (ScalarWrites.kind dst.length)]
      exact ScalarWrites.group_read active c src false dst empty nz widths col here
    simp only [ScalarWrites.combine, ScalarWrites.dispatch, ← show active = ix.filter (fun i => c i != 0) from rfl, eq]

end Sumeragi.Availability.SimdLane
