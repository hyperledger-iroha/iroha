import FastpqGroupPointBase
import FastpqGroupLookup

/-! Graviola 0.4.5, edwards25519_scalarmuldouble.rs, epadd and pepadd.
Each let corresponds to a macro call, including writes back to the same
stack slot. The two routines store the coordinates in different orders.
The result is read as X,Y,Z,W at offsets 0,32,64,96 from X22. -/
namespace Fastpq.Security.GroupPoint
open GroupPointBase
open GroupScan (Field Registers unpack)
open GroupWords (Fits)
open GroupLinear (add sub twice)
open SignatureInput (Point prime mul d affine)
set_option maxRecDepth 16384
set_option maxHeartbeats 1600000

/-- MOVZ followed by three MOVKs, from low to high halfword. -/
def word (a b c d : Nat) := a + 2^16*(b + 2^16*(c + 2^16*d))

/-- load_k25519 stores X0..X3 in the slot previously used for Y2−X2. -/
def k : Field :=
  ((word 0xf159 0x26b2 0x9b94 0xebd6,word 0xb156 0x8283 0x149a 0x00e0),
   (word 0xd130 0xeef3 0x80f2 0x198e,word 0xfce7 0x56df 0xd9dc 0x2406))

theorem constant : Fits k ∧ val k = 2*d%prime := by
  unfold Fits
  decide +kernel

/-- Extended addition, words 3766 through 4774. -/
def epadd (p q : Extended) : Extended :=
  let t0 := times p.w q.w
  let t1 := sub p.y p.x
  let t2 := sub q.y q.x
  let t3 := add p.y p.x
  let t4 := add q.y q.x
  let t5 := twice q.z
  let t1 := times t1 t2
  let t3 := times t3 t4
  let t2 := k
  let t2 := times t2 t0
  let t4 := times p.z t5
  let t0 := sub t3 t1
  let t5 := add t3 t1
  let t1 := sub t4 t2
  let t3 := add t4 t2
  let w := times t0 t5
  let x := times t0 t1
  let y := times t3 t5
  let z := times t1 t3
  ⟨x,y,z,w⟩

/-- Mixed addition, words 4775 through 5545. The second operand
consists of Y−X, Y+X and 2dXY for an affine point. -/
def pepadd (p : Extended) (r : Registers) : Extended :=
  let t0 := twice p.z
  let t1 := sub p.y p.x
  let t2 := add p.y p.x
  let t3 := times p.w r.2.2
  let t1 := times t1 r.1
  let t2 := times t2 r.2.1
  let t4 := sub t0 t3
  let t0 := add t0 t3
  let t5 := sub t2 t1
  let t1 := add t2 t1
  let z := times t4 t0
  let x := times t5 t4
  let y := times t0 t1
  let w := times t5 t1
  ⟨x,y,z,w⟩

private theorem pair (a b : Field) (ha : Fits a) (hb : Fits b)
    (h : unpack a < 2*prime ∨ unpack b < 2*prime) (le : unpack b ≤ 2*prime) :
    (Fits (sub a b) ∧ val (sub a b) = SignatureInput.sub (val a) (val b)) ∧
    (Fits (add a b) ∧ val (add a b) = (val a + val b)%prime) := by
  obtain ⟨ok,e⟩ := GroupLinear.add_mod a b ha hb h
  exact ⟨GroupLinear.sub_mod a b ha hb le,ok,e.trans (Nat.add_mod _ _ _)⟩

private theorem doubled (a : Field) (h : Tight a) :
    Fits (twice a) ∧ val (twice a) = mul 2 (val a) := by
  obtain ⟨ok,e⟩ := GroupLinear.twice_mod a h.1 h.2
  exact ⟨ok,e.trans (Nat.mul_mod_mod _ _ _).symm⟩

private def finish (a b c z : Field) : Extended :=
  let e := sub b a
  let f := sub z c
  let g := add z c
  let h := add b a
  ⟨times e f,times g h,times f g,times e h⟩

