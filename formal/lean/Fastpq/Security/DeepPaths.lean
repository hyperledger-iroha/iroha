import Fastpq.Security.DeepGeometry

/-! Transport a single accepted compressed opening to a live start. The
caller supplies the messages. The verifier constructs each round's width,
arity, butterfly and ideal binding check. Even if multiple starts enter
one leaf, the statement retains every original index. -/

-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn check_terminal_degree(
-- Rust: crates/fastpq_prover/src/backend/fri_fold.rs::fn fold_coset(
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::fn decode(&self)

namespace Fastpq.Security.DeepPaths
open Lean.Grind QueryPaths QueryPathsAlgebra GraphDegree
open QuerySampler (modulus)
open Sumeragi.Availability.Interpolation (evaluate)
attribute [local instance] Semiring.natCast
noncomputable section
open scoped Classical
variable {B K : Type} [Field B] [Field K] [IsCharP B modulus]

/-- All fields chosen after the query tape. An extra check may reject a
batch, but cannot override the requirement that each leaf be committed. -/
structure Opening (K : Type) where
  indices : List Nat
  payload : Nat → List K
  authenticate : Leaves K → Bool

abbrev Frames (K : Type) := (Nat → Opening K) → List (Frame K)

def frame (s : Stage) (f : K → K) (β : K) (o : Opening K) : Frame K :=
  let auth := fun batch => o.authenticate batch &&
    batch.all fun e => decide (e.2 = (nodes s e.1).map f)
  ⟨(oracle s [] β auth).toRound,o.indices,o.payload⟩

def append (pre : Frames K) (s : Stage) (f : K → K) (β : K) : Frames K :=
  fun op => pre op ++ [frame s f β (op (pre op).length)]

/-- Before a comparison, the path still carries the predicted incoming
value at the current coordinate. Its index is the residue from the last
round, while the live bit still belongs to the original query i. -/
def Reaches (source : Nat → K) (pre : Frames K) (stride n : Nat) (t : Travel K)
    (prediction : K → K) : Prop :=
  ∀ op rs terminal i, i < QuerySampler.domain →
    Path terminal (pre op ++ rs) i (source i) →
    ∃ j < n, t.live i = true ∧ t.position i = point stride j ∧
      Path terminal rs j (prediction (t.position i))

theorem cell (s : Stage) (f : K → K) {j : Nat} (hj : j < s.width*s.arity) :
    ((nodes s (j%s.width)).map f)[j/s.width]? = some (f (point s.stride j)) := by
  have lt : j/s.width < s.arity :=
    (Nat.div_lt_iff_lt_mul s.widthPos).mpr (Nat.mul_comm s.arity s.width ▸ hj)
  simp only [nodes,List.getElem?_map,List.getElem?_range lt,Option.map_some,Nat.mod_add_div]

/-- Authenticate the leaf and read the entry at the quotient index,
including entries reconstructed by the verifier from an incoming edge. -/
theorem step (s : Stage) (f : K → K) (β : K) (o : Opening K)
    {rs : List (Frame K)} {terminal : List K} {j : Nat} {v : K}
    (hj : j < s.width*s.arity)
    (h : Path terminal (frame s f β o :: rs) j v) :
    v = f (point s.stride j) ∧ Path terminal rs (j%s.width)
      ((oracle s [] β (fun _ => true)).fold (j%s.width) ((nodes s (j%s.width)).map f)) := by
  obtain ⟨leaves,fiber,_,auth,mem,_,read,tail⟩ := h
  change (_ && leaves.all (fun e => decide (e.2 = (nodes s e.1).map f))) = true at auth
  simp only [Bool.and_eq_true,List.all_eq_true,decide_eq_true_eq] at auth
  have pinned : fiber = (nodes s (j%s.width)).map f :=
    auth.2 _ mem
  subst fiber
  change ((nodes s (j%s.width)).map f)[j/s.width]? = some v at read
  exact ⟨Option.some.inj (read.symm.trans (cell s f hj)),tail⟩

variable [IsCharP K modulus]

theorem initial (m : OpeningPrivacy.Map B K) (pred : K → K) :
    Reaches (fun i => pred ((DeepVerifier.start m).position i)) (fun _ => [])
      1 8388608 (DeepVerifier.start m) pred := by
  intro op rs terminal i hi path
  exact ⟨i,hi,rfl,DeepVerifier.position m i,path⟩

/-- The degree check yields a word on the entire field. Only its 128
terminal evaluations are consulted by the concrete verifier. -/
def line (v : Nat → K) (f : K → K) : Prop :=
  Represented 2 f ∧ ∀ j < 128, v j = f (point 65536 j)

def last (v : Nat → K) : K → K :=
  if h : ∃ f, line v f then Classical.choose h else fun _ => 0

def vector (v : Nat → K) := (List.range 128).map v

/-- Recover the affine extension from the complete inverse Fourier test. -/
theorem affine (v : Nat → K) (ok : Algebra.Terminal.accepts (Geometry.terminalDomain K) v) :
    line v (last v) := by
  obtain ⟨a,b,eq⟩ := (Geometry.profile_terminal_iff v).mp ok
  have existsLine : ∃ f, line v f := by
    refine ⟨fun x => a + b*x,⟨[a,b],Nat.le_refl 2,?_⟩,?_⟩
    · intro x
      simp only [evaluate,Semiring.mul_zero,Semiring.add_zero,CommSemiring.mul_comm b]
    · intro j hj
      rw [terminal_point,eq j hj]
  rw [last,dif_pos existsLine]
  exact Classical.choose_spec existsLine

/-- Advance one live start. The actual bit-reversed fold on its opened
leaf equals the power batch of the fixed fiber coefficients. -/
theorem advance {source : Nat → K} {pre : Frames K} {t : Travel K}
    {pred : K → K} (s : Stage) (f : K → K) (β : K)
    (reach : Reaches source pre s.stride (s.width*s.arity) t pred) :
    Reaches source (append pre s f β) (s.stride*s.arity) s.width
      ((t.check pred f).push s.arity) (batch (DeepGeometry.words s f) β) := by
  intro op rs terminal i hi path
  simp only [append,List.append_assoc,List.singleton_append] at path
  obtain ⟨j,hj,live,pointAt,next⟩ := reach op _ _ i hi path
  obtain ⟨equal,tail⟩ := step s f β _ hj next
  have hit := equal.trans (congrArg f pointAt.symm)
  have pos : ((t.check pred f).push s.arity).position i =
      point (s.stride*s.arity) (j%s.width) := by
    change (t.position i)^s.arity = _
    rw [pointAt,DeepGeometry.push]
  have lt := Nat.mod_lt j s.widthPos
  refine ⟨j%s.width,lt,?_,pos,?_⟩
  · simp [Travel.push,Travel.check,live,hit]
  · rw [pos,DeepGeometry.fold s f β lt]
    exact tail

omit [IsCharP K modulus] in
theorem accepted {source : Nat → K} {pre : Frames K} {t : Travel K}
    {pred : K → K} {v : Nat → K} {op : Nat → Opening K} {raw : List Nat}
    (reach : Reaches source pre 65536 128 t pred)
    (degree : line v (last v)) (ok : verifyQ77 raw source (pre op) (vector v) = true) :
    Sampling.accepts (t.check pred (last v)).live raw = true := by
  obtain ⟨qs,read,_,_,_,_,path⟩ := q77_accepted_paths ok
  simp only [Sampling.accepts,read,Option.map_some,Option.getD_some,List.all_eq_true]
  intro i hi
  obtain ⟨bound,h⟩ := path i hi
  obtain ⟨j,hj,live,pointAt,endAt⟩ := reach op [] (vector v) i bound (by simpa using h)
  simp only [Path,vector,List.getElem?_map,List.getElem?_range hj,Option.map_some,
    Option.some.injEq] at endAt
  have eq := endAt.symm.trans ((degree.2 j hj).trans (congrArg (last v) pointAt.symm))
  simp only [Travel.check,live,eq,decide_true,Bool.and_self]

end
end Fastpq.Security.DeepPaths


