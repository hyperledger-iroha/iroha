import Fastpq.Security.Reduction
import Fastpq.Security.CompressedRecord

/-! Appendix C.3. Combining the interactive reductions with classical
lazy sampling and the compressed-query and record calculations. We state
the representation obligations on the parser, queries and selected records
explicitly. Their realization for a concrete verifier is separate. -/

-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn challenge_owned(
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn commit_digest(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(

namespace Fastpq.Security.FiatShamir
open Std Lean.Grind Oracle
attribute [local instance] Semiring.natCast
variable {K : Type} [Field K] {o : Alphabet} {coins zs D : List K}
  {p : Parser o}

/-- In a collision-free table, the recovered schedule has all ten tape
cells and a legal path through the interactive tree for a false context. -/
def Recovered (coins zs D : List K) (p : Parser o) (d : Table) : Prop :=
  (d.map output).Nodup →
    ∃ a, Path p d a ∧ (current p d a).e :: (current p d a).rest = Game.costs ∧
      ∀ y ∈ o.values a, ∀ u, (current p d a).legal y u → AlphaTree coins zs D u

theorem recovered_flag (space : ChallengeSpace coins zs D) {d : Table}
    (proof : Recovered coins zs D p d) : flagged (frontierTest p) d := by
  by_cases unique : (d.map output).Nodup
  · obtain ⟨a,path,order,legal⟩ := proof unique
    exact Oracle.record path (ready_q77 space _ order legal)
  · exact .inl unique

/-- Addresses count only at the first read. Complete verification is
included in the same adaptive tree as adversarial preprocessing. -/
inductive ClassicalRun (coins zs D : List K) (p : Parser o) :
    Nat → Table → Game.Tree Nat → Prop where
  | done {n d b} (proof : b = true → Recovered coins zs D p d) :
      ClassicalRun coins zs D p n d (.stop b)
  | read {n d next} (a : Address) (pos : 0 < (o.values a).length)
      (fresh : a ∉ d.map Prod.fst)
      (branches : ∀ y ∈ o.values a, ClassicalRun coins zs D p n ((a,y)::d) (next y)) :
      ClassicalRun coins zs D p (n+1) d (.read (o.values a) pos next)

theorem classical_run (space : ChallengeSpace coins zs D) {n d t}
    (run : ClassicalRun coins zs D p n d t) :
    Run o (frontierTest p) n d t := by
  induction run with
  | done proof => exact .finish fun h => recovered_flag space (proof h)
  | read a pos fresh _ ih => exact .ask a pos fresh ih

set_option maxRecDepth 8192 in
theorem classical (space : ChallengeSpace coins zs D) {t tree}
    (run : ClassicalRun coins zs D p t [] tree) :
    Game.prob tree ≤ (t : Rat)*delta Game.costs.sum t :=
  Oracle.classical (rate p) (classical_run space run) (by decide +kernel)

theorem classical_example (space : ChallengeSpace coins zs D) {tree}
    (run : ClassicalRun coins zs D p (2^40) [] tree) :
    Game.prob tree < 1/2^157 :=
  Oracle.classical_example (rate p) (classical_run space run)

open Quantum Hybrid CompressedRecord
variable {R : Type} [CommRing R] [LE R] [LT R] [LawfulOrderLT R]
  [IsLinearOrder R] [OrderedRing R]

/-- Every layer is identified by a real address, its other table entries,
the squared reflection weights, and the induced predicate on answers.
An intermediate diagonal sign and workspace changes preserve the sum of
flagged masses. We allow a different decomposition at every layer. -/
inductive Layers (R : Type) [CommRing R] (p : Parser o) (t : Nat) : Nat → R → Prop where
  | initial : Layers R p t 0 0
  | step {n} (blocks : List (Block R (Option Nat)))
      (norm : total blocks (fun b => mass b.xs b.input) = 1)
      (ids : ∀ x ∈ blocks, CompressedCell.Identified o (frontierTest p) t x)
      (prev : Layers R p t n (total blocks Block.initial)) :
      Layers R p t (n+1) (total blocks Block.final)

theorem layers (e : HybridExample.Embedding R) {n t : Nat} {q : R}
    (run : Layers R p t n q) :
    Quantum.History R (Option Nat) (e.f (delta Game.costs.sum t)) n q := by
  induction run with
  | initial => exact .initial
  | step blocks norm ids _ ih =>
    exact .step (CompressedCell.layer e (rate p) blocks norm ids) ih

/-- Undoing compression on the selected coordinates leaves all other
coordinates unchanged. Empty coordinates have no table entry. -/
def rebuild (d : Table) : List (Factor R o) → Index → Table
  | f::fs, some y::ys => (f.address,y) :: rebuild d fs ys
  | _::fs, none::ys => rebuild d fs ys
  | _, _ => d

noncomputable def check (p : Parser o) (d : Table) (fs : List (Factor R o)) (i : Index) : Bool := by
  classical
  exact decide (flagged (frontierTest p) (rebuild d fs i))

def Verified (coins zs D : List K) (p : Parser o) (r : Record R Index) : Prop :=
  ∃ (d : Table) (fs : List (Factor R o)),
    (d.map Prod.fst ++ fs.map Factor.address).Nodup ∧ fs.length ≤ calls ∧
    r = CompressedRecord.record fs r.input (check p d fs) ∧
    Recovered coins zs D p (rebuild d fs (selected fs))

theorem records (space : ChallengeSpace coins zs D) (e : HybridExample.Embedding R)
    {r : Record R Index} (ok : Verified coins zs D p r) :
    Valid (e.f (1/2^256)) r := by
  obtain ⟨d,fs,_,len,h,good⟩ := ok
  have flagged : check p d fs (selected fs) = true := by
    classical
    simp [check, recovered_flag space good]
  exact h.symm ▸ CompressedRecord.valid e fs r.input _ len flagged

/-- The model assigns one orthogonal summand per accepting false
record and remaining basis index. The selected summands are part of the
final state, hence input mass at most one and flagged mass at most q. -/
theorem quantum (space : ChallengeSpace coins zs D) (e : HybridExample.Embedding R)
    {t : Nat} {q b c : R} (rs : List (Record R Index))
    (hb : 0 ≤ b) (hc : 0 ≤ c)
    (step : 2*e.f (delta Game.costs.sum t) ≤ b^2)
    (readout : 2*(calls:R)*e.f (1/2^256) ≤ c^2)
    (run : Layers R p t (2*t) q)
    (ok : ∀ r ∈ rs, Verified coins zs D p r)
    (unit : total rs (fun r => mass r.xs r.input) ≤ 1)
    (sub : total rs Record.flagged ≤ q) :
    total rs Record.accept ≤ (((2*t:Nat):R)*b + c)^2 := by
  have zero : e.f 0 = 0 := by simpa only [Semiring.natCast_zero] using e.natural 0
  have hp := e.le (show (0:Rat) ≤ 1/2^256 by decide +kernel)
  rw [zero] at hp
  exact soundness rs hb hc hp step readout (layers e run)
    (fun r hr => records space e (ok r hr)) unit sub

def t0 : Nat := 2^40
def b0 : Rat := 5/2^101
def c0 : Rat := 1/2^120

set_option maxRecDepth 8192 in
set_option maxHeartbeats 2000000 in
theorem example_slack : 0 ≤ b0 ∧ 0 ≤ c0 ∧
    2*delta Game.costs.sum t0 ≤ b0^2 ∧ 2*(calls:Rat)*(1/2^256) ≤ c0^2 ∧
    ((((2*t0 : Nat):Rat)*b0 + c0)^2 ≤ 1/2^114) := by decide +kernel

theorem quantum_example (space : ChallengeSpace coins zs D) (e : HybridExample.Embedding R)
    {q : R} (rs : List (Record R Index))
    (run : Layers R p t0 (2*t0) q)
    (ok : ∀ r ∈ rs, Verified coins zs D p r)
    (unit : total rs (fun r => mass r.xs r.input) ≤ 1)
    (sub : total rs Record.flagged ≤ q) :
    total rs Record.accept ≤ e.f (1/2^114) := by
  have zero : e.f 0 = 0 := by simpa only [Semiring.natCast_zero] using e.natural 0
  have two : e.f 2 = 2 := by simpa only [← Semiring.ofNat_eq_natCast] using e.natural 2
  have sq (x : Rat) : e.f (x^2) = (e.f x)^2 := by
    rw [show x^2 = x*x by grind, e.mul]
    grind
  obtain ⟨hb,hc,hs,hr,hf⟩ := example_slack
  have b := e.le hb
  have c := e.le hc
  have s := e.le hs
  have r := e.le hr
  have final := e.le hf
  rw [zero] at b c
  rw [e.mul, two, sq] at s
  rw [e.mul, e.mul, two, e.natural, sq] at r
  rw [sq, e.add, e.mul, e.natural] at final
  exact le_trans (quantum space e rs b c s r run ok unit sub) final

end Fastpq.Security.FiatShamir
