import FastpqDeployNormalWire

/-! Model the compact length bytes passed to write_all by Norito's
write_varint_len. The remaining capacity counts unused buffer slots.
The model exposes the used slice only. It does not assume I/O success. -/

-- Rust: crates/norito/src/core.rs::const MAX_VARINT_BYTES:
-- Rust: crates/norito/src/core.rs::fn encode_varint(
-- Rust: crates/norito/src/core.rs::pub fn write_varint_len<

namespace Fastpq.Security.PayloadStream
open NoritoProof (Bytes digits)
set_option maxHeartbeats 460000

/-- None signals an attempt to write past the available buffer. -/
def encode : Nat → UInt64 → Option Bytes
  | 0, _ => none
  | k+1, value =>
    let byte := (value &&& 0x7f).toUInt8
    let rest := value >>> 7
    if rest = 0 then some [byte]
    else (encode k rest).map fun bs => (byte ||| 0x80) :: bs

/-- The Rust entry takes a u64. Reject wider naturals with an empty
slice, a value which cannot represent any valid encoded length. -/
def «prefix» (n : Nat) : Bytes :=
  if n < 2^64 then (encode 10 n.toUInt64).getD [] else []

private theorem low (v : UInt64) :
    (v &&& 0x7f).toUInt8.toNat = v.toNat%128 := by
  rw [UInt64.toNat_toUInt8,UInt64.toNat_and,
    show (127:UInt64).toNat = 2^7-1 by decide,Nat.and_two_pow_sub_one_eq_mod]
  omega

private theorem high (v : UInt64) : (v >>> 7).toNat = v.toNat / 128 := by
  rw [UInt64.toNat_shiftRight]
  exact Nat.shiftRight_eq_div_pow v.toNat 7

private theorem carry (v : UInt64) :
    ((v &&& 0x7f).toUInt8 ||| 0x80) = (128+v.toNat%128).toUInt8 := by
  apply UInt8.toNat_inj.mp
  have bound : v.toNat%128 < 2^7 := Nat.mod_lt _ (by decide)
  rw [UInt8.toNat_or,low,show (128:UInt8).toNat = (1:Nat) <<< 7 by decide,
      Nat.or_comm,← Nat.shiftLeft_add_eq_or_of_lt bound,Nat.shiftLeft_eq,
      Nat.toUInt8,UInt8.toNat_ofNat']
  omega

/-- Every invocation either has a final byte or has sufficient space
for the current byte and all remaining digits. -/
theorem encoded {k : Nat} (v : UInt64) (pos : 0 < k) (fit : v.toNat < 128^k) :
    encode k v = some (digits k v.toNat) ∧
      0 < (digits k v.toNat).length ∧ (digits k v.toNat).length ≤ k := by
  induction k generalizing v with
  | zero => omega
  | succ k ih =>
    have stop : (v >>> 7) = 0 ↔ v.toNat < 128 := by
      rw [← UInt64.toNat_inj,high,show (0:UInt64).toNat = 0 by decide]
      omega
    rw [encode,digits]
    by_cases small : v.toNat < 128
    · have last : (v &&& 0x7f).toUInt8 = v.toNat.toUInt8 := by
        apply UInt8.toNat_inj.mp
        rw [low,Nat.toUInt8,UInt8.toNat_ofNat']
        omega
      simp only [last,stop,small,↓reduceIte,List.length_cons,List.length_nil]
      exact ⟨trivial,by omega,by omega⟩
    · have room : 0 < k := by
        cases k with
        | zero => simp at fit;omega
        | succ => omega
      rw [Nat.pow_succ] at fit
      have next := ih (v >>> 7) room (by rw [high];omega)
      rw [high] at next
      simp only [stop,small,↓reduceIte,next.1,Option.map_some,carry,List.length_cons]
      exact ⟨trivial,by omega,by have := next.2.2;omega⟩

theorem buffer (v : UInt64) :
    encode 10 v = some (digits 10 v.toNat) ∧
      0 < (digits 10 v.toNat).length ∧ (digits 10 v.toNat).length ≤ 10 :=
  encoded v (by decide) (by have := v.toNat_lt;omega)

theorem prefix_eq {n : Nat} (fit : n < 2^64) : «prefix» n = digits 10 n := by
  rw [«prefix»,DeployStrictExit.selected fit,(buffer n.toUInt64).1,GuardPowerBytes.repr fit]
  rfl

theorem prefix_bound {n : Nat} (fit : n < 2^64) :
    0 < («prefix» n).length ∧ («prefix» n).length ≤ 10 := by
  have size := (buffer n.toUInt64).2
  rw [GuardPowerBytes.repr fit] at size
  rw [prefix_eq fit]
  exact size

#print axioms encoded
#print axioms buffer
#print axioms prefix_eq
#print axioms prefix_bound
end Fastpq.Security.PayloadStream
