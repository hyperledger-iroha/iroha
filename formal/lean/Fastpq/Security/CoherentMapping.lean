import Fastpq.Security.CoherentSource

/-! Appendix C.5. Use the same coherent observer before the outcome
predicate is chosen. The conditional layouts and matrix columns are
shared by all predicates. No measured probability is a hypothesis. -/

-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn prepare_parent(
-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn build_unobserved<
-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn open_quotient_masks(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(

namespace Fastpq.Security.Coherent
open Std Lean.Grind Hybrid RawOperations RawExecution RawExperiment QuerySampler
open MaskLawEndpoint (Request Witness)
noncomputable section
variable {R X I J B K H Ω : Type} [CommRing R] [LE R] {xs : List X} {q : Nat}

structure Location (g : Circuit R Ω H xs) (body : Gates R Ω xs)
    (d : Law R Ω) (head : Nat) {n : Nat} (i : Fin n) (tail : Nat)
    (c : Comparison R) (frames : ∀ y, Frame R (c.edit y).Coin (c.edit y).ys) where
  layout : Layout d c
  chart : ∀ y, Ω → Chart xs (frames y) H
  label : ∀ y, (c.edit y).Out → H
  checks : ∀ y j, ∀ k ∈ (layout.rest y j).atoms,
    let u := layout.pack y j k
    Fits g body (chart y u) (label y) head i tail u j

variable [LT R] [LawfulOrderLT R] [IsLinearOrder R] [OrderedRing R] [Field B] [Field K]
  [IsCharP B modulus] [IsCharP K modulus] [DecidableEq B] [DecidableEq K]
  {p : Request B K R I}

structure Source (p : Request B K R I) (J H : Type) (xs : List X) (q : Nat) where
  witness : Witness p
  machine : Machine R I J K H xs
  batches : Fin batchCount → BatchPlan R p.m q
  reads : Fin q → ReadPlan R B K

variable (e : HybridExample.Embedding R) (g : Source p J H xs q)

def Source.circuit := g.machine.compile (honest p g.witness)

def Source.samples := population e p g.machine.extra

def Source.batch (i : Fin batchCount) :=
  ((g.batches i).batch i).comparison e p.sizes p.distinct

def Source.read (i : Fin q) :=
  ((g.reads i).read i).reads.comparison e p.sizes

/-- Input consists of a circuit, its observer-independent sample
layout and coefficient checks for the physical gates at each site. -/
structure Verified (e : HybridExample.Embedding R) (g : Source p J H xs q) where
  swaps : ∀ i, Location g.circuit g.circuit.swaps (g.samples e) 0 i q (g.batch e i)
    (fun y => ((g.batches i).operation y).frame)
  queries : ∀ i, Location g.circuit g.circuit.reads (g.samples e) batchCount i 0 (g.read e i)
    (fun y => ((g.reads i).operation y.1 y.2).frame y.2)

variable {e g} (ok : Verified e g) (test : H → Bool)

def Verified.batches (i : Fin batchCount) : BatchPlan R p.m q :=
  { g.batches i with
    operation := fun y => { (g.batches i).operation y with
      accept := fun x => test ((ok.swaps i).label y x) } }

def Verified.reads (i : Fin q) : ReadPlan R B K :=
  { g.reads i with
    operation := fun y t => { (g.reads i).operation y t with
      accept := fun x => test ((ok.queries i).label (y,t) x) } }

def Verified.early (i : Fin batchCount) :=
  ((ok.batches test i).batch i).comparison e p.sizes p.distinct

def Verified.late (i : Fin q) :=
  ((ok.reads test i).read i).reads.comparison e p.sizes

set_option maxRecDepth 7000 in
def Verified.before (i : Fin batchCount) :
    Packed (g.samples e) (g.circuit.segment g.circuit.swaps) (g.circuit.measure test)
      0 i q (ok.early test i) (fun y => ((ok.batches test i).operation y).frame) :=
  let r := ok.swaps i
  let l := r.layout
  { layout := ⟨l.Noise,l.rest,l.pack,l.decode,l.inverse,l.cover,l.point⟩
    basis := fun y u => (r.chart y u).basis
    steps := fun y j k hk => (r.checks y j k hk).steps
      (fun b => linear_swap ((g.batches i).operation y) b j) test }

set_option maxRecDepth 7000 in
def Verified.after (i : Fin q) :
    Packed (g.samples e) (g.circuit.segment g.circuit.reads) (g.circuit.measure test)
      batchCount i 0 (ok.late test i)
      (fun y => ((ok.reads test i).operation y.1 y.2).frame y.2) :=
  let r := ok.queries i
  let l := r.layout
  { layout := ⟨l.Noise,l.rest,l.pack,l.decode,l.inverse,l.cover,l.point⟩
    basis := fun y u => (r.chart y u).basis
    steps := fun y j k hk => (r.checks y j k hk).steps
      (fun b => linear_read ((g.reads i).operation y.1 y.2) y.2 b j) test }

def Source.startReads := advance (program g.circuit.swaps) g.circuit.init batchCount

def Source.finish (g : Source p J H xs q) (test : H → Bool) (u : Sample I J) (v : X → R) :=
  g.circuit.measure test u (suffix (program g.circuit.reads) 0 q u v)

set_option maxRecDepth 7000 in
def Verified.earlyCut (i : Fin batchCount) :
    Cut (g.samples e) (program g.circuit.swaps) g.circuit.init (g.finish test) i (ok.early test i) :=
  (ok.before test i).model.cut (by intro y j b; cases b <;> rfl)

set_option maxRecDepth 7000 in
def Verified.lateCut (i : Fin q) :
    Cut (g.samples e) (program g.circuit.reads) g.startReads (g.circuit.measure test) i
      (ok.late test i) :=
  (ok.after test i).model.cut (by intro y j b; cases b <;> rfl)

end
end Fastpq.Security.Coherent
