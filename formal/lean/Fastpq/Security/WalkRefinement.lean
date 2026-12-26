import Fastpq.Security.VerifierSchedule

/-! Appendix C.3. The compressed verifier loop compares all incoming
edges for each authenticated group. A successful nested scan implies the
flat per-query predicate even for many-to-one folds. The source subset
starts at ordered, preflighted frame data, with the composition values,
folds, hash decisions and terminal degree supplied by their respective
owners. Only the arity-sized prefix of the Rust scratch buffer is used. -/

-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn check_chains(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn check_terminal_degree(
-- Rust: crates/fastpq_prover/src/backend/deep_proof/fri_values.rs::fn expand(&self,
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::fn omitted_coordinate(
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::const GROUP_LEAVES:
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::fn new(queries: &[usize])
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::fn plans_for(
-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::const FRI_ARITIES:
-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::const FRI_LENGTHS:

namespace Fastpq.Security.WalkRefinement
open QueryPaths VerifierSchedule
open OracleStep (draw)
variable {F : Type} [DecidableEq F]

structure Chain (F : Type) where
  valueAt : Nat → F
  frames : List (Frame F)
  terminal : List F
  degree : Bool

-- Begin translated walk.
def shape : List (Nat × Nat) := [(524288,16),(32768,16),(4096,8),(512,8),(128,4)]

def omitted (width g : Nat) (known : Samples F) :=
  ((known.map Prod.fst).find? (fun i => i % width == g)).map (· / width)

def reconstruct (r : Frame F) (known : Samples F) (g : Nat) : List F :=
  match firstEdge r.width g known, omitted r.width g known with
  | some e, some j =>
    if e.1 / r.width = j ∧ j < r.arity ∧ (r.payload g).length+1 = r.arity then
      (r.payload g).insertIdx j e.2
    else []
  | _, _ => []

def checkGroup (r : Frame F) (known : Samples F) (g : Nat) : Bool :=
  let full := reconstruct r known g
  (full.length == r.arity) && known.all (fun e =>
    if e.1 % r.width == g then decide (full[e.1/r.width]? = some e.2) else true)

def layer (r : Frame F) (known : Samples F) :=
  decide (0 < r.width ∧ 0 < r.arity ∧ r.indices = groups r.width known) &&
    r.indices.all (checkGroup r known) &&
    r.authenticate (leaves r.indices (reconstruct r known))

def walk (terminal : List F) (degree : Bool) : List (Frame F) → Samples F → Bool
  | [], known => degree && known.all fun e => decide (terminal[e.1]? = some e.2)
  | r::rs, known =>
    layer r known &&
      walk terminal degree rs (advance r.toRound r.indices (reconstruct r known))

def check (c : Chain F) (qs : List Nat) :=
  decide (c.frames.map (fun r => (r.width,r.arity)) = shape ∧ c.terminal.length = 128) &&
    walk c.terminal c.degree c.frames (qs.map fun i => (i,c.valueAt i))
-- End translated walk.

omit [DecidableEq F] in
/-- Every `FriValues::expand` index is either the inserted known value
or the corresponding transmitted coordinate before/after the omission. -/
theorem cell (xs : List F) (x : F) {i j : Nat} (slot : i ≤ xs.length) :
    (xs.insertIdx i x)[j]? =
      if j = i then some x else xs[if j < i then j else j-1]? := by
  rw [List.getElem?_insertIdx]
  by_cases equal : j = i
  · subst j
    simp [slot]
  · simp only [equal,↓reduceIte]
    split <;> rfl

omit [DecidableEq F] in
/-- The same index search is made on the plan and the actual sample list. -/
theorem omitted_eq (w g : Nat) (known : Samples F) :
    omitted w g known = (firstEdge w g known).map (fun e => e.1 / w) := by
  rw [omitted,List.find?_map,Option.map_map]
  rfl

omit [DecidableEq F] in
theorem expand_eq (r : Frame F) (known : Samples F) :
    reconstruct r known = expand r known := by
  funext g
  rw [reconstruct,omitted_eq,expand]
  cases firstEdge r.width g known <;> simp

theorem layer_eq (r : Frame F) (known : Samples F) :
    layer r known = roundOK r known := by
  apply Bool.eq_iff_iff.mpr
  simp only [layer,checkGroup,expand_eq,roundOK,Bool.and_eq_true,decide_eq_true_eq,
    List.all_eq_true,beq_iff_eq]
  constructor
  · rintro ⟨⟨plan,each⟩,auth⟩
    refine ⟨⟨⟨plan,fun g hg => (each g hg).1⟩,?_⟩,auth⟩
    intro e he
    have grp : e.1 % r.width ∈ r.indices := plan.2.2 ▸ mem_groups.mpr ⟨e,he,rfl⟩
    simpa using (each _ grp).2 e he
  · rintro ⟨⟨⟨plan,sizes⟩,incoming⟩,auth⟩
    refine ⟨⟨plan,?_⟩,auth⟩
    intro g hg
    refine ⟨sizes g hg,?_⟩
    intro e he
    split
    · next same =>
      subst g
      simpa using incoming e he
    · rfl

theorem walk_eq (terminal : List F) (degree : Bool) (rs : List (Frame F)) (known : Samples F) :
    walk terminal degree rs known = (degree && QueryPaths.verify terminal rs known) := by
  induction rs generalizing known with
  | nil => rfl
  | cons r rs ih =>
    rw [walk,layer_eq,expand_eq,ih,QueryPaths.verify]
    simp only [← Bool.and_assoc]
    rw [Bool.and_comm _ degree]

theorem check_eq (c : Chain F) {tape qs : List Nat}
    (dec : QuerySampler.decode tape = some qs) :
    check c qs = (c.degree && verifyQ77 tape c.valueAt c.frames c.terminal) := by
  rw [check,walk_eq,verifyQ77,dec]
  simp only [← Bool.and_assoc]
  rw [Bool.and_comm _ c.degree]
  rfl

/-- The caller supplies the arithmetic and authentication owners for this
attempt. The nested comparisons and all terminal reads are mandatory. -/
def owners (base : Owners) (c : Chain F) : Owners :=
  {base with chains := fun alpha z lam beta qs =>
    base.chains alpha z lam beta qs && check c qs}

private theorem gate_checked (base : Owners) (c : Chain F) {rs : List Vector} {qs : List Nat}
    (ok : gate (owners base c) rs qs = true) : check c qs = true := by
  unfold gate at ok
  split at ok
  · simp only [owners,Bool.and_eq_true] at ok
    exact ok.2.2
  · contradiction

/-- From acceptance derive the flat predicate and the actual call budget.
Neither the ordered set of queries nor its successful decoding is a premise. -/
theorem accepted {d : Oracle.Table} {ctx : Nat} {p : Proof} {base : Owners}
    {c : Chain F} {a : Receipt} (typed : Typed d)
    (ok : VerifierSchedule.verify ctx d p (owners base c) = some a) :
    c.degree = true ∧ verifyQ77 (raw (draw ctx a.prior.links) a.final) c.valueAt
      c.frames c.terminal = true ∧ FrontierCount.work a.queries c.frames ≤ 5993 := by
  have log := VerifierSchedule.accepted typed ok
  have chk := gate_checked base c log.checked
  rw [check_eq c log.query,Bool.and_eq_true] at chk
  exact ⟨chk.1,chk.2,FrontierCount.accepted log.query chk.2⟩

end Fastpq.Security.WalkRefinement
