import FastpqFiatPoint
import FastpqWideLimbs

/-! The five pairs of product accumulators in strict_point's square_n.
The first pass propagates 51-bit carries with EXTR, ADDS and CINC.
The second pass folds the final carry into the low limb with MADD. -/
namespace Fastpq.Security.GuardRound
open StrictField (Limbs B Tight Fits Wide)
open WideLimbs (mul umulh adcs)
set_option maxRecDepth 16384
set_option maxHeartbeats 1400000

abbrev Pair := Nat × Nat

structure ALU where
  mul : Nat → Nat → Nat
  high : Nat → Nat → Nat
  twice : Nat → Nat
  adds : Nat → Nat → Pair
  adc : Nat → Nat → Nat → Nat
  extr : Nat → Nat → Nat
  mask : Nat → Nat
  madd : Nat → Nat → Nat → Nat
  shifted : Nat → Nat → Nat

def arm : ALU := ⟨mul,umulh,(fun x => (x*2)%2^64),
  (fun x y => adcs x y 0),(fun x y c => (adcs x y c).1),
  (fun hi lo => ((lo+2^64*hi)/B)%2^64),(fun x => x%B),
  (fun x y z => (x*y+z)%2^64),(fun x y => (x+y/B)%2^64)⟩

structure Rows where
  a : Pair
  b : Pair
  c : Pair
  d : Pair
  e : Pair

section
variable (u : ALU)

def product (x y : Nat) : Pair := (u.mul x y,u.high x y)

def plus (x y : Pair) : Pair :=
  let t := u.adds x.1 y.1
  (t.1,u.adc x.2 y.2 t.2)

def three (x y z : Pair) := plus u (plus u x y) z

def rows (x : Limbs) (m n : Nat) : Rows :=
  let e38 := u.mul x.e n
  let d38 := u.mul x.d n
  let d19 := u.mul x.d m
  let e19 := u.mul x.e m
  let b2 := u.twice x.b
  let c2 := u.twice x.c
  let d2 := u.twice x.d
  let e2 := u.twice x.e
  let p := product u
  ⟨three u (p d38 x.c) (p x.a x.a) (p e38 x.b),
   three u (p d19 x.d) (p b2 x.a) (p e38 x.c),
   three u (p c2 x.a) (p x.b x.b) (p e38 x.d),
   three u (p d2 x.a) (p c2 x.b) (p e19 x.e),
   three u (p d2 x.b) (p x.c x.c) (p e2 x.a)⟩

def pass (x y : Pair) : Pair :=
  let z := u.adds y.1 (u.extr x.2 x.1)
  (z.1,u.adc y.2 0 z.2)

def propagate (p : Rows) : Rows :=
  let b := pass u p.a p.b
  let c := pass u b p.c
  let d := pass u c p.d
  ⟨p.a,b,c,d,pass u d p.e⟩

def finish (p : Rows) (m : Nat) : Limbs :=
  let z := u.madd (u.extr p.e.2 p.e.1) m (u.mask p.a.1)
  let t := u.shifted (u.mask p.b.1) z
  ⟨u.mask z,u.mask t,u.shifted (u.mask p.c.1) t,u.mask p.d.1,u.mask p.e.1⟩

def square (x : Limbs) (m n : Nat) := finish u (propagate u (rows u x m n)) m

end

def pair (x : Nat) : Pair := (x%2^64,x/2^64)
def split (x : Limbs) : Rows := ⟨pair x.a,pair x.b,pair x.c,pair x.d,pair x.e⟩

theorem plus_eq (x y : Nat) (h : x+y < 2^128) :
    plus arm (pair x) (pair y) = pair (x+y) := by
  simp only [plus,arm,pair,adcs,Prod.mk.injEq]
  omega

theorem three_eq (x y z : Nat) (h : x+y+z < 2^128) :
    three arm (pair x) (pair y) (pair z) = pair (x+y+z) := by
  rw [three,plus_eq _ _ (by omega),plus_eq _ _ h]

theorem extr_eq (x : Nat) (h : x/B < 2^64) :
    arm.extr (pair x).2 (pair x).1 = x/B := by
  simp only [arm,pair,Nat.mod_add_div,Nat.mod_eq_of_lt h]

theorem pass_eq (x y : Nat) (short : x/B < 2^64) (wide : x/B+y < 2^128) :
    pass arm (pair x) (pair y) = pair (x/B+y) := by
  rw [pass,extr_eq _ short]
  simp only [arm,pair,adcs,Prod.mk.injEq]
  generalize x/B = c at *
  omega

/-- Integer expressions in the order in which the pairs are accumulated. -/
def sums (x : Limbs) : Limbs :=
  ⟨x.d*38*x.c + x.a*x.a + x.e*38*x.b,
   x.d*19*x.d + x.b*2*x.a + x.e*38*x.c,
   x.c*2*x.a + x.b*x.b + x.e*38*x.d,
   x.d*2*x.a + x.c*2*x.b + x.e*19*x.e,
   x.d*2*x.b + x.c*x.c + x.e*2*x.a⟩

