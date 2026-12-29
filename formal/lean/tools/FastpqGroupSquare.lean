import FastpqGroupWords

/-! The first 45 instructions of Graviola's arm64 sqr_4 before MOV #38.
The two LDPs put the input in X2..X5 in increasing significance.
The result occupies X8..X14 followed by X6. The six off-diagonal
products are accumulated once, then doubled as a single six-limb number.
The four diagonal products are added after CSET saves the top carry. -/
namespace Fastpq.Security.GroupSquare
open GroupScan (Field unpack)
open GroupWords (Fits Wide halves)
open WideLimbs (mul umulh adcs adcs_eq)
set_option maxHeartbeats 1600000
set_option maxRecDepth 8192
set_option exponentiation.threshold 512

/-- The six registers holding the middle limbs at the two chain boundaries. -/
structure Middle where
  x9 : Nat
  x10 : Nat
  x11 : Nat
  x12 : Nat
  x13 : Nat
  x14 : Nat

def middle (u : Middle) :=
  u.x9 + 2^64*(u.x10 + 2^64*(u.x11 + 2^64*(u.x12 + 2^64*(u.x13 + 2^64*u.x14))))

def cross (a b c d : Nat) : Middle :=
  let x9 := mul a b
  let x10 := umulh a b
  let x11 := mul a d
  let x12 := umulh a d
  let x10 := adcs x10 (mul a c) 0
  let x11 := adcs x11 (umulh a c) x10.2
  let x6 := (adcs (umulh b c) 0 x11.2).1
  let x11 := adcs x11.1 (mul b c) 0
  let x13 := mul c d
  let x14 := umulh c d
  let x12 := adcs x12 x6 x11.2
  let x6 := (adcs (umulh b d) 0 x12.2).1
  let x12 := adcs x12.1 (mul b d) 0
  let x13 := adcs x13 x6 x12.2
  let x14 := (adcs x14 0 x13.2).1
  ⟨x9,x10.1,x11.1,x12.1,x13.1,x14⟩

private theorem adc (x y : Nat) (hx : x < 2^64-1) (hy : y ≤ 1) :
    (adcs x 0 y).1 < 2^64 ∧ (adcs x 0 y).1 = x+y := by
  simp only [adcs]
  omega

def terms (a b c d : Nat) :=
  a*b + 2^64*(a*c + 2^64*(a*d+b*c + 2^64*(b*d+2^64*(c*d))))

