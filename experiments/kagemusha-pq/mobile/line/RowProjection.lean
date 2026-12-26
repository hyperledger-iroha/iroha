import PowerRows
import RankTwo

/-!
Both inputs of RankTwo.masked are evaluated from their original coefficient
tables. Project the columns first. The result is exactly one rank-two row
functional over the same blended coefficients, without a division step.
-/
namespace RankTwo.Rows
open Setup Lean.Grind
variable {K : Type u} [Field K]
abbrev Source (K : Type u) (m n : Nat) := Bits m → Table K n

def cols (m n : Nat) (A : Source K m n) (z : K) : Table K m :=
  fun j => dot n (A j) (powers n z)

def project (m n : Nat) (A M : Source K m n) (r : Vec K m) (τ : K) : Table K n :=
  fun x => mle m (mix τ (fun j => A j x) (fun j => M j x)) r

private theorem mul_total (k : Nat) (f : Table K k) (v : K) :
    total k f * v = total k (fun x => f x * v) := by
  have h : (fun x => f x * v) = (fun x => v * f x) := by funext x; grind
  rw [h,total_scale]
  grind

/-- Column interpolation commutes with evaluation along the row axis. -/
theorem transpose (m n : Nat) (A M : Source K m n) (r : Vec K m) (τ z : K) :
    mle m (mix τ (cols m n A z) (cols m n M z)) r =
    dot n (project m n A M r τ) (powers n z) := by
  unfold mle mix cols blend project dot
  simp only [mle,dot,mix,blend,← total_sub,← total_scale,← total_add,mul_total]
  rw [total_swap]
  congr 1
  funext x
  congr 1
  funext j
  grind

/-- The exact input to the seven-round column tape, parameterized by m. -/
def carry (m n : Nat) (A M : Source K m n) (W V : Table K m)
    (r : Vec K m) (z b τ s d : K) :=
  replay m (blend τ s d)
    (tape m W V (mix τ (cols m n A z) (cols m n M z))
      (mix τ (cols m n A b) (cols m n M b)) r) r

theorem pair_rows (m n : Nat) (A M : Source K m n) (W V : Table K m)
    (r : Vec K m) (z b τ s d : K)
    (data : s = joint m W V (cols m n A z) (cols m n A b))
    (mask : d = joint m W V (cols m n M z) (cols m n M b)) :
    carry m n A M W V r z b τ s d =
    dot n (project m n A M r τ) (weight n z b (mle m W r) (mle m V r)) := by
  rw [carry,masked _ _ _ _ _ _ _ _ _ _ _ data mask,transpose,transpose,dot_weight]

/-- Physical index order is row bits, column bits, then data/mask. -/
def allCoeffs (m n : Nat) (A M : Source K m n) : Table K (1+m+n) :=
  block (1+m) n (fun x => block 1 m
    (fun j d => if d.1 then M j x else A j x))

def query (m n : Nat) (r : Vec K m) (t : Vec K n) (τ : K) : Vec K (1+m+n) :=
  plus (1+m) n t (plus 1 m r (τ,PUnit.unit))

theorem project_mle (m n : Nat) (A M : Source K m n)
    (r : Vec K m) (t : Vec K n) (τ : K) :
    mle n (project m n A M r τ) t =
      mle (1+m+n) (allCoeffs m n A M) (query m n r t τ) := by
  have face (a c : K) :
      mle 1 (fun d => if d.1 then c else a) (τ,PUnit.unit) = blend τ a c := by
    change a*((1-τ)*1) + c*(τ*1) = _
    unfold blend
    grind
  unfold allCoeffs query
  rw [mle_block]
  simp only [mle_block,face]
  rfl

/-- Optional extension by a row sumcheck uses the original coefficient MLE. -/
theorem row_replay (m n : Nat) (A M : Source K m n) (W V : Table K m)
    (r : Vec K m) (t : Vec K n) (z b τ s d : K)
    (data : s = joint m W V (cols m n A z) (cols m n A b))
    (mask : d = joint m W V (cols m n M z) (cols m n M b)) :
    replay n (carry m n A M W V r z b τ s d)
      (messages n (project m n A M r τ) (weight n z b (mle m W r) (mle m V r)) t) t =
    mle (1+m+n) (allCoeffs m n A M) (query m n r t τ) *
      (mle m W r * geometric n z t + mle m V r * geometric n b t) := by
  rw [pair_rows _ _ _ _ _ _ _ _ _ _ _ _ data mask, endpoint, project_mle, row_mle]

#print axioms transpose
#print axioms pair_rows
#print axioms project_mle
#print axioms row_replay
end RankTwo.Rows
