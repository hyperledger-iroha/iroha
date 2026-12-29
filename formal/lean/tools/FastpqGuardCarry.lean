import FastpqFiatPoint

/-! Word arithmetic shared by the inlined field operations in the
arm64 strict-key check. SUB can wrap before the balancing constant
is added. UMADDL reads only the low 32 bits of both factors. -/
namespace Fastpq.Security.GuardCarry
open StrictField (Limbs Fp Tight B)
set_option maxHeartbeats 1800000
set_option maxRecDepth 8192

def plus (x y : Nat) := (x+y)%2^64
def minus (x y : Nat) := (x+2^64-y)%2^64
def umadd (x y z : Nat) := ((x%2^32)*(y%2^32)+z)%2^64
def twice (x : Nat) := (x*2)%2^64
def half (x : Nat) := x/2%2^50*2
def next (x y : Nat) := plus x (y/B)

def top := 0xffffffffffffe
def base := 0xfffffffffffda

def normalize (p : Limbs) (low : Nat) : Limbs :=
  let z := umadd (p.e/B) 19 low
  let t := next (p.b%B) z
  ⟨z%B,t%B,next (p.c%B) t,p.d%B,p.e%B⟩

def fold (p : Limbs) := normalize p (p.a%B)

def propagate (x : Limbs) : Limbs :=
  let b := next x.b x.a
  let c := next x.c b
  let d := next x.d c
  ⟨x.a,b,c,d,next x.e d⟩

def joined (x y : Limbs) : Limbs :=
  ⟨plus y.a x.a,plus y.b x.b,plus y.c x.c,plus y.d x.d,plus y.e x.e⟩

def addRaw (x y : Limbs) := fold (propagate (joined x y))

def diff (x y z : Nat) := plus (next (minus x y) z) top

def difference (x y : Limbs) (a : Nat) : Limbs :=
  let b := diff x.b y.b a
  let c := diff x.c y.c b
  let d := diff x.d y.d c
  ⟨a,b,c,d,diff x.e y.e d⟩

def subRaw (x y : Limbs) := fold (difference x y (plus (minus x.a y.a) base))

def reversed (x : Limbs) (k : Nat) : Limbs :=
  let a := minus k x.a
  let b := plus (minus (a/B) x.b) top
  let c := plus (minus (b/B) x.c) top
  let d := plus (minus (c/B) x.d) top
  ⟨a,b,c,d,plus (minus (d/B) x.e) top⟩

def negRaw (x : Limbs) := fold (reversed x base)

def doubled (x : Limbs) : Limbs :=
  let a := twice x.a
  let b := next (twice x.b) a
  let c := plus (b/B) (twice x.c)
  let d := plus (c/B) (twice x.d)
  ⟨a,b,c,d,plus (d/B) (twice x.e)⟩

def doubleRaw (x : Limbs) := normalize (doubled x) (half (twice x.a))

theorem folded (x : Limbs) (h : StrictField.Loose x) :
    fold (StrictField.chain x) = StrictField.carry x := by
  let p := StrictField.chain x
  obtain ⟨⟨_,_,_,_,n⟩,_,_,w,t,r,_⟩ := (StrictField.carry_loose h).1
  have cap : p.e < 2^64 := Nat.lt_of_le_of_lt n (by decide)
  have s : p.e/B < 2^32 := by unfold B;omega
  have z : umadd (p.e/B) 19 (p.a%B) = StrictField.wrap p := by
    rw [umadd,Nat.mod_eq_of_lt s,show 19%2^32 = 19 by rfl,Nat.add_comm]
    exact Nat.mod_eq_of_lt w
  have y : next (p.b%B) (StrictField.wrap p) = StrictField.tail p := by
    rw [next,plus,Nat.add_comm]
    exact Nat.mod_eq_of_lt t
  have v : next (p.c%B) (StrictField.tail p) = StrictField.tail p/B + p.c%B := by
    have b := Nat.mod_lt p.c (show 0 < B by decide)
    change StrictField.tail p/B ≤ 1 at r
    rw [next,plus,Nat.add_comm,Nat.mod_eq_of_lt (by unfold B at *;omega)]
  change fold p = _
  simp only [fold,normalize,z,y,v]
  rfl

