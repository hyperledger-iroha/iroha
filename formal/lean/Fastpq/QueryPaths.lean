import Fastpq.QuerySampler

/-! The bounded DEEP verifier starts with composition values at the sampled positions.
Each round opens one compressed fiber per distinct residue. Authentication and the fold
are parameters here. QueryPathsAlgebra supplies the five concrete CPU butterflies and
the terminal degree test. Authenticating the Merkle openings remains a hypothesis. -/

-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::const FRI_ARITIES:
-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::const FRI_LENGTHS:
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::fn new(queries: &[usize])
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::fn omitted_coordinate(
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::fn preflight(
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::fn plans_for(
-- Rust: crates/fastpq_prover/src/backend/deep_proof/fri_values.rs::fn omit(values:
-- Rust: crates/fastpq_prover/src/backend/deep_proof/fri_values.rs::fn expand(&self,
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn check_chains(

namespace Fastpq.QueryPaths

abbrev Samples (F : Type) := List (Nat × F)
abbrev Leaves (F : Type) := List (Nat × List F)

/-- Width is the length of the next domain. The fold includes its challenge and
point, and authentication includes the index, round, root and minimal frontier. -/
structure Round (F : Type) where
  width : Nat
  arity : Nat
  fold : Nat → List F → F
  authenticate : Leaves F → Bool

/-- Preflight sees this ordered list of group indices. Payload is consulted only
at those indices after exact equality with the derived plan. -/
structure Frame (F : Type) extends Round F where
  indices : List Nat
  payload : Nat → List F

variable {F : Type}

/-- The sorted set of residues computed by the production opening plan. -/
def groups (width : Nat) (known : Samples F) : List Nat :=
  ((known.map fun e => e.1 % width).eraseDups).mergeSort

theorem mem_groups {g w : Nat} {known : Samples F} :
    g ∈ groups w known ↔ ∃ e ∈ known, e.1 % w = g := by
  simp only [groups, List.mem_mergeSort, List.mem_eraseDups, List.mem_map]

def firstEdge (width g : Nat) (known : Samples F) : Option (Nat × F) :=
  known.find? fun e => e.1 % width == g

private theorem exists_first {g w : Nat} {known : Samples F} (h : g ∈ groups w known) :
    ∃ e, firstEdge w g known = some e ∧ e ∈ known ∧ e.1 % w = g := by
  obtain ⟨edge, hmem, hg⟩ := mem_groups.mp h
  cases hfind : firstEdge w g known with
  | none =>
    have hnone := List.find?_eq_none.mp hfind edge hmem
    simp [hg] at hnone
  | some e =>
    have test := List.find?_some (p := fun entry : Nat × F => entry.1 % w == g) hfind
    exact ⟨e, rfl, List.mem_of_find?_eq_some hfind, beq_iff_eq.mp test⟩

/-- Empty denotes a failed expansion. The round requires positive arity and an
exact reconstructed length before accepting this leaf. -/
def expand (r : Frame F) (known : Samples F) (g : Nat) : List F :=
  match firstEdge r.width g known with
  | none => []
  | some e =>
    if e.1 / r.width < r.arity ∧ (r.payload g).length + 1 = r.arity then
      (r.payload g).insertIdx (e.1 / r.width) e.2
    else []

def leaves (indices : List Nat) (fiber : Nat → List F) : Leaves F :=
  indices.map fun g => (g, fiber g)

def advance (r : Round F) (indices : List Nat) (fiber : Nat → List F) : Samples F :=
  indices.map fun g => (g, r.fold g (fiber g))

/-- Checking every incoming value by its residue is the nested Rust comparison:
preflight fixes one unique group per residue, including groups shared by queries. -/
def roundOK [DecidableEq F] (r : Frame F) (known : Samples F) : Bool :=
  let full := expand r known
  decide (0 < r.width ∧ 0 < r.arity ∧ r.indices = groups r.width known) &&
    r.indices.all (fun g => (full g).length == r.arity) &&
    known.all (fun e => decide ((full (e.1 % r.width))[e.1 / r.width]? = some e.2)) &&
    r.authenticate (leaves r.indices full)

/-- Evaluates the chain comparisons after terminal authentication and its
independent degree check. All recursion is structural on the verifier's rounds. -/
def verify [DecidableEq F] (terminal : List F) : List (Frame F) → Samples F → Bool
  | [], known => known.all fun e => decide (terminal[e.1]? = some e.2)
  | r :: rs, known => roundOK r known &&
      verify terminal rs (advance r.toRound r.indices (expand r known))

/-- An independently stated path property. Each value is at its exact quotient
coordinate in a batch accepted by that round's authenticator. The fold of the
same leaf at the same group index supplies the next value. -/
def Path (terminal : List F) : List (Frame F) → Nat → F → Prop
  | [], i, v => terminal[i]? = some v
  | r :: rs, i, v =>
    ∃ batch fiber, batch.map Prod.fst = r.indices ∧ r.authenticate batch = true ∧
      (i % r.width, fiber) ∈ batch ∧ fiber.length = r.arity ∧
      fiber[i / r.width]? = some v ∧
      Path terminal rs (i % r.width) (r.fold (i % r.width) fiber)

/-- Safety for each original query, including every incoming edge after a merge. -/
theorem accepted_paths [DecidableEq F] {terminal : List F} {rs : List (Frame F)}
    {known : Samples F} (h : verify terminal rs known = true) :
    ∀ e ∈ known, Path terminal rs e.1 e.2 := by
  induction rs generalizing known with
  | nil =>
    simpa [verify, Path, List.all_eq_true] using h
  | cons r rs ih =>
    simp only [verify, Bool.and_eq_true] at h
    obtain ⟨ok, tail⟩ := h
    simp only [roundOK, Bool.and_eq_true, decide_eq_true_eq, List.all_eq_true,
      beq_iff_eq] at ok
    obtain ⟨⟨⟨⟨_, _, exactPlan⟩, sizes⟩, edges⟩, auth⟩ := ok
    intro e he
    have hg : e.1 % r.width ∈ r.indices := exactPlan ▸ mem_groups.mpr ⟨e, he, rfl⟩
    refine ⟨leaves r.indices (expand r known), expand r known (e.1 % r.width),
      by simp [leaves, List.map_map, Function.comp_def], auth,
      List.mem_map.mpr ⟨_, hg, rfl⟩, sizes _ hg, edges _ he, ?_⟩
    exact ih tail _ (List.mem_map.mpr ⟨_, hg, rfl⟩)

/-- Re-inserting an omitted honest cell recovers every value of the fiber. -/
theorem expand_omit {xs : List F} {i : Nat} {v : F} (h : xs[i]? = some v) :
    (xs.eraseIdx i).insertIdx i v = xs := by
  induction xs generalizing i with
  | nil => simp at h
  | cons x xs ih =>
    cases i with
    | zero => simpa using h.symm
    | succ j =>
      simp only [List.getElem?_cons_succ] at h
      exact congrArg (x :: ·) (ih h)

/-- Full oracle used by the honest prover, before wire compression. -/
structure Oracle (F : Type) extends Round F where
  fiber : Nat → List F

def honestFrame (o : Oracle F) (known : Samples F) : Frame F :=
  { toRound := o.toRound, indices := groups o.width known
    payload := fun g => match firstEdge o.width g known with
      | none => []
      | some e => (o.fiber g).eraseIdx (e.1 / o.width) }

def honestNext (o : Oracle F) (known : Samples F) : Samples F :=
  advance o.toRound (groups o.width known) o.fiber

def encode : List (Oracle F) → Samples F → List (Frame F)
  | [], _ => []
  | o :: os, known => honestFrame o known :: encode os (honestNext o known)

/-- Conditions on the *uncompressed* codewords. They do not refer to wire
payloads or the verifier. Only selected leaves require authentication. -/
def Consistent (terminal : List F) : List (Oracle F) → Samples F → Prop
  | [], known => ∀ e ∈ known, terminal[e.1]? = some e.2
  | o :: os, known =>
    0 < o.width ∧ 0 < o.arity ∧
    (∀ g ∈ groups o.width known, (o.fiber g).length = o.arity) ∧
    (∀ e ∈ known, (o.fiber (e.1 % o.width))[e.1 / o.width]? = some e.2) ∧
    o.authenticate (leaves (groups o.width known) o.fiber) = true ∧
    Consistent terminal os (honestNext o known)

/-- Honest completeness: canonical compression preserves the complete opened
leaves and a finite, consistent oracle chain reaches its terminal successfully. -/
theorem honest_completeness [DecidableEq F] {terminal : List F} {os : List (Oracle F)}
    {known : Samples F} (h : Consistent terminal os known) :
    verify terminal (encode os known) known = true := by
  induction os generalizing known with
  | nil => simpa [verify, encode, List.all_eq_true, Consistent] using h
  | cons o os ih =>
    obtain ⟨wpos, apos, sizes, edges, auth, tail⟩ := h
    have full : ∀ g ∈ groups o.width known, expand (honestFrame o known) known g = o.fiber g := by
      intro g hg
      obtain ⟨e, first, he, eg⟩ := exists_first hg
      have val := edges e he
      rw [eg] at val
      have bound := (List.getElem?_eq_some_iff.mp val).1
      have len := sizes g hg
      have payloadLen := List.length_eraseIdx_of_lt bound
      have inRange : e.1 / o.width < o.arity := by omega
      have compressedLen : ((o.fiber g).eraseIdx (e.1 / o.width)).length + 1 = o.arity := by omega
      simp [expand, honestFrame, first, inRange, compressedLen, expand_omit val]
    have mapLeaves : leaves (groups o.width known) (expand (honestFrame o known) known) =
        leaves (groups o.width known) o.fiber := by
      apply List.map_congr_left
      intro g hg
      rw [full g hg]
    have next : advance o.toRound (groups o.width known) (expand (honestFrame o known) known) =
        honestNext o known := by
      apply List.map_congr_left
      intro g hg
      rw [full g hg]
    have valid : roundOK (honestFrame o known) known = true := by
      simp only [roundOK, Bool.and_eq_true, decide_eq_true_eq, List.all_eq_true, beq_iff_eq]
      refine ⟨⟨⟨⟨wpos, apos, rfl⟩, ?_⟩, ?_⟩, ?_⟩
      · intro g hg
        exact (congrArg List.length (full g hg)).trans (sizes g hg)
      · intro e he
        change (expand (honestFrame o known) known (e.1 % o.width))[e.1 / o.width]? = some e.2
        rw [full _ (mem_groups.mpr ⟨e, he, rfl⟩)]
        exact edges e he
      · exact mapLeaves ▸ auth
    simp only [encode, verify, valid, Bool.true_and]
    change verify terminal (encode os (honestNext o known))
      (advance o.toRound (groups o.width known) (expand (honestFrame o known) known)) = true
    rw [next]
    exact ih tail

/-- Under binding, the whole path is determined by the committed oracles,
without an existential choice of any intermediate value or leaf. -/
def CommittedPath (reference : Frame F → Nat → List F) (terminal : List F) :
    List (Frame F) → Nat → F → Prop
  | [], i, v => terminal[i]? = some v
  | r :: rs, i, v =>
    let g := i % r.width
    let fiber := reference r g
    fiber[i / r.width]? = some v ∧ CommittedPath reference terminal rs g (r.fold g fiber)

theorem path_under_binding {reference : Frame F → Nat → List F} {terminal : List F}
    {rs : List (Frame F)} {i : Nat} {v : F}
    (binding : ∀ r ∈ rs, ∀ batch, r.authenticate batch = true →
      ∀ g fiber, (g, fiber) ∈ batch → fiber = reference r g)
    (path : Path terminal rs i v) : CommittedPath reference terminal rs i v := by
  induction rs generalizing i v with
  | nil => exact path
  | cons r rs ih =>
    obtain ⟨batch, fiber, _, auth, inBatch, _, cell, tail⟩ := path
    have pinned := binding r (by simp) batch auth _ _ inBatch
    subst fiber
    exact ⟨cell, ih (fun s hs => binding s (by simp [hs])) tail⟩

def q77Geometry : List (Nat × Nat) := [(524288, 16), (32768, 16), (4096, 8), (512, 8), (128, 4)]

/-- Composition with the fixed q77 sampler and preflight dimensions. The caller
supplies the masked composition value at each query and an already authenticated,
degree-checked terminal. The verifier fixes each round's fold and authenticator. -/
def verifyQ77 [DecidableEq F] (tape : List Nat) (valueAt : Nat → F)
    (rs : List (Frame F)) (terminal : List F) : Bool :=
  match Fastpq.QuerySampler.decode tape with
  | none => false
  | some qs => decide (rs.map (fun r => (r.width, r.arity)) = q77Geometry ∧ terminal.length = 128)
      && verify terminal rs (qs.map fun i => (i, valueAt i))

/-- Every one of the 77 distinct transcript-derived queries has a checked path
through the five fixed rounds to the whole committed terminal. -/
theorem q77_accepted_paths [DecidableEq F] {tape : List Nat} {valueAt : Nat → F}
    {rs : List (Frame F)} {terminal : List F} (h : verifyQ77 tape valueAt rs terminal = true) :
    ∃ qs, Fastpq.QuerySampler.decode tape = some qs ∧ qs.length = 77 ∧ qs.Pairwise (· < ·) ∧
      rs.map (fun r => (r.width, r.arity)) = q77Geometry ∧ terminal.length = 128 ∧
      ∀ i ∈ qs, i < Fastpq.QuerySampler.domain ∧ Path terminal rs i (valueAt i) := by
  cases dec : Fastpq.QuerySampler.decode tape with
  | none => simp [verifyQ77, dec] at h
  | some qs =>
    simp only [verifyQ77, dec, Bool.and_eq_true, decide_eq_true_eq] at h
    have ⟨count, sorted, bounded⟩ := Fastpq.QuerySampler.accepted_geometry dec
    refine ⟨qs, rfl, count, sorted, h.1.1, h.1.2, fun i hi => ⟨bounded i hi, ?_⟩⟩
    exact accepted_paths h.2 (i, valueAt i) (List.mem_map.mpr ⟨i, hi, rfl⟩)

private theorem encode_geometry (os : List (Oracle F)) (known : Samples F) :
    (encode os known).map (fun r => (r.width, r.arity)) = os.map (fun o => (o.width, o.arity)) := by
  induction os generalizing known with
  | nil => rfl
  | cons o os ih => exact congrArg ((o.width, o.arity) :: ·) (ih (honestNext o known))

theorem q77_honest_completeness [DecidableEq F] {tape qs : List Nat} {valueAt : Nat → F}
    {os : List (Oracle F)} {terminal : List F} (dec : Fastpq.QuerySampler.decode tape = some qs)
    (geometry : os.map (fun o => (o.width, o.arity)) = q77Geometry)
    (size : terminal.length = 128)
    (consistent : Consistent terminal os (qs.map fun i => (i, valueAt i))) :
    verifyQ77 tape valueAt (encode os (qs.map fun i => (i, valueAt i))) terminal = true := by
  simp [verifyQ77, dec, encode_geometry, geometry, size, honest_completeness consistent]

section Witnesses

/-! Two arity-four rounds have shared fibers. Index 4 provides the omitted
coordinate one, index 8 provides coordinate two of the same first fiber, and
both resulting folds enter the same second fiber. Authentication checks the
entire ordered batch against explicit leaves. -/
private def samples : Samples Nat := [(4, 7), (5, 17), (8, 11)]
private def firstLeaves : Leaves Nat := [(0, [3,7,11,13]), (1, [5,17,19,23])]
private def r₁ : Frame Nat where
  width := 4
  arity := 4
  fold := fun _ => List.sum
  authenticate := (· == firstLeaves)
  indices := [0, 1]
  payload := fun g => if g = 0 then [3,11,13] else [5,19,23]

private def r₂ : Frame Nat where
  width := 1
  arity := 4
  fold := fun _ => List.sum
  authenticate := (· == [(0, [34,64,29,31])])
  indices := [0]
  payload := fun _ => [64,29,31]

example : verify [158] [r₁, r₂] samples = true := by
  cbv
-- The omitted input still reconstructs the original authentic leaf. Only the
-- other incoming equality distinguishes this case.
example : verify [158] [r₁, r₂] [(4, 7), (5, 17), (8, 12)] = false := by
  cbv
example : verify [158] [{ r₁ with indices := [1, 0] }, r₂] samples = false := by
  cbv
example : verify [158] [{ r₁ with indices := [0] }, r₂] samples = false := by
  cbv
example : verify [158] [{ r₁ with payload := fun _ => [3,11] }, r₂] samples = false := by
  cbv
example : verify [158] [{ r₁ with authenticate := fun _ => false }, r₂] samples = false := by
  cbv
example : verify [159] [r₁, r₂] samples = false := by
  cbv

end Witnesses
end Fastpq.QueryPaths
