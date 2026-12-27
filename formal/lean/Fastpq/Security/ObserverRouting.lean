import Fastpq.Security.ObserverCompiler

/-! Appendix C.5. Recover the observer's intermediate wire assignments
from its encoding at the oracle instruction and at the final measurement.
Each physical route permutes its finite coordinates. The logical
instruction itself need not be injective. -/

-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn build_unobserved<
-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn open_quotient_masks(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(

namespace Fastpq.Security.Observer
open Std Lean.Grind Hybrid RawOperations RawExecution AdaptiveReplies QuerySampler
attribute [local instance] Semiring.natCast
noncomputable section
variable {X Y S : Type} {xs : List X} {ys : List Y}

abbrev Coord (xs : List X) := {x // x ∈ xs}

theorem Route.onto (r : Route xs xs) (y : Coord xs) : ∃ x : Coord xs, r.send x.val = y.val := by
  classical
  apply Classical.byContradiction
  intro absent
  have small := countInjection (ys := xs.erase y.val) r.input r.send r.injective
    (fun x mem => (List.mem_erase_of_ne (show r.send x ≠ y.val from
      fun h => absent ⟨⟨x,mem⟩,h⟩)).mpr (r.inside x mem))
  rw [List.length_erase_of_mem y.property] at small
  have := List.length_pos_of_mem y.property
  omega

def Route.undo (r : Route xs xs) (y : Coord xs) : Coord xs :=
  Classical.choose (r.onto y)

theorem Route.restore (r : Route xs xs) (y : Coord xs) :
    r.send (r.undo y).val = y.val := Classical.choose_spec (r.onto y)

variable (routes : Nat → Route xs xs) (step : Nat → S → S) (finish : S → Coord xs)

def rewind : Nat → Nat → S → Coord xs
  | 0, _, k => finish k
  | n+1, j, k => (routes j).undo (rewind n (j+1) (step j k))

def coordinates (stop j : Nat) := rewind routes step finish (stop-j) j

theorem propagate {j stop : Nat} (lt : j < stop) (k : S) :
    (coordinates routes step finish stop (j+1) (step j k)).val =
      (routes j).send (coordinates routes step finish stop j k).val := by
  unfold coordinates
  rw [show stop-j = stop-(j+1)+1 by omega,rewind,Route.restore]

theorem endpoint (stop : Nat) :
    coordinates routes step finish stop stop = finish := by
  funext k
  rw [coordinates,Nat.sub_self,rewind]

variable {R W C H B K J : Type} [CommRing R] [LE R] [Field B] [Field K]
  [IsCharP B modulus] [IsCharP K modulus] [DecidableEq B] [DecidableEq K]
  {head n tail : Nat} {i : Fin n}

/-- The coordinate assigned to each key just before the operation, and
the coordinate read at measurement. -/
structure Ports (W H : Type) (xs : List X) (ys : List Y) where
  input : Key W H → Coord xs
  output : Key W H → Coord ys

variable (p : Public B K R H) (w : ∀ j, FixedAirInputs.Witness p.m (p.statement j))
  (m : Machine p J W) (body : Nat → Sample p.Index J → Command W H K)
  (u : Sample p.Index J) (s : Script C xs ys) (d : Device R C X Y)
  (a : Ports W H xs ys) (label : Y → Option H)

def Ports.wire (head : Nat) (i : Fin n) (tail : Nat) (c : C) : Wiring W H xs ys where
  pre := coordinates (fun j => if j < head then s.earlier j else s.before (j-head))
    (fun j => if j < head then (m.swap j u).eval p u true
      else (body (j-head) u).eval p u true) a.input (head+i.val)
  post := coordinates (fun j => if j < n then s.after c j else s.later c (j-n))
    (fun j => if j < n then (body j u).eval p u false
      else (m.read (j-n) u).eval p u false) a.output (n+tail)

/-- The checks that involve preparation, the actual oracle operation
and the label at measurement. All intervening wiring is derived. -/
structure Connected (head : Nat) (i : Fin n) (tail : Nat) (c : C) : Prop where
  prepare : ((a.wire p m body u s head i tail c).pre 0
    (m.initial u,visible p u (honest p u w))).val = s.start.send ()
  gate : ∀ b, ∀ k ∈ m.keys, d.effect b c (a.input k).val
    ((a.wire p m body u s head i tail c).post (i.val+1) ((body i u).eval p u b k)).val
  measure : ∀ k ∈ m.keys, label (a.output k).val = k.2

variable {p w m body u s d a label} {c : C}

theorem Connected.check (ok : Connected p w m body u s d a label head i tail c) :
    Check p w m body u s d (a.wire p m body u s head i tail c) label head i tail c := by
  constructor
  · exact ok.prepare
  · intro j hj k _
    have h := propagate (fun j => if j < head then s.earlier j else s.before (j-head))
      (fun j => if j < head then (m.swap j u).eval p u true
        else (body (j-head) u).eval p u true) a.input
      (show j < head+i.val by omega) k
    simpa only [Ports.wire,hj,if_true] using h
  · intro j hj k _
    have h := propagate (fun j => if j < head then s.earlier j else s.before (j-head))
      (fun j => if j < head then (m.swap j u).eval p u true
        else (body (j-head) u).eval p u true) a.input
      (show head+j < head+i.val by omega) k
    simpa only [Ports.wire,show ¬head+j < head by omega,if_false,Nat.add_sub_cancel_left,
      Nat.add_assoc] using h
  · intro b k hk
    simp only [Ports.wire,endpoint]
    exact ok.gate b k hk
  · intro j _ hj k _
    have h := propagate (fun j => if j < n then s.after c j else s.later c (j-n))
      (fun j => if j < n then (body j u).eval p u false
        else (m.read (j-n) u).eval p u false) a.output
      (show j < n+tail by omega) k
    simpa only [Ports.wire,hj,if_true] using h
  · intro j hj k _
    have h := propagate (fun j => if j < n then s.after c j else s.later c (j-n))
      (fun j => if j < n then (body j u).eval p u false
        else (m.read (j-n) u).eval p u false) a.output
      (show n+j < n+tail by omega) k
    simpa only [Ports.wire,show ¬n+j < n by omega,if_false,Nat.add_sub_cancel_left,
      Nat.add_assoc] using h
  · intro k hk
    simp only [Ports.wire,endpoint]
    exact ok.measure k hk

open RawExperiment RequestIteration
variable [LT R] [LawfulOrderLT R] [IsLinearOrder R] [OrderedRing R]
  {q : Nat} {g : Source p J W q} {e : HybridExample.Embedding R}

/-- A description with only the two endpoint encodings per sample.
The conditional sample layouts supply the unique operand at each site. -/
structure Endpoints (e : HybridExample.Embedding R) (g : Source p J W q) where
  early : ∀ i, Layout (g.samples e) (g.early e i)
  late : ∀ i, Layout (g.samples e) (g.late e i)
  batch : ∀ i y, Sample p.Index J → Ports W H
    (RawSwap.before ((g.batches i).site y).coords) ((g.batches i).site y).coords
  read : ∀ i y t, Sample p.Index J → Ports W H
    (wires ((g.queries i).site y t).width ((g.queries i).site y t).bits)
    (wires ((g.queries i).site y t).width ((g.queries i).site y t).bits)
  batchOK : ∀ i y j, ∀ k ∈ ((early i).rest y j).atoms,
    let u := (early i).pack y j k
    let site := (g.batches i).site y
    Connected p g.witness g.machine g.machine.swap u site.code (site.device p.m)
      (batch i y u) ((g.batches i).label y) 0 i q j
  readOK : ∀ i y j, ∀ k ∈ ((late i).rest y j).atoms,
    let u := (late i).pack y j k
    let site := (g.queries i).site y.1 y.2
    Connected p g.witness g.machine g.machine.read u site.code (Device.read site.lookup y.2)
      (read i y.1 y.2 u) ((g.queries i).label y.1 y.2) batchCount i 0 j

set_option maxRecDepth 7000 in
def Endpoints.compile (z : Endpoints e g) : Verified e g where
  early := z.early
  late := z.late
  batchMap i y u := (z.batch i y u).wire p g.machine g.machine.swap u
    ((g.batches i).site y).code 0 i q ((z.early i).decode y u)
  readMap i y t u := (z.read i y t u).wire p g.machine g.machine.read u
    ((g.queries i).site y t).code batchCount i 0 ((z.late i).decode (y,t) u)
  batchCheck i y j k hk := by
    dsimp only
    rw [(z.early i).inverse y j k hk]
    exact (z.batchOK i y j k hk).check
  readCheck i y j k hk := by
    dsimp only
    erw [(z.late i).inverse y j k hk]
    exact (z.readOK i y j k hk).check

theorem routed {I : Type} (e : HybridExample.Embedding R) (schedule : List I)
    (plans : I → H → Public B K R H) (sources : ∀ i h, Source (plans i h) J W (2^40))
    (z : ∀ i ∈ schedule, ∀ h, Endpoints e (sources i h))
    (score : Score R H) (h : H) :
    let diff := (iterate (schedule.map (fun i => AdaptiveReplies.actual e (plans i)
      (fun x => (sources i x).producer))) score).f h -
        (iterate (schedule.map (fun i => AdaptiveReplies.simulated e (plans i))) score).f h
    let cost := (schedule.length:R)*e.f (1/2^72)
    (-1 ≤ diff ∧ diff ≤ 1) ∧ (-cost ≤ diff ∧ diff ≤ cost) :=
  sequential e schedule plans sources (fun i hi y => (z i hi y).compile) score h

end
end Fastpq.Security.Observer
