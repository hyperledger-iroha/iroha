import Fastpq.Security.CounterExecution
import Fastpq.Security.MerkleExecution

/-! Count the jobs assigned to each Merkle level. Feed the resulting
work records and live vector lengths through the linked update blocks. -/

-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn authenticate(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_tree(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(
-- Rust: crates/fastpq_prover/src/backend/merkle_multiproof.rs::struct MultiproofWork {

namespace Fastpq.Security.CounterWork
open CounterMachine CounterExecution MerkleExecution
open ReportExecution (wrap)
set_option maxRecDepth 16384
set_option maxHeartbeats 150000

def layers : Nat → List Nat → List Job
  | 0,_ => []
  | h+1,xs => jobs xs ++ layers h (indices (jobs xs))

theorem job_count (h : Nat) (xs : List Nat) :
    (layers h xs).length = FrontierCount.hashes h xs := by
  induction h generalizing xs with
  | zero => rfl
  | succ h ih =>
    have eq := congrArg List.length (scan xs).1
    simp only [indices,List.length_map] at eq
    rw [layers,List.length_append,ih,(scan xs).1,eq,FrontierCount.hashes]

def planned (pad : UInt64) (h : Nat) (xs : List Nat) : Option Nat := do
  let js := layers h xs
  let t ← merkle pad xs.length (js.filter (!·.paired)).length js.length xs.length
  let some [p] := t.payload | none
  return p

theorem planned_eq (pad : UInt64) (h : Nat) (xs : List Nat) :
    planned pad h xs = some (FrontierCount.hashes h xs) := by
  unfold planned
  dsimp only
  rw [parent_field,job_count]
  rfl

/-- Rust plans a single leaf as one parent, without a sibling. -/
def terminal (pad : UInt64) : Option Nat := do
  let t ← merkle pad 1 0 1 1
  let some [p] := t.payload | none
  return p

theorem terminal_eq (pad : UInt64) : terminal pad = some 1 := by
  rw [terminal,parent_field]
  rfl

def authenticate (pad : UInt64) (xs : List Nat) : Option Tuple := do
  let p ← planned pad 23 xs
  let (_, .num first) ← beginPair p | none
  let u ← planned pad 23 xs
  let (.num l, .num total) ← execute CounterImage.quotient 0 278
    (middle xs.length first xs.length u) totals | none
  let t ← terminal pad
  execute CounterImage.finishPair pad 449 (lastPair l total t) (output 2)

theorem addition {a b : Nat} (h : a+b < 2^64) : wrap a b = a+b :=
  Nat.mod_eq_of_lt h

theorem authenticated (pad : UInt64) (xs : List Nat)
    (l : 2*xs.length+1 < 2^64) (p : 2*FrontierCount.hashes 23 xs+1 < 2^64) :
    authenticate pad xs = some (tuple pad [2*xs.length+1,2*FrontierCount.hashes 23 xs+1]) := by
  let n := FrontierCount.hashes 23 xs
  have a : n+n+1 < 2^64 := by unfold n; omega
  have b : xs.length+xs.length+1 < 2^64 := by omega
  have m := observed (middle_trace xs.length n xs.length n)
  rw [addition (Nat.lt_of_succ_lt a),addition (Nat.lt_of_succ_lt b)] at m
  simp [Nat.not_lt.mpr (Nat.le_add_right _ _)] at m
  have f := observed (pair_trace pad (xs.length+xs.length) (n+n) 1)
  rw [addition a,addition b] at f
  simp [Nat.not_lt.mpr (Nat.le_add_right _ _)] at f
  simp only [authenticate,bind,planned_eq,terminal_eq,pair_spills,Option.bind_some]
  rewrite [m]
  simp only [Option.bind_some,Nat.two_mul]
  exact f

def edges : Nat → Counts → Option Counts
  | 0,c => some c
  | n+1,c => do
    let d ← (execute CounterImage.increment 0 952 (walk c) readCounts).join
    edges n d

theorem edges_eq (n : Nat) (c : Counts) (fits : c.checks+n < 2^64) :
    edges n c = some {c with checks := c.checks+n} := by
  induction n generalizing c with
  | zero => rfl
  | succ n ih =>
    have h := observed (increment_trace c)
    rw [addition (by omega)] at h
    simp [Nat.not_lt.mpr (Nat.le_add_right _ _)] at h
    rw [edges,h]
    change edges n ⟨c.checks+1,c.leaves,c.parents⟩ = _
    rw [ih _ (by dsimp; omega)]
    simp [Nat.add_assoc,Nat.add_comm 1]

theorem edge_overflow (c : Counts) (full : c.checks = 2^64-1) (n : Nat) :
    edges (n+1) c = none := by
  have h := observed (increment_trace c)
  rw [full] at h
  have carry : decide (wrap (2^64-1) 1 < 2^64-1) = true := by decide
  rw [carry] at h
  rw [edges,h]
  rfl

def addRound (c : Counts) (l p : Nat) : Option Counts :=
  (execute CounterImage.round 0 693 (layer c l p) readCounts).join

theorem round_eq (c : Counts) (l p : Nat) (hl : c.leaves+l < 2^64) (hp : c.parents+p < 2^64) :
    addRound c l p = some ⟨c.checks,c.leaves+l,c.parents+p⟩ := by
  have h := observed (layer_trace c l p)
  rw [addition hp,addition hl] at h
  simp [Nat.not_lt.mpr (Nat.le_add_right _ _)] at h
  rw [addRound,h]
  rfl

end Fastpq.Security.CounterWork
