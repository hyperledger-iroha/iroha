import Fastpq.Security.RawReply
import Fastpq.Security.MaskLawEndpoint

/-! Appendix C.5. Use raw entropy for the two endpoints, and construct the
intermediate read comparisons from conditional populations and a pair of
permutations on the query register. The continuation may differ on abort.
The links below identify adjacent physical experiments. No endpoint law,
selection of a maximum or numerical bound on their distance is assumed. -/

-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn prepare_parent(
-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn build_unobserved<
-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn open_quotient_masks(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(

namespace Fastpq.Security.RawExperiment
open Std Lean.Grind Hybrid QuerySampler
attribute [local instance] Semiring.natCast
noncomputable section
variable {R I B K : Type} [CommRing R] [LE R] [LT R] [LawfulOrderLT R]
  [IsLinearOrder R] [OrderedRing R]
  [Field B] [Field K] [IsCharP B modulus] [IsCharP K modulus] [DecidableEq B] [DecidableEq K]

/-- An independent history for each comparison. A later read has one
address, even on a superposition of distinct addresses. -/
structure ReadStep (R B K : Type) [CommRing R] [LE R] [Field B] [Field K]
    [IsCharP B modulus] [IsCharP K modulus] [DecidableEq B] [DecidableEq K] where
  History : Type
  reads : Reads R History B K

variable (e : HybridExample.Embedding R)

structure Switch (B K : Type) [Field B] [Field K] [IsCharP B modulus] [IsCharP K modulus]
    [DecidableEq B] [DecidableEq K] (t : Nat) (a b : R) where
  History : Type
  p : MaskLawEndpoint.Request B K R History
  w : MaskLawEndpoint.Witness p
  early : Nat → R
  late : Nat → R
  starts : early 0 = a
  middle : early batchCount = late 0
  batch : ∀ i, i < batchCount → Comparison R
  read : ∀ i, i < t → ReadStep R B K
  before : ∀ i h, (batch i h).connects (early i) (early (i+1))
  after : ∀ i h, ((read i h).reads.comparison e p.sizes).connects (late i) (late (i+1))
  reached : ∀ i h y j, ∃ s, s ≤ t ∧ Reachable _ s (((batch i h).edit y).cells j)
  sources : ∀ i h y x, Sources.Mixture B K
    (((batch i h).edit y).d.avg fun u => mark R (((batch i h).edit y).hit u x))
  finish : late t = MaskLawEndpoint.real e p w
  target : b = MaskLawEndpoint.simulated e p

variable {e} {t : Nat} {a b : R}

def Switch.reply (s : Switch e B K t a b) :
    Reply R t (e.f HybridExample.rho) (e.f HybridExample.eta) (e.f HybridAbort.failure) a b where
  batchGame := s.early
  queryGame := s.late
  starts := s.starts
  middle := s.middle
  batch i h := Sources.certify e (s.batch i h) (s.sources i h)
  query i h := (s.read i h).reads.comparison e s.p.sizes
  batchLink := s.before
  queryLink := s.after
  prior := s.reached
  preAddress := fun _ _ _ => le_refl _
  single := fun _ _ _ _ => Nat.le_refl 1
  postAddress := fun i h => (s.read i h).reads.bound e s.p.sizes s.p.distinct
  dropped := by
    have transport {x y u v : R} (hx : x = u) (hy : y = v)
        (c : Abort R u v (e.f HybridAbort.failure)) : Abort R x y (e.f HybridAbort.failure) := by
      subst x y
      exact c
    exact transport s.finish s.target (MaskLawEndpoint.couple e s.p s.w)

theorem one_request (s : Switch e B K (2^40) a b) :
    -e.f (1/2^72) < a-b ∧ a-b < e.f (1/2^72) :=
  HybridExample.scalar e s.reply

theorem sequential {m : Nat} (game : Nat → R)
    (valid : ∀ i, i ≤ m → 0 ≤ game i ∧ game i ≤ 1)
    (switch : ∀ i, i < m → Switch e B K t (game i) (game (i+1)))
    {u v : R} (hu : 0 ≤ u) (hu' : (t:R)*e.f HybridExample.rho ≤ u^2)
    (hv : 0 ≤ v) (hv' : e.f HybridExample.eta ≤ v^2) :
    let budget := (m:R)*(272*u + 2*(t:R)*v + e.f HybridAbort.failure)
    (-1 ≤ game 0 - game m ∧ game 0 - game m ≤ 1) ∧
    (-budget ≤ game 0 - game m ∧ game 0 - game m ≤ budget) :=
  adaptive game valid (fun i hi => (switch i hi).reply) hu hu' hv hv'

end
end Fastpq.Security.RawExperiment
