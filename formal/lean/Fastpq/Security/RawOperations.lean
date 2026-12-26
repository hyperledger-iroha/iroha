import Fastpq.Security.RawTransport
import Fastpq.Security.SuccessTests
import Fastpq.Security.EntropyProgram

/-! Appendix C.5. Assemble the circuit from a local description of every
swap and XOR read. The sample layout and the individual gate equations
refer to the same global execution. A protected report is loaded from the
raw honest producer and carried through the switched program. -/

-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn build_unobserved<
-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn open_quotient_masks(
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn prepare_parent(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(

namespace Fastpq.Security.RawOperations
open Std Lean.Grind Hybrid RawExperiment RawExecution RawTargets RawSequence
open MaskLawEndpoint QuerySampler OpeningView
attribute [local instance] Semiring.natCast
noncomputable section
variable {R I J S B K : Type} [CommRing R] [Field B] [Field K]
  [IsCharP B modulus] [IsCharP K modulus] [DecidableEq B] [DecidableEq K]
  {m : OpeningPrivacy.Map B K} {h : Hidden B K} {q : Nat}

def Read.frame (r : Read R h) (t : K) : Frame R (Nat × Pads B) r.ys where
  Before := Wire r.width r.bits
  After := Wire r.width r.bits
  input := wires r.width r.bits
  output := wires r.width r.bits
  front := r.front
  action b c v := v ∘ xorRead (r.lookup.answer t b c)
  back := r.back

def Swap.blank (s : Swap R m q) (v : s.Work × (s.Addr → s.Value) → R)
    (x : RawSwap.Register s.Work s.Addr s.Value s.zero q) :=
  withFresh s.zero (fun w f => v (w,f)) x.work x.live x.spare

def Swap.frame (s : Swap R m q) : Frame R s.Coin s.ys where
  Before := s.Work × (s.Addr → s.Value)
  After := RawSwap.Register s.Work s.Addr s.Value s.zero q
  input := RawSwap.before s.xs
  output := s.xs
  front := s.front
  action b c v :=
    if b then s.blank v ∘ RawSwap.exchange (fun x => hit m (s.target x) (s.extra x) c)
    else s.blank v
  back := s.back

variable [LE R] [LT R] [LawfulOrderLT R] [IsLinearOrder R] [OrderedRing R]

structure BatchPlan (R : Type) [CommRing R] [LE R] (m : OpeningPrivacy.Map B K) (q : Nat) where
  History : Type
  prior : Law R History
  operation : History → Swap R m q

def BatchPlan.batch (plan : BatchPlan R m q) (i : Fin batchCount) : Batch R m q :=
  ⟨plan.History,plan.prior,fun y => (plan.operation y).branch 0 i batchCount q⟩

structure ReadPlan (R B K : Type) [CommRing R] [LE R] [Field B] [Field K]
    [IsCharP B modulus] [IsCharP K modulus] [DecidableEq B] [DecidableEq K] where
  History : Type
  prior : Law R History
  hidden : History → Hidden B K
  operation : ∀ y : History, K → Read R (hidden y)

def ReadPlan.read (plan : ReadPlan R B K) (i : Fin q) : ReadStep R B K :=
  ⟨plan.History,⟨plan.prior,plan.hidden,fun y t =>
    (plan.operation y t).patch t batchCount i q 0⟩⟩

variable (e : HybridExample.Embedding R) (a : Request B K R I) (w : Witness a)
  (extra : Law R J) (z : Run I J S K)

def first (z : Run I J S K) : Stream (Sample I J) S :=
  ⟨z.initial,z.swaps,z.swaps,z.reads⟩

def last (z : Run I J S K) : Stream (Sample I J) S :=
  ⟨z.initial,z.swaps,z.reads,z.reads⟩

/-- The scalar in a read branch is retained separately from the label
and pad. No input describes the vectors at a cut. -/
def BatchPlan.check (plan : BatchPlan R a.m q) (i : Fin batchCount) :=
  Model (population e a extra) (first z) (observe a z) 0 i q
    ((plan.batch i).comparison e a.sizes a.distinct)
    (fun y => (plan.operation y).frame)

def ReadPlan.check (plan : ReadPlan R B K) (i : Fin q) :=
  Model (population e a extra) (last z) (observe a z) batchCount i 0
    ((plan.read i).reads.comparison e a.sizes)
    (fun y => (plan.operation y.1 y.2).frame y.2)

def BatchPlan.cut (plan : BatchPlan R a.m q) (i : Fin batchCount)
    (ok : plan.check e a extra z i) :
    Cut (population e a extra) z.swaps z.initial (afterSwaps a z q) i
      ((plan.batch i).comparison e a.sizes a.distinct) := by
  apply Model.cut ok
  intro y j b
  cases b <;> rfl

set_option maxRecDepth 4096 in
def ReadPlan.cut (plan : ReadPlan R B K) (i : Fin q) (ok : plan.check e a extra z i) :
    Cut (population e a extra) z.reads (readStart z) (observe a z) i
      ((plan.read i).reads.comparison e a.sizes) := by
  apply Model.cut ok
  intro y j b
  cases b <;> rfl

/-- A protected register is loaded with the report. Its location may
change at each instruction. Only the switched form of a gate must carry
it forward, and an abort is transported just like a successful report. -/
structure Storage (q : Nat) where
  load : Sample I J → MaskLawSchedule.Observation K → S
  project : Nat → Sample I J → S → MaskLawSchedule.Observation K
  initialized : ∀ u, z.initial u = load u (EntropyProgram.run a.generator
    (MaskLawSchedule.honest a.m a.sizes a.root (a.statement u.1.1) (w u.1.1)) u.1.2)
  restore : ∀ u x, project 0 u (load u x) = x
  swap : ∀ i, i < batchCount → ∀ u s,
    project (i+1) u (z.swaps.gate i true u s) = project i u s
  read : ∀ i, i < q → ∀ u s,
    project (batchCount+(i+1)) u (z.reads.gate i true u s) = project (batchCount+i) u s
  finish : ∀ u s, z.report u s = project (batchCount+q) u s

variable {e a w extra z}

private theorem transport {Ω V : Type} (p : Program Ω S) (start : Ω → S)
    (read : Nat → Ω → S → V) (len : Nat) (u : Ω)
    (step : ∀ i, i < len → ∀ w s, read (i+1) w (p.gate i true w s) = read i w s) :
    read len u (advance p start len u) = read 0 u (start u) := by
  induction len with
  | zero => rfl
  | succ n ih =>
    exact (step n (by omega) _ _).trans (ih (fun i hi => step i (by omega)))

omit [LT R] [LawfulOrderLT R] [IsLinearOrder R] [OrderedRing R] in
theorem Storage.terminal (st : Storage a w z q) (u : Sample I J) :
    z.report u (advance z.reads (readStart z) q u) = source a w u.1.1 u.1.2 := by
  have read := transport z.reads (readStart z) (fun i => st.project (batchCount+i)) q u st.read
  have swap := transport z.swaps z.initial st.project batchCount u st.swap
  simp only [Nat.add_zero] at read
  rw [st.finish,read,readStart,swap,st.initialized,st.restore,EntropyProgram.source]

/-- A program with one instruction-level simulation at each location.
All observers use the same program and population across both phases. -/
structure Circuit (e : HybridExample.Embedding R) (a : Request B K R I) (w : Witness a)
    (extra : Law R J) (z : Run I J S K) (q : Nat) where
  batches : Fin batchCount → BatchPlan R a.m q
  reads : Fin q → ReadPlan R B K
  swaps : ∀ i, (batches i).check e a extra z i
  queries : ∀ i, (reads i).check e a extra z i
  storage : Storage a w z q

def Circuit.realizes (ok : Circuit e a w extra z q) :
    Realizes e a w (fun i => (ok.batches i).batch i) (fun i => (ok.reads i).read i) extra z where
  early i := (ok.batches i).cut e a extra z i (ok.swaps i)
  late i := (ok.reads i).cut e a extra z i (ok.queries i)
  terminal := ok.storage.terminal

theorem one_request (ok : Circuit e a w extra z (2^40)) :
    -e.f (1/2^72) < actual e a extra z (2^40) - simulated e a ∧
    actual e a extra z (2^40) - simulated e a < e.f (1/2^72) :=
  RawExecution.one_request ok.realizes

open AdaptiveReplies RequestIteration
variable {H : Type} (e : HybridExample.Embedding R)

/-- The gate descriptions can depend on the Boolean event. The witness,
public data, and actual producer at a given history cannot. -/
def Tests (p : H → Public B K R H) (runs : ∀ h, Producer (p h) q) : Prop :=
  ∀ h, ∃ w : ∀ i, FixedAirInputs.Witness (p h).m ((p h).statement i),
    ∀ test : H → Bool, Nonempty
      (Circuit e (successEvent (p h) test) w (runs h).extra (runs h).run q)

theorem success {p : H → Public B K R H} {runs : ∀ h, Producer (p h) q}
    (ok : Tests e p runs) : SuccessTests e p runs := by
  intro h
  obtain ⟨w,hw⟩ := ok h
  refine ⟨w,?_⟩
  intro test
  obtain ⟨circuit⟩ := hw test
  exact ⟨_,_,⟨circuit.realizes⟩⟩

theorem sequential (schedule : List I) (plans : I → H → Public B K R H)
    (runs : ∀ i h, Producer (plans i h) (2^40))
    (ok : ∀ i ∈ schedule, Tests e (plans i) (runs i))
    (score : Score R H) (h : H) :
    let diff := (iterate (schedule.map (fun i => AdaptiveReplies.actual e (plans i) (runs i)))
      score).f h - (iterate (schedule.map (fun i => AdaptiveReplies.simulated e (plans i)))
      score).f h
    let cost := (schedule.length:R)*e.f (1/2^72)
    (-1 ≤ diff ∧ diff ≤ 1) ∧ (-cost ≤ diff ∧ diff ≤ cost) :=
  success_sequential e schedule plans runs (fun i hi => success e (ok i hi)) score h

end
end Fastpq.Security.RawOperations
