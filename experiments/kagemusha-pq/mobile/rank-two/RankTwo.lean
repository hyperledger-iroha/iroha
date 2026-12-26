import Cube

/-!
Two products share one sumcheck on the column cube. Every transition
sends one constant and one quadratic term. Both products fold at the
same coordinate. The initial mask coefficient is arbitrary.
-/
namespace RankTwo
open Lean.Grind Setup
variable {K : Type u} [Field K]

def blend (τ a b : K) := a + τ*(b-a)

def mix {n : Nat} (τ : K) (y m : Table K n) : Table K n :=
  fun i => blend τ (y i) (m i)

/-- Scalar equation for both evaluation points. -/
def joint (n : Nat) (W V Y Z : Table K n) :=
  dot n W Y + dot n V Z

theorem update_add (s t c d a b r : K) :
    update (s+t) (c+d) (a+b) r = update s c a r + update t d b r := by
  unfold update
  grind

/-- A pair of summed coefficients drives both quadratic checks. -/
theorem step (n : Nat) (W V Y Z : Table K (n+1)) (r : K) :
    update (joint (n+1) W V Y Z)
      (first n W Y + first n V Z) (second n W Y + second n V Z) r =
    joint n (fold n r W) (fold n r V) (fold n r Y) (fold n r Z) := by
  unfold joint
  rw [update_add, honest, honest]

def tape : (n : Nat) → Table K n → Table K n → Table K n → Table K n →
    Vec K n → Vec (K × K) n
  | 0, _, _, _, _, _ => PUnit.unit
  | n+1, W, V, Y, Z, (r,rs) =>
    ((first n W Y + first n V Z, second n W Y + second n V Z),
      tape n (fold n r W) (fold n r V) (fold n r Y) (fold n r Z) rs)

theorem replay_joint (n : Nat) (W V Y Z : Table K n) (rs : Vec K n) :
    replay n (joint n W V Y Z) (tape n W V Y Z rs) rs =
    mle n W rs * mle n Y rs + mle n V rs * mle n Z rs := by
  induction n with
  | zero => simp only [replay, joint, mle, dot, total, chi]; grind
  | succ n ih =>
    obtain ⟨r,rs⟩ := rs
    rw [tape, replay, step, ih, fold_mle, fold_mle, fold_mle, fold_mle]

theorem dot_mix (n : Nat) (W Y M : Table K n) (τ : K) :
    dot n W (mix τ Y M) = blend τ (dot n W Y) (dot n W M) := by
  unfold dot mix blend
  rw [← total_sub, ← total_scale, ← total_add]
  congr 1
  funext i
  grind

theorem mask_step (n : Nat) (W V Y Z M N : Table K n) (τ : K) :
    blend τ (joint n W V Y Z) (joint n W V M N) =
    joint n W V (mix τ Y M) (mix τ Z N) := by
  unfold joint
  rw [dot_mix,dot_mix]
  unfold blend
  grind

/-- With the scalar mask message d, the honest tape yields one
    weighted sum of evaluations at a common column point. -/
theorem masked (n : Nat) (W V Y Z M N : Table K n) (rs : Vec K n) (τ s d : K)
    (data : s = joint n W V Y Z) (mask : d = joint n W V M N) :
    replay n (blend τ s d) (tape n W V (mix τ Y M) (mix τ Z N) rs) rs =
    mle n W rs * mle n (mix τ Y M) rs + mle n V rs * mle n (mix τ Z N) rs := by
  rw [data,mask,mask_step,replay_joint]

/-- Fold order matches the native left-plus-difference form. -/
theorem fold_as_blend (n : Nat) (Y : Table K (n+1)) (r : K) (i : Bits n) :
    fold n r Y i = blend r (Y (false,i)) (Y (true,i)) := by
  unfold fold blend
  grind

/-- Cubic residue coefficient implied by the final weighted claim. -/
def recover (u v a b e high : K) := (e - (u*a+v*b)*high)/(u+v)

theorem reconstruct_iff (u v a b e low high : K) (nz : u+v ≠ 0) :
    recover u v a b e high = low ↔
      u*(low+a*high)+v*(low+b*high) = e := by
  have inv : (u+v)*(u+v)⁻¹ = 1 := by grind
  unfold recover
  constructor <;> intro h <;> grind

#print axioms update_add
#print axioms step
#print axioms replay_joint
#print axioms dot_mix
#print axioms mask_step
#print axioms masked
#print axioms fold_as_blend
#print axioms reconstruct_iff
end RankTwo
