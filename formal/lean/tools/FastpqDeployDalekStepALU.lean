import FastpqDeployDalekStepMath

/-! Five doubled 128-bit cross terms, the through-carry recurrence,
and the final parallel reduction, in deployed operand order. -/
namespace Fastpq.Security.DeployDalekStep
open StrictField (Limbs B eval value Tight Bound Fits Wide squares)
open GuardRound (pair Pair split Rows product plus arm)
set_option maxRecDepth 16384
set_option maxHeartbeats 650000

structure ALU extends GuardRound.ALU where
  ext63 : Nat → Nat → Nat
  shr : Nat → Nat
  add : Nat → Nat → Nat
  umadd : Nat → Nat → Nat → Nat

def a64 : ALU :=
  ⟨arm,fun h l => ((l+2^64*h)/2^63)%2^64,fun x => x/B,fun x y => (x+y)%2^64,
    fun x y z => (x%2^32*(y%2^32)+z)%2^64⟩

section
variable (u : ALU)

/-- Sum the two off-diagonal products, then double the pair with EXTR
and a shifted ADDS. Word 65 uses reversed high addends. -/
def column (rev : Bool) (p q r : Pair) : Pair :=
  let f := plus u.toALU q r
  let a := u.adds p.1 (u.twice f.1)
  let b := u.ext63 f.2 f.1
  (a.1,if rev then u.adc p.2 b a.2 else u.adc b p.2 a.2)

def rows (x : Limbs) : Rows :=
  let d := u.mul x.d 19
  let e := u.mul x.e 19
  let p := product u.toALU
  ⟨column u false (p x.a x.a) (p e x.b) (p d x.c),
   column u false (p d x.d) (p e x.c) (p x.b x.a),
   column u false (p x.b x.b) (p x.e d) (p x.c x.a),
   column u true (p e x.e) (p x.d x.a) (p x.c x.b),
   column u false (p x.c x.c) (p x.e x.a) (p x.d x.b)⟩

def join (x y : Pair) : Pair :=
  let z := u.adds y.1 (u.extr x.2 x.1)
  (z.1,u.adc y.2 (u.shr x.2) z.2)

def propagate (p : Rows) : Rows :=
  let b := join u p.a p.b
  let c := join u b p.c
  let d := join u c p.d
  ⟨p.a,b,c,d,join u d p.e⟩

def finish (p : Rows) : Limbs :=
  let a := u.madd (u.extr p.e.2 p.e.1) 19 (u.mask p.a.1)
  let b := u.shifted (u.mask p.b.1) a
  ⟨u.mask a,b,u.mask p.c.1,u.mask p.d.1,u.mask p.e.1⟩

def computed (x : Limbs) := finish u (propagate u (rows u x))

def raised (x : Limbs) : Limbs :=
  ⟨u.add x.a bias.a,u.add x.b bias.b,u.add x.c bias.c,u.add x.d bias.d,u.add x.e bias.e⟩

def reduced (p : Limbs) : Limbs :=
  ⟨u.umadd (u.shr p.e) 19 (u.mask p.a),u.shifted (u.mask p.b) p.a,
    u.shifted (u.mask p.c) p.b,u.shifted (u.mask p.d) p.c,u.shifted (u.mask p.e) p.d⟩

end

def sums (x : Limbs) : Limbs :=
  ⟨x.a*x.a+2*(x.e*19*x.b+x.d*19*x.c),
   x.d*19*x.d+2*(x.e*19*x.c+x.b*x.a),
   x.b*x.b+2*(x.e*(x.d*19)+x.c*x.a),
   x.e*19*x.e+2*(x.d*x.a+x.c*x.b),
   x.c*x.c+2*(x.e*x.a+x.d*x.b)⟩

theorem sums_eq (x : Limbs) : sums x = squares x := by
  simp only [sums,squares,Limbs.mk.injEq]
  grind

theorem column_eq (rev : Bool) (a b c : Nat) (le : a+2*(b+c) ≤ 700*B*B) :
    column a64 rev (pair a) (pair b) (pair c) = pair (a+2*(b+c)) := by
  have sz : a+2*(b+c) < 2^128 := Nat.lt_of_le_of_lt le (by decide)
  rw [column,show a64.toALU = arm from rfl,GuardRound.plus_eq _ _ (by omega)]
  have ext : a64.ext63 (pair (b+c)).2 (pair (b+c)).1 = (2*(b+c))/2^64 := by
    simp only [a64,pair,Nat.mod_add_div]
    omega
  have tw : arm.twice (pair (b+c)).1 = (2*(b+c))%2^64 := by
    change ((b+c)%2^64*2)%2^64 = _
    rw [Nat.mod_mul_mod,Nat.mul_comm]
  rw [ext,tw]
  cases rev
  · have eq (x y z : Nat) : arm.adc x y z = arm.adc y x z := by
      simp only [arm,WideLimbs.adcs,Nat.add_comm x y]
    simp only [Bool.false_eq_true,↓reduceIte]
    rw [eq]
    exact GuardRound.plus_eq _ _ sz
  · exact GuardRound.plus_eq _ _ sz

