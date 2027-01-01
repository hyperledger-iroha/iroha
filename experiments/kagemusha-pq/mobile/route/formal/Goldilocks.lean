import Average
namespace Hider

def prime : Int := 18446744069414584321

private theorem numeric :
    (2^224 * 2^224) * ((2^384 * (prime^20 * prime^8)) *
      (prime^21 * (prime^8 * (prime^8 * prime^20)))) <
    (2 * prime^21 * prime^20 * prime^8) * (2 * prime^21 * prime^20 * prime^8) := by
  decide +kernel

private theorem exactFactor :
    (4 * prime^13) * ((2^384 * (prime^20 * prime^8)) *
      (prime^21 * (prime^8 * (prime^8 * prime^20)))) =
    (2^384) * ((2 * prime^21 * prime^20 * prime^8) * (2 * prime^21 * prime^20 * prime^8)) := by
  decide +kernel

private theorem from_square {x y : Int} (pos : 0 < y) (h : x*x < y*y) : x < y := by
  apply Int.lt_of_not_ge
  intro p
  have q := Int.mul_self_le_mul_self (Int.le_of_lt pos) p
  omega

variable {R S Y Z : Type} [DecidableEq R] [DecidableEq Y] [DecidableEq Z]
variable (rs : List R) (ss : List S) (ys : List Y) (zs : List Z)
variable (tag : R → Y) (pad : S → R → Z)

/-- Integer form of TV ≤ (1/2) sqrt(2^384 / p^13) and TV < 2^-224.
The marginal on (tag,seed) is identical in the two distributions. -/
theorem distance (hr : full rs) (hy : full ys) (hz : full zs)
    (h : universal ss zs pad)
    (nr : size rs = prime^21) (ns : size ss = prime^20)
    (ny : size ys = 2^384) (nz : size zs = prime^8) :
    let n := numer rs ss ys zs tag pad
    let d := denom rs ss zs
    0 ≤ n ∧ 0 < d ∧ (4 * prime^13) * (n*n) ≤ (2^384) * (d*d) ∧ 2^224 * n < d := by
  let n := numer rs ss ys zs tag pad
  have q := bound rs ss ys zs tag pad hr hy hz h
  rw [nr,ns,ny,nz] at q
  dsimp only [denom]
  rw [nr,ns,nz]
  have nd : (0 : Int) < 2 * prime^21 * prime^20 * prime^8 := by decide +kernel
  refine ⟨nn _ _ (fun _ => Int.natCast_nonneg _), nd, ?_, ?_⟩
  · rw [← exactFactor]
    exact Int.mul_le_mul_of_nonneg_left q (by decide +kernel)
  · have strict := Int.lt_of_le_of_lt (Int.mul_le_mul_of_nonneg_left q
      (show (0 : Int) ≤ 2^224 * 2^224 by decide +kernel)) numeric
    have mul (x c : Int) : (c*c)*(x*x) = (c*x)*(c*x) := by grind
    rw [mul n (2^224)] at strict
    exact from_square nd strict

end Hider
#print axioms Hider.distance
