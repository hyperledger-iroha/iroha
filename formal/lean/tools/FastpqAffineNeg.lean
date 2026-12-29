import FastpqWideLimbs

/-! The affine x-coordinate operation in Graviola 0.4.5,
low/aarch64/bignum_neg_p25519.rs. VerifyingKey::verify inlines this
sequence at object offsets 0x5c98 through 0x5ce0. X1 addresses the four
input words and X0 the separate four-word destination. Only C is live
between the subtractions. CMP then sets Z for four CSEL NE instructions. -/
namespace Fastpq.Security.AffineNeg
open WideLimbs (sbcs sbcs_eq)
open NoritoProof (Bytes)
open DecoderRefinement (little)
open SignatureInput (prime neg)
set_option maxRecDepth 16384
set_option maxHeartbeats 1600000

abbrev Quad := Nat × Nat × Nat × Nat

def pack (x : Quad) := x.1 + 2^64*(x.2.1 + 2^64*(x.2.2.1 + 2^64*x.2.2.2))

def select (zero : Bool) (x : Nat) := if zero then 0 else x

def negate (a b c d : Nat) : Quad :=
  let sum := a ||| b
  let u := sbcs (2^64-19) a 1
  let v := sbcs (2^64-1) b u.2
  let sum := sum ||| c
  let w := sbcs (2^64-1) c v.2
  let sum := sum ||| d
  let z := (sbcs 0x7fffffffffffffff d w.2).1
  let zero := decide (sum = 0)
  (select zero u.1, select zero v.1, select zero w.1, select zero z)

private theorem or_zero (a b : Nat) : a ||| b = 0 ↔ a = 0 ∧ b = 0 := by
  constructor
  · intro h
    exact ⟨Nat.eq_zero_of_le_zero (h ▸ (Nat.left_le_or : a ≤ a ||| b)),
      Nat.eq_zero_of_le_zero (h ▸ (Nat.right_le_or : b ≤ a ||| b))⟩
  · rintro ⟨rfl,rfl⟩; rfl

theorem flags (a b c d : Nat)
    (ha : a < 2^64) (hb : b < 2^64) (hc : c < 2^64) (hd : d < 2^64) :
    a ||| b ||| c ||| d < 2^64 ∧
    (a ||| b ||| c ||| d = 0 ↔ a + 2^64*(b + 2^64*(c + 2^64*d)) = 0) := by
  refine ⟨Nat.or_lt_two_pow (Nat.or_lt_two_pow (Nat.or_lt_two_pow ha hb) hc) hd,?_⟩
  simp only [or_zero]
  omega

theorem negate_eq (a b c d : Nat)
    (ha : a < 2^64) (hb : b < 2^64) (hc : c < 2^64) (hd : d < 2^64)
    (small : a+2^64*(b+2^64*(c+2^64*d)) < prime) :
    let (u,v,w,z) := negate a b c d
    u < 2^64 ∧ v < 2^64 ∧ w < 2^64 ∧ z < 2^64 ∧
    u + 2^64*(v+2^64*(w+2^64*z)) = neg (a+2^64*(b+2^64*(c+2^64*d))) := by
  have zero := (flags a b c d ha hb hc hd).2
  by_cases h : a ||| b ||| c ||| d = 0
  · simp [negate,h,select,neg,zero.mp h]
  obtain ⟨u,c0,e0⟩ := sbcs_eq (2^64-19) a 1 (by decide) ha (by decide)
  obtain ⟨v,c1,e1⟩ := sbcs_eq (2^64-1) b _ (by decide) hb c0
  obtain ⟨w,c2,e2⟩ := sbcs_eq (2^64-1) c _ (by decide) hc c1
  obtain ⟨z,c3,e3⟩ := sbcs_eq 0x7fffffffffffffff d _ (by decide) hd c2
  simp only [negate,h,decide_false,select,Bool.false_eq_true,↓reduceIte]
  refine ⟨u,v,w,z,?_⟩
  have nz := mt zero.mpr h
  rw [neg,Nat.mod_eq_of_lt (by omega)]
  unfold prime at small ⊢
  omega

def text : List Nat := [
  0xa9400c22,0x92800247,0xaa030046,0xeb0200e2,0x92800007,0xfa0300e3,
  0xa9411424,0xaa0400c6,0xfa0400e4,0x92f00007,0xaa0500c6,0xda0500e5,
  0xeb1f00df,0x9a9f1042,0x9a9f1063,0x9a9f1084,0x9a9f10a5,0xa9000c02,
  0xa9011404]