theorem rows_eq (x : Limbs) (h : Tight x) (w : Wide (squares x)) :
    rows a64 x = split (squares x) := by
  obtain ⟨_,_,_,d,e⟩ := h
  have factor (n : Nat) (b : n ≤ B) : a64.mul n 19 = n*19 :=
    Nat.mod_eq_of_lt (by unfold B at b; omega)
  have p (a b : Nat) : product a64.toALU a b = pair (a*b) := rfl
  rw [← sums_eq] at w ⊢
  obtain ⟨f,g,i,j,k⟩ := w.1
  simp only [rows,factor _ d,factor _ e,p]
  simp only [sums] at f g i j k
  rw [column_eq _ _ _ _ f,column_eq _ _ _ _ g,column_eq _ _ _ _ i,
    column_eq _ _ _ _ j,column_eq _ _ _ _ k]
  rfl

theorem join_eq (a b : Nat) (lo : a/B < 2^64) (hi : a/B+b < 2^128) :
    join a64 (pair a) (pair b) = pair (a/B+b) := by
  have z : a64.shr (pair a).2 = 0 := by
    change a/2^64/B = 0
    unfold B at *
    omega
  rw [join,z]
  exact GuardRound.pass_eq _ _ lo hi

theorem propagated (x : Limbs) (h : Fits 128 x) :
    propagate a64 (split x) = split (StrictField.chain x) := by
  let p := StrictField.chain x
  obtain ⟨_,b,c,d,e⟩ := h.1
  obtain ⟨a',b',c',d',_⟩ := h.2.1
  have lt {a n : Nat} (le : a ≤ 2^n-1) (pos : 0 < 2^n) : a < 2^n := by omega
  have f := join_eq x.a x.b (lt a' (by decide)) (lt b (by decide))
  have g := join_eq p.b x.c (lt b' (by decide)) (lt c (by decide))
  have i := join_eq p.c x.d (lt c' (by decide)) (lt d (by decide))
  have j := join_eq p.d x.e (lt d' (by decide)) (lt e (by decide))
  change join a64 (pair x.a) (pair x.b) = pair p.b at f
  change join a64 (pair p.b) (pair x.c) = pair p.c at g
  change join a64 (pair p.c) (pair x.d) = pair p.d at i
  change join a64 (pair p.d) (pair x.e) = pair p.e at j
  simp only [propagate,split,f,g,i,j]
  rfl

theorem finished (x : Limbs) (h : Fits 128 x) :
    finish a64 (split (StrictField.chain x)) = short (StrictField.chain x) := by
  let p := StrictField.chain x
  obtain ⟨_,⟨_,_,_,_,n⟩,_,w,t,_,_⟩ := h
  have s : p.e/B < 2^64 := Nat.lt_of_le_of_lt n (by decide)
  have z : arm.madd (p.e/B) 19 (p.a%B) = StrictField.wrap p := by
    change (p.e/B*19 + p.a%B)%2^64 = _
    rw [Nat.add_comm]; exact Nat.mod_eq_of_lt w
  have y : arm.shifted (p.b%B) (StrictField.wrap p) = StrictField.tail p := by
    change (p.b%B + StrictField.wrap p/B)%2^64 = _
    rw [Nat.add_comm]; exact Nat.mod_eq_of_lt t
  change finish a64 (split p) = _
  simp only [finish,split,show a64.toALU = arm from rfl,GuardRound.mask_eq,GuardRound.extr_eq _ s,z,y]
  rfl

theorem computed_eq {x : Limbs} (h : Tight x) : computed a64 x = square x := by
  have w := StrictField.product_bounds (StrictField.relax h) (StrictField.relax h)
  rw [← StrictField.squares_exact] at w
  have fit := StrictField.carry_wide w
  rw [computed,rows_eq _ h w,propagated _ fit,finished _ fit]
  rfl

theorem raised_eq {x : Limbs} (h : Bound (2*B-1) x) : raised a64 x = StrictField.add x bias := by
  have bound := bias_bound h
  simp only [Bound,StrictField.add,B] at bound
  simp only [raised,StrictField.add,a64,Limbs.mk.injEq]
  omega

theorem reduced_eq {x : Limbs} (h : Bound (18*B-1) x) : reduced a64 x = parallel x := by
  simp only [reduced,a64,arm,parallel,Limbs.mk.injEq,B,Bound] at *
  rw [Nat.mod_eq_of_lt (show x.e/2^51 < 2^32 by omega)]
  omega

theorem subtracted {x : Limbs} (h : Bound (2*B-1) x) :
    reduced a64 (raised a64 x) = numerator x := by
  rw [raised_eq h,reduced_eq (bias_bound h)]
  rfl

#print axioms computed_eq
#print axioms subtracted
end Fastpq.Security.DeployDalekStep