theorem sums_eq (x : Limbs) : sums x = StrictField.squares x := by
  simp only [sums,StrictField.squares,Limbs.mk.injEq]
  grind

private theorem factors (x : Nat) (b : x ≤ B) :
    arm.mul x 19 = x*19 ∧ arm.mul x 38 = x*38 ∧ arm.twice x = x*2 := by
  unfold B at b
  exact ⟨Nat.mod_eq_of_lt (by omega), Nat.mod_eq_of_lt (by omega), Nat.mod_eq_of_lt (by omega)⟩

theorem rows_eq (x : Limbs) (h : Tight x) (w : Wide (StrictField.squares x)) :
    rows arm x 19 38 = split (StrictField.squares x) := by
  obtain ⟨_,b,c,d,e⟩ := h
  obtain ⟨d19,d38,d2⟩ := factors x.d d
  obtain ⟨e19,e38,e2⟩ := factors x.e e
  have p (a b : Nat) : product arm a b = pair (a*b) := rfl
  have lt {a b c : Nat} (h : a+b+c ≤ 700*B*B) :
      three arm (pair a) (pair b) (pair c) = pair (a+b+c) :=
    three_eq _ _ _ (Nat.lt_of_le_of_lt h (by decide))
  rw [← sums_eq] at w ⊢
  obtain ⟨f,g,i,j,k⟩ := w.1
  simp only [rows,e38,d38,e19,d19,(factors x.b b).2.2,(factors x.c c).2.2,d2,e2,p]
  simp only [sums] at f g i j k
  rw [lt f,lt g,lt i,lt j,lt k]
  rfl

theorem propagated (x : Limbs) (h : Fits 128 x) :
    propagate arm (split x) = split (StrictField.chain x) := by
  let p := StrictField.chain x
  obtain ⟨_,b,c,d,e⟩ := h.1
  obtain ⟨a',b',c',d',_⟩ := h.2.1
  have lt {a n : Nat} (le : a ≤ 2^n-1) (pos : 0 < 2^n) : a < 2^n := by omega
  have f := pass_eq x.a x.b (lt a' (by decide)) (lt b (by decide))
  have g := pass_eq p.b x.c (lt b' (by decide)) (lt c (by decide))
  have i := pass_eq p.c x.d (lt c' (by decide)) (lt d (by decide))
  have j := pass_eq p.d x.e (lt d' (by decide)) (lt e (by decide))
  change pass arm (pair x.a) (pair x.b) = pair p.b at f
  change pass arm (pair p.b) (pair x.c) = pair p.c at g
  change pass arm (pair p.c) (pair x.d) = pair p.d at i
  change pass arm (pair p.d) (pair x.e) = pair p.e at j
  simp only [propagate,split,f,g,i,j]
  rfl

theorem mask_eq (x : Nat) : arm.mask (pair x).1 = x%B := by
  change (x%2^64)%2^51 = x%2^51
  omega

theorem finished (x : Limbs) (h : Fits 128 x) :
    finish arm (split (StrictField.chain x)) 19 = StrictField.carry x := by
  let p := StrictField.chain x
  obtain ⟨_,⟨_,_,_,_,n⟩,_,w,t,r,_⟩ := h
  have s : p.e/B < 2^64 := Nat.lt_of_le_of_lt n (by decide)
  have z : arm.madd (p.e/B) 19 (p.a%B) = StrictField.wrap p := by
    change (p.e/B*19 + p.a%B)%2^64 = _
    rw [Nat.add_comm]; exact Nat.mod_eq_of_lt w
  have y : arm.shifted (p.b%B) (StrictField.wrap p) = StrictField.tail p := by
    change (p.b%B + StrictField.wrap p/B)%2^64 = _
    rw [Nat.add_comm]; exact Nat.mod_eq_of_lt t
  have v : arm.shifted (p.c%B) (StrictField.tail p) = StrictField.tail p/B + p.c%B := by
    change (p.c%B + StrictField.tail p/B)%2^64 = _
    have b := Nat.mod_lt p.c (show 0 < B by decide)
    change StrictField.tail p/B ≤ 1 at r
    rw [Nat.add_comm,Nat.mod_eq_of_lt (by unfold B at *;omega)]
  change finish arm (split p) 19 = _
  simp only [finish,split,mask_eq,extr_eq _ s,z,y,v]
  rfl

theorem correct (x : Limbs) (h : Tight x) : square arm x 19 38 = StrictField.sq x := by
  have w := StrictField.product_bounds (StrictField.relax h) (StrictField.relax h)
  rw [← StrictField.squares_exact] at w
  have fit := StrictField.carry_wide w
  rw [square,rows_eq x h w,propagated _ fit,finished _ fit]
  rfl

end Fastpq.Security.GuardRound