structure CPU where
  x2 : Nat := 0
  x3 : Nat := 0
  x4 : Nat := 0
  x5 : Nat := 0
  x6 : Nat := 0
  x7 : Nat := 0
  carry : Nat := 0
  zero : Bool := false
  low : Option (Nat × Nat) := none
  high : Option (Nat × Nat) := none

/-- The two LDPs read offsets 0 and 16. The STPs replace the two pairs
of output words in the same order. No branch or other opcode is accepted. -/
def step (src : Quad) (r : CPU) (op : Nat) : Option CPU :=
  match op with
  | 0xa9400c22 => some {r with x2 := src.1, x3 := src.2.1}
  | 0x92800247 => some {r with x7 := 2^64-19}
  | 0xaa030046 => some {r with x6 := r.x2 ||| r.x3}
  | 0xeb0200e2 =>
      let u := sbcs r.x7 r.x2 1
      some {r with x2 := u.1, carry := u.2}
  | 0x92800007 => some {r with x7 := 2^64-1}
  | 0xfa0300e3 =>
      let v := sbcs r.x7 r.x3 r.carry
      some {r with x3 := v.1, carry := v.2}
  | 0xa9411424 => some {r with x4 := src.2.2.1, x5 := src.2.2.2}
  | 0xaa0400c6 => some {r with x6 := r.x6 ||| r.x4}
  | 0xfa0400e4 =>
      let w := sbcs r.x7 r.x4 r.carry
      some {r with x4 := w.1, carry := w.2}
  | 0x92f00007 => some {r with x7 := 0x7fffffffffffffff}
  | 0xaa0500c6 => some {r with x6 := r.x6 ||| r.x5}
  | 0xda0500e5 => some {r with x5 := (sbcs r.x7 r.x5 r.carry).1}
  | 0xeb1f00df => some {r with zero := decide (r.x6 = 0), carry := 1}
  | 0x9a9f1042 => some {r with x2 := select r.zero r.x2}
  | 0x9a9f1063 => some {r with x3 := select r.zero r.x3}
  | 0x9a9f1084 => some {r with x4 := select r.zero r.x4}
  | 0x9a9f10a5 => some {r with x5 := select r.zero r.x5}
  | 0xa9000c02 => some {r with low := some (r.x2,r.x3)}
  | 0xa9011404 => some {r with high := some (r.x4,r.x5)}
  | _ => none

def run (code : List Nat) (src : Quad) (start : CPU) : Option Quad := do
  let r ← code.foldlM (step src) start
  let lo ← r.low
  let hi ← r.high
  return (lo.1,lo.2,hi.1,hi.2)

theorem execution (a b c d : Nat) (start : CPU) :
    run text (a,b,c,d) start = some (negate a b c d) := by rfl

def execute (code : List Nat) (bs : Bytes) : Option Nat :=
  if bs.length = 32 then
    match ScalarWords.load 4 bs with
    | [a,b,c,d] => (run code (a.toNat,b.toNat,c.toNat,d.toNat) {}).map pack
    | _ => none
  else none

def words (bs : Bytes) := execute text bs

theorem reject (code : List Nat) (bs : Bytes) (size : bs.length ≠ 32) :
    execute code bs = none := by simp [execute,size]

theorem words_eq (bs : Bytes) (size : bs.length = 32) (small : little bs < prime) :
    words bs = some (neg (little bs)) := by
  have length := ScalarWords.count 4 bs
  have read := ScalarWords.read 4 bs size
  simp only [words,execute,size,↓reduceIte]
  generalize ScalarWords.load 4 bs = xs at length read ⊢
  obtain _|⟨a,_|⟨b,_|⟨c,_|⟨d,_|⟨e,rest⟩⟩⟩⟩⟩ := xs <;>
    simp only [List.length_cons,List.length_nil] at length <;> try omega
  simp only [ScalarWords.value,Nat.mul_zero,Nat.add_zero] at read
  rw [← read] at small ⊢
  simp only [execution,Option.map_some]
  exact congrArg some (negate_eq _ _ _ _ a.toNat_lt b.toNat_lt c.toNat_lt d.toNat_lt small).2.2.2.2

end Fastpq.Security.AffineNeg
