import Fastpq.Security.VerifierLog

/-! Appendix C.3. The successful multiproof scan. A worker reads its portion
of the common sibling array, emits one cell per parent and passes the
ordered frontier to the next level. Only the emission order within a level
depends on the worker schedule. Sibling values and the other digests are
supplied at their positions in the log's tree. -/

-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_tree(
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn hash_leaf(
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn hash_parent(
-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::const LDE_ROWS:
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::fn plan(leaves:
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn authenticate(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::fn preflight(
-- Rust: crates/fastpq_prover/src/backend/merkle_multiproof.rs::pub(super) fn new(
-- Rust: crates/fastpq_prover/src/backend/merkle_multiproof.rs::fn verify_with<
-- Rust: crates/fastpq_prover/src/backend/merkle_multiproof.rs::fn verify_parallel_with<
-- Rust: crates/fastpq_prover/src/backend/merkle_multiproof.rs::fn reconstruct<
-- Rust: crates/fastpq_prover/src/backend/merkle_multiproof.rs::const MAX_PARALLEL_PARENT_JOBS:

namespace Fastpq.Security.MerkleExecution
open Std Lean.Grind Oracle OracleStep VerifierSchedule VerifierLog FrontierCount

structure Job where
  index : Nat
  paired : Bool

variable (ctx : Nat) (t : VerifierLog.Tree) (level : Nat)

-- Begin translated scan.
def jobs : List Nat → List Job
  | [] => []
  | [i] => [⟨i,false⟩]
  | i::j::xs => if i%2 = 0 ∧ j = i+1 then ⟨i,true⟩ :: jobs xs
      else ⟨i,false⟩ :: jobs (j::xs)

def position (js : List Job) : Nat := (js.map fun j => if j.paired then 2 else 1).sum

def siblings (js : List Job) : List Nat :=
  js.filterMap fun j => if j.paired then none else some (t.digest level (j.index ^^^ 1))

def offset (base first pos : Nat) : Nat := base + (first - (pos - first))

def cell (i left right : Nat) : Cell :=
  (.parent ctx (t.pos (level+1) (i/2)) left right,t.digest (level+1) (i/2))

def chunk : List Job → List Nat → Option Table
  | [], _ => some []
  | ⟨i,true⟩::js, ss =>
    (chunk js ss).map ((cell ctx t level i (t.digest level i) (t.digest level (i+1))) :: ·)
  | ⟨_,false⟩::_, [] => none
  | ⟨i,false⟩::js, s::ss =>
    let d := t.digest level i
    let c := if i%2 = 0 then cell ctx t level i d s else cell ctx t level i s d
    (chunk js ss).map (c :: ·)

def schedule (base : Nat) (stream : List Nat) (width : Nat) :
    Nat → List Job → List Job → Option (List Table)
  | _, _, [] => some []
  | ordinal, prior, j::js => do
    let first := ordinal * (width + 1)
    let ss := stream.drop (offset base first (position prior))
    let batch := j :: js.take width
    let out ← chunk ctx t level batch ss
    let rest ← schedule base stream width (ordinal+1) (prior ++ batch) (js.drop width)
    return out :: rest
termination_by _ _ js => js.length
decreasing_by simp; omega
-- End translated scan.

def indices (js : List Job) : List Nat := js.map (fun j => j.index/2)

theorem scan (xs : List Nat) :
    indices (jobs xs) = parents xs ∧ ∀ j ∈ jobs xs, j.paired = true → j.index%2 = 0 := by
  unfold indices
  fun_induction jobs xs with
  | case1 => simp [parents]
  | case2 i => simp [parents]
  | case3 i k xs pair ih => simp [parents,pair,ih.1]; exact ih.2
  | case4 i k xs single ih => simp [parents,single,ih.1]; exact ih.2

/-- Neither subtraction in the worker start formula can underflow. -/
theorem start (base : Nat) (js : List Job) :
    js.length ≤ position js ∧ position js ≤ 2*js.length ∧
    offset base js.length (position js) = base + (siblings t level js).length := by
  induction js with
  | nil => simp [position,offset,siblings]
  | cons j js ih =>
    cases j with
    | mk i p =>
      cases p <;> simp [offset,position,siblings] at * <;> omega

theorem other (i : Nat) : i ^^^ 1 = if i%2 = 0 then i+1 else i-1 := by
  have div : (i ^^^ 1) / 2 = i / 2 := by rw [Nat.xor_div_two]; simp
  have parity : (i ^^^ 1) % 2 = 1 ↔ i%2 ≠ 1 := by simp
  split <;> omega

theorem chunk_ok (js : List Job) (rest : List Nat)
    (ok : ∀ j ∈ js, j.paired = true → j.index%2 = 0) :
    chunk ctx t level js (siblings t level js ++ rest) =
      some ((indices js).map (parent ctx t level)) := by
  induction js with
  | nil => simp [chunk,indices]
  | cons j js ih =>
    have even := ok j (.head _)
    specialize ih (fun k hk => ok k (.tail _ hk))
    obtain ⟨i,p⟩ := j
    cases p
    · by_cases e : i%2 = 0
      · have eq : 2 * (i/2) = i := by omega
        simp [chunk,siblings,indices,other,e,cell,parent,eq] at ih ⊢
        rw [ih]
      · have eq : 2 * (i/2) = i-1 := by omega
        simp [chunk,siblings,indices,other,e,cell,parent,eq,show i-1+1 = i by omega] at ih ⊢
        rw [ih]
    · have e : i%2 = 0 := even rfl
      simp [chunk,siblings,indices,cell,parent,show 2 * (i/2) = i by omega] at ih ⊢
      rw [ih]

theorem siblings_append (xs ys : List Job) : siblings t level (xs ++ ys) =
    siblings t level xs ++ siblings t level ys := by simp [siblings]

/-- For every positive chunk width and initial sibling cursor, successful
workers produce the serial result in slot order. The final slice may have
fewer entries than the others. -/
theorem schedule_ok (before after : List Nat) (width ordinal : Nat) (prior js : List Job)
    (ok : ∀ j ∈ js, j.paired = true → j.index%2 = 0)
    (rank : js ≠ [] → ordinal*(width+1) = prior.length) :
    ∃ out, schedule ctx t level before.length
      (before ++ siblings t level (prior ++ js) ++ after) width ordinal prior js = some out ∧
      out.flatten = (indices js).map (parent ctx t level) := by
  cases js with
  | nil => exact ⟨[], by rw [schedule], rfl⟩
  | cons j js =>
    let batch := j :: js.take width
    let rem := js.drop width
    have eq : batch ++ rem = j::js := by simp [batch,rem]
    have valid := ok
    rw [← eq] at valid
    have bs := chunk_ok ctx t level batch (siblings t level rem ++ after)
      (fun k hk => valid k (List.mem_append_left _ hk))
    specialize rank (by simp)
    have next : rem ≠ [] → (ordinal+1)*(width+1) = (prior ++ batch).length := by
      intro ne
      have lt : width < js.length := by
        apply Nat.lt_of_not_ge
        intro h
        exact ne (List.drop_eq_nil_of_le h)
      simp [batch,Nat.add_mul,rank,Nat.min_eq_left (Nat.le_of_lt lt)]
    obtain ⟨out,result,flat⟩ := schedule_ok before after width (ordinal+1) (prior ++ batch)
      rem (fun k hk => valid k (List.mem_append_right _ hk)) next
    rw [List.append_assoc prior,eq] at result
    refine ⟨(indices batch).map (parent ctx t level) :: out,?_,?_⟩
    · have drop : (before ++ siblings t level (prior ++ j::js) ++ after).drop
          (offset before.length (ordinal*(width+1)) (position prior)) =
          siblings t level batch ++ (siblings t level rem ++ after) := by
        rw [rank,(start t level before.length prior).2.2,← eq,siblings_append,
          siblings_append,← List.append_assoc before,← List.length_append,
          List.append_assoc,List.drop_left,List.append_assoc]
      rw [schedule]
      unfold batch rem at bs result
      simp only [drop,batch,rem,bs,result,bind,Option.bind_some]; rfl
    · rw [List.flatten_cons,flat,← eq]
      simp [indices]
termination_by js.length
decreasing_by subst_vars; simp; omega

/-- One step removes the next callback of any ready worker. -/
inductive Drain : List Table → Table → Prop
  | done {workers} (empty : workers.flatten = []) : Drain workers []
  | emit {before head lane after rest}
      (next : Drain (before ++ lane :: after) rest) :
      Drain (before ++ (head::lane) :: after) (head::rest)

theorem Drain.perm {workers : List Table} {d : Table} (order : Drain workers d) :
    d.Perm workers.flatten := by
  induction order with
  | done empty => rw [empty]
  | emit _ ih =>
    simp only [List.flatten_append,List.flatten_cons,List.cons_append] at *
    exact (List.Perm.cons _ ih).trans List.perm_middle.symm

theorem worker_level {xs before after : List Nat} {width : Nat} {workers : List Table} {d : Table}
    (computed : schedule ctx t level before.length
      (before ++ siblings t level (jobs xs) ++ after) width 0 [] (jobs xs) = some workers)
    (executed : Drain workers d) : d.Perm ((parents xs).map (parent ctx t level)) := by
  obtain ⟨out,eq,flat⟩ := schedule_ok ctx t level before after width 0 [] (jobs xs)
    (scan xs).2 (by simp)
  rw [List.nil_append,computed] at eq
  cases eq
  rw [← (scan xs).1,← flat]
  exact executed.perm

/-- The serial branch scans the same job sequence with one cursor. -/
theorem serial_level {xs after : List Nat} {d : Table}
    (computed : chunk ctx t level (jobs xs) (siblings t level (jobs xs) ++ after) = some d) :
    d = (parents xs).map (parent ctx t level) := by
  rw [chunk_ok ctx t level _ _ (scan xs).2,(scan xs).1] at computed
  exact (Option.some.inj computed).symm

def stream : Nat → Nat → List Nat → List Nat
  | 0, _, _ => []
  | h+1, l, xs => siblings t l (jobs xs) ++ stream h (l+1) (indices (jobs xs))

/-- A valid callback order for one reconstruction level. The width
parameter is the number of additional slots after a chunk's first slot.
The parallel branch covers every positive chunk width. -/
inductive Level (xs before after : List Nat) : Table → Prop
  | serial {d}
      (computed : chunk ctx t level (jobs xs) (siblings t level (jobs xs) ++ after) = some d) :
      Level xs before after d
  | parallel {width workers d}
      (computed : schedule ctx t level before.length
        (before ++ siblings t level (jobs xs) ++ after) width 0 [] (jobs xs) = some workers)
      (done : Drain workers d) : Level xs before after d

inductive Upper : Nat → Nat → List Nat → List Nat → Table → Prop
  | root {l xs before} : Upper 0 l xs before []
  | step {h l xs before d rest}
      (done : Level ctx t l xs before (stream t h (l+1) (indices (jobs xs))) d)
      (next : Upper h (l+1) (indices (jobs xs)) (before ++ siblings t l (jobs xs)) rest) :
      Upper (h+1) l xs before (d ++ rest)

theorem upper_perm {h l xs before d} (execution : Upper ctx t h l xs before d) :
    d.Perm (upper ctx t h l xs) := by
  induction execution with
  | root => exact .refl _
  | @step h l xs before d rest done next ih =>
    rw [upper,← (scan xs).1]
    apply List.Perm.append _ ih
    rw [(scan xs).1]
    cases done with
    | serial computed => rw [serial_level ctx t l computed]
    | parallel computed done => exact worker_level ctx t l computed done

def Opening (h : Nat) (xs : List Nat) (d : Table) : Prop :=
  ∃ rest, Upper ctx t h 0 xs [] rest ∧ d = xs.map (leaf ctx t) ++ rest

theorem opening_perm {h xs d} (execution : Opening ctx t h xs d) :
    d.Perm (opening ctx t h xs) := by
  obtain ⟨_,ok,rfl⟩ := execution
  exact List.Perm.append (.refl _) (upper_perm ctx t ok)

variable {F : Type}

-- Begin translated authentication.
inductive Layers (ts : Nat → VerifierLog.Tree) :
    Nat → List (QueryPaths.Frame F) → Table → Prop
  | done {i} : Layers ts i [] []
  | step {i r rs d rest}
      (auth : Opening ctx (ts i) r.width.log2 r.indices d)
      (next : Layers ts (i+1) rs rest) : Layers ts i (r::rs) (d ++ rest)

/-- The terminal uses the serial single-leaf special case. -/
def duplicate : Table :=
  [leaf ctx t 0,cell ctx t 0 0 (t.digest 0 0) (t.digest 0 0)]

def Execution (s : VerifierLog.Attempt F) (a : Receipt) (d : Table) : Prop :=
  ∃ rows pairs rounds,
    Opening s.context s.trees.row 23 a.queries rows ∧
    Opening s.context s.trees.quotient 23 a.queries pairs ∧
    Layers s.context s.trees.fri 0 s.chain.frames rounds ∧
    d = links s.context s.proof.oodPayload a.prior.links ++
      [(draw s.context a.prior.links,a.final)] ++ rows ++ pairs ++
      duplicate s.context s.trees.last ++ rounds
-- End translated authentication.

theorem layers_perm {ts i rs d} (execution : Layers (F := F) ctx ts i rs d) :
    d.Perm (layers ts ctx i rs) := by
  induction execution with
  | done => exact .refl _
  | step auth _ ih => exact List.Perm.append (opening_perm _ _ auth) ih

theorem permutation {s : VerifierLog.Attempt F} {a : Receipt} {d : Table}
    (execution : Execution s a d) : d.Perm (calls s a) := by
  obtain ⟨_,_,_,row,pair,rounds,rfl⟩ := execution
  exact List.Perm.append (List.Perm.append (List.Perm.append (List.Perm.append
    (.refl _) (opening_perm _ _ row)) (opening_perm _ _ pair)) (.refl _))
    (layers_perm _ rounds)

theorem budget [DecidableEq F] {s : VerifierLog.Attempt F} {a : Receipt} {d : Table}
    (typed : Typed d)
    (accepted : verify s.context d s.proof (WalkRefinement.owners s.base s.chain) = some a)
    (execution : Execution s a d) : d.length ≤ 5993 :=
  VerifierLog.budget typed accepted (permutation execution)

open FixedAirInputs Purified
open QuerySampler (modulus)
noncomputable section
variable {B K R : Type} [Field B] [Field K] [IsCharP B modulus] [IsCharP K modulus]
  [DecidableEq K] [CommRing R]
variable (v : Verifier.Profile B K) (read : DeepScript.Reader LeafReader.Message B K)
  (pub : Nat → PublicData K) (attempts : Nat → VerifierLog.Attempt K) {logs : Nat → Log alphabet}

/-- The verifier recorded the actual arguments of its calls. The recovered
payloads must still realize the algebraic verifier on distinct outputs. -/
structure Observed (b : Outcome R logs) : Prop where
  evidence : ∀ a,
    let s := attempts b.work
    let d := (logs b.work).calls
    verify s.context d s.proof (WalkRefinement.owners s.base s.chain) = some a →
    Execution s a d ∧
    (((d.eraseDups ++ b.other).map output).Nodup →
      DeepReplay.Accepts (Purified.scripts v read pub) s.context
        (d.eraseDups ++ b.other) a.prior.links a.final)

set_option maxRecDepth 4096 in
omit [CommRing R] in
theorem recorded {b : Outcome R logs} (run : Observed v read pub attempts b) :
    Recorded v read pub attempts b := by
  constructor
  intro a s d ok
  obtain ⟨exec,legal⟩ := run.evidence a ok
  exact ⟨permutation exec,legal⟩

variable [LE R] [LT R] [LawfulOrderLT R] [IsLinearOrder R] [OrderedRing R]

theorem quantum_example (e : HybridExample.Embedding R) (h : R) (root : 2*h^2 = 1)
    {bs : List (Outcome R logs)}
    (run : Circuit (q77 h root) (2^40) (wires (q77 h root) (bs.map (Outcome.copied (q77 h root)))))
    (ok : ∀ z ∈ bs, Observed v read pub attempts z) :
    readWork (event v (candidates pub attempts) logs)
      (wires (q77 h root) (bs.map (Outcome.copied (q77 h root)))) ≤ e.f (1/2^114) :=
  VerifierLog.quantum_example v read pub attempts e h root run
    (fun z hz => recorded v read pub attempts (ok z hz))

end
end Fastpq.Security.MerkleExecution
