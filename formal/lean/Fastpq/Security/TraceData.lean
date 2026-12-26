import Fastpq.Security.WireReceipt
import Fastpq.Security.TraceCalls

/-! Assemble one verifier attempt from decoded openings and the digest
registers of a run. The payload of each FRI leaf is the expanded fiber of
the same frame used for incoming comparisons and for the CPU butterfly.
No expanded leaves, folded samples, challenges, callback predicates or
arithmetic outputs are fields of the input. -/

-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn authenticate(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(
-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::fn check_ood(
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::fn plans_for(
-- Rust: crates/fastpq_prover/src/backend/fri_fold.rs::fn fold_coset(
-- Rust: crates/fastpq_prover/src/backend/deep_proof/fri_values.rs::fn expand(&self,

namespace Fastpq.Security.VerifierTrace
open Lean.Grind FieldRealization DeepWire DeepGeometry QueryPaths QueryPathsAlgebra
open FixedAirInputs FixedColumnGeometry FixedView
open VerifierLog (Attempt Tree Trees)
open VerifierSchedule (Owners Proof Receipt Typed)
open DeepFrames (nextBatch)
noncomputable section

abbrev Digest := Nat → Nat → Nat

structure Compressed where
  indices : List Nat
  payload : Nat → List Extension
  digest : Digest
  root : Nat

/-- After preflight, the sorted indices key the corresponding rows and
pairs. The digest registers include the supplied siblings. The trace
checks each hash input and output at every reached position. -/
structure Input where
  ctx : Nat
  queries : List Nat
  row : Nat → Fin 301 → Base
  pair : Nat → DeepTables.Pair Extension
  ood : OodAnswers Extension
  terminal : Fin 128 → Extension
  rowRoot : Nat
  pairRoot : Nat
  lastRoot : Nat
  rowHash : Digest
  pairHash : Digest
  lastHash : Digest
  fri : Nat → Compressed
  scheduler : TraceCalls.Scheduler

structure Scalars where
  z : Extension
  lam : Extension
  β0 : Extension
  β1 : Extension
  β2 : Extension
  β3 : Extension
  β4 : Extension

def read (g : Extension) (q : Receipt) : Scalars :=
  match q.prior.responses.reverse.map (List.map (Tapes.fp4 g)) with
  | [[],_,[z],[lam],[b0],[b1],[b2],[b3],[b4]] => ⟨z,lam,b0,b1,b2,b3,b4⟩
  | _ => ⟨0,0,0,0,0,0,0⟩

def Input.proof (x : Input) : Proof :=
  ⟨x.rowRoot,x.pairRoot,DeepPayload.ood.encode x.ood,
    fun j => if j = 5 then x.lastRoot else (x.fri j).root⟩

def Input.roots (x : Input) : Bool :=
  decide (x.rowRoot = x.rowHash 23 0 ∧ x.pairRoot = x.pairHash 23 0 ∧
    x.lastRoot = x.lastHash 1 0)

def frame (s : Stage) (β : Extension) (c : Compressed) : Frame Extension :=
  ⟨(oracle s [] β (fun _ => decide (c.digest s.width.log2 0 = c.root))).toRound,
    c.indices,c.payload⟩

def frames (x : Input) (a : Scalars) : List (Frame Extension) :=
  [frame s₀ a.β0 (x.fri 0),frame s₁ a.β1 (x.fri 1),frame s₂ a.β2 (x.fri 2),
    frame s₃ a.β3 (x.fri 3),frame s₄ a.β4 (x.fri 4)]

def vector (n : Nat) (xs : List Extension) (i : Fin n) := xs[i.val]?.getD 0

def branch (p : Labels) (s : Stage) (β : Extension) (c : Compressed)
    (known : Samples Extension) : Tree where
  pos := p.fri s
  payload j := (DeepPayload.group s).encode
    (vector s.arity (WalkRefinement.reconstruct (frame s β c) known j))
  digest := c.digest

private theorem vector_is {n : Nat} {xs : List Extension} (len : xs.length = n) :
    xs = List.ofFn (vector n xs) := by
  subst n
  have h : vector xs.length xs = xs.get := by
    funext i
    simp only [vector,List.getElem?_eq_getElem i.isLt,Option.getD_some]
    rfl
  rw [h]
  exact List.ofFn_getElem.symm

theorem authenticated (p : Labels) (s : Stage) (β : Extension) (c : Compressed)
    {known : Samples Extension} (ok : roundOK (frame s β c) known = true) :
    Layer p (branch p s β c known) c.root s β (frame s β c) known := by
  simp only [roundOK,Bool.and_eq_true,List.all_eq_true,decide_eq_true_eq,beq_iff_eq] at ok
  have same : decide (c.digest s.width.log2 0 = c.root) = true := ok.2
  refine ⟨rfl,rfl,rfl,rfl,of_decide_eq_true same,?_⟩
  intro j hj
  obtain ⟨e,_,eq⟩ := mem_groups.mp (ok.1.1.1.2.2 ▸ hj :
    j ∈ groups (frame s β c).width known)
  refine ⟨eq ▸ Nat.mod_lt _ s.widthPos,_,vector_is (ok.1.1.2 j hj),?_⟩
  simp only [branch,WalkRefinement.expand_eq]

variable (v : Verifier.Profile Base Extension) (p : Labels) (pub : Nat → PublicData Extension)
  (x : Input) (a : Scalars)

def value (i : Nat) : Extension :=
  let pair := x.pair i
  let next := v.m.apply (rotation : Base) * a.z
  let point := (DeepVerifier.start v.m).position i
  let atPoint := CompositionEvaluation.optimizedValue a.z next point a.lam
    (fun j => v.m.apply (x.row i j)) x.ood.current x.ood.next (pair.low,pair.high) x.ood.quotient
  atPoint * a.lam + pair.mask

def trees (qs : List Nat) : Trees where
  row := ⟨p.row,fun i => DeepPayload.row.encode (x.row i),x.rowHash⟩
  quotient := ⟨p.pair,fun i => DeepPayload.quotient.encode (x.pair i),x.pairHash⟩
  last := ⟨p.last,fun _ => DeepPayload.terminal.encode x.terminal,x.lastHash⟩
  fri :=
    let k₀ := qs.map (fun i => (i,value v x a i))
    let k₁ := nextBatch k₀ (frame s₀ a.β0 (x.fri 0))
    let k₂ := nextBatch k₁ (frame s₁ a.β1 (x.fri 1))
    let k₃ := nextBatch k₂ (frame s₂ a.β2 (x.fri 2))
    let k₄ := nextBatch k₃ (frame s₃ a.β3 (x.fri 3))
    fun
    | 0 => branch p s₀ a.β0 (x.fri 0) k₀
    | 1 => branch p s₁ a.β1 (x.fri 1) k₁
    | 2 => branch p s₂ a.β2 (x.fri 2) k₂
    | 3 => branch p s₃ a.β3 (x.fri 3) k₃
    | _ => branch p s₄ a.β4 (x.fri 4) k₄

def owners (complete : Bool) : Owners where
  plans qs := decide (qs = x.queries)
  geometry := true
  ood := DeepOOD.ood v.m (pub x.ctx) v.g x.ood
  authenticate := x.roots
  chains _ _ _ _ _ := complete

def build (qs : List Nat) (complete : Bool) : Attempt Extension where
  context := x.ctx
  proof := x.proof
  base := owners v pub x complete
  chain := TerminalSource.chain (value v x a) (frames x a) (List.ofFn x.terminal)
  trees := trees v p x a qs

private theorem value_eq (i : Nat) :
    value v x a i = (x.pair i).mask + CompositionView.batched a.z
      (v.m.apply (rotation : Base)*a.z) a.lam ((DeepVerifier.start v.m).position i)
      (fun j => v.m.apply (x.row i j)) ((x.pair i).low,(x.pair i).high) x.ood := by
  unfold value CompositionView.batched
  rw [AddCommMonoid.add_comm,CommSemiring.mul_comm _ a.lam]

private theorem gates (qs : List Nat) (complete : Bool) (q : Receipt)
    (ok : VerifierSchedule.gate (WalkRefinement.owners (owners v pub x complete)
      (build v p pub x a qs complete).chain) q.prior.responses q.queries = true) :
    x.roots = true ∧ complete = true := by
  unfold VerifierSchedule.gate at ok
  split at ok
  · simp only [WalkRefinement.owners,owners,Bool.and_eq_true] at ok
    exact ⟨ok.1.2,ok.2.1⟩
  · contradiction

set_option maxRecDepth 1536 in
theorem checked {q : Receipt} {complete : Bool} {log : Oracle.Table} (typed : Typed log)
    (ok : DeepEndToEnd.verifyAttempt
      (build v p pub x (read v.g q) q.queries complete) log = some q)
    (exec : complete = true → MerkleExecution.Execution
      (build v p pub x (read v.g q) q.queries complete) q log) :
    DeepEndToEnd.Logged v (keys p) DeepPayload.decoders pub
      (build v p pub x (read v.g q) q.queries complete) q log := by
  have path := VerifierSchedule.accepted typed ok
  obtain ⟨b⟩ := DeepDraws.of_accepted v.g path
  have raw : read v.g q = ⟨b.z,b.lam,b.β0,b.β1,b.β2,b.β3,b.β4⟩ := by
    rw [read,b.responses]
  rw [raw] at path ok exec ⊢
  let challenge : Scalars := ⟨b.z,b.lam,b.β0,b.β1,b.β2,b.β3,b.β4⟩
  have gate := gates v p pub x challenge q.queries complete q path.checked
  have roots := gate.1
  rw [Input.roots,decide_eq_true_eq] at roots
  have valid := (WalkRefinement.accepted typed ok).2.1
  rw [verifyQ77,path.query,Bool.and_eq_true] at valid
  have walk := valid.2
  simp only [build,TerminalSource.chain,frames,QueryPaths.verify,Bool.and_eq_true] at walk
  refine DeepWire.logged v p pub b (exec gate.2) ?_ rfl ?_
  · refine ⟨roots.1,roots.2.1,roots.2.2,rfl,rfl,rfl,⟨x.ood,rfl,rfl,?_⟩,⟨x.terminal,rfl,rfl⟩,rfl⟩
    intro i _
    refine ⟨x.row i,x.pair i,rfl,rfl,?_⟩
    simp only [build,TerminalSource.chain]
    rw [value_eq]
  · exact ⟨authenticated p _ _ _ walk.1,authenticated p _ _ _ walk.2.1,
      authenticated p _ _ _ walk.2.2.1,authenticated p _ _ _ walk.2.2.2.1,
      authenticated p _ _ _ walk.2.2.2.2.1⟩

end
end Fastpq.Security.VerifierTrace
