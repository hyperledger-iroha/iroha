import Fastpq.Security.PrivacyCRT

/-! Finite event counts for a hidden row and a joined opening. The conditioning
space is a list of equally weighted coins. A shift is required to preserve that
space and be injective there. No independence between guesses is used. -/

-- Rust: crates/fastpq_prover/src/backend/deep_composition.rs::fn base_value_at(&self, point:
-- Rust: crates/fastpq_prover/src/backend/deep_masked_replay.rs::fn coefficient(&self, column:
-- Rust: crates/fastpq_prover/src/backend/deep_polynomial.rs::fn compose(&self, lambda:

namespace Fastpq.Security
open Lean.Grind Fastpq.OpeningPrivacy
open Sumeragi.Availability.Interpolation (evaluate)
variable {B K A : Type} [Field B] [Field K]

def pairs {X Y : Type} (xs : List X) (ys : List Y) : List (X × Y) :=
  xs.flatMap fun x => ys.map (Prod.mk x)

theorem pairCount {X Y : Type} (xs : List X) (ys : List Y) :
    (pairs xs ys).length = xs.length * ys.length := by
  induction xs with
  | nil => simp [pairs]
  | cons x xs ih =>
    simp only [pairs, List.flatMap_cons, List.length_append, List.length_map] at *
    rw [ih, List.length_cons, Nat.succ_mul, Nat.add_comm]

theorem inPairs {X Y : Type} {xs : List X} {ys : List Y} {a : X × Y} :
    a ∈ pairs xs ys ↔ a.1 ∈ xs ∧ a.2 ∈ ys := by
  cases a
  simp [pairs, List.mem_flatMap, List.mem_map]

theorem pairsDistinct {X Y : Type} {xs : List X} {ys : List Y}
    (hx : xs.Nodup) (hy : ys.Nodup) : (pairs xs ys).Nodup := by
  rw [pairs, List.Nodup, List.pairwise_flatMap]
  refine ⟨fun x _ => List.Pairwise.map _ (fun _ _ ne eq => ne (congrArg Prod.snd eq)) hy, ?_⟩
  refine List.Pairwise.imp ?_ hx
  intro a b ne x px y py eq
  obtain ⟨_,_,rfl⟩ := List.mem_map.mp px
  obtain ⟨_,_,rfl⟩ := List.mem_map.mp py
  exact ne (congrArg Prod.fst eq)

/-- Translation action on a fixed public fiber. Every allowed perturbation lifts
to an injective permutation of the coins giving that same disclosure. -/
structure Fiber (m : Map B K) (c : RowCheck m) (A : Type) where
  coins : List A
  unique : coins.Nodup
  row : A → PrivateRow B
  move : PrivateRow B → A → A
  preserves : ∀ w, c.read w = 0 → ∀ a ∈ coins, move w a ∈ coins
  action : ∀ w, c.read w = 0 → ∀ a ∈ coins, ∀ j, row (move w a) j = row a j + w j
  injective : ∀ w, c.read w = 0 → ∀ a ∈ coins, ∀ b ∈ coins, move w a = move w b → a = b

/-- Translating each successful guess by a list of distinct observable
increments embeds the product into the original conditional sample space. -/
theorem fiberCount {m : Map B K} {c : RowCheck m} (f : Fiber m c A)
    {X : Type} (xs : List X) (unique : xs.Nodup) (delta : X → PrivateRow B)
    (ker : ∀ x ∈ xs, c.read (delta x) = 0) (win : A → Bool)
    (separate : ∀ x ∈ xs, ∀ y ∈ xs, ∀ a ∈ f.coins, ∀ b ∈ f.coins,
      win a → win b → f.move (delta x) a = f.move (delta y) b → x = y) :
    xs.length * f.coins.countP win ≤ f.coins.length := by
  rw [List.countP_eq_length_filter, ← pairCount]
  apply countInjection (pairsDistinct unique (List.Pairwise.filter _ f.unique))
    (fun p => f.move (delta p.1) p.2)
  · intro a ha b hb eq
    obtain ⟨x,a⟩ := a
    obtain ⟨y,b⟩ := b
    obtain ⟨hx,ha⟩ := inPairs.mp ha
    obtain ⟨hy,hb⟩ := inPairs.mp hb
    obtain ⟨ha,wa⟩ := List.mem_filter.mp ha
    obtain ⟨hb,wb⟩ := List.mem_filter.mp hb
    have same := separate x hx y hy a ha b hb wa wb eq
    subst y
    exact Prod.ext rfl (f.injective _ (ker x hx) a ha b hb eq)
  · intro p hp
    obtain ⟨hx,ha⟩ := inPairs.mp hp
    exact f.preserves _ (ker _ hx) _ (List.mem_filter.mp ha).1

set_option exponentiation.threshold 320 in
/-- Count the kernel by partitioning all rows according to their single
quartic readout. No rank-nullity theorem or independence hypothesis is required. -/

theorem rowGuess {m : Map B K} {c : RowCheck m} (sizes : FieldSizes B K)
    (f : Fiber m c A) (win : A → Bool)
    (guess : ∀ a ∈ f.coins, ∀ b ∈ f.coins, win a → win b → f.row a = f.row b) :
    QuerySampler.modulus^297 * f.coins.countP win ≤ f.coins.length := by
  classical
  let rows := vectors sizes.base 301
  let valid := fun r => decide (c.read r = 0)
  let kernel := rows.filter valid
  have allRows {n : Nat} (r : Fin n → B) : r ∈ vectors sizes.base n := by
    induction n with
    | zero =>
      rw [vectors, List.mem_singleton]
      exact funext fun i => Fin.elim0 i
    | succ n ih =>
      rw [vectors, List.mem_flatMap]
      refine ⟨r 0, sizes.allBase _, List.mem_map.mpr ⟨_,ih (fun i => r i.succ),?_⟩⟩
      funext i
      exact Fin.cases (motive := fun i => prepend (r 0) (fun i => r i.succ) i = r i) rfl
        (fun _ => rfl) i
  let repr := fun x => if h : ∃ r, c.read r = x then Classical.choose h else fun _ => 0
  have reads (r) : c.read (repr (c.read r)) = c.read r := by
    have h : ∃ s, c.read s = c.read r := ⟨r,rfl⟩
    simp only [repr, dif_pos h]
    exact Classical.choose_spec h
  let delta := fun r j => (1:B) * (r j - repr (c.read r) j)
  have lower : rows.length ≤ (pairs sizes.extension kernel).length := by
    apply countInjection (vectorsDistinct sizes.distinct 301) (fun r => (c.read r, delta r))
    · intro a _ b _ eq
      have read : c.read a = c.read b := congrArg Prod.fst eq
      have same : delta a = delta b := congrArg Prod.snd eq
      funext j
      have h := congrFun same j
      simp only [delta, read, Semiring.one_mul] at h
      grind only
    · intro a _
      apply inPairs.mpr
      refine ⟨sizes.allExtension _, List.mem_filter.mpr ⟨allRows _, ?_⟩⟩
      change decide (c.read (delta a) = 0) = true
      apply _root_.decide_eq_true
      unfold delta
      rw [c.linear, reads]
      grind only
  change (vectors sizes.base 301).length ≤ _ at lower
  have decompose (p : Nat) : p^301 = p^4 * p^297 := Nat.pow_add p 4 297
  rw [vectorCount, pairCount, sizes.quartic,
      decompose, sizes.baseCount] at lower
  have width := Nat.le_of_mul_le_mul_left lower (by decide : 0 < QuerySampler.modulus ^ 4)
  refine Nat.le_trans (Nat.mul_le_mul_right _ width) (fiberCount f kernel
    (List.Pairwise.filter _ (vectorsDistinct sizes.distinct 301)) id ?_ win ?_)
  · exact fun x hx => of_decide_eq_true (List.mem_filter.mp hx).2
  · intro x hx y hy a ha b hb wa wb eq
    have ex := f.action x (of_decide_eq_true (List.mem_filter.mp hx).2) a ha
    have ey := f.action y (of_decide_eq_true (List.mem_filter.mp hy).2) b hb
    funext j
    have same := congrFun (congrArg f.row eq) j
    simp only [id, ex, ey, guess a ha b hb wa wb] at same
    grind only

/-- At a nonexceptional point of orbit length d, a guess of the weighted
row sum costs a factor p^d. The orbit hypotheses allow lengths 1, 2 and 4. -/
theorem evalGuess {m : Map B K} {c : RowCheck m} (sizes : FieldSizes B K)
    (f : Fiber m c A) (σ : Map K K)
    (fixed : ∀ x, σ.apply x = x ↔ ∃ b, m.apply b = x)
    (x : K) (good : ¬ BadPoint m c x) (nodes : List K) (unique : nodes.Nodup)
    (width : nodes.length ≤ 301)
    (conjugate : ∀ y ∈ nodes, y = x ∨ y = σ.apply x ∨
      y = σ.apply (σ.apply x) ∨ y = σ.apply (σ.apply (σ.apply x)))
    (win : A → Bool)
    (guess : ∀ a ∈ f.coins, ∀ b ∈ f.coins, win a → win b →
      padEval m (f.row a) x = padEval m (f.row b) x) :
    QuerySampler.modulus^nodes.length * f.coins.countP win ≤ f.coins.length := by
  classical
  have reach (p : Fin nodes.length → B) : ∃ w : PrivateRow B,
      c.read w = 0 ∧ padEval m w x = padEval m p x := by
    obtain ⟨r,hr⟩ := padExtend m (List.ofFn p) 301 (by simpa)
    apply Classical.byContradiction
    intro none
    exact good ⟨r, fun w hw eq => none ⟨w,hw,eq.trans (hr _)⟩⟩
  let delta := fun p => Classical.choose (reach p)
  have ker (p) := (Classical.choose_spec (reach p)).1
  have val (p) : padEval m (delta p) x = padEval m p x := (Classical.choose_spec (reach p)).2
  rw [← sizes.baseCount, ← vectorCount]
  apply fiberCount f _ (vectorsDistinct sizes.distinct _) delta (fun p _ => ker p)
  intro p _ q _ a ha b hb wa wb eq
  have row (r u) (hu : u ∈ f.coins) :
      padEval m (f.row (f.move (delta r) u)) x =
        padEval m (f.row u) x + padEval m r x := by
    rw [funext (f.action _ (ker r) u hu), evalPadAdd, val]
  have same := congrArg (fun u => padEval m (f.row u) x) eq
  dsimp only at same
  rw [row _ _ ha, row _ _ hb, guess a ha b hb wa wb] at same
  have start : padEval m p x = padEval m q x := by grind only
  have step (y) (h : padEval m p y = padEval m q y) :
      padEval m p (σ.apply y) = padEval m q (σ.apply y) := by
    have applyF (r : Fin nodes.length → B) :
        σ.apply (padEval m r y) = padEval m r (σ.apply y) := by
      have base (b : B) := (fixed (m.apply b)).2 ⟨b, rfl⟩
      rw [padEval, padEval, ← mapEval, List.map_map]
      simp only [Function.comp_def, base]
    rw [← applyF, ← applyF, h]
  have polys := sameCoefficients ((List.ofFn p).map m.apply) ((List.ofFn q).map m.apply)
    nodes unique (by simp) (by simp) (by
      intro y hy
      rcases conjugate y hy with rfl | rfl | rfl | rfl
      · exact start
      · exact step _ start
      · exact step _ (step _ start)
      · exact step _ (step _ (step _ start)))
  funext i
  apply m.injective
  have get := congrArg (fun l => l[i.val]?) polys
  simpa only [List.getElem?_map, List.getElem?_eq_getElem (by simp : i.val < (List.ofFn p).length),
    List.getElem?_eq_getElem (by simp : i.val < (List.ofFn q).length),
    List.getElem_ofFn, Option.map_some, Option.some.injEq] using get

end Fastpq.Security
