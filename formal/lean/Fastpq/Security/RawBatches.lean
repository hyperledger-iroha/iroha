import Fastpq.Security.RawTargets
import Fastpq.Security.RawSwap

/-! Pre-disclosure batch comparisons. Each branch fixes the addresses it
could name before seeing an independent uniformly sampled coordinate.
The controlled swap, its support, the event mass and the bound on that
mass are all constructed from the same branch. -/

-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn prepare_parent(
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn commit_digest(
-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn commit_fri_layers<

namespace Fastpq.Security.RawTargets
open Std Lean.Grind OpeningPrivacy Hybrid RawExperiment
attribute [local instance] Semiring.natCast
noncomputable section
variable {B K R : Type} [Field B] [Field K] [CommRing R]
  [LE R] [LT R] [LawfulOrderLT R] [IsLinearOrder R] [OrderedRing R]
  {m : Map B K} {t : Nat}

structure Branch (R : Type) [CommRing R] (m : Map B K) (t : Nat) where
  Coin : Type
  Addr : Type
  xs : List Coin
  pos : 0 < xs.length
  nd : xs.Nodup
  target : Addr → Target B K Coin xs
  extra : Addr → Coin → Bool
  gate : RawSwap.Gate R Coin Addr t
    (fun c a => hit m (target a) (extra a) c)

structure Batch (R : Type) [CommRing R] [LE R] (m : Map B K) (t : Nat) where
  History : Type
  prior : Law R History
  branch : History → Branch R m t

variable (e : HybridExample.Embedding R) (s : FieldSizes B K) (nd : s.extension.Nodup)

def Branch.edit (b : Branch R m t) := b.gate.edit (uniform e b.xs b.pos)

def Branch.source (b : Branch R m t) (a : (b.edit e).Addr) :
    Sources.Mixture B K ((b.edit e).d.avg fun c => mark R ((b.edit e).hit c a)) :=
  Sources.Mixture.single (Classical.choice
    (measured e m s nd b.pos b.nd (b.target a) (b.extra a)))

def Batch.comparison (b : Batch R m t) : Comparison R where
  Branch := b.History
  branches := b.prior
  edit y := (b.branch y).edit e
  envelope _ := e.f HybridExample.rho
  rare y := by
    refine ⟨?_,fun a => Sources.preAddress e ((b.branch y).source e s nd a)⟩
    have h := e.le (show 0 ≤ HybridExample.rho by decide +kernel)
    have zero : e.f 0 = 0 := by simpa only [Semiring.natCast_zero] using e.natural 0
    rwa [zero] at h

theorem Batch.prior_support (b : Batch R m t) (y : b.History)
    (i : ((b.comparison e s nd).edit y).Idx) :
    ∃ j, j ≤ t ∧ Reachable _ j (((b.comparison e s nd).edit y).cells i) :=
  (b.branch y).gate.sparse (uniform e _ (b.branch y).pos) i

end
end Fastpq.Security.RawTargets
