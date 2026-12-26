import Fastpq.Security.DeepReplay

/-! Forward execution of the reconstructed q77 transcript. Each successful
decoder result advances by exactly one commitment. The terminal step
uses the full affine test and a successful opening on the final tape. -/

-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn check_terminal_degree(
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn commit_digest(
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::fn decode(&self)

namespace Fastpq.Security.DeepExecution
open Lean.Grind Oracle OracleStep DeepReplay DeepScript DeepPaths QueryPathsAlgebra
open LeafReader (Message fixed)
open VerifierSchedule (unpackWords)
open DecoderRefinement (roundWords)
open QuerySampler (modulus)
noncomputable section
open scoped Classical

def At (p : Nat → Program) (ctx : Nat) (d : Table) (ls : List Link) (y : Nat)
    (s : Program) : Prop := ∃ c, atPrefix p ctx d ls = some c ∧ c y = s

variable {p : Nat → Program} {ctx : Nat} {d : Table} {ls : List Link} {l : Link}

theorem start (p : Nat → Program) (ctx : Nat) (d : Table) (y : Nat) :
    At p ctx d [] y (p ctx) := ⟨_,rfl,rfl⟩

theorem append_link {n : Nat} {e : Message → Prop} {next : Message → List Nat → Program}
    (atDraw : At p ctx d ls l.raw (.draw n e next))
    (dim : n = roundWords (ls.length+2)) (valid : e (fixed ctx d l)) (y : Nat) :
    At p ctx d (l::ls) y (next (fixed ctx d l) (unpackWords n y)) := by
  obtain ⟨prev,before,here⟩ := atDraw
  refine ⟨fun j => next (fixed ctx d l) (unpackWords n j),?_,rfl⟩
  unfold atPrefix at before ⊢
  rw [List.map_cons,replay,List.length_map,before]
  change DeepReplay.advance (roundWords (ls.length+2)) (fixed ctx d l) (prev l.raw) = _
  rw [here,DeepReplay.advance,if_pos ⟨dim,valid⟩,← dim]

theorem field_step {A : Type} {coins : List A} {n : Nat} {e : Message → Prop}
    {draw : Draw coins} {next : Message → A → Program}
    (atDraw : At p ctx d ls l.raw (.draw n e (fun m => DeepScript.decode draw (next m))))
    (dim : n = roundWords (ls.length+2)) (valid : e (fixed ctx d l)) {y : Nat} {a : A}
    (eq : draw.decode (unpackWords n y) = some a) :
    At p ctx d (l::ls) y (next (fixed ctx d l) a) := by
  have hit := append_link atDraw dim valid y
  rw [DeepScript.decode,eq] at hit
  exact hit

variable {K : Type} [Field K] [IsCharP K modulus] {g : K} {read : Layers Message K}
  {source : Nat → K} {pre : Frames K}

theorem fold_step {s : Stage} {ss : List Stage}
    (atDraw : At p ctx d ls l.raw (fri g read source (s::ss) pre))
    (dim : 10 = roundWords (ls.length+2)) {y : Nat} {β : K}
    (eq : (Tapes.scalar (Tapes.fp4 g)).decode (unpackWords 10 y) = some β) :
    At p ctx d (l::ls) y (fri g read source ss
      (DeepPaths.append pre s (read.word s (fixed ctx d l)) β)) := by
  rw [fri] at atDraw
  exact field_step (next := fun msg t => fri g read source ss
    (DeepPaths.append pre s (read.word s msg) t)) atDraw dim trivial eq

theorem finish (atDraw : At p ctx d ls l.raw (fri g read source [] pre))
    (dim : 93 = roundWords (ls.length+2)) (y : Nat)
    (degree : Algebra.Terminal.accepts (Geometry.terminalDomain K) (read.terminal (fixed ctx d l)))
    (check : ∃ op, QueryPaths.verifyQ77 (unpackWords 93 y) source (pre op)
      (vector (read.terminal (fixed ctx d l))) = true) :
    Accepts p ctx d (l::ls) y := by
  rw [fri] at atDraw
  obtain ⟨cursor,ok,step⟩ := append_link atDraw dim degree y
  exact ⟨cursor,_,ok,step,check⟩

end
end Fastpq.Security.DeepExecution

