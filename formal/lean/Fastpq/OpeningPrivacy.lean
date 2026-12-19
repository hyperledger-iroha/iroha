import Fastpq.Geometry
import Sumeragi.AvailabilityInterpolation

/-! Algebraic masking for fixed FASTPQ query coordinates. The trace pad has base-field
coefficients even when openings are in the quartic extension. Descent of interpolation
uses Frobenius closure and the fixed-field characterization of the chosen extension. -/

-- Rust: crates/fastpq_isi/src/compact_challenge.rs::const QUERY_COUNT:
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::const COMPOSITION_MASK_COEFFICIENTS:
-- Rust: crates/fastpq_prover/src/backend/deep_polynomial.rs::fn compose(&self, lambda:
-- Rust: crates/fastpq_prover/src/backend/deep_composition.rs::fn new(z: F, trace_root:
-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::fn check_ood(
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::const TRACE_MASK_COEFFICIENTS:
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::const QUOTIENT_MASK_COEFFICIENTS:
-- Rust: crates/fastpq_prover/src/backend/deep_masked_replay.rs::fn coefficient(&self, column:
-- Rust: crates/fastpq_prover/src/backend/quotient_pair_masking.rs::fn apply(&self, quotient:

namespace Fastpq.OpeningPrivacy

open Lean.Grind
open Sumeragi.Availability.Interpolation (evaluate interpolatingPolynomial uniqueCodeword)

variable {B : Type u} {K : Type v} [Field B] [Field K]

/-- Algebraic interface for a base-field embedding or an extension-field endomorphism. -/
structure Map (A : Type u) (E : Type v) [Field A] [Field E] where
  apply : A → E
  zero : apply 0 = 0
  one : apply 1 = 1
  add : ∀ x y, apply (x + y) = apply x + apply y
  mul : ∀ x y, apply (x * y) = apply x * apply y

theorem mapEval (m : Map B K) (p : List B) (x : B) :
    evaluate (p.map m.apply) (m.apply x) = m.apply (evaluate p x) := by
  induction p with
  | nil => simp [evaluate, m.zero]
  | cons a p ih => simp only [List.map_cons, evaluate, m.add, m.mul, ih]

/-- Equality of equal-width coefficient arrays follows from agreement at enough
distinct points. Trailing zeroes are allowed. -/
theorem sameCoefficients (p q nodes : List K) (unique : nodes.Nodup)
    (width : p.length = q.length) (bound : p.length ≤ nodes.length)
    (agree : ∀ x ∈ nodes, evaluate p x = evaluate q x) : p = q := by
  classical
  induction p generalizing q nodes with
  | nil =>
    have h : q.length = 0 := width.symm
    exact (List.length_eq_zero_iff.mp h).symm
  | cons a p ih =>
    cases q with
    | nil => simp at width
    | cons b q =>
      have everywhere := uniqueCodeword unique bound (width ▸ bound) agree
      have head := everywhere 0
      simp only [evaluate, Semiring.zero_mul, Semiring.add_zero] at head
      subst b
      congr 1
      apply ih q (nodes.erase 0) (unique.erase _) (by simpa using width)
      · rw [List.length_erase]
        simp only [List.length_cons] at bound
        split <;> omega
      · intro x mem
        have nz : x ≠ 0 := fun h => unique.not_mem_erase (h ▸ mem)
        have eq := everywhere x
        simp only [evaluate] at eq
        have inv := Field.mul_inv_cancel nz
        grind

private theorem descendList (m : Map B K) (σ : Map K K)
    (fixed : ∀ x, σ.apply x = x → ∃ b, m.apply b = x)
    (p : List K) (stable : p.map σ.apply = p) :
    ∃ q : List B, q.map m.apply = p := by
  induction p with
  | nil => exact ⟨[], rfl⟩
  | cons a p ih =>
    obtain ⟨ha, hp⟩ := List.cons.inj stable
    obtain ⟨b, hb⟩ := fixed a ha
    obtain ⟨q, hq⟩ := ih hp
    exact ⟨b :: q, by simp [hb, hq]⟩

/-- Every compatible table on a Frobenius-closed set has an interpolant of the
same degree bound with base-field coefficients. The preimage condition on nodes
also permits shorter orbits and intersections among the opening sets. -/
theorem interpolateOverBase (m : Map B K) (σ : Map K K)
    (fixed : ∀ x, σ.apply x = x → ∃ b, m.apply b = x)
    (nodes : List K) (unique : nodes.Nodup)
    (closed : ∀ y ∈ nodes, ∃ x ∈ nodes, σ.apply x = y)
    (sample : K → K) (compatible : ∀ x ∈ nodes, σ.apply (sample x) = sample (σ.apply x)) :
    ∃ p : List B, p.length ≤ nodes.length ∧
      ∀ x ∈ nodes, evaluate (p.map m.apply) x = sample x := by
  classical
  obtain ⟨c, bound, hit⟩ := interpolatingPolynomial nodes unique sample
  have stable : c.map σ.apply = c := by
    apply sameCoefficients _ _ nodes unique (by simp) (by simpa using bound)
    intro y hy
    obtain ⟨x, hx, rfl⟩ := closed y hy
    rw [mapEval, ← hit x hx, compatible x hx, hit _ hy]
  obtain ⟨p, hp⟩ := descendList m σ fixed c stable
  have size := congrArg List.length hp
  exact ⟨p, by simpa using (show (p.map m.apply).length ≤ nodes.length from size ▸ bound),
    fun x hx => hp ▸ (hit x hx).symm⟩

/-- A fixed-width pad, in the producer's increasing coefficient order. -/
def padEval (m : Map B K) {n : Nat} (r : Fin n → B) (x : K) : K :=
  evaluate ((List.ofFn r).map m.apply) x

private theorem padAdd (m : Map B K) {n : Nat} (r s : Fin n → B) (x : K) :
    padEval m (fun i => r i + s i) x = padEval m r x + padEval m s x := by
  induction n with
  | zero => simp [padEval, evaluate, Semiring.add_zero]
  | succ n ih =>
    simp only [padEval, List.ofFn_succ, List.map_cons, evaluate, m.add]
    have eq := ih (fun i => r i.succ) (fun i => s i.succ)
    simp only [padEval] at eq
    rw [eq]
    grind

private theorem padZeros (m : Map B K) (p : List B) (k : Nat) (x : K) :
    evaluate ((p ++ List.replicate k 0).map m.apply) x = evaluate (p.map m.apply) x := by
  induction p with
  | nil =>
    induction k with
    | zero => rfl
    | succ k ih =>
      simp only [List.nil_append, List.replicate_succ, List.map_cons, evaluate, m.zero,
        List.map_nil] at *
      rw [ih]
      grind
  | cons a p ih =>
    simp only [List.cons_append, List.map_cons, evaluate, ih]

private theorem extendPad (m : Map B K) (n : Nat) (p : List B) (bound : p.length ≤ n) :
    ∃ r : Fin n → B, ∀ x, padEval m r x = evaluate (p.map m.apply) x := by
  let q := p ++ List.replicate (n-p.length) 0
  have len : q.length = n := by simp [q]; omega
  obtain ⟨r, eq⟩ : ∃ r : Fin n → B, List.ofFn r = q := by
    rw [← len]
    exact ⟨_, List.ofFn_getElem⟩
  exact ⟨r, fun x => by rw [padEval, eq]; exact padZeros m p _ x⟩

/-- For fixed coins, each opening is a witness value plus the vanishing polynomial
times the independent pad. -/
def traceView (m : Map B K) (w : K → K) (r : Fin 162 → B) (x : K) : K :=
  w x + (x^65536 - 1) * padEval m r x

/-- Translation of every one of the 162 pad coefficients by a fixed vector
permutes the complete pad space, with subtraction providing its inverse. -/
theorem padTranslationInverse {n : Nat} (s r : Fin n → B) :
    (fun i => (r i + s i) - s i) = r ∧ (fun i => (r i - s i) + s i) = r := by
  constructor <;> funext i <;> grind

/-- For two witnesses, a single reversible pad translation preserves every opened
value on the joint current-row, next-row and OOD closure. With uniform pads this
bijection gives identical distributions on that fixed view. The normalized difference
must respect Frobenius, as it does for evaluations of base-field witness polynomials. -/
theorem traceViewCoupling (m : Map B K) (σ : Map K K)
    (fixed : ∀ x, σ.apply x = x → ∃ b, m.apply b = x)
    (nodes : List K) (unique : nodes.Nodup) (width : nodes.length ≤ 162)
    (closed : ∀ y ∈ nodes, ∃ x ∈ nodes, σ.apply x = y)
    (offTrace : ∀ x ∈ nodes, x^65536 - 1 ≠ 0) (w₁ w₂ : K → K)
    (compatible : ∀ x ∈ nodes,
      σ.apply ((w₁ x - w₂ x) / (x^65536 - 1)) =
        (w₁ (σ.apply x) - w₂ (σ.apply x)) / ((σ.apply x)^65536 - 1)) :
    ∃ s : Fin 162 → B, ∀ r x, x ∈ nodes →
      traceView m w₂ (fun i => r i + s i) x = traceView m w₁ r x := by
  obtain ⟨p, hp, hit⟩ := interpolateOverBase m σ fixed nodes unique closed _ compatible
  obtain ⟨s, lift⟩ := extendPad m 162 p (Nat.le_trans hp width)
  refine ⟨s, fun r x hx => ?_⟩
  rw [traceView, traceView, padAdd, lift, hit x hx, Field.div_eq_mul_inv]
  have cancel := Field.mul_inv_cancel (offTrace x hx)
  grind

theorem mapSub (σ : Map B K) (a b : B) :
    σ.apply (a-b) = σ.apply a - σ.apply b := by
  have eq := σ.add (a-b) b
  rw [show a-b+b = a by grind] at eq
  grind

theorem mapPow (σ : Map B K) (a : B) (n : Nat) :
    σ.apply (a^n) = (σ.apply a)^n := by
  induction n with
  | zero => simp only [Semiring.pow_zero, σ.one]
  | succ n ih => simp only [Semiring.pow_succ, σ.mul, ih]

theorem mapDiv (σ : Map K K) (a b : K) (nz : b ≠ 0) :
    σ.apply (a/b) = σ.apply a / σ.apply b := by
  have prod := σ.mul b b⁻¹
  rw [Field.mul_inv_cancel nz, σ.one] at prod
  have imageNz : σ.apply b ≠ 0 := by
    intro eq
    rw [eq, Semiring.zero_mul] at prod
    exact Field.zero_ne_one prod.symm
  have inv := Field.mul_inv_cancel imageNz
  rw [Field.div_eq_mul_inv, Field.div_eq_mul_inv, σ.mul]
  grind

private theorem witnessCompatible (m : Map B K) (σ : Map K K)
    (base : ∀ b, σ.apply (m.apply b) = m.apply b) (p : List B) (x : K) :
    σ.apply (evaluate (p.map m.apply) x) = evaluate (p.map m.apply) (σ.apply x) := by
  rw [← mapEval, List.map_map]
  simp [Function.comp_def, base]

/-- Two arbitrary base-field witness polynomials admit the same fixed opening view
under a permutation of the producer's 162 independent pad coordinates. -/
theorem witnessTraceCoupling (m : Map B K) (σ : Map K K)
    (fixed : ∀ x, σ.apply x = x ↔ ∃ b, m.apply b = x)
    (nodes : List K) (unique : nodes.Nodup) (width : nodes.length ≤ 162)
    (closed : ∀ y ∈ nodes, ∃ x ∈ nodes, σ.apply x = y)
    (offTrace : ∀ x ∈ nodes, x^65536 - 1 ≠ 0) (p q : List B) :
    ∃ s : Fin 162 → B, ∀ r x, x ∈ nodes →
      traceView m (evaluate (q.map m.apply)) (fun i => r i + s i) x =
      traceView m (evaluate (p.map m.apply)) r x := by
  have base (b : B) := (fixed (m.apply b)).2 ⟨b, rfl⟩
  apply traceViewCoupling m σ (fun x => (fixed x).1) nodes unique width closed offTrace
  intro x hx
  rw [mapDiv _ _ _ (offTrace x hx), mapSub, mapSub, mapPow, σ.one,
    witnessCompatible m σ base p x, witnessCompatible m σ base q x]

/-- The quotient and composition pads have coefficients in the opening field itself. -/
def identityMap : Map K K := ⟨id, rfl, rfl, fun _ _ => rfl, fun _ _ => rfl⟩

/-- Given the same reconstructed quotient on the queries and OOD point, a
permutation of the 78 independent extension-field coefficients makes *both*
masked chunk openings identical, even for unequal chunk degrees. -/
theorem quotientPairCoupling (nodes : List K) (unique : nodes.Nodup) (width : nodes.length ≤ 78)
    (lo₁ hi₁ lo₂ hi₂ : K → K)
    (total : ∀ x ∈ nodes, lo₁ x + x^65536 * hi₁ x = lo₂ x + x^65536 * hi₂ x) :
    ∃ s : Fin 78 → K, ∀ (r : Fin 78 → K) x, x ∈ nodes →
      let shifted := padEval identityMap (fun i => r i + s i) x
      let original := padEval identityMap r x
      (lo₂ x + x^65536 * shifted, hi₂ x - shifted) =
        (lo₁ x + x^65536 * original, hi₁ x - original) := by
  classical
  obtain ⟨p, hp, hit⟩ := interpolatingPolynomial nodes unique (fun x => hi₂ x - hi₁ x)
  obtain ⟨s, lift⟩ := extendPad (identityMap (K := K)) 78 p (Nat.le_trans hp width)
  refine ⟨s, fun r x hx => ?_⟩
  dsimp only
  rw [padAdd, lift]
  simp only [identityMap, List.map_id] at *
  rw [← hit x hx]
  have agree := total x hx
  congr 1 <;> grind

private def orbit (f : K → K) (z : K) : List K := [z, f z, f (f z), f (f (f z))]

omit [Field K] in
private theorem orbitPreimage (f : K → K) (period : ∀ y, f (f (f (f y))) = y)
    (z y : K) (hy : y ∈ orbit f z) : ∃ x ∈ orbit f z, f x = y := by
  simp only [orbit, List.mem_cons, List.not_mem_nil, or_false] at *
  rcases hy with rfl | rfl | rfl | rfl
  · exact ⟨_, .inr (.inr (.inr rfl)), period _⟩
  · exact ⟨_, .inl rfl, rfl⟩
  · exact ⟨_, .inr (.inl rfl), rfl⟩
  · exact ⟨_, .inr (.inr (.inl rfl)), rfl⟩

/-- The current and next rows for every base query, and the two Frobenius orbits.
A quadratic OOD challenge or overlapping rows may repeat points in this list. -/
def closure (m : Map B K) (σ : Map K K) (queries : List B) (ω : B) (z : K) : List K :=
  (queries ++ queries.map (fun x => ω*x)).map m.apply ++
    (orbit σ.apply z ++ orbit σ.apply (m.apply ω * z))

omit [Field K] in
private theorem distinctSupport (xs : List K) :
    ∃ ys : List K, ys.Nodup ∧ ys.length ≤ xs.length ∧ ∀ x, x ∈ ys ↔ x ∈ xs := by
  classical
  induction xs with
  | nil => exact ⟨[], .nil, Nat.le_refl 0, fun _ => Iff.rfl⟩
  | cons a xs ih =>
    obtain ⟨ys, unique, size, mem⟩ := ih
    by_cases h : a ∈ ys
    · refine ⟨ys, unique, by simp; omega, fun x => ?_⟩
      simp only [List.mem_cons, ← mem]
      grind
    · exact ⟨a :: ys, List.nodup_cons.mpr ⟨h, unique⟩, Nat.succ_le_succ size,
        fun x => by simp only [List.mem_cons, mem]⟩

/-- At most 77 base queries fit the real 162-coefficient trace pad even after
including next rows and both conjugate orbits. Only field and off-subgroup
conditions remain on coordinates. No orbit disjointness or degree-four OOD
assumption is needed. -/
theorem profileTraceCoupling (m : Map B K) (σ : Map K K)
    (fixed : ∀ x, σ.apply x = x ↔ ∃ b, m.apply b = x)
    (period : ∀ x, σ.apply (σ.apply (σ.apply (σ.apply x))) = x)
    (queries : List B) (count : queries.length ≤ 77) (ω : B) (z : K)
    (offTrace : ∀ x ∈ closure m σ queries ω z, x^65536 - 1 ≠ 0) (p q : List B) :
    ∃ s : Fin 162 → B, ∀ r x, x ∈ closure m σ queries ω z →
      traceView m (evaluate (q.map m.apply)) (fun i => r i + s i) x =
      traceView m (evaluate (p.map m.apply)) r x := by
  let xs := closure m σ queries ω z
  obtain ⟨nodes, unique, bound, mem⟩ := distinctSupport xs
  have width : nodes.length ≤ 162 := by
    simp only [xs, closure, List.length_append, List.length_map, orbit, List.length_cons,
      List.length_nil] at bound
    omega
  have closed (y : K) (hy : y ∈ nodes) : ∃ x ∈ nodes, σ.apply x = y := by
    have hx := (mem y).1 hy
    simp only [xs, closure, List.mem_append] at hx
    rcases hx with h | h | h
    · obtain ⟨b, _, rfl⟩ := List.mem_map.mp h
      exact ⟨_, hy, (fixed _).2 ⟨_, rfl⟩⟩
    · obtain ⟨x, hx, eq⟩ := orbitPreimage _ period _ _ h
      exact ⟨x, (mem x).2 (List.mem_append_right _ (List.mem_append_left _ hx)), eq⟩
    · obtain ⟨x, hx, eq⟩ := orbitPreimage _ period _ _ h
      exact ⟨x, (mem x).2 (List.mem_append_right _ (List.mem_append_right _ hx)), eq⟩
  obtain ⟨s, shift⟩ := witnessTraceCoupling m σ fixed nodes unique width closed
    (fun x hx => offTrace x ((mem x).1 hx)) p q
  exact ⟨s, fun r x hx => shift r x ((mem x).2 hx)⟩


/-- For a fixed challenge the producer adds its bounded DEEP relation polynomial
to the independent 131072-coefficient pad. Given equal relation evaluations at
the queries, translation couples the complete composition polynomial, every
deterministic FRI disclosure computed from it, and the opened pad values. -/
theorem compositionCoupling {View : Type w} (disclose : (Fin 131072 → K) → View)
    (d₁ d₂ : Fin 131072 → K) (nodes : List K)
    (agree : ∀ x ∈ nodes, padEval identityMap d₁ x = padEval identityMap d₂ x) :
    ∃ s : Fin 131072 → K, ∀ r : Fin 131072 → K,
      (fun i => (r i + s i) + d₂ i) = (fun i => r i + d₁ i) ∧
      disclose (fun i => (r i + s i) + d₂ i) = disclose (fun i => r i + d₁ i) ∧
      ∀ x ∈ nodes, padEval identityMap (fun i => r i + s i) x = padEval identityMap r x := by
  let s := fun i => d₁ i - d₂ i
  refine ⟨s, fun r => ?_⟩
  have same : (fun i => (r i + s i) + d₂ i) = (fun i => r i + d₁ i) := by
    funext i
    dsimp [s]
    grind
  refine ⟨same, congrArg disclose same, fun x hx => ?_⟩
  have eq := congrArg (fun p => padEval identityMap p x) same
  simp only [padAdd] at eq
  have h := agree x hx
  rw [h] at eq
  rw [padAdd]
  grind


/-- A unital map between fields is injective. -/
theorem Map.injective (m : Map B K) {a b : B} (eq : m.apply a = m.apply b) : a = b := by
  apply Classical.byContradiction
  intro different
  have nz : a-b ≠ 0 := by grind
  have prod := m.mul (a-b) (a-b)⁻¹
  rw [Field.mul_inv_cancel nz, m.one, mapSub, eq] at prod
  exact Field.zero_ne_one (α := K) (by grind)

/-- A base-field query maps to the initial LDE coset. Multiplying it by the
trace generator advances exactly one trace row. -/
def queryPoint [IsCharP B QuerySampler.modulus] (i : Nat) : B :=
  letI := Semiring.natCast (α := B)
  (Geometry.initialOffset : B) * (Geometry.initialRoot : B)^i

private theorem powTimes (x : B) (n m : Nat) : (x^n)^m = x^(n*m) := by
  induction m with
  | zero => simp [Semiring.pow_zero]
  | succ m ih => rw [Semiring.pow_succ, ih, Nat.mul_succ, Semiring.pow_add]

attribute [local instance] Semiring.natCast

/-- Every current row, next row and OOD conjugate lies outside the trace subgroup.
The two checked integer powers for the fixed LDE coset suffice at every index. -/
theorem offTraceOnCoset [IsCharP B QuerySampler.modulus] (m : Map B K) (σ : Map K K)
    (frobenius : ∀ x, σ.apply x = x^QuerySampler.modulus)
    (fixed : ∀ x, σ.apply x = x ↔ ∃ b, m.apply b = x)
    (indices : List Nat) (z : K) (ood : ¬ ∃ b, m.apply b = z) :
    ∀ x ∈ closure m σ (indices.map queryPoint) ((Geometry.initialRoot : B)^128) z,
      x^65536 - 1 ≠ 0 := by
  let ω : B := (Geometry.initialRoot : B)^128
  have dom := Geometry.initial_domain (F := B)
  have ωPower : ω^65536 = 1 := by
    change ((Geometry.initialRoot : B)^128)^65536 = 1
    rw [powTimes]
    exact dom.1
  have baseOff (i : Nat) : (queryPoint i : B)^65536 ≠ 1 := by
    intro h
    have lifted : ((queryPoint i : B)^65536)^128 = (1 : B)^128 := congrArg (fun a : B => a^128) h
    rw [powTimes, Semiring.one_pow] at lifted
    change ((Geometry.initialOffset : B) * (Geometry.initialRoot : B)^i)^8388608 = 1 at lifted
    rw [CommSemiring.mul_pow, powTimes, Nat.mul_comm i, ← powTimes, dom.1, Semiring.one_pow,
      Semiring.mul_one] at lifted
    exact dom.2.1 lifted
  have zOff : z^65536 ≠ 1 := by
    intro h
    apply ood
    apply (fixed z).1
    rw [frobenius, show QuerySampler.modulus = 65536*281474976645120+1 by decide,
      Semiring.pow_succ, ← powTimes, h, Semiring.one_pow, Semiring.one_mul]
  have rotated : (m.apply ω*z)^65536 ≠ 1 := by
    rw [CommSemiring.mul_pow, ← mapPow, ωPower, m.one, Semiring.one_mul]
    exact zOff
  have nextOff (a : K) (ha : a^65536 ≠ 1) : (σ.apply a)^65536 ≠ 1 := by
    intro eq
    exact ha (σ.injective (by rw [mapPow, σ.one, eq]))
  have orbitOff (a : K) (ha : a^65536 ≠ 1) (y : K) (hy : y ∈ orbit σ.apply a) :
      y^65536 ≠ 1 := by
    simp only [orbit, List.mem_cons, List.not_mem_nil, or_false] at hy
    rcases hy with rfl | rfl | rfl | rfl
    · exact ha
    · exact nextOff _ ha
    · exact nextOff _ (nextOff _ ha)
    · exact nextOff _ (nextOff _ (nextOff _ ha))
  intro x hx zero
  have eq : x^65536 = 1 := AddCommGroup.sub_eq_zero_iff.mp zero
  simp only [closure, List.mem_append] at hx
  rcases hx with hbase | hz | hrot
  · obtain ⟨b, hb, rfl⟩ := List.mem_map.mp hbase
    have bb : b^65536 = 1 := m.injective (by rw [mapPow, m.one]; exact eq)
    rcases List.mem_append.mp hb with hc | hn
    · obtain ⟨i, _, rfl⟩ := List.mem_map.mp hc
      exact baseOff i bb
    · obtain ⟨c, hc, rfl⟩ := List.mem_map.mp hn
      obtain ⟨i, _, rfl⟩ := List.mem_map.mp hc
      rw [CommSemiring.mul_pow, ωPower, Semiring.one_mul] at bb
      exact baseOff i bb
  · exact orbitOff z zOff _ hz eq
  · exact orbitOff _ rotated _ hrot eq

/-- For any accepted tape and an OOD point outside the base field, the actual
q77 coset and its two OOD orbits satisfy the trace masking theorem. The
Frobenius is the p-th power map with period four and the stated fixed field. -/
theorem q77TraceCoupling [IsCharP B QuerySampler.modulus] (m : Map B K) (σ : Map K K)
    (frobenius : ∀ x, σ.apply x = x^QuerySampler.modulus)
    (fixed : ∀ x, σ.apply x = x ↔ ∃ b, m.apply b = x)
    (period : ∀ x, σ.apply (σ.apply (σ.apply (σ.apply x))) = x)
    {tape indices : List Nat} (decoded : QuerySampler.decode tape = some indices)
    (z : K) (ood : ¬ ∃ b, m.apply b = z) (p q : List B) :
    let ω : B := (Geometry.initialRoot : B)^128
    ∃ s : Fin 162 → B, ∀ r x, x ∈ closure m σ (indices.map queryPoint) ω z →
      traceView m (evaluate (q.map m.apply)) (fun i => r i + s i) x =
      traceView m (evaluate (p.map m.apply)) r x := by
  apply profileTraceCoupling m σ fixed period
  · simp only [List.length_map, (QuerySampler.accepted_geometry decoded).1, Nat.le_refl]
  · exact offTraceOnCoset m σ frobenius fixed indices z ood

/-- The two masked quotient chunks are sampled at the base queries and the first
OOD point. Equal AIR numerators there force equal quotient totals, since this
whole set is off the trace subgroup. A permutation of the independent quartic
pad then preserves *both* chunks at every one of those points. -/
theorem q77QuotientCoupling [IsCharP B QuerySampler.modulus] (m : Map B K) (σ : Map K K)
    (frobenius : ∀ x, σ.apply x = x^QuerySampler.modulus)
    (fixed : ∀ x, σ.apply x = x ↔ ∃ b, m.apply b = x)
    {tape indices : List Nat} (decoded : QuerySampler.decode tape = some indices)
    (z : K) (ood : ¬ ∃ b, m.apply b = z) (lo₁ hi₁ lo₂ hi₂ : K → K) :
    let opened := z :: (indices.map (fun i => m.apply (queryPoint i)))
    (∀ x ∈ opened, (x^65536-1) * (lo₁ x + x^65536*hi₁ x) =
      (x^65536-1) * (lo₂ x + x^65536*hi₂ x)) →
    ∃ s : Fin 78 → K, ∀ (r : Fin 78 → K) x, x ∈ opened →
      let shifted := padEval identityMap (fun i => r i + s i) x
      let original := padEval identityMap r x
      (lo₂ x + x^65536 * shifted, hi₂ x - shifted) =
        (lo₁ x + x^65536 * original, hi₁ x - original) := by
  intro opened agree
  obtain ⟨nodes, unique, bound, mem⟩ := distinctSupport opened
  have width : nodes.length ≤ 78 := by
    simpa [opened, (QuerySampler.accepted_geometry decoded).1] using bound
  have off := offTraceOnCoset m σ frobenius fixed indices z ood
  obtain ⟨s, paired⟩ := quotientPairCoupling nodes unique width lo₁ hi₁ lo₂ hi₂ (by
    intro x hx
    have present := (mem x).1 hx
    have subset : x ∈ closure m σ (indices.map queryPoint) ((Geometry.initialRoot : B)^128) z := by
      rcases List.mem_cons.mp present with rfl | base
      · exact List.mem_append_right _ (List.mem_append_left _ (.head _))
      · obtain ⟨i, hi, rfl⟩ := List.mem_map.mp base
        exact List.mem_append_left _ (List.mem_map.mpr ⟨_, List.mem_append_left _
          (List.mem_map.mpr ⟨i, hi, rfl⟩), rfl⟩)
    have eq := congrArg (fun k => (x^65536-1)⁻¹ * k) (agree x present)
    simpa only [← Semiring.mul_assoc, Field.inv_mul_cancel (off x subset), Semiring.one_mul]
      using eq)
  exact ⟨s, fun r x hx => paired r x ((mem x).2 hx)⟩

end Fastpq.OpeningPrivacy