theorem cross_eq (a b c d : Nat)
    (ha : a < 2^64) (hb : b < 2^64) (hc : c < 2^64) (hd : d < 2^64) :
    middle (cross a b c d) = terms a b c d := by
  obtain ⟨_,ab,eab⟩ := halves a b ha hb
  obtain ⟨ad,ad',ead⟩ := halves a d ha hd
  obtain ⟨ac,ac',eac⟩ := halves a c ha hc
  obtain ⟨bc,bc',ebc⟩ := halves b c hb hc
  obtain ⟨cd,cd',ecd⟩ := halves c d hc hd
  obtain ⟨bd,bd',ebd⟩ := halves b d hb hd
  obtain ⟨_,f0,e0⟩ := adcs_eq _ _ 0 (Nat.lt_of_lt_of_le ab (Nat.sub_le ..)) ac (by decide)
  obtain ⟨w1,f1,e1⟩ := adcs_eq _ _ _ ad (Nat.lt_of_lt_of_le ac' (Nat.sub_le ..)) f0
  obtain ⟨w2,e2⟩ := adc _ _ bc' f1
  obtain ⟨_,f3,e3⟩ := adcs_eq _ _ 0 w1 bc (by decide)
  obtain ⟨w4,f4,e4⟩ := adcs_eq _ _ _ (Nat.lt_of_lt_of_le ad' (Nat.sub_le ..)) w2 f3
  obtain ⟨w5,e5⟩ := adc _ _ bd' f4
  obtain ⟨_,f6,e6⟩ := adcs_eq _ _ 0 w4 bd (by decide)
  obtain ⟨_,f7,e7⟩ := adcs_eq _ _ _ cd w5 f6
  obtain ⟨_,e8⟩ := adc _ _ cd' f7
  simp only [cross,middle,terms]
  omega

/-- CSET X6, CS captures the carry from the last doubling. -/
def twice (u : Middle) : Middle × Nat :=
  let x9 := adcs u.x9 u.x9 0
  let x10 := adcs u.x10 u.x10 x9.2
  let x11 := adcs u.x11 u.x11 x10.2
  let x12 := adcs u.x12 u.x12 x11.2
  let x13 := adcs u.x13 u.x13 x12.2
  let x14 := adcs u.x14 u.x14 x13.2
  (⟨x9.1,x10.1,x11.1,x12.1,x13.1,x14.1⟩,x14.2)

theorem twice_eq (u : Middle) :
    middle (twice u).1 + 2^384*(twice u).2 = 2*middle u := by
  simp only [middle,twice,adcs]
  omega

/-- The quotient copied by CSET is always a single bit. All six input
registers to the doubling chain already hold reduced machine words. -/
theorem cset_bit (a b c d : Nat) : (twice (cross a b c d)).2 ≤ 1 := by
  simp only [twice,cross,adcs,mul]
  omega

/-- Keep the carry discarded by the final non-flag-setting ADC as a
mathematical witness. It must vanish for every four-limb square. -/
def diagonal (a b c d : Nat) (u : Middle × Nat) : (Field × Field) × Nat :=
  let x8 := mul a a
  let x9 := adcs u.1.x9 (umulh a a) 0
  let x10 := adcs u.1.x10 (mul b b) x9.2
  let x11 := adcs u.1.x11 (umulh b b) x10.2
  let x12 := adcs u.1.x12 (mul c c) x11.2
  let x13 := adcs u.1.x13 (umulh c c) x12.2
  let x14 := adcs u.1.x14 (mul d d) x13.2
  let x6 := adcs u.2 (umulh d d) x14.2
  ((((x8,x9.1),(x10.1,x11.1)),((x12.1,x13.1),(x14.1,x6.1))),x6.2)

def diagonals (a b c d : Nat) :=
  a*a + 2^128*(b*b + 2^128*(c*c + 2^128*(d*d)))

theorem diagonal_eq (a b c d : Nat) (u : Middle × Nat)
    (ha : a < 2^64) (hb : b < 2^64) (hc : c < 2^64) (hd : d < 2^64) :
    let r := diagonal a b c d u
    Fits r.1.1 ∧ Fits r.1.2 ∧
    unpack r.1.1 + 2^256*unpack r.1.2 + 2^512*r.2 =
      diagonals a b c d + 2^64*(middle u.1 + 2^384*u.2) := by
  have ea := (halves a a ha ha).2.2
  have eb := (halves b b hb hb).2.2
  have ec := (halves c c hc hc).2.2
  have ed := (halves d d hd hd).2.2
  simp only [diagonal,adcs,Fits,unpack,middle,diagonals]
  refine ⟨⟨(halves a a ha ha).1,?_,?_,?_⟩,⟨?_,?_,?_,?_⟩,?_⟩
  all_goals first | exact Nat.mod_lt _ (by decide) | omega

def square (x : Field) : Field × Field :=
  let a := x.1.1
  let b := x.1.2
  let c := x.2.1
  let d := x.2.2
  (diagonal a b c d (twice (cross a b c d))).1

private theorem polynomial (a b c d : Nat) :
    diagonals a b c d + 2^64*(2*terms a b c d) =
      unpack ((a,b),(c,d)) * unpack ((a,b),(c,d)) := by
  simp only [diagonals,terms,unpack]
  grind

/-- The full result fits in eight words, so the final ADC loses no bits. -/
theorem finish (a : Field) (ha : Fits a) :
    Wide (square a) (unpack a * unpack a) ∧
    (diagonal a.1.1 a.1.2 a.2.1 a.2.2
      (twice (cross a.1.1 a.1.2 a.2.1 a.2.2))).2 = 0 := by
  have size := GroupWords.bound ha
  have bound := Nat.mul_lt_mul_of_lt_of_lt size size
  rcases a with ⟨⟨x,y⟩,⟨z,t⟩⟩
  obtain ⟨hx,hy,hz,ht⟩ := ha
  obtain ⟨low,high,eq⟩ := diagonal_eq x y z t (twice (cross x y z t)) hx hy hz ht
  rw [twice_eq,cross_eq _ _ _ _ hx hy hz ht,polynomial] at eq
  refine ⟨⟨low,high,?_⟩,?_⟩ <;> dsimp only [square] <;> omega

theorem correct (a : Field) (ha : Fits a) : Wide (square a) (unpack a * unpack a) :=
  (finish a ha).1

end Fastpq.Security.GroupSquare
