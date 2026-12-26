import Fastpq.Security.Privacy

/-! The five-orbit argument in Appendix C.4. We use Frobenius descent instead of
constructing irreducible factors, and a counting injection instead of a dual basis.
A single quartic linear observation cannot obstruct five disjoint evaluation maps. -/

-- Rust: crates/fastpq_prover/src/backend/deep_composition.rs::const TRACE_COLUMNS:
-- Rust: crates/fastpq_prover/src/backend/deep_composition.rs::fn for_challenge(&self, lambda:
-- Rust: crates/fastpq_prover/src/backend/deep_composition.rs::fn base_value_at(&self, point:

namespace Fastpq.Security
open Lean.Grind Fastpq.OpeningPrivacy
open Sumeragi.Availability.Interpolation (evaluate)
variable {B K : Type} [Field B] [Field K]

/-- Cardinality comparison without a finite-type library. -/
theorem countInjection {A C : Type} {xs : List A} {ys : List C}
    (unique : xs.Nodup) (f : A → C) (inject : ∀ a ∈ xs, ∀ b ∈ xs, f a = f b → a = b)
    (maps : ∀ a ∈ xs, f a ∈ ys) : xs.length ≤ ys.length := by
  classical
  induction xs generalizing ys with
  | nil => simp
  | cons x xs ih =>
    obtain ⟨absent, rest⟩ := List.nodup_cons.mp unique
    have mem := maps x (.head _)
    have bound := ih (ys := ys.erase (f x)) rest
      (fun a ha b hb => inject a (.tail _ ha) b (.tail _ hb)) (by
        intro a ha
        have ne : f a ≠ f x := fun eq => absent (inject a (.tail _ ha) x (.head _) eq ▸ ha)
        exact (List.mem_erase_of_ne ne).mpr (maps a (.tail _ ha)))
    rw [List.length_erase_of_mem mem] at bound
    have pos : 0 < ys.length := List.length_pos_of_mem mem
    simp only [List.length_cons]
    omega

def prepend {A : Type} {n : Nat} (a : A) (r : Fin n → A) (i : Fin (n+1)) : A :=
  Fin.cases a r i

/-- Enumerate all vectors by adjoining one coordinate at a time. -/
def vectors {A : Type} (base : List A) : (n : Nat) → List (Fin n → A)
  | 0 => [fun i => Fin.elim0 i]
  | n+1 => base.flatMap fun a => (vectors base n).map (prepend a)

theorem vectorCount {A : Type} (base : List A) (n : Nat) :
    (vectors base n).length = base.length^n := by
  induction n with
  | zero => simp [vectors]
  | succ n ih =>
    rw [vectors, List.length_flatMap, Nat.pow_succ, Nat.mul_comm]
    simp only [List.length_map, ih]
    generalize base.length ^ n = size
    clear ih
    induction base with
    | nil => simp
    | cons _ _ h => simp only [List.map_cons, List.sum_cons, List.length_cons, Nat.succ_mul]; omega

theorem vectorsDistinct {A : Type} {base : List A} (distinct : base.Nodup) (n : Nat) :
    (vectors base n).Nodup := by
  induction n with
  | zero => simp [vectors]
  | succ n ih =>
    rw [vectors, List.Nodup, List.pairwise_flatMap]
    refine ⟨?_, ?_⟩
    · intro a _
      refine List.Pairwise.map _ (fun r s ne eq => ne ?_) ih
      funext i
      exact congrFun eq i.succ
    · refine List.Pairwise.imp ?_ distinct
      intro a b ne x hx y hy eq
      obtain ⟨r, _, rfl⟩ := List.mem_map.mp hx
      obtain ⟨s, _, rfl⟩ := List.mem_map.mp hy
      exact ne (congrFun eq 0)

/-- Canonical, finite representations of the base field and quartic extension. -/
structure FieldSizes (B K : Type) where
  base : List B
  extension : List K
  distinct : base.Nodup
  allBase : ∀ x, x ∈ base
  allExtension : ∀ x, x ∈ extension
  baseCount : base.length = QuerySampler.modulus
  quartic : extension.length = base.length^4

abbrev PrivateRow (B : Type) := Fin 301 → B

/-- The linear part of the fixed next-row total, with its F-linear action. -/
structure RowCheck (m : Map B K) where
  read : PrivateRow B → K
  linear : ∀ (a : B) (r t : PrivateRow B),
    read (fun j => a * (r j - t j)) = m.apply a * (read r - read t)

/-- Failure to cover the unrestricted row-evaluation image when the check
is held fixed. Each such failure supplies a missing target in the full image. -/
def BadPoint (m : Map B K) (c : RowCheck m) (x : K) : Prop :=
  ∃ b : PrivateRow B, ∀ w : PrivateRow B, c.read w = 0 → padEval m w x ≠ padEval m b x

/-- A Frobenius-stable block of at most four points with a marked element.
The proof also works for any disjoint closed blocks of the stated sizes. -/
structure OrbitBlock (σ : Map K K) where
  points : List K
  marked : K
  inside : marked ∈ points
  unique : points.Nodup
  bound : points.length ≤ 4
  closed : ∀ x ∈ points, σ.apply x ∈ points
  previous : ∀ y ∈ points, ∃ x ∈ points, σ.apply x = y

def Apart {σ : Map K K} (a b : OrbitBlock σ) : Prop :=
  ∀ x ∈ a.points, x ∉ b.points

theorem padExtend (m : Map B K) (p : List B) (n : Nat) (bound : p.length ≤ n) :
    ∃ r : Fin n → B, ∀ x, padEval m r x = evaluate (p.map m.apply) x := by
  induction n generalizing p with
  | zero =>
    have nil := List.length_eq_zero_iff.mp (Nat.eq_zero_of_le_zero bound)
    exact ⟨fun i => Fin.elim0 i, by simp [padEval, nil]⟩
  | succ n ih =>
    cases p with
    | nil =>
      obtain ⟨r,hr⟩ := ih [] (by simp)
      refine ⟨prepend 0 r, fun x => ?_⟩
      rw [padEval, List.ofFn_succ, List.map_cons, evaluate]
      change m.apply 0 + x * padEval m r x = _
      rw [m.zero, hr]
      simp [evaluate, Semiring.mul_zero, Semiring.add_zero]
    | cons a p =>
      obtain ⟨r,hr⟩ := ih p (by simpa using bound)
      refine ⟨prepend a r, fun x => ?_⟩
      rw [padEval, List.ofFn_succ, List.map_cons, evaluate]
      change m.apply a + x * padEval m r x = _
      rw [hr]
      rfl

theorem padFrobenius (m : Map B K) (σ : Map K K)
    (fixed : ∀ x, σ.apply x = x ↔ ∃ b, m.apply b = x)
    (r : PrivateRow B) (x : K) :
    σ.apply (padEval m r x) = padEval m r (σ.apply x) := by
  have base (b : B) := (fixed (m.apply b)).2 ⟨b, rfl⟩
  rw [padEval, padEval, ← mapEval, List.map_map]
  simp only [Function.comp_def, base]

/-- Simultaneous evaluation onto the product of five evaluation images.
The proof interpolates at at most twenty conjugates and descends to F. -/
theorem fiveBlockCRT (m : Map B K) (σ : Map K K)
    (fixed : ∀ x, σ.apply x = x ↔ ∃ b, m.apply b = x)
    (blocks : Fin 5 → OrbitBlock σ)
    (disjoint : ∀ i j, i ≠ j → Apart (blocks i) (blocks j))
    (targets : Fin 5 → PrivateRow B) (coeff : Fin 5 → B) :
    ∃ r : PrivateRow B, ∀ i, padEval m r (blocks i).marked =
      m.apply (coeff i) * padEval m (targets i) (blocks i).marked := by
  classical
  let ids := List.ofFn (fun i : Fin 5 => i)
  let nodes := ids.flatMap fun i => (blocks i).points
  have mem (x : K) : x ∈ nodes ↔ ∃ i, x ∈ (blocks i).points := by
    rw [List.mem_flatMap]
    exact ⟨fun ⟨i,_,p⟩ => ⟨i,p⟩, fun ⟨i,p⟩ => ⟨i,List.mem_ofFn.mpr ⟨i,rfl⟩,p⟩⟩
  have unique : nodes.Nodup := by
    rw [List.Nodup, List.pairwise_flatMap]
    refine ⟨fun i _ => (blocks i).unique, ?_⟩
    have distinct : ids.Nodup := by
      apply List.pairwise_iff_getElem.mpr
      intro i j hi hj lt
      simp only [ids, List.getElem_ofFn]
      exact fun eq => Nat.ne_of_lt lt (congrArg Fin.val eq)
    refine List.Pairwise.imp ?_ distinct
    intro i j ne x hx y hy eq
    exact disjoint i j ne x hx (eq.symm ▸ hy)
  have size : nodes.length ≤ 301 := by
    have aux (l : List (Fin 5)) : (l.flatMap fun i => (blocks i).points).length ≤ 4*l.length := by
      induction l with
      | nil => simp
      | cons i l ih =>
        rw [List.flatMap_cons, List.length_append, List.length_cons]
        have := (blocks i).bound
        omega
    exact Nat.le_trans (aux ids) (by simp [ids])
  let index := fun x => if h : x ∈ nodes then Classical.choose ((mem x).mp h) else 0
  have pick (i) (x : K) (hx : x ∈ (blocks i).points) : index x = i := by
    have h := (mem x).mpr ⟨i,hx⟩
    simp only [index, dif_pos h]
    exact Classical.byContradiction fun ne =>
      disjoint _ i ne x (Classical.choose_spec ((mem x).mp h)) hx
  let sample := fun x => m.apply (coeff (index x)) * padEval m (targets (index x)) x
  have compat (x : K) (hx : x ∈ nodes) : σ.apply (sample x) = sample (σ.apply x) := by
    obtain ⟨i,hi⟩ := (mem x).mp hx
    simp only [sample, pick i x hi, pick i _ ((blocks i).closed _ hi), σ.mul,
      padFrobenius m σ fixed, (fixed (m.apply (coeff i))).2 ⟨_, rfl⟩]
  have back (y : K) (hy : y ∈ nodes) : ∃ x ∈ nodes, σ.apply x = y := by
    obtain ⟨i,hi⟩ := (mem y).mp hy
    obtain ⟨x,hx,eq⟩ := (blocks i).previous y hi
    exact ⟨x, (mem x).mpr ⟨i,hx⟩, eq⟩
  obtain ⟨p, bound, hit⟩ := interpolateOverBase m σ (fun x => (fixed x).1)
    nodes unique back sample compat
  obtain ⟨r, eval⟩ := padExtend m p 301 (Nat.le_trans bound size)
  refine ⟨r, fun i => ?_⟩
  rw [eval, hit _ ((mem _).mpr ⟨i, (blocks i).inside⟩)]
  simp only [sample, pick i _ (blocks i).inside]

theorem padScaleSub (m : Map B K) {n : Nat} (a : B) (r t : Fin n → B) (x : K) :
    padEval m (fun j => a * (r j - t j)) x =
      m.apply a * (padEval m r x - padEval m t x) := by
  induction n with
  | zero => simp only [padEval, List.ofFn_zero, List.map_nil, evaluate]; grind
  | succ n ih =>
    have eq := ih (fun i => r i.succ) (fun i => t i.succ)
    simp only [padEval] at eq
    simp only [padEval, List.ofFn_succ, List.map_cons, evaluate, mapSub, m.mul, eq]
    grind

/-- A choice of one missing target on each of five bad blocks would encode
five arbitrary F scalars in one quartic observation. -/
theorem noFiveBad (m : Map B K) (σ : Map K K) (sizes : FieldSizes B K)
    (fixed : ∀ x, σ.apply x = x ↔ ∃ b, m.apply b = x)
    (c : RowCheck m) (blocks : Fin 5 → OrbitBlock σ)
    (disjoint : ∀ i j, i ≠ j → Apart (blocks i) (blocks j))
    (bad : ∀ i, BadPoint m c (blocks i).marked) : False := by
  classical
  let targets := fun i => Classical.choose (bad i)
  have miss (i) : ∀ w : PrivateRow B, c.read w = 0 →
      padEval m w (blocks i).marked ≠ padEval m (targets i) (blocks i).marked :=
    Classical.choose_spec (bad i)
  have crt := fiveBlockCRT m σ fixed blocks disjoint targets
  let r := fun a => Classical.choose (crt a)
  have ev (a i) : padEval m (r a) (blocks i).marked =
      m.apply (a i) * padEval m (targets i) (blocks i).marked :=
    Classical.choose_spec (crt a) i
  have inj (a b : Fin 5 → B) (eq : c.read (r a) = c.read (r b)) : a = b := by
    funext i
    apply Classical.byContradiction; intro ne
    have nz : a i - b i ≠ 0 := fun h => ne (AddCommGroup.sub_eq_zero_iff.mp h)
    let scale := (a i - b i)⁻¹
    have unit : m.apply (a i) * m.apply scale - m.apply (b i) * m.apply scale = 1 := by
      have one := congrArg m.apply (Field.mul_inv_cancel nz)
      rw [m.mul, mapSub, m.one] at one
      unfold scale
      grind only
    apply miss i (fun j => scale * (r a j - r b j))
    · rw [c.linear, eq]
      grind only
    · rw [padScaleSub, ev, ev]
      grind only
  have size := countInjection (vectorsDistinct sizes.distinct 5) (ys := sizes.extension)
    (fun a => c.read (r a)) (fun a _ b _ => inj a b) (fun _ _ => sizes.allExtension _)
  rw [vectorCount, sizes.quartic, sizes.baseCount] at size
  exact (by decide : ¬ QuerySampler.modulus^5 ≤ QuerySampler.modulus^4) size

/-- Repeated conjugates are grouped before this count. A marked element on each
exceptional block can be any point witnessing the failure of surjectivity. -/
theorem badBlockCount (m : Map B K) (σ : Map K K) (sizes : FieldSizes B K)
    (fixed : ∀ x, σ.apply x = x ↔ ∃ b, m.apply b = x)
    (c : RowCheck m) (blocks : List (OrbitBlock σ))
    (disjoint : blocks.Pairwise Apart)
    (bad : ∀ b ∈ blocks, BadPoint m c b.marked) : blocks.length ≤ 4 := by
  apply Classical.byContradiction; intro large
  let five := fun i : Fin 5 => blocks[i.val]'(by omega)
  apply noFiveBad m σ sizes fixed c five
  · intro i j ne x hi hj
    have sep := List.pairwise_iff_getElem.mp disjoint
    have diff : i.val ≠ j.val := fun eq => ne (Fin.ext eq)
    rcases Nat.lt_or_gt_of_ne diff with lt | gt
    · exact sep _ _ (by omega : i.val < blocks.length) (by omega : j.val < blocks.length) lt x hi hj
    · exact sep _ _ (by omega : j.val < blocks.length) (by omega : i.val < blocks.length) gt x hj hi
  · exact fun i => bad _ (List.getElem_mem (l := blocks) (n := i.val) (by omega))

end Fastpq.Security
