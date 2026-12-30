import Fastpq.Security.OracleStep
import Fastpq.Security.FrontierCount
import Fastpq.Security.Goldilocks
import Fastpq.Security.XorQuery

/-! Appendix C.1–C.3. Join the compiled AIR, the typed transcript and
the opening plan. The semantic interpreter and the correspondence of its
branches to the verifier remain explicit. No recovered path, oracle rate,
reflection count or record-size inequality is a caller premise. -/

-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn authenticate(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn challenge_owned(
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn commit_digest(
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::fn decode(&self)

namespace Fastpq.Security.Verifier
open Std Lean.Grind OpeningPrivacy FixedAirInputs QuerySampler Oracle OracleStep
open CompressedRecord Hybrid Quantum
attribute [local instance] Semiring.natCast
noncomputable section
variable {B K : Type} [Field B] [Field K] [IsCharP B modulus] [IsCharP K modulus]
  [DecidableEq K] {o : Alphabet} {f : Interpreter o}

/-- Exact field sizes and the single external coding theorem. -/
structure Profile (B K : Type) [Field B] [Field K] where
  m : Map B K
  sizes : FieldSizes B K
  g : K
  root : g^4 = 7
  agreement : Agreement.Correlated (Tapes.canonical 4 (Tapes.fp4 g))

variable (v : Profile B K)

theorem interactive (d : PublicData K) (bad : ¬ Compiled.Satisfiable v.m d)
    {next : List Nat → Fastpq.Security.History}
    (run : ∀ raw ∈ Sampling.rawTapes 4, Compiled.Continuation v.m d v.g (next raw)) :
    Game.prob (.read (Sampling.rawTapes 4) Compiled.dummy_positive next) < 1/2^198 :=
  Compiled.interactive v.m (Goldilocks.sigma v.m v.sizes)
    (Goldilocks.fixed v.m v.sizes) d bad v.root v.agreement run

/-- The commitment list records typed raw responses in reverse order.
The final read has no successor. The interpreter needs to agree with the
legal continuations only in the absence of output collisions. -/
structure Trace (v : Profile B K) (f : Interpreter o) (d : Table) where
  ctx : Nat
  pub : PublicData K
  falseClaim : ¬ Compiled.Satisfiable v.m pub
  links : List Link
  nine : links.length = 9
  finalTape : Nat
  recorded : transcript ctx links finalTape ⊆ d
  possible : ∀ z ∈ transcript ctx links finalTape, z.2 ∈ o.values z.1
  legal : (d.map output).Nodup → Semantics f d ctx links finalTape
    (Compiled.Continuation v.m pub v.g)

omit [IsCharP K modulus] in
theorem recovered {d : Table} (a : Trace v f d) :
    FiatShamir.Recovered (Tapes.canonical 4 (Tapes.fp4 v.g))
      (Tapes.outcomes 4 (Tapes.nonbase (Tapes.fp4 v.g))) (Compiled.points v.m) (parse f) d :=
  OracleStep.recovered v.m (Goldilocks.sigma v.m v.sizes) (Goldilocks.fixed v.m v.sizes)
    a.falseClaim a.nine a.recorded a.possible a.legal

/-- Contract deterministic re-reads. At each leaf the statement and
the proof can depend on the entire table reached by this branch. -/
inductive Classical (v : Profile B K) (f : Interpreter o) :
    Nat → Table → Game.Tree Nat → Prop where
  | finish {n d b} (a : b = true → Nonempty (Trace v f d)) : Classical v f n d (.stop b)
  | read {n d next} (a : Address) (pos : 0 < (o.values a).length)
      (fresh : a ∉ d.map Prod.fst)
      (branches : ∀ y ∈ o.values a, Classical v f n ((a,y)::d) (next y)) :
      Classical v f (n+1) d (.read (o.values a) pos next)

omit [IsCharP K modulus] in
theorem toRun {t tree d} (run : Classical v f t d tree) :
    FiatShamir.ClassicalRun (Tapes.canonical 4 (Tapes.fp4 v.g))
      (Tapes.outcomes 4 (Tapes.nonbase (Tapes.fp4 v.g))) (Compiled.points v.m) (parse f) t d tree := by
  induction run with
  | finish a => exact .done (fun h => (a h).elim (recovered v))
  | read a pos fresh _ ih => exact .read a pos fresh ih

theorem classical {t tree} (run : Classical v f t [] tree) :
    Game.prob tree ≤ min 1 ((t:Rat)*delta Game.costs.sum t) := by
  rw [Rat.min_def]
  split
  · exact Game.at_most_one _
  · exact FiatShamir.classical (Compiled.space v.m v.root v.agreement) (toRun v run)

theorem classical_example {tree} (run : Classical v f (2^40) [] tree) :
    Game.prob tree < 1/2^157 :=
  FiatShamir.classical_example (Compiled.space v.m v.root v.agreement) (toRun v run)

variable {R : Type} [CommRing R]

/-- One accepting classical record and its orthogonal workspace coordinate.
The final raw tape generates both the recorded trace and the multiproof
plan. Every selected factor must occur in this verifier's call log. -/
inductive Readout (v : Profile B K) (f : Interpreter o) (r : Record R Index) : Prop where
  | observed (other : Table) (fs : List (Factor R o))
      (distinct : (other.map Prod.fst ++ fs.map Factor.address).Nodup)
      (row : r = CompressedRecord.record fs r.input (FiatShamir.check (parse f) other fs))
      (ctx finalTape : Nat) (links : List Link) (nine : links.length = 9)
      (pub : PublicData K) (bad : ¬ Compiled.Satisfiable v.m pub)
      (selectedCalls : transcript ctx links finalTape ⊆ answers fs)
      (legal : ((answers fs ++ other).map output).Nodup →
        Semantics f (answers fs ++ other) ctx links finalTape (Compiled.Continuation v.m pub v.g))
      (raw qs : List Nat)
      (last : (direct f (answers fs ++ other) ctx links).raw finalTape = raw)
      (decoded : QuerySampler.decode raw = some qs)
      (valueAt : Nat → K) (frames : List (QueryPaths.Frame K)) (terminal : List K)
      (verified : QueryPaths.verifyQ77 raw valueAt frames terminal = true)
      (log : Fin (FrontierCount.work qs frames) → Address)
      (seen : ∀ x ∈ fs, ∃ i, log i = x.address) : Readout v f r

omit [IsCharP K modulus] in
theorem readout {r : Record R Index} (a : Readout v f r) :
    FiatShamir.Verified (Tapes.canonical 4 (Tapes.fp4 v.g))
      (Tapes.outcomes 4 (Tapes.nonbase (Tapes.fp4 v.g))) (Compiled.points v.m) (parse f) r := by
  cases a with
  | observed other fs unique row ctx finalTape links nine pub bad selectedCalls legal
      raw qs last decoded valueAt frames terminal verified log seen =>
    subst raw
    apply FrontierCount.verified decoded verified log other fs unique seen row
    rw [rebuild_selected]
    apply recovered v
    refine ⟨ctx,pub,bad,links,nine,finalTape,
      List.Subset.trans selectedCalls (List.subset_append_left _ _),?_,legal⟩
    intro z hz
    obtain ⟨x,_,rfl⟩ := List.mem_map.mp (selectedCalls hz)
    exact x.mem

variable [LE R] [LT R] [LawfulOrderLT R] [IsLinearOrder R] [OrderedRing R]

/-- b and c are nonnegative upper bounds on the single-reflection and
record amplitudes. This formulation avoids a real square-root primitive. -/
theorem quantum (e : HybridExample.Embedding R) {t : Nat} {q b c : R}
    {rs : List (Record R Index)} (run : XorQuery.Reads R (parse f) t q)
    (part : XorQuery.Partition R q rs) (accepted : ∀ r ∈ rs, Readout v f r)
    (hb : 0 ≤ b) (hc : 0 ≤ c) (step : 2*e.f (delta Game.costs.sum t) ≤ b^2)
    (expand : 2*((5993:Nat):R)*e.f (1/2^256) ≤ c^2) :
    total rs Record.accept ≤ 1 ∧ total rs Record.accept ≤ (((2*t:Nat):R)*b + c)^2 := by
  have space := Compiled.space v.m v.root v.agreement
  constructor
  · apply le_trans _ part.unit
    apply on_support
    intro r hr
    have unit := (FiatShamir.records space e (readout v (accepted r hr))).unit
    have bound := cauchy r.xs r.row r.input
    rw [unit,Semiring.one_mul] at bound
    exact bound
  · apply FiatShamir.quantum space e rs hb hc step _
      (XorQuery.layers run (Nat.le_refl _)) (fun r hr => readout v (accepted r hr)) part.unit part.sub
    rw [calls_eq]
    exact expand

theorem quantum_example (e : HybridExample.Embedding R) {q : R}
    {rs : List (Record R Index)} (run : XorQuery.Reads R (parse f) (2^40) q)
    (part : XorQuery.Partition R q rs) (accepted : ∀ r ∈ rs, Readout v f r) :
    total rs Record.accept ≤ e.f (1/2^114) :=
  FiatShamir.quantum_example (Compiled.space v.m v.root v.agreement) e rs
    (XorQuery.layers run (Nat.le_refl _)) (fun r hr => readout v (accepted r hr)) part.unit part.sub

end
end Fastpq.Security.Verifier
