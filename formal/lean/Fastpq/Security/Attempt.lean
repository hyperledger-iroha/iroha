import Fastpq.Security.SimulatorLaw
import Fastpq.Security.HybridExample

/-! Appendix C.5–C.6. Passing from independent raw draws to observations.
The retained event can forget the private pads and include earlier history.
Only the classification of a failure must be preserved by this projection. -/

-- Rust: crates/fastpq_isi/src/compact_challenge.rs::fn decode(&self)
-- Rust: crates/fastpq_prover/src/backend/deep_masked_replay.rs::fn sample_base(
-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn build_unobserved<

namespace Fastpq.Security.Attempt
open Std Lean.Grind Hybrid SimulatorLaw
variable {R E : Type} [CommRing R] [LE R] [LT R]

private theorem size (xs : List DrawBlock) : 0 < (space xs).length := by
  induction xs with
  | nil => exact Nat.zero_lt_succ 0
  | cons x xs ih =>
    have h : (space (x::xs)).length = (Sampling.rawTapes x.width).length * (space xs).length := by
      rw [space,List.length_flatMap]
      simp only [List.length_map]
      exact tally_const _ _
    rw [h,Sampling.size]
    exact Nat.mul_pos (Nat.pow_pos (by decide)) ih

private theorem complement {X : Type} (xs : List X) (p : X → Bool) :
    xs.countP (fun i => !(p i)) + xs.countP p = xs.length := by
  induction xs with
  | nil => rfl
  | cons i xs ih =>
    rw [List.countP_cons,List.countP_cons,List.length_cons]
    cases p i <;> simp only [Bool.not_true,Bool.not_false,if_true,if_false,
      Bool.false_eq_true] <;> omega

def frequency (xs : List DrawBlock) (event : List (List Nat) → Bool) : Rat :=
  ((space xs).countP event : Rat) / ((space xs).length:Rat)

private theorem rejection (xs : List DrawBlock) :
    frequency xs (fun raw => !(check xs raw)) = 1 - fullSuccess xs := by
  have eq := congrArg (fun n : Nat => (n:Rat)) (complement (space xs) (check xs))
  change (((space xs).countP (fun raw => !(check xs raw)) + (space xs).countP (check xs) : Nat) : Rat)
    = ((space xs).length : Rat) at eq
  rw [Rat.natCast_add] at eq
  have nz := Rat.ne_of_gt (Rat.natCast_pos.mpr (size xs))
  have cancel := Rat.mul_inv_cancel _ nz
  unfold frequency fullSuccess
  rw [Rat.div_def, Rat.div_def]
  grind only

/-- The law on events is the pushforward of the independent raw draws,
possibly mixed over classical histories and extra independent labels. The
event determines whether the original decoder would have aborted. -/
structure Projection (e : HybridExample.Embedding R) (dist : Law R E) (fail : E → Bool) where
  History : Type
  prior : Law R History
  observe : History → List (List Nat) → E
  marginal : ∀ f : E → Bool, dist.avg (fun i => mark R (f i)) =
    prior.avg (fun h => e.f (frequency (streamSchedule HybridAbort.maskCount 6) (f ∘ observe h)))
  decode : ∀ h, ∀ raw ∈ space (streamSchedule HybridAbort.maskCount 6),
    fail (observe h raw) = !(check (streamSchedule HybridAbort.maskCount 6) raw)

theorem Projection.failure {e : HybridExample.Embedding R} {dist : Law R E} {fail : E → Bool}
    (p : Projection e dist fail) :
    dist.avg (fun i => mark R (fail i)) = e.f HybridAbort.failure := by
  have eq (h : p.History) :
      frequency (streamSchedule HybridAbort.maskCount 6) (fail ∘ p.observe h) = HybridAbort.failure := by
    rw [← stream_failure,← rejection]
    unfold frequency
    apply congrArg (fun n : Nat => (n : Rat) / ((space (streamSchedule HybridAbort.maskCount 6)).length:Rat))
    apply List.countP_congr
    intro raw mem
    rw [Function.comp_apply,p.decode h raw mem]
  rw [p.marginal fail]
  simp only [eq,Law.const]

end Fastpq.Security.Attempt