/-- In mixed addition the doubled Z can be at least 2p. The other
operand of both its addition and its subtraction lies below 2p. -/
private theorem finish_eq (p q : Point) (a b c z : Field)
    (ha : Tight a) (hb : Tight b) (hc : Tight c) (hz : Fits z)
    (ea : val a = mul (SignatureInput.sub p.y p.x) (SignatureInput.sub q.y q.x))
    (eb : val b = mul (p.y+p.x) (q.y+q.x))
    (ec : val c = mul (2*d) (mul p.t q.t))
    (ez : val z = mul (2*p.z) q.z) :
    Bounded (finish a b c z) ∧ view (finish a b c z) = SignatureInput.add p q := by
  obtain ⟨⟨he,ee⟩,⟨hh,eh⟩⟩ := pair b a hb.1 ha.1 (.inr ha.2) (Nat.le_of_lt ha.2)
  obtain ⟨⟨hf,ef⟩,⟨hg,eg⟩⟩ := pair z c hz hc.1 (.inr hc.2) (Nat.le_of_lt hc.2)
  obtain ⟨hx,ex⟩ := times_eq _ _ he hf
  obtain ⟨hy,ey⟩ := times_eq _ _ hg hh
  obtain ⟨hz',ez'⟩ := times_eq _ _ hf hg
  obtain ⟨hw,ew⟩ := times_eq _ _ he hh
  refine ⟨⟨hx,hy,hz',hw⟩,?_⟩
  simp only [finish,view,ex,ey,ez',ew,ee,ef,eg,eh,ea,eb,ec,ez,SignatureInput.add]

private theorem sum_inputs (x y : Nat) : mul (x%prime) (y%prime) = mul x y :=
  (Nat.mul_mod _ _ _).symm

private theorem product_z (x y : Nat) : mul x (mul 2 y) = mul (2*x) y := by
  unfold mul
  rw [Nat.mul_mod_mod,Nat.mul_left_comm,Nat.mul_assoc]

private theorem product_t (x y : Nat) : mul x (mul (2*d) y) = mul (2*d) (mul x y) := by
  unfold mul
  rw [Nat.mul_mod_mod,Nat.mul_mod_mod,Nat.mul_left_comm]

theorem correct (p q : Extended) (hp : Signed p) (hq : Signed q) :
    Bounded (epadd p q) ∧ view (epadd p q) = SignatureInput.add (view p) (view q) := by
  obtain ⟨⟨px,xp⟩,⟨py,yp⟩,pz,pw,_⟩ := hp
  obtain ⟨⟨qx,xq⟩,⟨qy,yq⟩,qz,qw,_⟩ := hq
  obtain ⟨t0,e0⟩ := times_eq _ _ pw qw
  obtain ⟨⟨t1,e1⟩,⟨t3,e3⟩⟩ := pair _ _ py px (.inl yp) xp
  obtain ⟨⟨t2,e2⟩,⟨t4,e4⟩⟩ := pair _ _ qy qx (.inl yq) xq
  obtain ⟨t5,e5⟩ := doubled _ qz
  obtain ⟨a,ea⟩ := times_eq _ _ t1 t2
  obtain ⟨b,eb⟩ := times_eq _ _ t3 t4
  obtain ⟨c,ec⟩ := times_eq _ _ constant.1 t0.1
  obtain ⟨z,ez⟩ := times_eq _ _ pz.1 t5
  refine finish_eq (view p) (view q) _ _ _ _ a b c z.1 ?_ ?_ ?_ ?_
  · rw [ea,e1,e2]; rfl
  · rw [eb,e3,e4,sum_inputs]; rfl
  · rw [ec,constant.2,e0]
    exact Nat.mod_mul_mod _ _ _
  · rw [ez,e5,product_z]; rfl

def Precomputed (r : Registers) (x y : Nat) :=
  (Fits r.1 ∧ val r.1 = SignatureInput.sub y x) ∧
  (Fits r.2.1 ∧ val r.2.1 = (x+y)%prime) ∧
  (Fits r.2.2 ∧ val r.2.2 = mul (2*d) (mul x y))

theorem mixed (p : Extended) (r : Registers) (x y : Nat) (hp : Signed p)
    (hr : Precomputed r x y) :
    Bounded (pepadd p r) ∧ view (pepadd p r) = SignatureInput.add (view p) (affine x y) := by
  obtain ⟨⟨px,xp⟩,⟨py,yp⟩,pz,pw,_⟩ := hp
  obtain ⟨⟨minus,em⟩,⟨plus,ep⟩,w,ew⟩ := hr
  obtain ⟨t0,e0⟩ := doubled _ pz
  obtain ⟨⟨t1,e1⟩,⟨t2,e2⟩⟩ := pair _ _ py px (.inl yp) xp
  obtain ⟨c,ec⟩ := times_eq _ _ pw w
  obtain ⟨a,ea⟩ := times_eq _ _ t1 minus
  obtain ⟨b,eb⟩ := times_eq _ _ t2 plus
  refine finish_eq (view p) (affine x y) _ _ _ _ a b c t0 ?_ ?_ ?_ ?_
  · rw [ea,e1,em]; rfl
  · rw [eb,e2,ep,sum_inputs,Nat.add_comm x y]; rfl
  · rw [ec,ew,product_t]; rfl
  · rw [e0]
    simp only [view,affine,mul,Nat.mul_one]

open GroupLookup (selected changeSign mask raw index negative sign loaded execute)
open GroupText (constants)
open SignatureInput (scale basePoint)

def Three (r : Registers) := Fits r.1 ∧ Fits r.2.1 ∧ Fits r.2.2

/-- The eight fixed rows and the identity cover the entire selector range.
Both signs preserve the full 64-bit limb bounds, including the borrow chain. -/
theorem lookupFits (loop : Bool) (digit : Nat) (ok : GroupLookup.Valid loop digit) :
    Three (raw loop constants digit) := by
  have all : ∀ i : Fin 9, Three (selected i.val) ∧
      ∀ neg : Bool, Three (changeSign (mask neg) (selected i.val)) := by
    unfold Three Fits
    decide +kernel
  have bound := GroupLookup.magnitude loop digit ok
  cases loop
  · change Three (GroupScan.scan constants digit 8)
    rw [GroupLookup.selection _ ok]
    exact (all ⟨digit,ok⟩).1
  · simp only [raw,↓reduceIte,GroupLookup.digit digit ok,GroupLookup.selection _ bound]
    exact (all ⟨_,bound⟩).2 _

def AffineOf (x y : Nat) (q : Point) :=
  x < prime ∧ y < prime ∧ 0 < q.z ∧ q.z < prime ∧
    mul x q.z = q.x ∧ mul y q.z = q.y ∧ mul (mul x y) q.z = q.t

theorem precomputed (r : Registers) (q : Point) (hr : Three r)
    (h : GroupBase.Represents (GroupLookup.reduced (GroupScan.triple r)) q) :
    ∃ x y, AffineOf x y q ∧ Precomputed r x y := by
  let x := mul (SignatureInput.sub (unpack r.2.1) (unpack r.1)) ((prime+1)/2)
  let y := mul (unpack r.2.1 + unpack r.1) ((prime+1)/2)
  obtain ⟨lo,hi,em,ep,ew,hx,hy,ht⟩ := h
  have lt (u v : Nat) : mul u v < prime := Nat.mod_lt _ (by decide : 0 < prime)
  refine ⟨x,y,⟨lt _ _,lt _ _,lo,hi,hx,hy,ht⟩,⟨hr.1,?_⟩,⟨hr.2.1,?_⟩,hr.2.2,ew⟩
  · change unpack r.1 = SignatureInput.sub y x at em
    rw [val,em,SignatureInput.sub,Nat.mod_mod]
  · change unpack r.2.1 = (x+y)%prime at ep
    rw [val,ep,Nat.mod_mod]

/-- The mixed helper consumes the six pairs stored by the fixed-base lookup.
The affine point used in the equality represents the selected signed multiple
in all three extended coordinates. No choice of inverse is required. -/
theorem fromLookup {m : IteratorMapping.Process} {slide : Nat} (h : GroupLink.Mapped m slide)
    (v : ScalarLink.Valid slide) (loop : Bool) (digit : Nat) (ok : GroupLookup.Valid loop digit)
    (s : GroupLookup.Stack) (p : Extended) (hp : Signed p) :
    ∃ t x y, execute m slide loop digit s = some t ∧
      (∀ i, i < 64 ∨ 160 ≤ i → t i = s i) ∧
      AffineOf x y (sign (negative loop digit) (scale (index loop digit) basePoint)) ∧
      Precomputed (loaded t) x y ∧ Bounded (pepadd p (loaded t)) ∧
      view (pepadd p (loaded t)) = SignatureInput.add (view p) (affine x y) := by
  obtain ⟨t,run,frame,_,rep⟩ := GroupLookup.checked m slide h v loop digit ok s
  have fits : Three (loaded t) := by
    rw [GroupLookup.fetch h v loop digit s,Option.some.injEq] at run
    rw [← run,(GroupLookup.stored _ _).1]
    exact lookupFits loop digit ok
  obtain ⟨x,y,coords,fields⟩ := precomputed _ _ fits rep
  exact ⟨t,x,y,run,frame,coords,fields,mixed p _ x y hp fields⟩

end Fastpq.Security.GroupPoint
