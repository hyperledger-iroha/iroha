import Fastpq.Security.DeepPaths

/-! Move an accepted q77 opening to the reconstructed commitment words.
The initial values need agree only on the sampled indices. At a later
stage the new authenticator is tested on exactly the expanded leaves
visited by the verifier, including the omitted coordinates. The step
passes on the actual folded samples even when several queries merge. -/

-- Rust: crates/fastpq_prover/src/backend/deep_proof/fri_values.rs::fn expand(&self,
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn check_chains(
-- Rust: crates/fastpq_prover/src/backend/fri_fold.rs::fn fold_coset(
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::fn decode(&self)

namespace Fastpq.Security.DeepFrames
open Lean.Grind QueryPaths QueryPathsAlgebra
noncomputable section
open scoped Classical
variable {K : Type} {known : Samples K} {r s : Frame K} {rs ss : List (Frame K)}

def batch (known : Samples K) (r : Frame K) : Leaves K :=
  leaves r.indices (expand r known)

def nextBatch (known : Samples K) (r : Frame K) : Samples K :=
  advance r.toRound r.indices (expand r known)

/-- Equality of the wire data and fold, with a one-way authentication
implication only for the actual batch of this round. -/
inductive Backed : Samples K → List (Frame K) → List (Frame K) → Prop where
  | nil {known : Samples K} : Backed known [] []
  | cons {known : Samples K} {r s : Frame K} {rs ss : List (Frame K)}
      (width : r.width = s.width) (arity : r.arity = s.arity)
      (indices : r.indices = s.indices) (payload : r.payload = s.payload)
      (fold : r.fold = s.fold)
      (auth : r.authenticate (batch known r) = true → s.authenticate (batch known r) = true)
      (tail : Backed (nextBatch known r) rs ss) : Backed known (r::rs) (s::ss)

theorem Backed.geometry (h : Backed known rs ss) :
    rs.map (fun a => (a.width,a.arity)) = ss.map (fun a => (a.width,a.arity)) := by
  induction h with
  | nil => rfl
  | cons w a _ _ _ _ _ ih => rw [List.map_cons,List.map_cons,w,a,ih]

theorem expansion (known : Samples K) (width : r.width = s.width)
    (arity : r.arity = s.arity) (payload : r.payload = s.payload) :
    expand r known = expand s known := by
  funext i
  unfold expand
  rw [width,arity,payload]

theorem folded (known : Samples K) (width : r.width = s.width)
    (arity : r.arity = s.arity) (indices : r.indices = s.indices)
    (payload : r.payload = s.payload) (fold : r.fold = s.fold) :
    nextBatch known r = nextBatch known s := by
  unfold nextBatch advance
  rw [indices,fold,expansion known width arity payload]

/-- Work propositionally across two potentially different equality
implementations. This includes the one used by the scripted reader. -/
theorem Backed.accepted (h : Backed known rs ss) {terminal : List K}
    {d : DecidableEq K} (d' : DecidableEq K)
    (ok : @QueryPaths.verify K d terminal rs known = true) :
    @QueryPaths.verify K d' terminal ss known = true := by
  induction h with
  | nil =>
    simpa only [QueryPaths.verify,List.all_eq_true,decide_eq_true_eq] using ok
  | @cons known r s rs ss width arity indices payload fold auth tail ih =>
    simp only [QueryPaths.verify,Bool.and_eq_true] at ok ⊢
    constructor
    · have valid := ok.1
      simp only [roundOK,Bool.and_eq_true,List.all_eq_true,decide_eq_true_eq] at valid ⊢
      rw [← expansion known width arity payload,← width,← arity,← indices]
      exact ⟨valid.1,auth valid.2⟩
    · change @QueryPaths.verify K d' terminal ss (nextBatch known s) = true
      rw [← folded known width arity indices payload fold]
      exact ih ok.2

theorem transfer [DecidableEq K] {raw qs : List Nat} {valueAt source : Nat → K}
    {terminal : List K}
    (decoded : QuerySampler.decode raw = some qs)
    (ok : QueryPaths.verifyQ77 raw valueAt rs terminal = true)
    (reads : ∀ i ∈ qs, valueAt i = source i)
    (frames : Backed (qs.map fun i => (i,valueAt i)) rs ss) :
    @QueryPaths.verifyQ77 K (Classical.typeDecidableEq K) raw source ss terminal = true := by
  have samples : qs.map (fun i => (i,valueAt i)) = qs.map (fun i => (i,source i)) :=
    List.map_congr_left (fun i hi => congrArg (Prod.mk i) (reads i hi))
  simp only [verifyQ77,decoded,Bool.and_eq_true,decide_eq_true_eq] at ok ⊢
  rw [← frames.geometry,← samples]
  exact ⟨ok.1,frames.accepted _ ok.2⟩

/-- Retain the preflight indices, compressed payload and original
authenticator as the extra checks of the scripted frame. -/
def opening (r : Frame K) : DeepPaths.Opening K := ⟨r.indices,r.payload,r.authenticate⟩

variable [Field K]

/-- The reader need only supply the authenticated leaves. No agreement
is required at any other evaluation point. -/
theorem pinned (stage : Stage) (f : K → K) (β : K)
    (width : r.width = stage.width) (arity : r.arity = stage.arity)
    (fold : r.fold = (oracle stage [] β (fun _ => true)).fold)
    (leavesRead : r.authenticate (batch known r) = true →
      ∀ g ∈ r.indices, expand r known g = (nodes stage g).map f)
    (tail : Backed (nextBatch known r) rs ss) :
    Backed known (r::rs) (DeepPaths.frame stage f β (opening r)::ss) := by
  refine .cons width arity rfl rfl fold ?_ tail
  intro auth
  change (r.authenticate (batch known r) &&
    (batch known r).all (fun e => @decide (e.2 = (nodes stage e.1).map f) _)) = true
  simp only [auth,Bool.true_and,List.all_eq_true,decide_eq_true_eq]
  intro e he
  obtain ⟨g,hg,rfl⟩ := List.mem_map.mp he
  exact leavesRead auth g hg

/-- For two script frames the original authenticator already pins each
expanded leaf to the old word. It suffices to know pointwise equality on
the queried fibers. Both words can be arbitrary away from those fibers. -/
theorem replaceWord (stage : Stage) (f f' : K → K) (β : K) (o : DeepPaths.Opening K)
    (same : ∀ g ∈ o.indices, ∀ x ∈ nodes stage g, f x = f' x)
    (tail : Backed (nextBatch known (DeepPaths.frame stage f β o)) rs ss) :
    Backed known (DeepPaths.frame stage f β o :: rs) (DeepPaths.frame stage f' β o :: ss) := by
  refine .cons rfl rfl rfl rfl rfl ?_ tail
  let b := batch known (DeepPaths.frame stage f β o)
  change (o.authenticate b && b.all (fun e => decide (e.2 = (nodes stage e.1).map f))) = true →
    (o.authenticate b && b.all (fun e => decide (e.2 = (nodes stage e.1).map f'))) = true
  simp only [Bool.and_eq_true,List.all_eq_true,decide_eq_true_eq]
  intro ok
  refine ⟨ok.1,?_⟩
  intro e he
  have present : e.1 ∈ o.indices := by
    obtain ⟨g,hg,rfl⟩ := List.mem_map.mp he
    exact hg
  exact (ok.2 e he).trans (List.map_congr_left (same e.1 present))

end
end Fastpq.Security.DeepFrames
