import Fastpq.Security.ObserverProgram

/-! Appendix C.5. Compile a finite observer and its wiring into one
recorded circuit per history. Every test of the final record shares
the same compiled program. Conditional tape layouts remain explicit. -/

-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn build_unobserved<
-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn open_quotient_masks(
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn prepare_parent(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(

namespace Fastpq.Security.Observer
open Std Lean.Grind Hybrid RawOperations RawExecution AdaptiveReplies QuerySampler RawExperiment
attribute [local instance] Semiring.natCast
noncomputable section
variable {R H B K J W I : Type} [CommRing R] [LE R] [Field B] [Field K]
  [IsCharP B modulus] [IsCharP K modulus] [DecidableEq B] [DecidableEq K] {q : Nat}

structure Batches (B K R H : Type) [CommRing R] [LE R] [Field B] [Field K] (q : Nat) where
  History : Type
  prior : Law R History
  site : History → BatchSite B K q
  label : ∀ y, Reg (site y).Work (site y).Addr (site y).Value (site y).blank q → Option H

def Batches.plan (b : Batches B K R H q) (m : OpeningPrivacy.Map B K) : BatchPlan R m q :=
  ⟨b.History,b.prior,fun y => (b.site y).compile m⟩

structure Queries (B K R H : Type) [CommRing R] [LE R] [Field B] [Field K]
    [IsCharP B modulus] [IsCharP K modulus] [DecidableEq B] [DecidableEq K] where
  History : Type
  prior : Law R History
  hidden : History → Hidden B K
  site : ∀ y, K → Query (hidden y)
  label : ∀ y t, Wire (site y t).width (site y t).bits → Option H

def Queries.plan (r : Queries B K R H) : ReadPlan R B K :=
  ⟨r.History,r.prior,r.hidden,fun y t => (r.site y t).compile⟩

variable (p : Public B K R H)

structure Source (p : Public B K R H) (J W : Type) (q : Nat) where
  witness : ∀ j, FixedAirInputs.Witness p.m (p.statement j)
  extra : Law R J
  machine : Machine p J W
  batches : Fin batchCount → Batches B K R H q
  queries : Fin q → Queries B K R H

variable {p} (g : Source p J W q)

def Source.producer : Producer p q :=
  ⟨J,State W K,g.extra,machineRun p g.witness g.machine⟩

variable [LT R] [LawfulOrderLT R] [IsLinearOrder R] [OrderedRing R]
  (e : HybridExample.Embedding R)

def Source.samples := population e (successEvent p (fun _ => false)) g.extra

def Source.early (i : Fin batchCount) :=
  (((g.batches i).plan p.m).batch i).comparison e p.sizes p.distinct

def Source.late (i : Fin q) := ((g.queries i).plan.read i).reads.comparison e p.sizes

/-- Validate the finite control program. The hypotheses are entirely
on samples, symbols and addresses. Matrix actions and report transport
do not appear in this interface. -/
structure Verified (e : HybridExample.Embedding R) (g : Source p J W q) where
  early : ∀ i, Layout (g.samples e) (g.early e i)
  late : ∀ i, Layout (g.samples e) (g.late e i)
  batchMap : ∀ i y, Sample p.Index J → Wiring W H
    (RawSwap.before ((g.batches i).site y).coords) ((g.batches i).site y).coords
  readMap : ∀ i y t, Sample p.Index J → Wiring W H
    (wires ((g.queries i).site y t).width ((g.queries i).site y t).bits)
    (wires ((g.queries i).site y t).width ((g.queries i).site y t).bits)
  batchCheck : ∀ i y j, ∀ k ∈ ((early i).rest y j).atoms,
    let u := (early i).pack y j k
    let site := (g.batches i).site y
    Check p g.witness g.machine g.machine.swap u site.code (site.device p.m)
      (batchMap i y u) ((g.batches i).label y) 0 i q j
  readCheck : ∀ i y j, ∀ k ∈ ((late i).rest y j).atoms,
    let u := (late i).pack y j k
    let site := (g.queries i).site y.1 y.2
    Check p g.witness g.machine g.machine.read u site.code (Device.read site.lookup y.2)
      (readMap i y.1 y.2 u) ((g.queries i).label y.1 y.2) batchCount i 0 j

variable {g e}

set_option maxRecDepth 7000 in
def Verified.recorded (ok : Verified e g) :
    RecordedCircuit e p g.witness g.extra (machineRun p g.witness g.machine) q where
  batches i := (g.batches i).plan p.m
  reads i := (g.queries i).plan
  swaps i := {
    layout := ok.early i
    basis := fun y u => (ok.batchMap i y u).basis p u
      ((g.batches i).site y).code (((g.batches i).site y).device p.m)
    label := (g.batches i).label
    path := fun y j k hk => (ok.batchCheck i y j k hk).path
    projection := fun y j k hk => (ok.batchCheck i y j k hk).projector }
  queries i := {
    layout := ok.late i
    basis := fun y u => (ok.readMap i y.1 y.2 u).basis p u
      ((g.queries i).site y.1 y.2).code (Device.read ((g.queries i).site y.1 y.2).lookup y.2)
    label := fun y => (g.queries i).label y.1 y.2
    path := fun y j k hk => (ok.readCheck i y j k hk).path
    projection := fun y j k hk => (ok.readCheck i y j k hk).projector }
  storage := storage p g.witness g.machine q

theorem tests {plans : H → Public B K R H} {sources : ∀ h, Source (plans h) J W q}
    (ok : ∀ h, Verified e (sources h)) :
    RecordedTests e plans (fun h => (sources h).producer) :=
  fun h => ⟨(sources h).witness,⟨(ok h).recorded⟩⟩

open RequestIteration

theorem sequential (e : HybridExample.Embedding R) (schedule : List I)
    (plans : I → H → Public B K R H) (sources : ∀ i h, Source (plans i h) J W (2^40))
    (ok : ∀ i ∈ schedule, ∀ h, Verified e (sources i h))
    (score : Score R H) (h : H) :
    let diff := (iterate (schedule.map (fun i => AdaptiveReplies.actual e (plans i)
      (fun x => (sources i x).producer))) score).f h -
        (iterate (schedule.map (fun i => AdaptiveReplies.simulated e (plans i))) score).f h
    let cost := (schedule.length:R)*e.f (1/2^72)
    (-1 ≤ diff ∧ diff ≤ 1) ∧ (-cost ≤ diff ∧ diff ≤ cost) :=
  layout_sequential e schedule plans (fun i x => (sources i x).producer)
    (fun i hi => RecordedTests.layoutTests e (tests (ok i hi))) score h

end
end Fastpq.Security.Observer
