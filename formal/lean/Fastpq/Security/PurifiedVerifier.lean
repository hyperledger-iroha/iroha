import Fastpq.Security.PurifiedMeasurement
import Fastpq.Security.VerifierSchedule

/-! The q77 soundness experiment on the packed raw-tape registers.
A classical work label chooses the public data, attempted proof, owner
callbacks and call log. The acceptance event runs the translated verifier
on that log. Unmeasured cells may influence the recovery argument, but
cannot influence the event used to select work labels. -/

-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn challenge_owned(
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn commit_digest(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn authenticate(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::fn decode(&self)

namespace Fastpq.Security.Purified
open Std Lean.Grind Hybrid Quantum Oracle Workspace CompressedRecord OracleStep
open VerifierSchedule FixedAirInputs QuerySampler
attribute [local instance] Semiring.natCast
noncomputable section
open scoped Classical
variable {R : Type} [CommRing R]

/-- Response widths, alphabet cardinalities and all cell normalization
coefficients are fixed by the raw oracle schedule and one square root. -/
def q77 (h : R) (root : 2*h^2 = 1) : Device R alphabet :=
  QueryRealization.device h root bits alphabet_range

variable {logs : Nat → Log alphabet}

def Log.slot (l : Log alphabet) {n : Nat} (i : Fin n) : Address :=
  if h : i.val < l.calls.length then l.calls[i.val].1 else .leaf 0 0 0

theorem Log.seen (l : Log alphabet) (dev : Device R alphabet) {n : Nat}
    (fit : l.calls.length ≤ n) (x : Factor R alphabet) (hx : x ∈ l.factors dev) :
    ∃ i : Fin n, l.slot i = x.address := by
  have present : x.address ∈ (l.factors dev).map Factor.address := List.mem_map_of_mem hx
  rw [l.addresses dev] at present
  obtain ⟨z,m,addr⟩ := List.mem_map.mp present
  obtain ⟨i,hi,e⟩ := List.getElem_of_mem (List.mem_eraseDups.mp m)
  refine ⟨⟨i,Nat.lt_of_lt_of_le hi fit⟩,?_⟩
  simp only [slot,dif_pos hi,e,addr]

theorem raw_last (policy : Policy) (d : Table) (ctx : Nat) (ls : List Link) :
    (direct (interpret policy) d ctx ls).raw = raw (draw ctx ls) := by
  unfold direct schedule
  split <;> rfl

variable {B K : Type} [Field B] [Field K] [IsCharP B modulus] [IsCharP K modulus]
  [DecidableEq K]

structure Candidate (K : Type) where
  ctx : Nat
  proof : VerifierSchedule.Proof
  owners : Owners
  pub : PublicData K
  valueAt : Nat → K
  frames : List (QueryPaths.Frame K)
  terminal : List K

variable (v : Verifier.Profile B K) (policy : Policy) (attempts : Nat → Candidate K)

def event (logs : Nat → Log alphabet) (w : Nat) : Bool :=
  let c := attempts w
  decide (¬ Compiled.Satisfiable v.m c.pub ∧
    ∃ a, verify c.ctx (logs w).calls c.proof c.owners = some a)

/-- The remaining correspondence for callbacks and their concrete call
log. The transcript shape, successful tape decoding, and access to each
distinct selected address follow from the verifier and the projection. -/
structure Corresponds (b : Outcome R logs) : Prop where
  callbacks : ∀ a,
    verify (attempts b.work).ctx (logs b.work).calls (attempts b.work).proof
      (attempts b.work).owners = some a →
    let c := attempts b.work
    let d := (logs b.work).calls.eraseDups ++ b.other
    QueryPaths.verifyQ77 (raw (draw c.ctx a.prior.links) a.final) c.valueAt
      c.frames c.terminal = true ∧
    (logs b.work).calls.length ≤ FrontierCount.work a.queries c.frames ∧
    ((d.map output).Nodup →
      Semantics (interpret policy) d c.ctx a.prior.links a.final (Compiled.Continuation v.m c.pub v.g))

variable (dev : Device R alphabet)

omit [IsCharP K modulus] in
theorem observed (b : Outcome R logs) (ok : Corresponds v policy attempts b)
    (keep : event v attempts logs b.work = true) :
    Verifier.Readout v (interpret policy) (b.row dev (parse (interpret policy))) := by
  unfold event at keep
  obtain ⟨bad,a,receipt⟩ := _root_.of_decide_eq_true keep
  obtain ⟨checked,fit,legal⟩ := ok.callbacks a receipt
  have log := VerifierSchedule.accepted (logs b.work).possible receipt
  let c := attempts b.work
  refine Verifier.Readout.observed b.other (b.fs dev) (b.distinct dev) rfl c.ctx a.final
    a.prior.links log.nine c.pub bad ?_ ?_ (raw (draw c.ctx a.prior.links) a.final)
    a.queries ?_ log.query c.valueAt c.frames c.terminal checked (logs b.work).slot ?_
  · rw [Outcome.fs,Log.values]
    exact fun _ m => List.mem_eraseDups.mpr (log.recorded m)
  · rw [Outcome.fs,Log.values]
    exact legal
  · rw [raw_last]
  · exact (logs b.work).seen dev fit

omit [IsCharP K modulus] in
theorem selected {bs : List (Outcome R logs)} (ok : ∀ b ∈ bs, Corresponds v policy attempts b) :
    ∀ r ∈ rows dev (parse (interpret policy)) (event v attempts logs) bs,
      Verifier.Readout v (interpret policy) r := by
  intro r hr
  obtain ⟨b,hb,rfl⟩ := List.mem_map.mp hr
  obtain ⟨mem,h⟩ := List.mem_filter.mp hb
  exact observed v policy attempts dev b (ok b mem) h

variable [LE R] [LT R] [LawfulOrderLT R] [IsLinearOrder R] [OrderedRing R]

theorem quantum (e : HybridExample.Embedding R) {t : Nat} {b c : R}
    {bs : List (Outcome R logs)} (run : Circuit dev t (wires dev bs))
    (ok : ∀ z ∈ bs, Corresponds v policy attempts z)
    (hb : 0 ≤ b) (hc : 0 ≤ c) (step : 2*e.f (delta Game.costs.sum t) ≤ b^2)
    (expand : 2*((5993:Nat):R)*e.f (1/2^256) ≤ c^2) :
    probability dev (event v attempts logs) bs ≤ 1 ∧
    probability dev (event v attempts logs) bs ≤ (((2*t:Nat):R)*b + c)^2 := by
  rw [← projection dev (parse (interpret policy))]
  exact Verifier.quantum v e (run.reads _) (partition dev run _ _)
    (selected v policy attempts dev ok) hb hc step expand

theorem quantum_example (e : HybridExample.Embedding R)
    {bs : List (Outcome R logs)} (run : Circuit dev (2^40) (wires dev bs))
    (ok : ∀ z ∈ bs, Corresponds v policy attempts z) :
    probability dev (event v attempts logs) bs ≤ e.f (1/2^114) := by
  rw [← projection dev (parse (interpret policy))]
  exact Verifier.quantum_example v e (run.reads _) (partition dev run _ _)
    (selected v policy attempts dev ok)

end
end Fastpq.Security.Purified
