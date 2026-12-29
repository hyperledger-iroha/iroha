import FastpqInvResidue
import FastpqInvLinear
import FastpqInvSign

/-! The tenth matrix is used directly for the final nonnegative
residue. It does not write another full pair of signed operands. -/
namespace Fastpq.Security.InvFinal
open InvMatrix InvSteps InvResidue
open InvSetup (seed)
open SignatureInput (prime invert)
set_option maxHeartbeats 1800000
set_option maxRecDepth 16384
set_option exponentiation.threshold 1024

def value (r : InvMatrix.Row) (s : State) (u v : Int) :=
  let masked := InvSign.flip r s.f s.g
  let out := InvLinear.raw false masked r.a r.b u v
  InvFold.canonical (InvLinear.decode out)

theorem row (r : InvMatrix.Row) (s : State) (u v : Int) (h : r.a.natAbs+r.b.natAbs ≤ 2^59)
    (hu : Ready u) (hv : Ready v) :
    value r s u v = dot (InvSign.correct r s.f s.g) u v % p := by
  have b := InvResidue.range r u v h hu hv
  let f := InvSign.flip r s.f s.g
  have e := (InvLinear.raw_eq false f r.a r.b u v h hu hv).2.2
  change InvFold.canonical (InvLinear.decode (InvLinear.raw false f r.a r.b u v)) =
    dot (InvSign.adjusted f r) u v % p
  rw [e,InvSign.adjusted_eq _ _ h]
  cases f
  · exact InvFold.final_eq _ b
  · change InvFold.canonical (-(dot r u v)) =
      (-r.a*u + -r.b*v)%p
    rw [InvFold.final_eq _ (by omega),dot,Int.neg_mul,Int.neg_mul,Int.neg_add]
    rfl

private theorem negative (m : Mat) (r : InvMatrix.Row) :
    times (InvBlock.negative r) m = InvBlock.negative (times r m) := by
  simp [InvBlock.negative,times,dot,Int.neg_mul,Int.neg_add]

theorem adjust (s : State) (r : InvMatrix.Row) (m : Mat) (z : Nat)
    (bound : r.a.natAbs+r.b.natAbs ≤ 2^59)
    (last : dot r s.f s.g = 2^59 * (run (initial z) 590).f)
    (chain : times r m = (matrix (initial z) 590).x) :
    (times (InvSign.correct r s.f s.g) m).b * seed % p = (invert z : Int) := by
  by_cases h : z % prime = 0
  · have g : (initial z).g = 0 := congrArg Int.ofNat h
    have b := (noInput _ g 590).2
    rw [GroupInverse.zero _ h]
    rcases InvSign.signs r s.f s.g bound with e|e
    · rw [e,chain,b,Int.zero_mul,Int.zero_emod]; rfl
    · change InvSign.correct r s.f s.g = InvBlock.negative r at e
      rw [e,negative,chain,InvBlock.negative]
      simp only [b,Int.neg_zero,Int.zero_mul,Int.zero_emod,Int.natCast_zero]
  have eq := (result (initial z) (started z).1 590).1
  rcases InvTermination.signed z h with pos|neg
  · rw [pos,Int.mul_one] at eq last
    rw [InvSign.positive _ _ _ bound last,chain]
    exact finish _ _ eq h
  · rw [neg,Int.mul_neg,Int.mul_one] at eq last
    have e := InvSign.negative _ _ _ bound last
    change InvSign.correct r s.f s.g = InvBlock.negative r at e
    rw [e,negative,chain]
    apply finish _ _ _ h
    simp only [InvBlock.negative,dot,Int.neg_mul,← Int.neg_add]
    rw [← dot,eq,Int.neg_neg]

theorem completed (z n : Nat) (count : n + 59 = 590) (u v : Int)
    (h : Trace (matrix (initial z) n) u v) :
    let s := run (initial z) n
    value (matrix s 59).x s u v = (invert z : Int) := by
  let s := run (initial z) n
  have b := (fit s 59).1.1
  have endRow := (result s (odd _ (started z).1 n) 59).1
  have joined := InvMatrix.append (initial z) n 59
  rw [count] at joined
  rw [show run s 59 = run (initial z) 590 from
    (InvSteps.append (initial z) n 59).symm.trans (congrArg _ count)] at endRow
  exact (row _ _ _ _ b h.1.1 h.2.1).trans
    ((weights h _).trans (adjust s _ _ z b endRow (congrArg Mat.x joined).symm))

end Fastpq.Security.InvFinal
