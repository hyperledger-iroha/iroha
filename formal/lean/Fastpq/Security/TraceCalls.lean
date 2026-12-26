import Fastpq.Security.MerkleExecution

/-! Produce the callback trace of the translated multiproof scan.
The input specifies worker widths and a sequence of worker ordinals.
After the last ordinal the remaining workers drain in slot order. Every
schedule emits the same calls with multiplicity, even if an ordinal
refers to a worker that has already finished. -/

-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_tree(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn authenticate(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(
-- Rust: crates/fastpq_prover/src/backend/merkle_multiproof.rs::fn verify_parallel_with<
-- Rust: crates/fastpq_prover/src/backend/merkle_multiproof.rs::fn reconstruct<

namespace Fastpq.Security.TraceCalls
open Oracle OracleStep VerifierSchedule VerifierLog MerkleExecution

/-- Tree ordinal, level and number of jobs determine a chunk width
(minus one) and the interleaving of the worker callbacks. -/
abbrev Scheduler := Nat → Nat → Nat → Option (Nat × List Nat)

private theorem ordered (workers : List Table) : Drain workers workers.flatten := by
  have aux (before ws : List Table) (empty : before.flatten = []) :
      Drain (before ++ ws) ws.flatten := by
    induction ws generalizing before with
    | nil => exact .done (by rw [List.append_nil,empty])
    | cons lane ws ih =>
      induction lane with
      | nil =>
        have h := ih (before ++ [[]]) (by simp [empty])
        simpa using h
      | cons x xs tail => exact .emit tail
  exact aux [] workers rfl

def interleave : List Nat → List Table → Table
  | [], ws => ws.flatten
  | i::is, ws =>
    match ws.drop i with
    | (x::xs)::rest => x :: interleave is (ws.take i ++ xs::rest)
    | _ => interleave is ws

theorem drain (turns : List Nat) (ws : List Table) : Drain ws (interleave turns ws) := by
  induction turns generalizing ws with
  | nil => exact ordered ws
  | cons i is ih =>
    rw [interleave]
    split
    · next x xs rest eq =>
      have h : Drain (ws.take i ++ (x::xs)::rest)
          (x :: interleave is (ws.take i ++ xs::rest)) := .emit (ih _)
      rwa [← eq,List.take_append_drop] at h
    · exact ih _

variable (scheduler : Scheduler) (id ctx : Nat) (t : Tree)

def emit (level : Nat) (xs before after : List Nat) : Table :=
  let js := jobs xs
  let ss := siblings t level js ++ after
  match scheduler id level js.length with
  | none => (chunk ctx t level js ss).getD []
  | some (w,turns) =>
    let workers := schedule ctx t level before.length (before ++ ss) w 0 [] js
    interleave turns (workers.getD [])

theorem emitted (level : Nat) (xs before after : List Nat) :
    Level ctx t level xs before after (emit scheduler id ctx t level xs before after) := by
  unfold emit
  dsimp only
  split
  · apply Level.serial
    rw [chunk_ok ctx t level _ _ (scan xs).2]
    rfl
  · next w turns h =>
    obtain ⟨out,eq,_⟩ := schedule_ok ctx t level before after w 0 [] (jobs xs)
      (scan xs).2 (by simp)
    rw [List.nil_append,List.append_assoc] at eq
    rw [eq]
    exact .parallel (by rw [List.append_assoc]; exact eq) (drain turns out)

def lift : Nat → Nat → List Nat → List Nat → Table
  | 0, _, _, _ => []
  | h+1, l, xs, before =>
    let js := jobs xs
    let after := stream t h (l+1) (indices js)
    emit scheduler id ctx t l xs before after ++
      lift h (l+1) (indices js) (before ++ siblings t l js)

theorem lifted (h l : Nat) (xs before : List Nat) :
    Upper ctx t h l xs before (lift scheduler id ctx t h l xs before) := by
  induction h generalizing l xs before with
  | zero => exact .root
  | succ h ih => exact .step (emitted scheduler id ctx t l xs _ _) (ih _ _ _)

def tree (h : Nat) (xs : List Nat) : Table :=
  xs.map (leaf ctx t) ++ lift scheduler id ctx t h 0 xs []

theorem opened (h : Nat) (xs : List Nat) :
    Opening ctx t h xs (tree scheduler id ctx t h xs) :=
  ⟨_, lifted scheduler id ctx t h 0 xs [], rfl⟩

variable {K : Type} (ts : Nat → Tree)

def rounds : Nat → List (QueryPaths.Frame K) → Table
  | _, [] => []
  | j, r::rs => tree scheduler (j+2) ctx (ts j) r.width.log2 r.indices ++ rounds (j+1) rs

theorem layers (j : Nat) (rs : List (QueryPaths.Frame K)) :
    Layers ctx ts j rs (rounds scheduler ctx ts j rs) := by
  induction rs generalizing j with
  | nil => exact .done
  | cons r rs ih => exact .step (opened scheduler (j+2) ctx (ts j) _ _) (ih _)

def record (s : Attempt K) (q : Receipt) : Table :=
  links s.context s.proof.oodPayload q.prior.links ++
    [(draw s.context q.prior.links,q.final)] ++
    tree scheduler 0 s.context s.trees.row 23 q.queries ++
    tree scheduler 1 s.context s.trees.quotient 23 q.queries ++
    duplicate s.context s.trees.last ++ rounds scheduler s.context s.trees.fri 0 s.chain.frames

theorem execution (s : Attempt K) (q : Receipt) :
    MerkleExecution.Execution s q (record scheduler s q) :=
  ⟨_,_,_,opened scheduler 0 _ _ _ _,opened scheduler 1 _ _ _ _,layers scheduler _ _ _ _,rfl⟩

end Fastpq.Security.TraceCalls
