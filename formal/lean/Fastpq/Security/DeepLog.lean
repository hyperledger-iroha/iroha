import Fastpq.Security.MerkleExecution
import Fastpq.Security.DeepInputs
import Fastpq.Security.DeepTerminal

/-! Derive the authenticated input rows and terminal vector from a logged
multiproof. The label, decoder and computation equations refer to the
supplied payloads. There is no hypothesis about recovering the payloads
from a partial oracle table, and no condition on unqueried leaves. -/

-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_tree(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn authenticate(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn check_terminal_degree(
-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::fn check_ood(

namespace Fastpq.Security.DeepLog
open Lean.Grind Oracle OracleStep OpeningPrivacy FixedView FixedColumnGeometry FixedAirInputs
open DeepReader VerifierLog VerifierSchedule
open QuerySampler (modulus)
noncomputable section
variable {A B K : Type} {ctx : Nat} {log d : Table} {i h : Nat} {xs : List Nat}
  {t : VerifierLog.Tree} {key : LeafReader.Key} {l : Link} {decode : Nat → Option A}
  {v : A}

structure Read (t : VerifierLog.Tree) (h i : Nat) (key : LeafReader.Key)
    (decode : Nat → Option A) (v : A) : Prop where
  pos : key.pos = t.pos 0 i
  path : key.path = route t h 0 i []
  value : decode (t.payload i) = some v

theorem authenticated (hit : i ∈ xs) (bound : i < 2^h)
    (seen : opening ctx t h xs ⊆ d) (root : l.root = t.digest h 0)
    (read : Read t h i key decode v) : Opened ctx d l key decode v := by
  refine ⟨t.payload i,?_,read.value⟩
  rw [read.pos,read.path,root]
  exact VerifierLog.authenticated ctx t hit bound seen

/-- The last log calls the parent with the same digest twice. This case
does not require a separate sibling position in the tree. -/
theorem terminal_read (seen : VerifierLog.terminal ctx t ⊆ d)
    (root : l.root = t.digest 1 0) (read : Read t 1 0 key decode v) :
    Opened ctx d l key decode v := by
  refine ⟨t.payload 0,?_,read.value⟩
  rw [read.pos,read.path,root]
  have parent : (.parent ctx (t.pos 1 0) (t.digest 0 0) (t.digest 0 0),t.digest 1 0) ∈ d :=
    seen (.tail _ (.head _))
  exact .left parent (.leaf (seen (.head _)))

variable {s : Attempt K} {q : Receipt}

structure Seen (s : Attempt K) (q : Receipt) (d : Table) : Prop where
  rows : opening s.context s.trees.row 23 q.queries ⊆ d
  pairs : opening s.context s.trees.quotient 23 q.queries ⊆ d
  last : VerifierLog.terminal s.context s.trees.last ⊆ d
  fri : layers s.trees.fri s.context 0 s.chain.frames ⊆ d

theorem seen (execution : MerkleExecution.Execution s q log) (sub : log ⊆ d) :
    Seen s q d := by
  have all := List.Subset.trans (MerkleExecution.permutation execution).symm.subset sub
  have parts {x y : Table} (h : x ++ y ⊆ d) : x ⊆ d ∧ y ⊆ d :=
    ⟨List.Subset.trans (List.subset_append_left ..) h,
      List.Subset.trans (List.subset_append_right ..) h⟩
  unfold calls at all
  obtain ⟨rest,fri⟩ := parts all
  obtain ⟨rest,last⟩ := parts rest
  obtain ⟨rest,pairs⟩ := parts rest
  exact ⟨(parts rest).2,pairs,last,fri⟩

variable [Field B] [Field K] [IsCharP B modulus] [IsCharP K modulus] [DecidableEq K]
  {g : K} (keys : Keys) (dec : Decoders B K) (m : Map B K) (pub : Nat → PublicData K)

/-- Equations on tree digests, payload labels and the two computations
made by the host, independent of all oracle table extensions. -/
structure Inputs (s : Attempt K) (q : Receipt)
    (a : DeepDraws.Decoded g s.context q.prior.links q.prior.responses) : Prop where
  firstRoot : s.proof.row = s.trees.row.digest 23 0
  secondRoot : s.proof.quotient = s.trees.quotient.digest 23 0
  finalRoot : s.proof.fri 5 = s.trees.last.digest 1 0
  position : keys.ood.pos = 5
  direct : keys.ood.path = []
  input : ∃ o : OodAnswers K, dec.ood s.proof.oodPayload = some o ∧
    DeepInputs.Callback m pub (q := q) s.base a o ∧
    ∀ i ∈ q.queries, ∀ hi : i < 8388608, ∃ (row : Fin 301 → B) (r : DeepTables.Pair K),
      Read s.trees.row 23 i (keys.row ⟨i,hi⟩) dec.row row ∧
      Read s.trees.quotient 23 i (keys.pair ⟨i,hi⟩) dec.pair r ∧
      s.chain.valueAt i = r.mask + CompositionView.batched a.z (m.apply (rotation : B)*a.z)
        a.lam ((DeepVerifier.start m).position i) (fun j => m.apply (row j)) (r.low,r.high) o
  final : ∃ v, Read s.trees.last 1 0 keys.terminal dec.terminal v ∧
    s.chain.terminal = List.ofFn v
  degree : s.chain.degree = DeepTerminal.check s.chain.terminal

theorem recover (a : DeepDraws.Decoded g s.context q.prior.links q.prior.responses)
    (accepted : Accepted s.context log s.proof (WalkRefinement.owners s.base s.chain) q)
    (sub : log ⊆ d) (unique : (d.map output).Nodup)
    (callsSeen : Seen s q d) (info : Inputs keys dec m pub s q a) :
    let read := reader keys dec
    HonestVerifier.oodAccepts (AirNumerator.compiledAir (pub s.context).ledger
      (pub s.context).statement a.alpha ((pub s.context).checker m))
      a.z (read.opened (LeafReader.fixed s.context d a.l3)) = true ∧
    (∀ i ∈ q.queries, s.chain.valueAt i = DeepReceipt.source m read d a i) ∧
    s.chain.terminal = DeepPaths.vector (read.terminal (LeafReader.fixed s.context d a.l9)) ∧
    (s.chain.degree = true → Algebra.Terminal.accepts (Geometry.terminalDomain K)
      (read.terminal (LeafReader.fixed s.context d a.l9))) := by
  obtain ⟨row,pair,_,_,_,_,_,_,last⟩ := DeepDraws.roots accepted.history a
  obtain ⟨o,raw,callback,entries⟩ := info.input
  have ood := DeepInputs.committed keys dec (q := q) a accepted.history sub
    info.position info.direct raw
  have starts : DeepInputs.Starts keys dec m (q := q) d a s.chain o := by
    intro i hit
    have bound : i < 8388608 := (QuerySampler.accepted_geometry accepted.query).2.2 i hit
    obtain ⟨v,r,rv,rp,eq⟩ := entries i hit bound
    exact ⟨bound,v,r,authenticated hit bound callsSeen.rows (row.trans info.firstRoot) rv,
      authenticated hit bound callsSeen.pairs (pair.trans info.secondRoot) rp,eq⟩
  obtain ⟨check,initial⟩ := DeepInputs.inputs keys dec m pub (q := q) a unique
    accepted.checked ood callback starts
  obtain ⟨v,hv,same⟩ := info.final
  have term := terminal_read callsSeen.last (last.trans info.finalRoot) hv
  exact ⟨check,initial,DeepTerminal.terminal unique keys dec s.chain term same,
    DeepTerminal.degree unique keys dec s.chain term same info.degree⟩

end
end Fastpq.Security.DeepLog
