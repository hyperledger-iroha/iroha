import Fastpq.Security.Attempt
import Fastpq.Security.Disclosure

/-! Appendix C.4–C.6. A successful branch uses the compiled AIR producer
and the witness-free simulator with the same continuation on disclosed data.
A reply also records the prior and subsequent query experiments. These are
finite proof obligations on an implementation of the oracle experiment. -/

-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn build_unobserved<
-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn commit_ood_composition<
-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn open_quotient_masks(
-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn open_fri_rounds(
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::fn decode(&self)

namespace Fastpq.Security.ZeroKnowledge
open Std Lean.Grind Hybrid OpeningPrivacy FixedView QuerySampler
attribute [local instance] Semiring.natCast
variable {R B K : Type} [CommRing R] [LE R] [LT R] [LawfulOrderLT R]
  [IsLinearOrder R] [OrderedRing R]

omit [LE R] [LT R] [LawfulOrderLT R] [IsLinearOrder R] [OrderedRing R] in
private theorem equal_scores {X Y : Type} (xs : List X) (f g : X → Y) (score : Y → R)
    (equal : ∀ event : Y → Bool, xs.countP (event ∘ f) = xs.countP (event ∘ g)) :
    total (xs.map f) score = total (xs.map g) score := by
  classical
  have pair : (xs.map f).Perm (xs.map g) := by
    apply List.perm_iff_count.mpr
    intro y
    rw [List.count_eq_countP,List.count_eq_countP,List.countP_map,List.countP_map]
    exact equal _
  suffices ∀ a b : List Y, a.Perm b → total a score = total b score from this _ _ pair
  intro a b perm
  induction perm with
  | nil => rfl
  | cons _ _ ih => rw [total,total,ih]
  | swap => simp only [total]; grind
  | trans _ _ ih jh => exact ih.trans jh

variable [Field B] [Field K] [IsCharP B modulus] [IsCharP K modulus]
  [DecidableEq B] [DecidableEq K]

/-- All random labels, the external observer and later computations can be
included in the score. Only their dependence on the revealed answers is
permitted here. This branch has fixed independent tapes. -/
structure Branch (B K R : Type) [Field B] [Field K] [IsCharP B modulus] [IsCharP K modulus]
    [DecidableEq B] [DecidableEq K] [CommRing R] where
  m : Map B K
  sizes : FieldSizes B K
  distinct : sizes.extension.Nodup
  tape : List Nat
  indices : List Nat
  decoded : decode tape = some indices
  z : K
  lambda : K
  generator : K
  root : generator^4 = 7
  third : List Nat
  thirdWidth : third.length = 10
  thirdDecoded : (Tapes.ood (Tapes.fp4 generator)).decode third = some z
  d : FixedAirInputs.PublicData K
  w : FixedAirInputs.Witness m d
  coins : List (Coins B K)
  unique : coins.Nodup
  full : ∀ c, c ∈ coins
  positive : 0 < coins.length
  View : Type
  fri : CompositionPad K → View
  score : Answers K View → R

omit [LE R] [LT R] [LawfulOrderLT R] [IsLinearOrder R] [OrderedRing R] in
theorem Branch.ood (a : Branch B K R) : ¬ ∃ b, a.m.apply b = a.z :=
  Goldilocks.decoded_ood a.m a.sizes a.root a.thirdDecoded

noncomputable def Branch.real (a : Branch B K R) (c : Coins B K) :=
  let rot := a.m.apply ((Geometry.initialRoot : B)^128)
  let src := MaskedCoefficients.source a.m a.w.divided.masked a.z (rot*a.z) a.lambda
    (CompositionView.nonsingular a.m a.z a.ood).1
  src.answers a.m c (a.indices.map fun i => a.m.apply (queryPoint i)) a.z (rot*a.z) a.fri

def Branch.simulated (a : Branch B K R) (c : Coins B K) :=
  let rot := a.m.apply ((Geometry.initialRoot : B)^128)
  simulateOpenings a.m rot a.z (a.d.air a.m) (CompositionView.batched a.z (rot*a.z) a.lambda)
    (a.indices.map fun i => a.m.apply (queryPoint i)) a.fri c

theorem Branch.equal (a : Branch B K R) {u v : R}
    (left : (a.coins.length:R)*u = total (a.coins.map a.real) a.score)
    (right : (a.coins.length:R)*v = total (a.coins.map a.simulated) a.score) :
    u = v := by
  have eq := equal_scores a.coins a.real a.simulated a.score
    (fun event => compiledSimulation a.m (Goldilocks.sigma a.m a.sizes) (fun _ => rfl)
      (Goldilocks.fixed a.m a.sizes) (Goldilocks.period a.m a.sizes a.distinct) a.decoded a.z a.lambda
      a.ood a.d a.w a.coins a.unique a.full a.fri event)
  have hp : 0 < (a.coins.length:R) := by
    have n := OrderedRing.natCast_le_natCast_of_le 1 _ a.positive (R := R)
    rw [Semiring.natCast_one] at n
    exact lt_of_lt_of_le OrderedRing.zero_lt_one n
  have same := left.trans (eq.trans right.symm)
  by_cases l : u < v
  · have := OrderedRing.mul_lt_mul_of_pos_left l hp; grind
  by_cases g : v < u
  · have := OrderedRing.mul_lt_mul_of_pos_left g hp; grind
  grind

/-- An honest attempt, including one undifferentiated failure outcome.
The branch law disintegrates the retained experiment by tapes and labels.
A failed branch permits completely unrelated output probabilities. -/
structure Endpoints (B K : Type) [Field B] [Field K] [IsCharP B modulus] [IsCharP K modulus]
    [DecidableEq B] [DecidableEq K] (e : HybridExample.Embedding R) (a b : R) where
  events : Type
  dist : Law R events
  fail : events → Bool
  l : events → R
  r : events → R
  left : a = dist.avg l
  right : b = dist.avg r
  valid : ∀ i, (0 ≤ l i ∧ l i ≤ 1) ∧ (0 ≤ r i ∧ r i ≤ 1)
  branch : ∀ i, fail i = false → ∃ w : Branch B K R,
    (w.coins.length:R)*l i = total (w.coins.map w.real) w.score ∧
    (w.coins.length:R)*r i = total (w.coins.map w.simulated) w.score
  sampling : Attempt.Projection e dist fail

def Endpoints.couple {e : HybridExample.Embedding R} {a b : R} (c : Endpoints B K e a b) :
    Abort R a b (e.f HybridAbort.failure) where
  Coin := c.events
  d := c.dist
  fail := c.fail
  l := c.l
  r := c.r
  left := c.left
  right := c.right
  valid := c.valid
  failure := le_of_eq c.sampling.failure
  onSuccess := by
    intro i h
    obtain ⟨w,l,r⟩ := c.branch i h
    exact w.equal l r

/-- An aborted request has no omitted leaf. On a successful request use
the producer's entire population of mask triples and one selected address. -/
inductive AddressCase (B K : Type) [Field B] [Field K] [IsCharP B modulus] [IsCharP K modulus]
    [DecidableEq B] [DecidableEq K] (score : K → R) where
  | empty (zero : ∀ t, score t = 0)
  | disclosed (a : Retention.Disclosure B K) (selection : Retention.Selection a score)

noncomputable def AddressCase.witness (e : HybridExample.Embedding R) {score : K → R}
    (s : FieldSizes B K) (nd : s.extension.Nodup) (evidence : AddressCase B K score) :
    HybridEnvelope.Witness e s score := by
  cases evidence with
  | disclosed _ selection => exact selection.witness s nd
  | empty zero =>
    refine ⟨Unit,[],Nat.zero_le _,[()],by decide,fun _ _ _ => false,
      fun _ _ _ => false,?_,by simp,by simp⟩
    intro t
    have h := e.le (show (0:Rat) ≤ 1/2^256 by decide +kernel)
    have eq : e.f 0 = 0 := by simpa only [Semiring.natCast_zero] using e.natural 0
    rw [eq] at h
    exact .inl ((zero t).symm ▸ h)

/-- Conditional distribution of a query after disclosing the public
answers but before revealing the batching scalar. -/
structure Later (B K : Type) [Field B] [Field K] [IsCharP B modulus] [IsCharP K modulus]
    [DecidableEq B] [DecidableEq K] (e : HybridExample.Embedding R) (c : Comparison R) where
  sizes : FieldSizes B K
  Y : Type
  outer : Law R Y
  score : Y → K → R
  split : c.branches.avg c.envelope =
    outer.avg (fun y => (HybridEnvelope.scalars e sizes).avg (score y))
  distinct : sizes.extension.Nodup
  selection : ∀ y, AddressCase B K (score y)

/-- The two sequences of oracle comparisons used in one adaptive switch.
Both describe the physical query coordinates and their measured endpoints.
The bounds on the adjacent games are outputs. -/
structure Switch (B K : Type) [Field B] [Field K] [IsCharP B modulus] [IsCharP K modulus]
    [DecidableEq B] [DecidableEq K] (e : HybridExample.Embedding R) (t : Nat) (a b : R) where
  early : Nat → R
  late : Nat → R
  starts : early 0 = a
  middle : early batchCount = late 0
  batch : ∀ i, i < batchCount → Comparison R
  query : ∀ i, i < t → Comparison R
  before : ∀ i h, (batch i h).connects (early i) (early (i+1))
  after : ∀ i h, (query i h).connects (late i) (late (i+1))
  reached : ∀ i h y j, ∃ s, s ≤ t ∧ Reachable _ s (((batch i h).edit y).cells j)
  single : ∀ i h y j, (((query i h).edit y).cells j).length ≤ 1
  sources : ∀ i h y x, Sources.Mixture B K
    (((batch i h).edit y).d.avg fun u => mark R (((batch i h).edit y).hit u x))
  retained : ∀ i h, Later B K e (query i h)
  success : Endpoints B K e (late t) b

variable {e : HybridExample.Embedding R} {t : Nat} {a b : R}

def Switch.reply (s : Switch B K e t a b) :
    Reply R t (e.f HybridExample.rho) (e.f HybridExample.eta) (e.f HybridAbort.failure) a b where
  batchGame := s.early
  queryGame := s.late
  starts := s.starts
  middle := s.middle
  batch i h := Sources.certify e (s.batch i h) (s.sources i h)
  query := s.query
  batchLink := s.before
  queryLink := s.after
  prior := s.reached
  preAddress := fun _ _ _ => le_refl _
  single := s.single
  postAddress := fun i h =>
    let q := s.retained i h
    HybridEnvelope.postAddress e q.sizes _ q.outer q.score q.split
      (fun y => AddressCase.witness e q.sizes q.distinct (q.selection y))
  dropped := s.success.couple

theorem sequential {m : Nat} (game : Nat → R)
    (valid : ∀ i, i ≤ m → 0 ≤ game i ∧ game i ≤ 1)
    (switch : ∀ i, i < m → Switch B K e t (game i) (game (i+1)))
    {u v : R} (hu : 0 ≤ u) (hu' : (t:R)*e.f HybridExample.rho ≤ u^2)
    (hv : 0 ≤ v) (hv' : e.f HybridExample.eta ≤ v^2) :
    let budget := (m:R)*(272*u + 2*(t:R)*v + e.f HybridAbort.failure)
    (-1 ≤ game 0 - game m ∧ game 0 - game m ≤ 1) ∧
    (-budget ≤ game 0 - game m ∧ game 0 - game m ≤ budget) :=
  adaptive game valid (fun i hi => (switch i hi).reply) hu hu' hv hv'

theorem one_request (s : Switch B K e (2^40) a b) :
    -e.f (1/2^72) < a-b ∧ a-b < e.f (1/2^72) :=
  HybridExample.scalar e s.reply

end Fastpq.Security.ZeroKnowledge
