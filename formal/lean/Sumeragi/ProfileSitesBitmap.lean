import Sumeragi.ProfileSites
import Sumeragi.CompiledSignerKeysProgram
import Sumeragi.CompiledPoolProgram

/-! Release-profile verdicts for the certificate-bitmap sites in
`crates/iroha_sumeragi/src/types.rs`, stated over the generated
`CompiledSignerKeys` and `CompiledPoolProgram` definitions. Those programs model
byte shifts and index arithmetic on `Nat`; the theorems show that the checked
`usize`/`u8` operations they abstract cannot overflow on the modelled paths, and
that `u8` shifts by the amounts that occur agree with the release semantics
(which masks the shift amount). -/
namespace Sumeragi.ProfileSites

open CertificateBitmap (Bytes)

/-! ## `Bitmap::ones`: `index_of(byte_index * 8)` (types.rs:237) -/

theorem width_length (n : Nat) (bs : Bytes) (ok : CompiledSignerKeys.widthOK n bs = true) :
    bs.length = (n + 7) / 8 := by
  by_cases h : bs.length = (n + 7) / 8
  · exact h
  · simp [CompiledSignerKeys.widthOK, h] at ok

/-- `keysOf` evaluates `positions` (the `ones` iterator) only after `widthOK`
(`Bitmap::is_well_formed`) accepted the bitmap. -/
theorem keysOf_guard (members : List Nat) (bs : Bytes)
    (h : CompiledSignerKeys.keysOf members bs ≠ none) :
    CompiledSignerKeys.widthOK members.length bs = true := by
  by_cases k : CompiledSignerKeys.widthOK members.length bs = true
  · exact k
  · simp [CompiledSignerKeys.keysOf, k] at h

/-- On the `keys_of` path every visited byte index satisfies `j * 8 < n + 8`. -/
theorem ones_index_of_width (n : Nat) (bs : Bytes) (ok : CompiledSignerKeys.widthOK n bs = true) :
    ∀ j < bs.length, j * 8 < n + 8 := by
  intro j hj
  rw [width_length n bs ok] at hj
  omega

/-- The checked `byte_index * 8` cannot overflow on the `keys_of` path when the
committee is a Rust vector. -/
theorem ones_index_fits_keysOf (members : List Nat) (bs : Bytes) {size : Nat}
    (ok : CompiledSignerKeys.widthOK members.length bs = true)
    (vec : VecFits members.length size) (pos : 0 < size) :
    ∀ j < bs.length, j * 8 < 2^64 := by
  intro j hj
  have := ones_index_of_width _ bs ok j hj
  have := length_lt_of_vecFits vec pos
  omega

/-- `restore_round` iterates `lock.signers.ones()` of a restored record without a
width check (restart.rs:309); the enter program treats it as the opaque call
`bitmap_ones`. The product fits for every bitmap below `2^61` bytes, e.g. every
bitmap inside a record accepted by `SafetyRecord::decode`, which rejects inputs
over `MAX_RECORD_BYTES = 2^20` (safety.rs:20,155). -/
theorem ones_index_fits_of_len (len : Nat) (small : len ≤ 2^61) : ∀ j < len, j * 8 < 2^64 := by
  intro j hj
  omega

theorem ones_index_fits_record (len : Nat) (record : len ≤ 2^20) : ∀ j < len, j * 8 < 2^64 :=
  ones_index_fits_of_len len (by omega)

/-! ## `u8` shifts in `Bitmap::get`, `Bitmap::set`, `is_well_formed` and `ones` -/

/-- Every shift amount the generated bitmap definitions use is below 8:
`bit ∈ List.range 8` in `positions`, and `i % 8`/`n % 8` elsewhere. -/
theorem shift_amounts_small : (∀ bit ∈ List.range 8, bit < 8) ∧ ∀ i : Nat, i % 8 < 8 :=
  ⟨fun _ h => List.mem_range.mp h, fun i => Nat.mod_lt i (by decide)⟩

