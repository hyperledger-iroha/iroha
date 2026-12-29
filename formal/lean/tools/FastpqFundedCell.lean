import FastpqFundedArena

/-! The observed 64-bit little-endian layout of FundedPaths' Interval.
The two usize fields are slot indices. Bytes 25 through 31 are padding.
The decoder uses only the five fields, so padding need never be read. -/
namespace Fastpq.Security.FundedCell
open FundedArena (Interval)

/-- Byte k of a little-endian natural, counting from its low byte. -/
def digit (x : Nat) : Nat → UInt8
  | 0 => x.toUInt8
  | k+1 => digit (x / 256) k

/-- The zero outside the field range just makes this function total. -/
def byte (n : Interval) (off : Nat) : UInt8 :=
  if off < 8 then digit n.left off
  else if off < 16 then digit n.right (off - 8)
  else if off < 20 then digit n.start.toNat (off - 16)
  else if off < 24 then digit n.stop.toNat (off - 20)
  else if off = 24 then n.height else 0

def read (f : Nat → UInt8) (base : Nat) : Nat → Nat
  | 0 => 0
  | width+1 => (f base).toNat + 256 * read f (base+1) width

def decode (f : Nat → UInt8) : Interval :=
  { left := read f 0 8, right := read f 8 8,
    start := (read f 16 4).toUInt32, stop := (read f 20 4).toUInt32,
    height := f 24 }

private theorem field {x width base : Nat} {f : Nat → UInt8}
    (bound : x < 256^width) (same : ∀ k, k < width → f (base+k) = digit x k) :
    read f base width = x := by
  induction width generalizing x base with
  | zero => simp only [Nat.pow_zero] at bound; rw [read]; omega
  | succ width ih =>
    rw [Nat.pow_succ] at bound
    have tail : read f (base+1) width = x / 256 := by
      apply ih (by omega)
      intro k hk
      rw [show base+1+k = base+(k+1) by omega,same _ (by omega),digit]
    rw [read,tail,show f base = digit x 0 from same 0 (by omega),digit,Nat.toUInt8,UInt8.toNat_ofNat']
    omega

theorem decoded {n : Interval} {f : Nat → UInt8}
    (left : n.left < 2^64) (right : n.right < 2^64)
    (matchBytes : ∀ k, k < 25 → f k = byte n k) : decode f = n := by
  have l : read f 0 8 = n.left := by
    apply field left
    intro k hk
    simp [matchBytes k (by omega),byte,hk]
  have r : read f 8 8 = n.right := by
    apply field right
    intro k hk
    rw [matchBytes _ (by omega)]
    simp [byte,show ¬ 8+k < 8 by omega,show 8+k < 16 by omega]
  have lo : read f 16 4 = n.start.toNat := by
    apply field n.start.toNat_lt
    intro k hk
    rw [matchBytes _ (by omega)]
    simp [byte,show ¬ 16+k < 8 by omega,show ¬ 16+k < 16 by omega,show 16+k < 20 by omega]
  have hi : read f 20 4 = n.stop.toNat := by
    apply field n.stop.toNat_lt
    intro k hk
    rw [matchBytes _ (by omega)]
    simp [byte,show ¬ 20+k < 8 by omega,show ¬ 20+k < 16 by omega,
      show ¬ 20+k < 20 by omega,show 20+k < 24 by omega]
  have h : f 24 = n.height := matchBytes 24 (by decide)
  simp [decode,l,r,lo,hi,h]

end Fastpq.Security.FundedCell
