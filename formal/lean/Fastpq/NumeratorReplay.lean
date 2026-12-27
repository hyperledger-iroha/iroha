import Fastpq.NumeratorDomain
import Fastpq.CompositionPolynomial
import Fastpq.OpeningView

/-! The masked replay twists a whole trace column by a stripe's offset and
only masks its low coefficients. Its forward Fourier evaluations are the row
polynomial at the corresponding points of that stripe. -/

-- Rust: crates/fastpq_prover/src/backend/deep_masked_replay.rs::fn replay_selected(
-- Rust: crates/fastpq_prover/src/backend/deep_masked_replay.rs::fn transform_twisted_column(
-- Rust: crates/fastpq_prover/src/cyclotomic.rs::fn fft(values:

namespace Fastpq.NumeratorReplay
open Lean.Grind Fastpq.OpeningPrivacy Fastpq.OpeningView
open Fastpq.QuerySampler (modulus)
open Fastpq.NumeratorDomain (point powPow)
open Sumeragi.Availability.Interpolation (evaluate)
attribute [local instance] Semiring.natCast
variable {B : Type u} [Field B]

def twist (offset : B) (power : B) : List B → List B
  | [] => []
  | a :: cs => (a*power) :: twist offset (power*offset) cs

theorem evalTwist (cs : List B) (offset power y : B) :
    evaluate (twist offset power cs) y = power * evaluate cs (offset*y) := by
  induction cs generalizing power with
  | nil => simp [twist, evaluate, Semiring.mul_zero]
  | cons a cs ih =>
    simp only [twist, evaluate, ih]
    grind only

theorem length_twist (cs : List B) (offset power : B) :
    (twist offset power cs).length = cs.length := by
  induction cs generalizing power with
  | nil => rfl
  | cons a cs ih => simp only [twist, List.length_cons, ih]

private theorem evalScale (cs : List B) (s x : B) :
    evaluate (cs.map (s*·)) x = s * evaluate cs x := by
  induction cs with
  | nil => simp [evaluate, Semiring.mul_zero]
  | cons a cs ih => simp only [List.map_cons, evaluate, ih]; grind only

/-- The trace-domain forward DFT reads the offset-twisted coefficients after
adding a constant multiple of each of the first 162 randomizers. -/
def stripeRow (trace : Columns B) (r : Pads B) (s j : Nat) (c : Fin 301) : B :=
  let offset := (point s : B)
  let masked := CompositionPolynomial.add (trace c) ((List.ofFn (r c)).map ((offset^65536-1)*·))
  evaluate (twist offset 1 masked) (((Geometry.initialRoot : B)^128)^j)

theorem stripeRow_at [IsCharP B modulus] (trace : Columns B) (r : Pads B) (s j : Nat) :
    stripeRow trace r s j = row identityMap trace r (point (s+4*j)) := by
  let g := (Geometry.initialRoot : B)^32
  let rot := (Geometry.initialRoot : B)^128
  have four : g^4 = rot := powPow _ 32 4
  have pos : point (s+4*j) = (point s : B)*rot^j := by
    change _*g^(s+4*j) = (_*g^s)*rot^j
    rw [Semiring.pow_add, ← powPow, four, Semiring.mul_assoc]
  have period : rot^65536 = 1 := by
    rw [show rot = (Geometry.initialRoot : B)^128 from rfl, powPow]
    exact Geometry.initial_domain.1
  have unity : (rot^j)^65536 = 1 := by
    rw [powPow, Nat.mul_comm, ← powPow, period, Semiring.one_pow]
  funext c
  simp only [stripeRow, row, traceView, padEval, identityMap, List.map_id, evalTwist,
    Semiring.one_mul, CompositionPolynomial.eval_add, evalScale, pos]
  change _ = _ + (((point s : B)*rot^j)^65536 - 1)*_
  rw [CommSemiring.mul_pow, unity, Semiring.mul_one]

end Fastpq.NumeratorReplay
