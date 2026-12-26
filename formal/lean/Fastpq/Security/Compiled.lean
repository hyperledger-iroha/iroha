import Fastpq.Security.InteractiveLines
import Fastpq.Security.FiatShamir
import Fastpq.Security.Agreement
import Fastpq.NumeratorDomain

/-! Appendix C.1–C.3 for the compiled transfer statement. Field elements in
the initial coset and at a trace row are images of the base field. Falsity
refers solely to the pointwise AIR, with no commitment or ledger semantics
inside the definition. -/

-- Rust: crates/fastpq_prover/src/backend/compact_transfer_air.rs::fn combined_slots<
-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::const LDE_ROOT:
-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::fn check_ood(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::fn decode(&self)

namespace Fastpq.Security.Compiled
open Lean.Grind OpeningPrivacy CandidateWidth FixedAirInputs QuerySampler
attribute [local instance] Semiring.natCast
noncomputable section
open scoped Classical
variable {B K : Type} [Field B] [Field K] [IsCharP B modulus]

def points (m : Map B K) := (List.range domain).map (fun i => m.apply (queryPoint i))

theorem size (m : Map B K) : (points m).length = 8388608 := by
  rw [points,List.length_map,List.length_range]; rfl

private theorem offset : (Geometry.initialOffset : B) ≠ 0 :=
  fun h => (by decide : Geometry.initialOffset ≠ 0)
    ((IsCharP.natCast_eq_zero_iff_of_lt modulus (by decide)).mp h)

theorem distinct (m : Map B K) : (points m).Nodup := by
  rw [points, List.Nodup, List.pairwise_map]
  apply List.pairwise_iff_getElem.mpr
  intro i j hi hj lt eq
  rw [List.length_range] at hi hj
  simp only [List.getElem_range] at eq
  have same := m.injective eq
  simp only [queryPoint] at same
  have roots := congrArg (fun x => (Geometry.initialOffset:B)⁻¹*x) same
  simp only [← Semiring.mul_assoc, Field.inv_mul_cancel offset, Semiring.one_mul] at roots
  exact (Nat.ne_of_lt lt) (NumeratorDomain.initialRootDistinct _ _ hi hj roots)

theorem nonzero (m : Map B K) (x : K) (mem : x ∈ points m) : x ≠ 0 := by
  obtain ⟨i,hi,rfl⟩ := List.mem_map.mp mem
  have bound : i < 8388608 := List.mem_range.mp hi
  intro h
  have z := m.injective (h.trans m.zero.symm)
  simp only [queryPoint] at z
  have root := congrArg (fun x => (Geometry.initialOffset:B)⁻¹*x) z
  simp only [← Semiring.mul_assoc, Field.inv_mul_cancel offset, Semiring.one_mul,
    Semiring.mul_zero] at root
  have full := (Geometry.initial_domain (F := B)).1
  rw [show 8388608 = i + (8388608-i) by omega, Semiring.pow_add, root, Semiring.zero_mul] at full
  exact Field.zero_ne_one full

variable [DecidableEq K]

/-- Each of the 301 cells at any base point belongs to the base field.
The verifier sees a word with this property on its evaluation domain. -/
def BaseOn (m : Map B K) (xs : List K) (w : Row K) :=
  ∀ x ∈ xs, ∀ i, ∃ b, m.apply b = w x i

/-- A base-valued trace on H, represented by an arbitrary function. Only its
values on H are tested. Every slot must vanish, including transition slots. -/
def Satisfiable (m : Map B K) (d : PublicData K) :=
  ∃ r : Row K, (∀ x : B, ∀ i, ∃ b, m.apply b = r (m.apply x) i) ∧
    ∀ h : B, h^65536 = 1 → ∀ v ∈ slotsAt m d r (m.apply h), v = 0

omit [DecidableEq K] in
theorem candidate_base (m : Map B K) (σ : Map K K)
    (fixed : ∀ x, σ.apply x = x ↔ ∃ b, m.apply b = x)
    {word r : Row K} (canonical : BaseOn m (points m) word)
    (candidate : Candidate (points m) word r) (x : B) (i : Fin 301) :
    ∃ b, m.apply b = r (m.apply x) i := by
  have d (a : K) (h : a ∈ points m) : σ.apply a = a := by
    obtain ⟨j,_,rfl⟩ := List.mem_map.mp h
    exact (fixed _).mpr ⟨_,rfl⟩
  obtain ⟨p,_,same,eval⟩ := Tapes.candidate_fixed σ (size m) (distinct m) d
    (fun a h j => (fixed _).mpr (canonical a h j)) candidate i
  apply (fixed _).mp
  have e := mapEval σ p (m.apply x)
  rw [same,(fixed _).mpr ⟨x,rfl⟩,eval] at e
  exact e.symm

/-- Falsity supplies the violating row for each candidate without requiring
an algorithm to list-decode. The actual mixed degree and the 923 independent
coordinate lines follow from the compiled evaluator. -/
theorem false_air (m : Map B K) (σ : Map K K)
    (fixed : ∀ x, σ.apply x = x ↔ ∃ b, m.apply b = x) (d : PublicData K)
    (unsat : ¬Satisfiable m d) {word : Row K} (canonical : BaseOn m (points m) word)
    {coins : List K} (card : coins.length = Game.k) :
    Nonempty (FalseAir coins (points m) word (vectors coins 923) (coins.length^922)
      (numerator m d)) := by
  have bad (r : Row K) (c : Candidate (points m) word r) :
      ∃ h : B, h^65536 = 1 ∧ ∃ v ∈ slotsAt m d r (m.apply h), v ≠ 0 := by
    apply Classical.byContradiction
    intro none
    apply unsat
    refine ⟨r,candidate_base m σ fixed canonical c,?_⟩
    intro h root v mem
    exact Classical.byContradiction fun nz => none ⟨h,root,v,mem,nz⟩
  let h := fun r => if c : Candidate (points m) word r then
    m.apply (Classical.choose (bad r c)) else 0
  apply uniform_false_air m d card h
  · intro r c
    simp only [h,dif_pos c,← mapPow,(Classical.choose_spec (bad r c)).1,m.one]
  · intro r c
    simp only [h,dif_pos c]
    exact (Classical.choose_spec (bad r c)).2

variable [IsCharP K modulus]

/-- A valid post-dummy history either rejects, or it fixes a base-valued
word and draws the entire raw alpha tape. The next tree may depend on every
raw byte. The obligations on OOD, batching, fibers and paths are in PointTree. -/
inductive Continuation (m : Map B K) (d : PublicData K) (g : K) : History → Prop where
  | reject : Continuation m d g (.stop false)
  | row {word : Row K} {next : List Nat → History}
      (base : BaseOn m (points m) word)
      (abort : ∀ raw ∈ (Tapes.coefficientDraw (Tapes.fp4 g)).tapes,
        (Tapes.coefficientDraw (Tapes.fp4 g)).decode raw = none → next raw = .stop false)
      (follow : ∀ raw ∈ (Tapes.coefficientDraw (Tapes.fp4 g)).tapes, ∀ a,
        (Tapes.coefficientDraw (Tapes.fp4 g)).decode raw = some a →
        PointTree (Tapes.canonical 4 (Tapes.fp4 g)) (Tapes.outcomes 4 (Tapes.nonbase (Tapes.fp4 g)))
          (points m) word (numerator m d a) (next raw)) :
      Continuation m d g ((Tapes.coefficientDraw (Tapes.fp4 g)).ask next)

omit [IsCharP K modulus] in
theorem alpha (m : Map B K) (σ : Map K K)
    (fixed : ∀ x, σ.apply x = x ↔ ∃ b, m.apply b = x) (d : PublicData K)
    (unsat : ¬Satisfiable m d) {g : K} {tree : History}
    (ok : Continuation m d g tree) :
    AlphaTree (Tapes.canonical 4 (Tapes.fp4 g)) (Tapes.outcomes 4 (Tapes.nonbase (Tapes.fp4 g)))
      (points m) tree := by
  cases ok with
  | reject => exact .reject
  | row base abort follow =>
    obtain ⟨air⟩ := false_air m σ fixed d unsat base (Tapes.scalar_size (Tapes.fp4 g))
    exact .draw air (Tapes.coefficientDraw (Tapes.fp4 g)) abort follow

theorem dummy_positive : 0 < (Sampling.rawTapes 4).length := by
  rw [Sampling.size]
  exact Nat.pow_pos (by decide)

theorem interactive (m : Map B K) (σ : Map K K)
    (fixed : ∀ x, σ.apply x = x ↔ ∃ b, m.apply b = x) (d : PublicData K)
    (unsat : ¬Satisfiable m d) {g : K} (quartic : g^4 = 7)
    (agreement : Agreement.Correlated (Tapes.canonical 4 (Tapes.fp4 g)))
    {next : List Nat → History}
    (run : ∀ raw ∈ Sampling.rawTapes 4, Continuation m d g (next raw)) :
    Game.prob (.read (Sampling.rawTapes 4) dummy_positive next) < 1/2^198 :=
  Tapes.q77_tapes (Tapes.fp4_encoding g quartic)
    (Agreement.weighted (Tapes.scalar_distinct (Tapes.fp4_encoding g quartic)) agreement)
    (size m) (distinct m) (nonzero m)
    dummy_positive (fun raw hx => alpha m σ fixed d unsat (run raw hx))

omit [DecidableEq K] in
theorem space (m : Map B K) {g : K} (quartic : g^4 = 7)
    (agreement : Agreement.Correlated (Tapes.canonical 4 (Tapes.fp4 g))) :
    ChallengeSpace (Tapes.canonical 4 (Tapes.fp4 g))
      (Tapes.outcomes 4 (Tapes.nonbase (Tapes.fp4 g))) (points m) :=
  Tapes.challenge_space (Tapes.fp4_encoding g quartic)
    (Agreement.weighted (Tapes.scalar_distinct (Tapes.fp4_encoding g quartic)) agreement)
    (size m) (distinct m) (nonzero m)

omit [IsCharP K modulus] in
/-- The parser must recover the schedule and a legal path for the same
false statement. The AIR argument then supplies the first invariant for
every legal continuation, including those outside the observed path. -/
theorem recovered (m : Map B K) (σ : Map K K)
    (fixed : ∀ x, σ.apply x = x ↔ ∃ b, m.apply b = x) {g : K}
    {o : Oracle.Alphabet} {parser : Oracle.Parser o} {table : Oracle.Table}
    (conform : (table.map Oracle.output).Nodup →
      ∃ (ctx : Nat) (d : PublicData K), ¬ Satisfiable m d ∧
        Oracle.Path parser table (.draw ctx 1 0) ∧
        (Oracle.current parser table (.draw ctx 1 0)).e ::
          (Oracle.current parser table (.draw ctx 1 0)).rest = Game.costs ∧
        ∀ y ∈ o.values (.draw ctx 1 0), ∀ u,
          (Oracle.current parser table (.draw ctx 1 0)).legal y u → Continuation m d g u) :
    FiatShamir.Recovered (Tapes.canonical 4 (Tapes.fp4 g))
      (Tapes.outcomes 4 (Tapes.nonbase (Tapes.fp4 g))) (points m) parser table := by
  intro nd
  obtain ⟨ctx,d,bad,path,schedule,legal⟩ := conform nd
  exact ⟨_,path,schedule,fun y hy u hu => alpha m σ fixed d bad (legal y hy u hu)⟩

end
end Fastpq.Security.Compiled
