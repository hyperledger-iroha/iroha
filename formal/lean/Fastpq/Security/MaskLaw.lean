import Fastpq.Security.ProverCoins
import Fastpq.Security.Hybrid

/-! Appendix C.4. Equality of the two compiled algebraic experiments on
raw private entropy. Each event can include an arbitrary common response
to rejection. The reduction uses the sampler's actual preimage counts. -/

-- Rust: crates/fastpq_prover/src/backend/deep_masked_replay.rs::fn sample(plan:
-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn build_unobserved<
-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn commit_ood_composition<
-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn open_quotient_masks(
-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn open_fri_rounds(
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::fn decode(&self)

namespace Fastpq.Security.MaskLaw
open Lean.Grind OpeningPrivacy QuerySampler FixedView Sampling ProverCoins HybridAbort
attribute [local instance] Semiring.natCast
noncomputable section

variable {X Y B K V R : Type}

/-- An event on optional answers splits into the same failure contribution
for either answer function and a count on successful mask triples. -/
private theorem separate (xs : List X) (f : X → Option Y) (out : Y → V)
    (event : Option V → Bool) :
    xs.countP (fun x => event ((f x).map out)) =
      xs.countP (fun x => (f x).isNone && event none) +
        (xs.filterMap f).countP (fun y => event (some (out y))) := by
  rw [List.countP_filterMap]
  induction xs with
  | nil => rfl
  | cons x xs ih =>
    rw [List.countP_cons,List.countP_cons,List.countP_cons,ih]
    cases f x <;> simp only [Option.isNone_none,Option.isNone_some,Option.map_none,
      Option.map_some,Option.getD_some,Option.getD_none,Bool.true_and,Bool.false_and,
      Bool.false_eq_true,if_false,Nat.zero_add,Nat.add_assoc,Nat.add_comm,Nat.add_left_comm] <;> rfl

/-- Equal counts determine all finite observer scores, including arbitrary
real-coordinate computations represented over an ordered ring. -/
theorem scores [CommRing R] (xs : List X) (f g : X → Y) (score : Y → R)
    (eq : ∀ event : Y → Bool, xs.countP (fun x => event (f x)) =
      xs.countP (fun x => event (g x))) :
    Hybrid.total (xs.map f) score = Hybrid.total (xs.map g) score := by
  classical
  have pair : (xs.map f).Perm (xs.map g) := by
    apply List.perm_iff_count.mpr
    intro y
    rw [List.count_eq_countP,List.count_eq_countP,List.countP_map,List.countP_map]
    exact eq (fun t => t == y)
  suffices ∀ a b : List Y, a.Perm b → Hybrid.total a score = Hybrid.total b score from
    this _ _ pair
  intro a b perm
  induction perm with
  | nil => rfl
  | cons _ _ ih => rw [Hybrid.total,Hybrid.total,ih]
  | swap => simp only [Hybrid.total]; grind only
  | trans _ _ ih jh => exact ih.trans jh

variable [Field B] [Field K] [IsCharP B modulus] [IsCharP K modulus]
  [DecidableEq B] [DecidableEq K]

/-- The checked trace and the quotient derived from it are used only here. -/
def real (m : Map B K) (d : FixedAirInputs.PublicData K) (w : FixedAirInputs.Witness m d)
    (indices : List Nat) (z lambda : K) (outside : ¬ ∃ b, m.apply b = z)
    (fri : CompositionPad K → V) (c : Coins B K) : Answers K V :=
  let rot := m.apply ((Geometry.initialRoot : B)^128)
  let src := MaskedCoefficients.source m w.divided.masked z (rot*z) lambda
    (CompositionView.nonsingular m z outside).1
  src.answers m c (indices.map fun i => m.apply (queryPoint i)) z (rot*z) fri

/-- Public simulator, using an independent draw of the same raw stream. -/
def simulated (m : Map B K) (d : FixedAirInputs.PublicData K)
    (indices : List Nat) (z lambda : K)
    (fri : CompositionPad K → V) (c : Coins B K) : Answers K V :=
  let rot := m.apply ((Geometry.initialRoot : B)^128)
  simulateOpenings m rot z (d.air m) (CompositionView.batched z (rot*z) lambda)
    (indices.map fun i => m.apply (queryPoint i)) fri c

/-- Compiled witness against the public simulator for the entire raw
private stream, with any unused suffix. No list of coins, conditional
probability law or equations for the endpoints are inputs. -/
theorem counts (m : Map B K) (s : FieldSizes B K) (nd : s.extension.Nodup)
    {g : K} (root : g^4 = 7) {tape indices : List Nat}
    (decoded : decode tape = some indices) {third : List Nat} {z : K}
    (ood : (Tapes.ood (Tapes.fp4 g)).decode third = some z) (lambda : K)
    (d : FixedAirInputs.PublicData K) (w : FixedAirInputs.Witness m d)
    (fri : CompositionPad K → V) (n : Nat) (event : Option (Answers K V) → Bool) :
    let outside := Goldilocks.decoded_ood m s root ood
    let raw := rawTapes (5*maskCount+n)
    raw.countP (fun x => event ((draw g x).map (real m d w indices z lambda outside fri))) =
      raw.countP (fun x => event ((draw g x).map (simulated m d indices z lambda fri))) := by
  intro outside raw
  rw [separate,separate]
  unfold raw
  rw [pushforward,pushforward]
  have eq := compiledSimulation m (Goldilocks.sigma m s) (fun _ => rfl)
    (Goldilocks.fixed m s) (Goldilocks.period m s nd) decoded z lambda outside d w
    (population g) (unique root) (full s root) fri (fun ans => event (some ans))
  exact congrArg (fun k => (rawTapes (5*maskCount+n)).countP
    (fun x => (draw (B := B) g x).isNone && event none) + multiplicity n * k) eq

end
end Fastpq.Security.MaskLaw
