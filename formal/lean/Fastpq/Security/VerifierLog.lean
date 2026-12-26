import Fastpq.Security.PurifiedReplay
import Fastpq.Security.WalkRefinement

/-! Appendix C.3. Construct the uncontracted calls at each successful
verifier receipt. The Merkle inputs include supplied siblings at their
positions. At a fixed height only the parents reached by the current
frontier are called, once per shared parent. Parallel workers may permute
the calls. The log and the challenge result determine the call count. -/

-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_tree(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn authenticate(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn commit_ood(
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn commit_digest(
-- Rust: crates/fastpq_prover/src/backend/merkle_multiproof.rs::pub(super) fn new(
-- Rust: crates/fastpq_prover/src/backend/merkle_multiproof.rs::fn verify_parallel_with<
-- Rust: crates/fastpq_prover/src/backend/merkle_multiproof.rs::fn reconstruct<
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::const GROUP_LEAVES:

namespace Fastpq.Security.VerifierLog
open Std Lean.Grind Oracle OracleStep VerifierSchedule FrontierCount
open FixedAirInputs
open QuerySampler (modulus)

/-- A tree's position labels encode its oracle, height and index. Digests
include siblings supplied by the proof. Unvisited positions are irrelevant. -/
structure Tree where
  pos : Nat → Nat → Nat
  payload : Nat → Nat
  digest : Nat → Nat → Nat

variable (ctx : Nat) (t : Tree)

def leaf (i : Nat) : Cell := (.leaf ctx (t.pos 0 i) (t.payload i),t.digest 0 i)

def parent (level i : Nat) : Cell :=
  (.parent ctx (t.pos (level+1) i) (t.digest level (2*i)) (t.digest level (2*i+1)),
    t.digest (level+1) i)

def upper : Nat → Nat → List Nat → Table
  | 0, _, _ => []
  | h+1, level, xs =>
    let ys := parents xs
    ys.map (parent ctx t level) ++ upper h (level+1) ys

def opening (h : Nat) (xs : List Nat) : Table := xs.map (leaf ctx t) ++ upper ctx t h 0 xs

theorem upper_length (h level : Nat) (xs : List Nat) :
    (upper ctx t h level xs).length = hashes h xs := by
  induction h generalizing level xs with
  | zero => rfl
  | succ h ih => simp only [upper,List.length_append,List.length_map,hashes,ih]

theorem opening_length (h : Nat) (xs : List Nat) :
    (opening ctx t h xs).length = tree h xs := by
  rw [opening,List.length_append,List.length_map,upper_length]; rfl

/-- Both children of a shared parent remain represented by its one output. -/
theorem ascend {xs : List Nat} {i : Nat} (hit : i ∈ xs) : i/2 ∈ parents xs := by
  fun_induction parents xs with
  | case1 => contradiction
  | case2 j => simpa using congrArg (· / 2) (List.mem_singleton.mp hit)
  | case3 j k xs paired ih =>
    rcases List.mem_cons.mp hit with rfl|tail
    · exact .head _
    rcases List.mem_cons.mp tail with rfl|rest
    · exact List.mem_cons.mpr (.inl (by omega))
    · exact .tail _ (ih rest)
  | case4 j k xs _ ih =>
    rcases List.mem_cons.mp hit with rfl|tail
    · exact .head _
    · exact .tail _ (ih tail)

def route : Nat → Nat → Nat → Route → Route
  | 0, _, _, path => path
  | h+1, level, i, path =>
    route h (level+1) (i/2) ((t.pos (level+1) (i/2),decide (i%2 = 1)) :: path)

theorem route_length (h level i : Nat) (path : Route) :
    (route t h level i path).length = h + path.length := by
  induction h generalizing level i path with
  | zero => simp [route]
  | succ h ih => rw [route,ih,List.length_cons];omega

private theorem up {d : Table} {pos data : Nat} {xs : List Nat} {level i h : Nat} {path : Route}
    (hit : i ∈ xs) (bound : i < 2^h) (seen : upper ctx t h level xs ⊆ d)
    (below : Authenticated d ctx pos data (t.digest level i) path) :
    Authenticated d ctx pos data (t.digest (level+h) 0) (route t h level i path) := by
  induction h generalizing level i xs path with
  | zero =>
    have z : i = 0 := by rw [Nat.pow_zero] at bound;omega
    subst i
    exact below
  | succ h ih =>
    rw [upper] at seen
    have cell := seen (List.mem_append_left _
      (List.mem_map_of_mem (f := parent ctx t level) (ascend hit)))
    have left : upper ctx t h (level+1) (parents xs) ⊆ d :=
      List.Subset.trans (List.subset_append_right ..) seen
    rw [Nat.pow_succ] at bound
    rw [route,show level+(h+1) = level+1+h by omega]
    apply ih (ascend hit) (by omega) left
    by_cases odd : i%2 = 1
    · rw [decide_eq_true odd]
      apply Authenticated.right cell
      rwa [show 2*(i/2)+1 = i by omega]
    · rw [decide_eq_false odd]
      apply Authenticated.left cell
      rwa [show 2*(i/2) = i by omega]

/-- The concrete route to any opened position, including either child
of a shared parent. This also covers the one-leaf terminal when its
right sibling is the duplicate specified by the verifier. -/
theorem authenticated {d : Table} {xs : List Nat} {i h : Nat} (hit : i ∈ xs)
    (bound : i < 2^h) (seen : opening ctx t h xs ⊆ d) :
    Authenticated d ctx (t.pos 0 i) (t.payload i) (t.digest h 0) (route t h 0 i []) := by
  have leafCell := seen (List.mem_append_left _ (List.mem_map_of_mem (f := leaf ctx t) hit))
  have path := up ctx t hit bound (List.Subset.trans (List.subset_append_right ..) seen)
    (Authenticated.leaf leafCell)
  rw [Nat.zero_add] at path
  exact path

/-- Reading the commitment from the table gives the actual payload. -/
theorem opened {d : Table} {xs : List Nat} {i h : Nat} (hit : i ∈ xs)
    (bound : i < 2^h) (height : h ≤ 23) (seen : opening ctx t h xs ⊆ d)
    (unique : (d.map output).Nodup) :
    readLeaf ctx (t.pos 0 i) (route t h 0 i []) (recover d 10 44 (.digest,t.digest h 0)) =
      some (t.payload i) :=
  OracleStep.descend unique (authenticated ctx t hit bound seen) 10 (by rw [route_length];simp;omega)

/-- At height one the terminal uses one leaf as both parent arguments. -/
def terminal (ctx : Nat) (t : Tree) : Table :=
  [leaf ctx t 0,(.parent ctx (t.pos 1 0) (t.digest 0 0) (t.digest 0 0),t.digest 1 0)]

def links (ctx payload : Nat) : List Link → Table
  | [] => []
  | l::ls => links ctx payload ls ++ [(draw ctx ls,l.raw)] ++
    (if ls.length = 2 then [(.leaf ctx 5 payload,l.root)] else []) ++
    [(.chain ctx (ls.length+1) l.raw l.root,l.digest)]

theorem link_length (ctx payload : Nat) (ls : List Link) :
    (links ctx payload ls).length = 2*ls.length + if 3 ≤ ls.length then 1 else 0 := by
  induction ls with
  | nil => rfl
  | cons l ls ih =>
    simp only [links,List.length_append,List.length_cons,ih]
    split <;> split <;> split <;> simp <;> omega

variable {F : Type}

def layers (ts : Nat → Tree) (ctx : Nat) : Nat → List (QueryPaths.Frame F) → Table
  | _, [] => []
  | j, r::rs => opening ctx (ts j) r.width.log2 r.indices ++ layers ts ctx (j+1) rs

theorem layers_length (ts : Nat → Tree) (ctx j : Nat) (rs : List (QueryPaths.Frame F)) :
    (layers ts ctx j rs).length = rounds rs := by
  induction rs generalizing j with
  | nil => rfl
  | cons r rs ih => rw [layers,List.length_append,opening_length,ih,rounds]

structure Trees where
  row : Tree
  quotient : Tree
  last : Tree
  fri : Nat → Tree

structure Attempt (F : Type) where
  context : Nat
  proof : VerifierSchedule.Proof
  base : Owners
  chain : WalkRefinement.Chain F
  trees : Trees

def calls (s : Attempt F) (a : Receipt) : Table :=
  links s.context s.proof.oodPayload a.prior.links ++
  [(draw s.context a.prior.links,a.final)] ++
  opening s.context s.trees.row 23 a.queries ++
  opening s.context s.trees.quotient 23 a.queries ++
  terminal s.context s.trees.last ++ layers s.trees.fri s.context 0 s.chain.frames

theorem count (s : Attempt F) (a : Receipt) (nine : a.prior.links.length = 9) :
    (calls s a).length = work a.queries s.chain.frames := by
  simp only [calls,List.length_append,link_length,nine,if_pos (by decide : 3 ≤ 9),
    opening_length,terminal,List.length_cons,List.length_nil,layers_length,work]
  omega

/-- The log contains repetitions before the quantum projection contracts
repeated addresses. Parallel work can permute the same successful calls. -/
theorem budget [DecidableEq F] {s : Attempt F} {a : Receipt} {d : Table}
    (typed : Typed d)
    (receipt : verify s.context d s.proof (WalkRefinement.owners s.base s.chain) = some a)
    (log : d.Perm (calls s a)) : d.length ≤ 5993 := by
  rw [log.length_eq,count s a (VerifierSchedule.accepted typed receipt).nine]
  exact (WalkRefinement.accepted typed receipt).2.2

open Purified
noncomputable section
variable {B K R : Type} [Field B] [Field K] [IsCharP B modulus] [IsCharP K modulus]
  [DecidableEq K] [CommRing R]
variable (v : Verifier.Profile B K) (read : DeepScript.Reader LeafReader.Message B K)
  (pub : Nat → PublicData K) (attempts : Nat → Attempt K) {logs : Nat → Log alphabet}

/-- The public statement comes from the context throughout. The chain
owner runs the nested loop on precisely the frames of this work label. -/
def candidates (w : Nat) : Purified.Candidate K :=
  let s := attempts w
  ⟨s.context,s.proof,WalkRefinement.owners s.base s.chain,pub s.context,
    s.chain.valueAt,s.chain.frames,s.chain.terminal⟩

/-- The remaining owner boundary is about the content of a single log.
The verifier must record the typed calls with the frame's actual payloads,
and replaying the recovered leaves must accept when outputs are unique. -/
structure Recorded (b : Outcome R logs) : Prop where
  evidence : ∀ a,
    let s := attempts b.work
    let d := (logs b.work).calls
    verify s.context d s.proof (WalkRefinement.owners s.base s.chain) = some a →
    d.Perm (calls s a) ∧
    (((d.eraseDups ++ b.other).map output).Nodup →
      DeepReplay.Accepts (Purified.scripts v read pub) s.context
        (d.eraseDups ++ b.other) a.prior.links a.final)

set_option maxRecDepth 4096 in
omit [CommRing R] in
theorem replay {b : Outcome R logs} (actual : Recorded v read pub attempts b) :
    Replay v read pub (candidates pub attempts) b := by
  constructor
  intro a ok
  obtain ⟨perm,legal⟩ := actual.evidence a ok
  let s := attempts b.work
  have run : verify s.context (logs b.work).calls s.proof
      (WalkRefinement.owners s.base s.chain) = some a := ok
  have paths := WalkRefinement.accepted (logs b.work).possible run
  have len := count s a (VerifierSchedule.accepted (logs b.work).possible run).nine
  exact ⟨rfl,paths.2.1,Nat.le_of_eq (perm.length_eq.trans len),legal⟩

variable [LE R] [LT R] [LawfulOrderLT R] [IsLinearOrder R] [OrderedRing R]

/-- The verifier's path comparisons and readout budget are conclusions,
including on executions with repeated positions after a fold. -/
theorem quantum_example (e : HybridExample.Embedding R) (h : R) (root : 2*h^2 = 1)
    {bs : List (Outcome R logs)}
    (run : Circuit (q77 h root) (2^40) (wires (q77 h root) (bs.map (Outcome.copied (q77 h root)))))
    (ok : ∀ z ∈ bs, Recorded v read pub attempts z) :
    readWork (event v (candidates pub attempts) logs)
      (wires (q77 h root) (bs.map (Outcome.copied (q77 h root)))) ≤ e.f (1/2^114) :=
  replay_example v read pub (candidates pub attempts) e h root run
    (fun z hz => replay v read pub attempts (ok z hz))

end
end Fastpq.Security.VerifierLog
