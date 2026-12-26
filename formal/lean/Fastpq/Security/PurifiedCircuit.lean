import Fastpq.Security.PurifiedQuery

/-! Finite query circuits. Each control function has only the workspace
basis label as its argument. Matrix coefficients operate equally on all
tables. A transition may change the sparse enumeration, with explicit
permutations and zero insertion/removal. The model starts from a single
unit coordinate with an empty compressed table. -/

-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn challenge_owned(
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn commit_digest(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(

namespace Fastpq.Security.Purified
open Std Lean.Grind Hybrid Quantum Oracle Workspace XorQuery
noncomputable section
variable {R : Type} [CommRing R] {o : Alphabet}

/-- Two occupied fibers at the same work coordinate must differ at
another table cell. This constrains only the coordinate enumeration. -/
structure Read (R : Type) [CommRing R] (o : Alphabet) where
  gate : Control
  slices : List (Slice R o gate)
  separate : slices.Pairwise (fun a b => a.work ≠ b.work ∨ ¬ a.rest.Perm b.rest)

def Read.before (q : Read R o) := q.slices.flatMap Slice.before
def Read.after (dev : Device R o) (q : Read R o) := q.slices.flatMap (Slice.after dev)

theorem Read.slice_sparse (q : Read R o) {n} (h : Sparse n q.before)
    (b : Slice R o q.gate) (hb : b ∈ q.slices) : Sparse n b.before :=
  fun _ hx => h _ (List.mem_flatMap.mpr ⟨b,hb,hx⟩)

theorem Read.sparse (dev : Device R o) (q : Read R o) {n} (h : Sparse n q.before) :
    Sparse (n+1) (q.after dev) := by
  intro a ha
  obtain ⟨b,hb,mem⟩ := List.mem_flatMap.mp ha
  exact b.sparse dev (q.slice_sparse h b hb) _ mem

/-- Gate inputs are identified coordinate by coordinate. No global
normalization, progress, marked-probability or reachability hypothesis
participates in defining the circuit. -/
inductive Circuit (dev : Device R o) : Nat → State R → Prop where
  | initial (w : Nat) : Circuit dev 0 [⟨w,[],1⟩]
  | arrange {n s t} : Circuit dev n s → Layout R s t → Circuit dev n t
  | work {n} (m : Gate R) : Circuit dev n m.before → Circuit dev n m.after
  | query {n} (q : Read R o) : Circuit dev n q.before → Circuit dev (n+1) (q.after dev)

variable {dev : Device R o} {n : Nat} {s : State R}

theorem Circuit.sparse (run : Circuit dev n s) : Sparse n s := by
  induction run with
  | initial _ => simp [Sparse]
  | arrange _ layout ih => exact layout.sparse ih
  | work m _ ih => exact m.sparse ih
  | query q _ ih => exact q.sparse dev ih

variable [LE R] [LT R] [LawfulOrderLT R] [IsLinearOrder R] [OrderedRing R]

theorem Circuit.norm (run : Circuit dev n s) : total s weight = 1 := by
  induction run with
  | initial _ => simp only [total,weight]; grind only
  | arrange _ layout ih => exact layout.norm.trans ih
  | work m _ ih => exact m.norm.trans ih
  | query q _ ih =>
    rw [Read.after,flat_total]
    rw [Read.before,flat_total] at ih
    simp only [Slice.output_norm]
    exact ih

theorem Circuit.reads (run : Circuit dev n s) (p : Parser o) :
    Reads R p n (total s (marked (frontierTest p))) := by
  induction run with
  | initial w =>
    have h : total [Entry.mk w [] (1:R)] (marked (frontierTest p)) = 0 := by
      simp only [total,marked,Oracle.empty,if_false,Semiring.add_zero]
    rw [h]; exact .start
  | arrange _ layout ih => rw [layout.flag]; exact ih
  | work m _ ih => rw [m.flag]; exact ih
  | @query n q prev ih =>
    let test := frontierTest p
    let bs := q.slices.map (Slice.block dev test)
    have norm : total bs (fun b => mass b.xs b.input) = 1 := by
      rw [← prev.norm,Read.before,flat_total]
      unfold bs
      rw [map_total]
      exact sum_equal _ (fun b _ => b.input_norm dev test)
    have cells : ∀ b ∈ bs, Located p n b := by
      intro b hb
      obtain ⟨x,hx,rfl⟩ := List.mem_map.mp hb
      exact x.located dev p (q.slice_sparse prev.sparse x hx)
    have start : total bs Block.initial = total q.before (marked test) := by
      unfold bs
      rw [map_total,Read.before,flat_total]
      exact sum_equal _ (fun b _ => b.input_flag dev test)
    have finish : total ((bs.map (second readPhase))) Block.final =
        total (q.after dev) (marked test) := by
      unfold bs
      rw [map_total,map_total,Read.after,flat_total]
      exact sum_equal _ (fun b _ => b.output_flag dev test)
    change Reads R p (n+1) (total (q.after dev) (marked test))
    rw [← finish]
    exact .read bs readPhase norm cells (by rw [start]; exact ih)

end
end Fastpq.Security.Purified
