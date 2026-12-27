import Fastpq.Security.ObserverRealExecution

/-! Appendix C.5. Realize the two kinds of q77 sites. The batch device
allocates a blank spare register and conditionally exchanges addressed
cells. The read device XORs its answer into the response register.
Compilation produces the prefix and suffix matrices and the final
measurement predicate from the same wiring for every Boolean test. -/

-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn build_unobserved<
-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn open_quotient_masks(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(

namespace Fastpq.Security.ObserverReal
open Std Lean.Grind Hybrid RawOperations RawExecution Coherent Observer
noncomputable section
open scoped Classical

open RawExperiment RawTargets OpeningView QuerySampler
open MaskLawEndpoint (Request Witness)

variable {R X H B K I J : Type} [CommRing R] [Field B] [Field K] {xs : List X} {q : Nat}
  {i : Fin batchCount} {j : Fin q} {m : OpeningPrivacy.Map B K}

structure Batch (R H : Type) [CommRing R] (xs : List X) (m : OpeningPrivacy.Map B K)
    (i : Fin batchCount) (q : Nat) where
  Coin : Type
  Addr : Type
  samples : List Coin
  pos : 0 < samples.length
  unique : samples.Nodup
  target : Addr → Target B K Coin samples
  extra : Addr → Coin → Bool
  Work : Type
  Value : Type
  blank : Value
  coords : List (Reg Work Addr Value blank q)
  full : ∀ x, x ∈ coords
  site : Site R Coin H xs (RawSwap.before coords) coords 0 i q

def Batch.op (a : Batch R H xs m i q) (test : H → Bool) : Swap R m q where
  Coin := a.Coin
  Addr := a.Addr
  samples := a.samples
  pos := a.pos
  unique := a.unique
  target := a.target
  extra := a.extra
  Work := a.Work
  Value := a.Value
  zero := a.blank
  xs := a.coords
  distinct := a.site.distinct
  full := a.full
  Out := X
  ys := xs
  front := a.site.front
  back := a.site.back
  accept := fun x => test (a.site.label x)

def Batch.branch (a : Batch R H xs m i q) : Branch R a.Coin H xs 0 i q where
  Input := _
  Output := _
  ins := RawSwap.before a.coords
  outs := a.coords
  site := a.site
  device := Device.swap a.blank q (fun c x => hit m (a.target x) (a.extra x) c)
  linear := fun b c => linear_swap (a.op (fun _ => false)) b c

variable [IsCharP B modulus] [IsCharP K modulus] [DecidableEq B] [DecidableEq K]
  {h : Hidden B K}

structure Query (R H : Type) [CommRing R] (xs : List X) (h : Hidden B K) (j : Fin q) where
  width : Nat
  bits : Nat
  lookup : Lookup h width bits
  site : Site R (Nat × Pads B) H xs (wires width bits) (wires width bits) batchCount j 0

def Query.op (a : Query R H xs h j) (test : H → Bool) : Read R h where
  width := a.width
  bits := a.bits
  lookup := a.lookup
  Out := X
  ys := xs
  front := a.site.front
  back := a.site.back
  accept := fun x => test (a.site.label x)

def Query.branch (a : Query R H xs h j) (t : K) :
    Branch R (Nat × Pads B) H xs batchCount j 0 where
  Input := _
  Output := _
  ins := wires a.width a.bits
  outs := wires a.width a.bits
  site := a.site
  device := Device.read a.lookup t
  linear := fun b c => linear_read (a.op (fun _ => false)) t b c

variable [LE R] [LT R] [LawfulOrderLT R] [IsLinearOrder R] [OrderedRing R]
  {p : Request B K R I}

structure Source (p : Request B K R I) (J H : Type) (xs : List X) (q : Nat) where
  witness : Witness p
  machine : Coherent.Machine R I J K H xs
  Early : Fin batchCount → Type
  earlyLaw : ∀ i, Law R (Early i)
  batch : ∀ i, Early i → Batch R H xs p.m i q
  Late : Fin q → Type
  lateLaw : ∀ j, Law R (Late j)
  hidden : ∀ j, Late j → Hidden B K
  query : ∀ j y, K → Query R H xs (hidden j y) j

variable (r : Source p J H xs q) (test : H → Bool) (e : HybridExample.Embedding R)

def Source.compile : Coherent.Source p J H xs q where
  witness := r.witness
  machine := r.machine
  batches i := ⟨r.Early i,r.earlyLaw i,fun y => (r.batch i y).op test⟩
  reads j := ⟨r.Late j,r.lateLaw j,r.hidden j,fun y t => (r.query j y t).op test⟩

def Source.base := r.compile (fun _ => false)

structure Verified (e : HybridExample.Embedding R) (r : Source p J H xs q) where
  early : ∀ i, Layout (r.base.samples e) (r.base.batch e i)
  late : ∀ j, Layout (r.base.samples e) (r.base.read e j)
  batch : ∀ i y c, ∀ k ∈ ((early i).rest y c).atoms,
    let b := (r.batch i y).branch
    Connected b.site b.device r.base.circuit r.base.circuit.swaps ((early i).pack y c k) c
  query : ∀ j y c, ∀ k ∈ ((late j).rest y c).atoms,
    let b := (r.query j y.1 y.2).branch y.2
    Connected b.site b.device r.base.circuit r.base.circuit.reads ((late j).pack y c k) c

variable {r e} (ok : Verified e r)

set_option maxRecDepth 7000 in
def Verified.earlyCut (i : Fin batchCount) :
    Cut (r.base.samples e) (program r.base.circuit.swaps) r.base.circuit.init
      (r.base.finish test) i ((r.compile test).batch e i) :=
  let l := ok.early i
  cut r.base.circuit r.base.circuit.swaps test 0 i q ((r.compile test).batch e i)
    ⟨l.Noise,l.rest,l.pack,l.decode,l.inverse,l.cover,l.point⟩
    (fun y => (r.batch i y).branch) (ok.batch i) (fun _ => id)
    (fun _ _ => rfl) (by intro y c b; cases b <;> rfl)

set_option maxRecDepth 7000 in
def Verified.lateCut (j : Fin q) :
    Cut (r.base.samples e) (program r.base.circuit.reads) r.base.startReads
      (r.base.circuit.measure test) j ((r.compile test).read e j) :=
  let l := ok.late j
  cut r.base.circuit r.base.circuit.reads test batchCount j 0 ((r.compile test).read e j)
    ⟨l.Noise,l.rest,l.pack,l.decode,l.inverse,l.cover,l.point⟩
    (fun y => (r.query j y.1 y.2).branch y.2) (ok.query j) (fun _ => id)
    (fun _ _ => rfl) (by intro y c b; cases b <;> rfl)

end
end Fastpq.Security.ObserverReal
