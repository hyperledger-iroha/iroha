import FastpqGroupWords

/-! Shared first reduction in mul_4, sqr_4 and mul_p25519.
The first pass adds the low halves of the four products by 38.
The two middle high halves are still pending when CMN extracts bit 255.
Their positions are part of the invariant. -/
namespace Fastpq.Security.GroupFold
open GroupScan (Field unpack)
open GroupWords (Fits)
open WideLimbs (mul umulh adcs adcs_eq)
set_option maxRecDepth 8192
set_option maxHeartbeats 1400000

structure Pending where
  body : Field
  mid : Nat
  upper : Nat
  q : Nat

def low63 (n : Nat) := n &&& (2^63-1)

theorem mask (n : Nat) : low63 n = n%2^63 := Nat.and_two_pow_sub_one_eq_mod n 63

/-- At the multiplier this reads X12..X15, X16, X3..X5 and leaves
X12..X15, X9, X3 and X8. At the squarer the same values occupy
X8..X11, X12..X14, X6 then X8..X11, X4, X13 and X2. -/
def first (lo hi : Field) : Pending :=
  let a := adcs lo.1.1 (mul 38 hi.1.1) 0
  let b := adcs lo.1.2 (mul 38 hi.1.2) a.2
  let c := adcs lo.2.1 (mul 38 hi.2.1) b.2
  let d := adcs lo.2.2 (mul 38 hi.2.2) c.2
  let e := adcs d.1 (umulh 38 hi.2.1) 0
  let h := (adcs d.2 (umulh 38 hi.2.2) e.2).1
  let flag := (adcs e.1 e.1 0).2
  ⟨((a.1,b.1),(c.1,low63 e.1)),umulh 38 hi.1.1,umulh 38 hi.1.2,(adcs h h flag).1⟩

def total (f : Pending) :=
  unpack f.body + 2^64*f.mid + 2^128*f.upper + 19*f.q

structure Ready (f : Pending) : Prop where
  fits : Fits f.body
  top : f.body.2.2 < 2^63
  mid : f.mid < 38
  upper : f.upper < 38
  q : f.q < 80

theorem folded (lo hi : Field) (l : Fits lo) (r : Fits hi) :
    Ready (first lo hi) ∧
    total (first lo hi) + SignatureInput.prime*(first lo hi).q = unpack lo + 38*unpack hi := by
  obtain ⟨l0,l1,l2,l3⟩ := l
  obtain ⟨r0,r1,r2,r3⟩ := r
  have prod (x : Nat) (hx : x < 2^64) :
      mul 38 x < 2^64 ∧ umulh 38 x < 38 ∧ mul 38 x + 2^64*umulh 38 x = 38*x := by
    unfold mul umulh
    omega
  obtain ⟨a0,h0,t0⟩ := prod _ r0
  obtain ⟨a1,h1,t1⟩ := prod _ r1
  obtain ⟨a2,h2,t2⟩ := prod _ r2
  obtain ⟨a3,h3,t3⟩ := prod _ r3
  obtain ⟨b0,c0,z0⟩ := adcs_eq _ _ 0 l0 a0 (by decide)
  obtain ⟨b1,c1,z1⟩ := adcs_eq _ _ _ l1 a1 c0
  obtain ⟨b2,c2,z2⟩ := adcs_eq _ _ _ l2 a2 c1
  obtain ⟨b3,c3,z3⟩ := adcs_eq _ _ _ l3 a3 c2
  obtain ⟨b4,c4,z4⟩ := adcs_eq _ (umulh 38 hi.2.1) 0 b3 (by omega) (by decide)
  have last (x y z : Nat) (hx : x ≤ 1) (hy : y < 38) (hz : z ≤ 1) (u : Nat)
      (hu : u < 2^64) :
      (adcs (adcs x y z).1 (adcs x y z).1 (adcs u u 0).2).1 < 80 ∧
      low63 u + 2^63 * (adcs (adcs x y z).1 (adcs x y z).1 (adcs u u 0).2).1 =
        u + 2^64*(x+y+z) := by
    rw [mask]
    simp only [adcs]
    omega
  obtain ⟨bound,top⟩ := last _ _ _ c3 h3 c4 _ b4
  have cap (x : Nat) : low63 x < 2^63 := by rw [mask]; omega
  refine ⟨⟨⟨b0,b1,b2,Nat.lt_trans (cap _) (by decide)⟩,cap _,h0,h1,bound⟩,?_⟩
  simp only [total,first,unpack,SignatureInput.prime]
  omega

theorem tight {f : Pending} (ok : Ready f) : total f < 2^255+2^135 := by
  obtain ⟨⟨a,b,c,_⟩,d,e,g,h⟩ := ok
  unfold total unpack
  omega

end Fastpq.Security.GroupFold
