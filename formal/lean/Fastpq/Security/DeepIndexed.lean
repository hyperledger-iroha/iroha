import Fastpq.Security.DeepTables
import Fastpq.Security.DeepProtocol

/-! Ideal binding with finite tables in the verifier's leaf order.
The strategy chooses every table and can react to every earlier raw tape.
The normalized verifier reads the indexed rows, quotient and mask triples,
ordered fibers and 128-cell terminal. No polynomial producers are required. -/

-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn authenticate(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn check_terminal_degree(
-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::const FRI_LENGTHS:
-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::const FRI_ARITIES:
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::fn decode(&self)

namespace Fastpq.Security.DeepIndexed
open Lean.Grind FixedView FixedAirInputs OpeningPrivacy QueryPathsAlgebra
open QuerySampler (modulus)
attribute [local instance] Semiring.natCast
noncomputable section
open scoped Classical
variable {B K : Type} [Field K]

abbrev Prefix := List (List Nat)

def stage (h : Prefix) (ok : h.length < 5) : Stage := DeepFolds.stages[h.length]'ok

/-- Before the first beta the history is empty. Every new draw adds one
raw tape, so exactly the relevant table is fixed at that point. -/
structure Plan (K : Type) where
  proceed : Prefix → Bool
  table : (h : Prefix) → (ok : h.length < 5) → DeepTables.Table (stage h ok) K
  terminal : Prefix → Fin 128 → K
  openAt : Prefix → List Nat → Nat → DeepPaths.Opening K

structure Disclosure (K : Type) where
  opened : OodAnswers K
  plan : List Nat → K → Plan K

structure Commitment (K : Type) where
  pairs : DeepTables.Pairs K
  disclose : List Nat → K → Option (Disclosure K)

structure Strategy (B K : Type) where
  rows : DeepTables.Rows B
  commit : List Nat → (Fin 923 → K) → Option (Commitment K)

def plan (p : Plan K) : DeepFolds.Plan K where
  proceed := p.proceed
  word h := if ok : h.length < 5 then DeepTables.word (stage h ok) (p.table h ok) else fun _ => 0
  terminal h j := if ok : j < 128 then p.terminal h ⟨j,ok⟩ else 0
  openAt := p.openAt

def disclosure (a : Disclosure K) : DeepProtocol.Disclosure K :=
  ⟨a.opened,fun raw r => plan (a.plan raw r)⟩

def commitment (c : Commitment K) : DeepProtocol.Commitment K :=
  let data := DeepTables.commit c.pairs (fun _ _ => none)
  ⟨data.quotient,data.mask,fun raw z => (c.disclose raw z).map disclosure⟩

def strategy (p : Strategy B K) : DeepProtocol.Strategy B K :=
  ⟨DeepTables.row p.rows,fun raw a => (p.commit raw a).map commitment⟩

/-- The verifier's terminal comparison sees precisely the supplied vector. -/
theorem terminal_vector (p : Plan K) (h : Prefix) :
    DeepPaths.vector ((plan p).terminal h) = List.ofFn (p.terminal h) := by
  apply List.ext_getElem (by rw [DeepPaths.vector,List.length_map,List.length_range,List.length_ofFn])
  intro j _ hj
  rw [List.length_ofFn] at hj
  simp only [DeepPaths.vector,List.getElem_map,List.getElem_range,plan,dif_pos hj,
    List.getElem_ofFn]

variable [IsCharP K modulus]

theorem leaf (p : Plan K) (h : Prefix) (ok : h.length < 5) (j : Fin (stage h ok).width) :
    (nodes (stage h ok) j.val).map ((plan p).word h) = List.ofFn (p.table h ok j) := by
  simp only [plan,dif_pos ok,DeepTables.leaf]

/-- At bounded group indices, authentication in the binding game checks
the supplied predicate and equality of each reconstructed vector to its
indexed leaf. This includes every coordinate omitted in transmission. -/
theorem pinned (p : Plan K) (h : Prefix) (ok : h.length < 5)
    (β : K) (op : DeepPaths.Opening K) (batch : QueryPaths.Leaves K)
    (bounds : ∀ e ∈ batch, e.1 < (stage h ok).width) :
    (DeepPaths.frame (stage h ok) ((plan p).word h) β op).authenticate batch = true ↔
      op.authenticate batch = true ∧
      ∀ e ∈ batch, ∃ hg, e.2 = List.ofFn (p.table h ok ⟨e.1,hg⟩) := by
  simp only [DeepPaths.frame,oracle,Bool.and_eq_true,List.all_eq_true,decide_eq_true_eq]
  apply and_congr_right
  intro _
  constructor
  · intro same e mem
    exact ⟨bounds e mem,(same e mem).trans (leaf p h ok ⟨_,bounds e mem⟩)⟩
  · intro read e mem
    obtain ⟨lt,eq⟩ := read e mem
    exact eq.trans (leaf p h ok ⟨_,lt⟩).symm

/-- A successful verifier round supplies the index bounds in `pinned`
itself, because the preflight indices are residues modulo the width. -/
theorem round_pinned [DecidableEq K] (p : Plan K) (h : Prefix) (ok : h.length < 5)
    (β : K) (op : DeepPaths.Opening K) (known : QueryPaths.Samples K) :
    let frame := DeepPaths.frame (stage h ok) ((plan p).word h) β op
    let batch := QueryPaths.leaves frame.indices (QueryPaths.expand frame known)
    QueryPaths.roundOK frame known = true →
      op.authenticate batch = true ∧
      ∀ e ∈ batch, ∃ hg, e.2 = List.ofFn (p.table h ok ⟨e.1,hg⟩) := by
  intro frame batch good
  simp only [QueryPaths.roundOK,Bool.and_eq_true,decide_eq_true_eq] at good
  have bounds : ∀ e ∈ batch, e.1 < (stage h ok).width := by
    intro e he
    obtain ⟨i,hi,rfl⟩ := List.mem_map.mp he
    rw [good.1.1.1.2.2] at hi
    obtain ⟨a,_,rfl⟩ := QueryPaths.mem_groups.mp hi
    exact Nat.mod_lt _ (stage h ok).widthPos
  exact (pinned p h ok β op batch bounds).mp good.2

variable [Field B] [IsCharP B modulus]

/-- Recover the exact initial lookup used in the continuation of a
disclosed OOD answer. The source commitments precede both z and lambda. -/
theorem initial_value (m : Map B K) (p : Strategy B K) (c : Commitment K)
    (z zNext : K) (o : OodAnswers K) (r : K) (i : Fin 8388608) :
    let cp := commitment c
    let w := DeepVerifier.join (fun x j => m.apply ((strategy p).row x j))
      ⟨cp.quotient,cp.mask,fun _ _ => none⟩
    let x := (DeepVerifier.start m).position i.val
    DeepColumns.value w z zNext o r x =
      (c.pairs i).mask + CompositionView.batched z zNext r x
        (fun j => m.apply (p.rows i j)) ((c.pairs i).low,(c.pairs i).high) o :=
  DeepTables.initial_value m p.rows c.pairs (fun _ _ => none) (fun _ _ => none) z zNext o r i

variable [DecidableEq K]

def experiment (m : Map B K) (d : PublicData K) (g : K)
    (s : List Nat → Option (Strategy B K)) : History :=
  DeepProtocol.experiment m d g (fun raw => (s raw).map strategy)

/-- No hypotheses on the prover's indexed tables or answer functions.
The coding theorem concerns the four larger domains. Merkle binding and
Fiat-Shamir interpretation are outside this interactive experiment. -/
theorem soundness (m : Map B K) (sizes : FieldSizes B K) (d : PublicData K)
    (bad : ¬ Compiled.Satisfiable m d) {g : K} (root : g^4 = 7)
    (agreement : Agreement.Correlated (Tapes.canonical 4 (Tapes.fp4 g)))
    (s : List Nat → Option (Strategy B K)) :
    Game.prob (experiment m d g s) < 1/2^198 :=
  DeepProtocol.soundness m sizes d bad root agreement (fun raw => (s raw).map strategy)

end
end Fastpq.Security.DeepIndexed
