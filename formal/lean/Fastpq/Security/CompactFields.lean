import Fastpq.Security.TransactionAuth

/-! Compact signed-transaction field boundaries on a 64-bit host.
Every reader consumes its whole slice, and every variable count is bounded
by the bytes still available. A sequence begins with a fixed u64 count.
Each member has a minimal compact field length. -/

-- Rust: crates/iroha_data_model/src/transaction/signed.rs::fn read_aos_field(
-- Rust: crates/iroha_data_model/src/transaction/signed.rs::fn decode_slice_field<T>(
-- Rust: crates/iroha_data_model/src/transaction/signed.rs::fn decode_codec_field<T>(
-- Rust: crates/norito/src/core.rs::pub fn read_len_from_slice_with_flags(
-- Rust: crates/norito/src/core.rs::fn read_charged_field_len(
-- Rust: crates/iroha_data_model/src/transaction/signed.rs::fn finish(self) -> Result<usize
-- Rust: crates/norito/src/core.rs::pub fn with_slice_record_decoder<R>(
-- Rust: crates/norito/src/core.rs::pub fn take_field<'a>(
-- Rust: crates/norito/src/core.rs::pub(crate) fn read_field_len(
-- Rust: crates/norito/src/core.rs::fn take_prefixed_slice(
-- Rust: crates/norito/src/core.rs::pub fn with_layout<R>(
-- Rust: crates/norito/src/core.rs::fn decode_field_with_slice_decoder<T>(
-- Rust: crates/norito/src/core.rs::pub fn write_len_prefixed(
-- Rust: crates/norito/src/core.rs::pub fn write_element_sequence<

namespace Fastpq.Security.CompactFields
open NoritoProof (Bytes digits lengthReader length_roundtrip)
open DecoderRefinement (little writeLE)
set_option maxRecDepth 4096
set_option maxHeartbeats 1100000

def wrap (b : Bytes) := digits 10 b.length ++ b
def pack (xs : List Bytes) := xs.flatMap wrap
def sequence (xs : List Bytes) := writeLE 8 xs.length ++ pack xs
def Sized (xs : List Bytes) := ∀ b ∈ xs, b.length < 2^64

theorem width (n k : Nat) : (writeLE n k).length = n := by
  induction n generalizing k <;> simp [writeLE, *]

theorem little_write (n k : Nat) (h : k < 256^n) : little (writeLE n k) = k := by
  induction n generalizing k with
  | zero => simp [little,writeLE]; simp at h; omega
  | succ n ih =>
    rw [Nat.pow_succ] at h
    rw [writeLE,little,ih _ (by omega),Nat.toUInt8,UInt8.toNat_ofNat']
    omega

theorem write_little (bs : Bytes) :
    writeLE bs.length (little bs) = bs ∧ little bs < 256^bs.length := by
  induction bs with
  | nil => simp [writeLE,little]
  | cons b bs ih =>
    have small := b.toNat_lt
    simp only [List.length_cons,little,writeLE,Nat.pow_succ]
    rw [show (b.toNat + 256 * little bs) / 256 = little bs by omega,ih.1]
    exact ⟨congrArg (fun v => v :: bs) (UInt8.toNat_inj.mp
      (by simp only [Nat.toUInt8,UInt8.toNat_ofNat']; omega)),by omega⟩

def fixed (n : Nat) (bs : Bytes) : Option Nat :=
  if bs.length = n then some (little bs) else none

theorem fixed_iff {n bs k} : fixed n bs = some k ↔ k < 256^n ∧ bs = writeLE n k := by
  constructor
  · unfold fixed
    split
    · intro h
      cases h
      subst n
      exact ⟨(write_little bs).2,(write_little bs).1.symm⟩
    · intro h; contradiction
  · rintro ⟨h,rfl⟩
    simp [fixed,width,little_write n k h]

/-- Split the declared number of fields without interpreting a field
as data of the following field. The caller checks canonical re-encoding. -/
def project : Nat → Bytes → Option (List Bytes)
  | 0, bs => if bs.isEmpty then some [] else none
  | n+1, bs => do
    let (k,b) ← lengthReader 10 bs
    if k < 2^64 ∧ k ≤ b.length then
      let next ← project n (b.drop k)
      return b.take k :: next
    else none

theorem project_pack (xs : List Bytes) (h : Sized xs) :
    project xs.length (pack xs) = some xs := by
  induction xs with
  | nil => rfl
  | cons b bs ih =>
    have fit := h b (by simp)
    have rest : Sized bs := fun x hx => h x (by simp [hx])
    rw [List.length_cons,project,pack,List.flatMap_cons,wrap,List.append_assoc,
      length_roundtrip _ _ (by decide) (by omega)]
    simp only [bind,Option.bind,List.length_append,Nat.le_add_right,and_true,if_pos fit,
      List.take_left,List.drop_left,pure]
    rw [← pack,ih rest]

theorem count_le (xs : List Bytes) : xs.length ≤ (pack xs).length := by
  induction xs with
  | nil => exact Nat.zero_le _
  | cons b bs ih =>
    have pos : 0 < (wrap b).length := by rw [wrap,digits]; split <;> simp
    change bs.length+1 ≤ (wrap b ++ pack bs).length
    rw [List.length_append]
    omega

def read (n : Nat) (raw : Bytes) : Option (List Bytes) :=
  if n ≤ raw.length then
    (project n raw).bind fun xs =>
      if xs.length = n ∧ xs.all (fun b => decide (b.length < 2^64)) ∧ raw = pack xs then some xs
      else none
  else none

theorem read_iff {n raw xs} :
    read n raw = some xs ↔ xs.length = n ∧ Sized xs ∧ raw = pack xs := by
  constructor
  · unfold read
    split
    · intro h
      obtain ⟨ys,_,hy⟩ := Option.bind_eq_some_iff.mp h
      split at hy
      · rename_i ok
        obtain rfl := Option.some.inj hy
        simpa only [Sized,List.all_eq_true,decide_eq_true_eq] using ok
      · contradiction
    · intro h; contradiction
  · rintro ⟨rfl,h,rfl⟩
    simp only [read,if_pos (count_le xs),project_pack xs h,Option.bind_some,List.all_eq_true,
      decide_eq_true_eq,true_and,and_true]
    exact if_pos h

def elements (raw : Bytes) : Option (List Bytes) := do
  let n ← fixed 8 (raw.take 8)
  read n (raw.drop 8)

theorem elements_iff {raw xs} :
    elements raw = some xs ↔ xs.length < 2^64 ∧ Sized xs ∧ raw = sequence xs := by
  constructor
  · intro h
    obtain ⟨k,hk,rest⟩ := Option.bind_eq_some_iff.mp h
    obtain ⟨bound,head⟩ := fixed_iff.mp hk
    obtain ⟨rfl,ok,tail⟩ := read_iff.mp rest
    exact ⟨bound,ok,by rw [sequence,← head,← tail,List.take_append_drop]⟩
  · rintro ⟨fit,ok,rfl⟩
    have cut := width 8 xs.length
    have eq : (sequence xs).take 8 = writeLE 8 xs.length ∧ (sequence xs).drop 8 = pack xs := by
      unfold sequence
      conv => lhs; lhs; arg 1; rw [← cut]
      conv => rhs; lhs; arg 1; rw [← cut]
      exact ⟨List.take_left,List.drop_left⟩
    unfold elements
    rw [eq.1,eq.2,fixed_iff.mpr ⟨show xs.length < 256^8 from fit,rfl⟩]
    exact read_iff.mpr ⟨rfl,ok,rfl⟩

def one (raw : Bytes) : Option Bytes := do
  let [b] ← read 1 raw | none
  return b

theorem one_iff {raw b} : one raw = some b ↔ b.length < 2^64 ∧ raw = wrap b := by
  have eq : one raw = some b ↔ read 1 raw = some [b] := by
    cases h : read 1 raw with
    | none => simp [one,h]
    | some xs => cases xs with
      | nil => simp [one,h]
      | cons a xs => cases xs <;> simp [one,h]
  rw [eq,read_iff]
  simp [Sized,pack]

def positive (n : Nat) (raw : Bytes) : Option Nat := do
  let v ← fixed n (← one raw)
  if v = 0 then none else some v

theorem positive_iff {n raw k} (widthBound : n < 2^64) :
    positive n raw = some k ↔ 0 < k ∧ k < 256^n ∧ raw = wrap (writeLE n k) := by
  constructor
  · intro h
    obtain ⟨b,hb,rest⟩ := Option.bind_eq_some_iff.mp h
    obtain ⟨v,hv,last⟩ := Option.bind_eq_some_iff.mp rest
    obtain ⟨fit,rfl⟩ := fixed_iff.mp hv
    split at last
    · contradiction
    · obtain rfl := Option.some.inj last
      exact ⟨by omega,fit,(one_iff.mp hb).2⟩
  · rintro ⟨nz,fit,rfl⟩
    have e : one (wrap (writeLE n k)) = some (writeLE n k) :=
      one_iff.mpr ⟨by rw [width]; assumption,rfl⟩
    simp [positive,e,fixed,width,little_write n k fit,Nat.ne_of_gt nz]

def optional (n : Nat) : Bytes → Option (Option Nat)
  | [0] => some none
  | 1::b => (positive n b).map some
  | _ => none

theorem optional_none (n raw) : optional n raw = some none ↔ raw = [0] := by
  unfold optional
  split <;> simp_all

theorem optional_some {n raw k} (small : n < 2^64) :
    optional n raw = some (some k) ↔
      0 < k ∧ k < 256^n ∧ raw = 1 :: wrap (writeLE n k) := by
  constructor
  · unfold optional
    split
    · simp
    · rename_i b
      intro h
      obtain ⟨v,hv,hk⟩ := Option.map_eq_some_iff.mp h
      obtain rfl := Option.some.inj hk
      obtain ⟨nz,fit,rfl⟩ := (positive_iff small).mp hv
      exact ⟨nz,fit,rfl⟩
    · intro h; contradiction
  · rintro ⟨nz,fit,rfl⟩
    rw [show optional n (1 :: wrap (writeLE n k)) =
        (positive n (wrap (writeLE n k))).map some from rfl,
      (positive_iff small).mpr ⟨nz,fit,rfl⟩]
    rfl

end Fastpq.Security.CompactFields
