import FastpqGroupWords

/-! The common 67-word prefix of Graviola's arm64 mul_4 and mul_p25519.
The four LDPs supply X3..X6 and X7..X10 in increasing significance.
X12, X13, X14 and X15 reach their final values one row at a time.
The upper half ends in X16, X3, X4 and X5. The following MOV X7,#38
starts the separate field reduction. -/
namespace Fastpq.Security.GroupProduct
open GroupScan (Field unpack)
open GroupWords (Fits Wide bound halves)
open WideLimbs (mul umulh adcs adcs_eq)
set_option maxRecDepth 16384
set_option maxHeartbeats 1800000

/-- ADDS, ADCS, ADCS, ADC. Only the result of the last ADC is live.
Keep its carry here so we can prove the truncation loses no bits. -/
def chain (q : Field) (x y z : Nat) : Field × Nat :=
  let l := adcs q.1.1 x 0
  let m := adcs q.1.2 y l.2
  let h := adcs q.2.1 z m.2
  let t := adcs q.2.2 0 h.2
  (((l.1,m.1),(h.1,t.1)),t.2)

theorem chain_eq (q : Field) (x y z : Nat) (hq : Fits q)
    (hx : x < 2^64) (hy : y < 2^64) (hz : z < 2^64) :
    Fits (chain q x y z).1 ∧
    unpack (chain q x y z).1 + 2^256 * (chain q x y z).2 =
      unpack q + x + 2^64*(y + 2^64*z) := by
  obtain ⟨a,b,c,d⟩ := hq
  obtain ⟨l,lc,le⟩ := adcs_eq _ _ 0 a hx (by decide)
  obtain ⟨m,mc,me⟩ := adcs_eq _ _ _ b hy lc
  obtain ⟨h,hc,he⟩ := adcs_eq _ _ _ c hz mc
  obtain ⟨t,_,te⟩ := adcs_eq _ 0 _ d (by decide) hc
  refine ⟨⟨l,m,h,t⟩,?_⟩
  simp only [unpack,chain]
  omega

def Row (s : Nat × Field) (n : Nat) : Prop :=
  s.1 < 2^64 ∧ Fits s.2 ∧ s.1 + 2^64*unpack s.2 = n

/-- The top ADC after adding the high halves is safe because the whole
five-word quantity is strictly below 2^320. -/
theorem finish (l : Nat) (q : Field) (x y z n : Nat)
    (hl : l < 2^64) (hq : Fits q) (hx : x < 2^64) (hy : y < 2^64) (hz : z < 2^64)
    (hn : n < 2^320) (e : l + 2^64*(unpack q + x + 2^64*(y + 2^64*z)) = n) :
    Row (l,(chain q x y z).1) n ∧ (chain q x y z).2 = 0 := by
  obtain ⟨fit,eq⟩ := chain_eq q x y z hq hx hy hz
  have zero : (chain q x y z).2 = 0 := by omega
  refine ⟨⟨hl,fit,?_⟩,zero⟩
  change l + 2^64*unpack (chain q x y z).1 = n
  omega

/-- X12 takes the first low product. X13..X16 take the four high
halves, with the other three low products added through X11. -/
def first (a : Nat) (b : Field) : Nat × Field :=
  let x12 := mul a b.1.1
  let q := ((umulh a b.1.1,umulh a b.1.2),(umulh a b.2.1,umulh a b.2.2))
  (x12,(chain q (mul a b.1.2) (mul a b.2.1) (mul a b.2.2)).1)

private theorem distribute (a : Nat) (b : Field) :
    a * unpack b =
      a*b.1.1 + 2^64*(a*b.1.2 + 2^64*(a*b.2.1 + 2^64*(a*b.2.2))) := by
  simp only [unpack,Nat.mul_add,Nat.mul_left_comm a (2^64)]

private theorem room (a : Nat) (b : Field) (ha : a < 2^64) (hb : Fits b) :
    a * unpack b ≤ (2^64-1)*(2^256-1) :=
  Nat.mul_le_mul (by omega) (Nat.le_sub_one_of_lt (bound hb))

theorem first_eq (a : Nat) (b : Field) (ha : a < 2^64) (hb : Fits b) :
    Row (first a b) (a * unpack b) := by
  have size := room _ _ ha hb
  obtain ⟨l0,h0,e0⟩ := halves _ _ ha hb.1
  obtain ⟨l1,h1,e1⟩ := halves _ _ ha hb.2.1
  obtain ⟨l2,h2,e2⟩ := halves _ _ ha hb.2.2.1
  obtain ⟨l3,h3,e3⟩ := halves _ _ ha hb.2.2.2
  let q : Field := ((umulh a b.1.1,umulh a b.1.2),(umulh a b.2.1,umulh a b.2.2))
  have fit : Fits q := by simp only [Fits,q]; omega
  have exactRow : mul a b.1.1 + 2^64*(unpack q + mul a b.1.2 +
      2^64*(mul a b.2.1 + 2^64*mul a b.2.2)) = a*unpack b := by
    rw [distribute]
    simp only [unpack,q]
    omega
  exact (finish _ _ _ _ _ _ l0 fit l1 l2 l3 (by omega) exactRow).1