/-- `ones`'s bit test `(byte >> bit) & 1 == 1` with the release (masking) `u8`
shift equals the generated `selectedBit` for the amounts that occur. -/
theorem selectedBit_release (byte : UInt8) (bit : Nat) (small : bit < 8) :
    CompiledSignerKeys.selectedBit byte bit = (((byte >>> bit.toUInt8) &&& 1) == 1) := by
  have key : ((byte >>> bit.toUInt8) &&& 1).toNat = (byte.toNat >>> bit) &&& 1 := by
    rw [UInt8.toNat_and, u8_shift_right byte bit small]; rfl
  unfold CompiledSignerKeys.selectedBit
  rw [← key]
  cases h : ((byte >>> bit.toUInt8) &&& 1) == 1
  · have : ((byte >>> bit.toUInt8) &&& 1) ≠ 1 := by simpa using h
    have : ((byte >>> bit.toUInt8) &&& 1).toNat ≠ 1 := fun e => this (UInt8.toNat_inj.mp (by simpa using e))
    simpa using this
  · have : ((byte >>> bit.toUInt8) &&& 1) = 1 := by simpa using h
    simp [this]

/-- `Bitmap::get`'s `(byte >> (index % 8)) & 1 == 1` (types.rs:215): the
generated `bitmapGet` equals the release `u8` shift. -/
theorem bitmapGet_release (bs : List UInt8) (i : Nat) :
    CompiledPoolProgram.bitmapGet bs i =
      bs[(i / 8)]?.any (fun byte => ((byte >>> (i % 8).toUInt8) &&& 1) == 1) := by
  have h : ∀ byte : UInt8,
      (((byte.toNat >>> (i % 8)) &&& 1) == 1) = (((byte >>> (i % 8).toUInt8) &&& 1) == 1) :=
    fun byte => selectedBit_release byte (i % 8) (mod_eight_small i)
  unfold CompiledPoolProgram.bitmapGet
  simp only [h]

/-- `is_well_formed`'s `last >> (n % 8) == 0` (types.rs:247), reached only when
`n % 8 ≠ 0`: the generated `bitmapWell` equals the release `u8` shift. -/
theorem bitmapWell_release (n : Nat) (bs : List UInt8) :
    CompiledPoolProgram.bitmapWell n bs =
      (if bs.length != (n + 7) / 8 then false else
        match bs.getLast? with
        | some byte => if n % 8 == 0 then true else (byte >>> (n % 8).toUInt8) == 0
        | none => true) := by
  unfold CompiledPoolProgram.bitmapWell
  cases bs.getLast? with
  | none => rfl
  | some byte =>
    dsimp only
    rw [u8_shift_right_eq_zero byte (n % 8) (mod_eight_small n)]

/-- `Bitmap::set`'s checked `1 << (index % 8)` (types.rs:221): the amount is
below 8, the result fits a byte, and the generated `bitmapSet` equals the
release `u8` operations `byte | (1 << (i % 8))`. -/
theorem set_shift_fits (i : Nat) : i % 8 < 8 ∧ 1 <<< (i % 8) < 2^8 := by
  have small : i % 8 < 8 := Nat.mod_lt _ (by decide)
  refine ⟨small, ?_⟩
  rw [Nat.shiftLeft_eq, Nat.one_mul]
  exact Nat.pow_lt_pow_right (by decide) small

theorem bitmapSet_release (bs : List UInt8) (i : Nat) :
    CompiledPoolProgram.bitmapSet bs i =
      bs[(i / 8)]?.map (fun byte => bs.set (i / 8) (byte ||| ((1 : UInt8) <<< (i % 8).toUInt8))) := by
  unfold CompiledPoolProgram.bitmapSet
  congr 1
  funext byte
  congr 1
  apply UInt8.toNat_inj.mp
  have ⟨small, fits⟩ := set_shift_fits i
  rw [UInt8.toNat_or, u8_shift_left_one _ small]
  exact UInt8.toNat_ofNat_of_lt (Nat.or_lt_two_pow byte.toNat_lt fits)

end Sumeragi.ProfileSites