theorem propagated (x : Limbs) (h : StrictField.Loose x) :
    propagate x = StrictField.chain x := by
  let p := StrictField.chain x
  obtain ⟨_,b,c,d,e⟩ := (StrictField.carry_loose h).1.1
  have step (i j : Nat) (h : j/B+i ≤ 2^64-1) : next i j = j/B+i := by
    rw [next,plus,Nat.add_comm,Nat.mod_eq_of_lt (by omega)]
  have eb : next x.b x.a = p.b := step _ _ b
  have ec : next x.c p.b = p.c := step _ _ c
  have ed : next x.d p.c = p.d := step _ _ d
  have ee : next x.e p.d = p.e := step _ _ e
  simp only [propagate,eb,ec,ed,ee]
  rfl

theorem addRaw_eq (x y : Limbs) (hx : Tight x) (hy : Tight y) :
    addRaw x y = StrictField.plus x y := by
  have eq : joined x y = StrictField.add x y := by
    simp only [Tight,StrictField.Bound,B] at hx hy
    simp only [joined,plus,StrictField.add,Limbs.mk.injEq]
    omega
  have cap := (StrictField.add_safe hx hy).1
  rw [addRaw,eq,propagated _ cap,folded _ cap]
  rfl

private theorem diff_eq (x y z : Nat) (hx : x ≤ B) (hy : y ≤ B) (hz : z < 2^64) :
    diff x y z = z/B + (top+x-y) := by
  simp only [B] at hx hy
  simp only [diff,plus,next,minus,B,top]
  omega

theorem subRaw_eq (x y : Limbs) (hx : Tight x) (hy : Tight y) :
    subRaw x y = StrictField.minus x y := by
  have cap := (StrictField.sub_safe hx hy).1
  obtain ⟨a,b,c,d,e⟩ := hx
  obtain ⟨f,g,i,j,k⟩ := hy
  have low : plus (minus x.a y.a) base = base+x.a-y.a := by
    simp only [B] at a f
    simp only [plus,minus,base]
    omega
  have bounds := (StrictField.carry_loose cap).1.1
  let p := StrictField.chain (StrictField.sub x y)
  have l : p.a < 2^64 := Nat.lt_of_le_of_lt bounds.1 (by decide)
  have m : p.b < 2^64 := Nat.lt_of_le_of_lt bounds.2.1 (by decide)
  have n : p.c < 2^64 := Nat.lt_of_le_of_lt bounds.2.2.1 (by decide)
  have o : p.d < 2^64 := Nat.lt_of_le_of_lt bounds.2.2.2.1 (by decide)
  have hi : difference x y (base+x.a-y.a) = p := by
    have eb : diff x.b y.b (base+x.a-y.a) = p.b := diff_eq _ _ _ b g l
    have ec : diff x.c y.c p.b = p.c := diff_eq _ _ _ c i m
    have ed : diff x.d y.d p.c = p.d := diff_eq _ _ _ d j n
    have ee : diff x.e y.e p.d = p.e := diff_eq _ _ _ e k o
    simp only [difference,eb,ec,ed,ee]
    rfl
  rw [subRaw,low,hi]; exact folded _ cap

private theorem reverse_eq (x : Nat) (hx : x ≤ B) (z : Nat) (hz : z < 2^64) :
    plus (minus (z/B) x) top = diff 0 x z := by
  rw [diff_eq _ _ _ (Nat.zero_le _) hx hz]
  unfold B at hx
  simp only [top,plus,minus,B]
  omega

theorem reversed_eq (x : Limbs) (hx : Tight x) (z : Nat) (hz : z ≤ 1) :
    reversed x (base+z) = StrictField.chain (StrictField.sub ⟨z,0,0,0,0⟩ x) := by
  have a : minus (base+z) x.a = base+z-x.a := by
    have b := hx.1
    unfold B at b
    simp only [minus,base]
    omega
  have w : StrictField.Tight ⟨z,0,0,0,0⟩ :=
    ⟨Nat.le_trans hz (by decide),Nat.zero_le _,Nat.zero_le _,Nat.zero_le _,Nat.zero_le _⟩
  have cap := (StrictField.sub_safe w hx).1
  have bounds := (StrictField.carry_loose cap).1.1
  let p := StrictField.chain (StrictField.sub ⟨z,0,0,0,0⟩ x)
  have l : p.a < 2^64 := Nat.lt_of_le_of_lt bounds.1 (by decide)
  have m : p.b < 2^64 := Nat.lt_of_le_of_lt bounds.2.1 (by decide)
  have n : p.c < 2^64 := Nat.lt_of_le_of_lt bounds.2.2.1 (by decide)
  have o : p.d < 2^64 := Nat.lt_of_le_of_lt bounds.2.2.2.1 (by decide)
  obtain ⟨_,b,c,d,e⟩ := hx
  have eb : plus (minus ((base+z-x.a)/B) x.b) top = p.b :=
    (reverse_eq _ b _ l).trans (diff_eq _ _ _ (Nat.zero_le _) b l)
  have ec : plus (minus (p.b/B) x.c) top = p.c :=
    (reverse_eq _ c _ m).trans (diff_eq _ _ _ (Nat.zero_le _) c m)
  have ed : plus (minus (p.c/B) x.d) top = p.d :=
    (reverse_eq _ d _ n).trans (diff_eq _ _ _ (Nat.zero_le _) d n)
  have ee : plus (minus (p.d/B) x.e) top = p.e :=
    (reverse_eq _ e _ o).trans (diff_eq _ _ _ (Nat.zero_le _) e o)
  simp only [reversed,a,eb,ec,ed,ee]
  rfl