/-- The next three rows start by accumulating the four low halves.
UMULH writes the upper word of the last product into the register freed
by the previous row. The following ADC adds the carry to that word. -/
def lows (q : Field) (a : Nat) (b : Field) : Nat × Field :=
  let l := adcs q.1.1 (mul a b.1.1) 0
  let m := adcs q.1.2 (mul a b.1.2) l.2
  let h := adcs q.2.1 (mul a b.2.1) m.2
  let t := adcs q.2.2 (mul a b.2.2) h.2
  let u := adcs (umulh a b.2.2) 0 t.2
  (l.1,((m.1,h.1),(t.1,u.1)))

theorem lows_eq (q : Field) (a : Nat) (b : Field) (hq : Fits q)
    (ha : a < 2^64) (hb : Fits b) :
    Row (lows q a b) (unpack q + unpack ((mul a b.1.1,mul a b.1.2),
      (mul a b.2.1,mul a b.2.2)) + 2^256*umulh a b.2.2) := by
  obtain ⟨l,lc,le⟩ := adcs_eq _ _ 0 hq.1 (halves _ _ ha hb.1).1 (by decide)
  obtain ⟨m,mc,me⟩ := adcs_eq _ _ _ hq.2.1 (halves _ _ ha hb.2.1).1 lc
  obtain ⟨h,hc,he⟩ := adcs_eq _ _ _ hq.2.2.1 (halves _ _ ha hb.2.2.1).1 mc
  obtain ⟨lo,hi,_⟩ := halves _ _ ha hb.2.2.2
  obtain ⟨t,tc,te⟩ := adcs_eq _ _ _ hq.2.2.2 lo hc
  obtain ⟨u,_,ue⟩ := adcs_eq (umulh a b.2.2) 0 _ (by omega) (by decide) tc
  refine ⟨l,⟨m,h,t,u⟩,?_⟩
  simp only [unpack,lows]
  omega

/-- X13, X14 or X15 now contains the next finished word. Add the
remaining high halves one position higher, starting with a fresh ADDS. -/
def next (q : Field) (a : Nat) (b : Field) : Nat × Field :=
  let s := lows q a b
  (s.1,(chain s.2 (umulh a b.1.1) (umulh a b.1.2) (umulh a b.2.1)).1)

theorem next_eq (q : Field) (a : Nat) (b : Field) (hq : Fits q)
    (ha : a < 2^64) (hb : Fits b) :
    Row (next q a b) (unpack q + a * unpack b) := by
  have space := room _ _ ha hb
  have total : unpack q + a * unpack b < 2^320 := by
    have qlt := bound hq
    omega
  obtain ⟨l,fit,eq⟩ := lows_eq _ _ _ hq ha hb
  obtain ⟨_,h0,e0⟩ := halves _ _ ha hb.1
  obtain ⟨_,h1,e1⟩ := halves _ _ ha hb.2.1
  obtain ⟨_,h2,e2⟩ := halves _ _ ha hb.2.2.1
  have e3 := (halves _ _ ha hb.2.2.2).2.2
  have exactRow : (lows q a b).1 + 2^64*(unpack (lows q a b).2 + umulh a b.1.1 +
      2^64*(umulh a b.1.2 + 2^64*umulh a b.2.1)) = unpack q + a * unpack b := by
    rw [distribute]
    simp only [unpack] at eq ⊢
    omega
  exact (finish _ _ (umulh a b.1.1) (umulh a b.1.2) (umulh a b.2.1) _
    l fit (by omega) (by omega) (by omega) total exactRow).1

def product (a b : Field) : Field × Field :=
  let row0 := first a.1.1 b
  let row1 := next row0.2 a.1.2 b
  let row2 := next row1.2 a.2.1 b
  let row3 := next row2.2 a.2.2 b
  (((row0.1,row1.1),(row2.1,row3.1)),row3.2)

/-- Reassemble X12 through X15 and X16, X3, X4, X5, before the
first reduction instruction. Each operand may use all 256 bits. -/
theorem correct (a b : Field) (ha : Fits a) (hb : Fits b) :
    Wide (product a b) (unpack a * unpack b) := by
  obtain ⟨l0,f0,e0⟩ := first_eq _ _ ha.1 hb
  obtain ⟨l1,f1,e1⟩ := next_eq _ _ _ f0 ha.2.1 hb
  obtain ⟨l2,f2,e2⟩ := next_eq _ _ _ f1 ha.2.2.1 hb
  obtain ⟨l3,f3,e3⟩ := next_eq _ _ _ f2 ha.2.2.2 hb
  refine ⟨⟨l0,l1,l2,l3⟩,f3,?_⟩
  have split : unpack a * unpack b = a.1.1 * unpack b +
      2^64*(a.1.2 * unpack b + 2^64*(a.2.1 * unpack b + 2^64*(a.2.2 * unpack b))) := by
    conv => lhs; lhs; unfold unpack
    simp only [Nat.add_mul,Nat.mul_assoc]
  rw [split]
  simp only [product,unpack] at e0 e1 e2 e3 ⊢
  omega

end Fastpq.Security.GroupProduct