theorem negRaw_eq (x : Limbs) (h : Tight x) : negRaw x = StrictField.opp x := by
  have eq : reversed x base = StrictField.chain (StrictField.sub StrictField.zero x) :=
    reversed_eq x h 0 (by decide)
  rw [negRaw,eq]; exact folded _ (StrictField.sub_safe StrictField.zeroF.tight h).1

theorem doubled_eq (x : Limbs) (h : Tight x) :
    doubled x = StrictField.chain (StrictField.add x x) := by
  simp only [Tight,StrictField.Bound,B] at h
  simp only [doubled,twice,plus,next,StrictField.chain,StrictField.add,Limbs.mk.injEq,B]
  omega

theorem doubleRaw_eq (x : Limbs) (h : Tight x) : doubleRaw x = StrictField.plus x x := by
  have low : half (twice x.a) = (doubled x).a%B := by
    change half (twice x.a) = twice x.a%B
    simp only [half,twice,B]
    omega
  rw [doubleRaw,low,← fold,doubled_eq _ h,folded _ (StrictField.add_safe h h).1]
  rfl

def add (x y : Fp) : Fp := ⟨addRaw x.raw y.raw,by
  rw [addRaw_eq _ _ x.tight y.tight]; exact (StrictField.plusF x y).tight⟩

def sub (x y : Fp) : Fp := ⟨subRaw x.raw y.raw,by
  rw [subRaw_eq _ _ x.tight y.tight]; exact (StrictField.subF x y).tight⟩

def neg (x : Fp) : Fp := ⟨negRaw x.raw,by
  rw [negRaw_eq _ x.tight]; exact (StrictField.negF x).tight⟩

def double (x : Fp) : Fp := ⟨doubleRaw x.raw,by
  rw [doubleRaw_eq _ x.tight]; exact (StrictField.plusF x x).tight⟩

private theorem same {x y : Fp} (h : x.raw = y.raw) : x = y := by
  cases x
  cases y
  simp only [Fp.mk.injEq]
  exact h

theorem add_eq (x y : Fp) : add x y = FiatPoint.add x y :=
  (same (x := add x y) (y := StrictField.plusF x y)
    (addRaw_eq _ _ x.tight y.tight)).trans (FiatPoint.add_eq x y).symm

theorem sub_eq (x y : Fp) : sub x y = FiatPoint.sub x y :=
  (same (x := sub x y) (y := StrictField.subF x y)
    (subRaw_eq _ _ x.tight y.tight)).trans (FiatPoint.sub_eq x y).symm

theorem neg_eq (x : Fp) : neg x = FiatPoint.neg x :=
  (same (x := neg x) (y := StrictField.negF x)
    (negRaw_eq _ x.tight)).trans (FiatPoint.neg_eq x).symm

theorem double_eq (x : Fp) : double x = FiatPoint.add x x :=
  (same (x := double x) (y := StrictField.plusF x x)
    (doubleRaw_eq _ x.tight)).trans (FiatPoint.add_eq x x).symm

structure Checked : Prop where
  plus : ∀ x y, add x y = FiatPoint.add x y
  minus : ∀ x y, sub x y = FiatPoint.sub x y
  negative : ∀ x, neg x = FiatPoint.neg x
  twice : ∀ x, double x = FiatPoint.add x x

theorem checked : Checked := ⟨add_eq,sub_eq,neg_eq,double_eq⟩

end Fastpq.Security.GuardCarry
