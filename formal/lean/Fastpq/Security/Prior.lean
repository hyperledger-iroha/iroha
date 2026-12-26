import Fastpq.Security.PrivacyEntropy
import Fastpq.Security.HybridExample

/-! Appendix C.5. Address probabilities before an honest batch is installed.
A position is fixed by its typed address. Four field constants in distinct
retained columns already suffice, even at a quadratic OOD point. The joined
tree uses the independent degree-131071 composition mask. -/

-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn prepare_parent(
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn hash_ood(
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn chain(
-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn build_unobserved<
-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn open_quotient_masks(
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::fn tape_bytes(

namespace Fastpq.Security.Prior
open Lean.Grind OpeningPrivacy OpeningView FixedView
open Sumeragi.Availability.Interpolation (evaluate)
variable {B K : Type} [Field B] [Field K]

/-- Translating one successful event in k disjoint ways injects k
copies of that event into the uniform source. -/
theorem copies {X Y : Type} (xs : List X) (ys : List Y) (win : X → Bool)
    (ux : xs.Nodup) (uy : ys.Nodup) (all : ∀ x, x ∈ xs) (move : Y → X → X)
    (separate : ∀ x z, win x → win z → ∀ a b, move a x = move b z → a = b)
    (undo : ∀ y x z, move y x = move y z → x = z) :
    ys.length * xs.countP win ≤ xs.length := by
  rw [List.countP_eq_length_filter, ← pairCount]
  apply countInjection (pairsDistinct uy (List.Pairwise.filter _ ux))
    (fun t => move t.1 t.2) _ (fun _ _ => all _)
  rintro ⟨a,x⟩ hx ⟨b,z⟩ hz same
  obtain ⟨_,wx⟩ := List.mem_filter.mp (inPairs.mp hx).2
  obtain ⟨_,wz⟩ := List.mem_filter.mp (inPairs.mp hz).2
  have eq := separate x z wx wz a b same
  subst b
  exact congrArg (Prod.mk a) (undo a x z same)

def bump {n : Nat} (a : B) (r : Fin (n+1) → B) : Fin (n+1) → B :=
  Fin.cases (r 0 + a) (fun i => r i.succ)

theorem unbump {n : Nat} (a : B) (r s : Fin (n+1) → B) (eq : bump a r = bump a s) :
    r = s := by
  funext i
  cases i using Fin.cases with
  | zero =>
    have h : r 0 + a = s 0 + a := congrFun eq 0
    grind
  | succ j => exact congrFun eq j.succ

theorem bumped {n : Nat} (m : Map B K) (x : K) (a : B) (r : Fin (n+1) → B) :
    padEval m (bump a r) x = padEval m r x + m.apply a := by
  simp only [padEval, List.ofFn_succ, List.map_cons, evaluate, bump,
    Fin.cases_zero, Fin.cases_succ, m.add]
  grind

def byColumn (a : Fin 4 → B) (j : Fin 301) : B :=
  if h : j.val < 4 then a ⟨j.val,h⟩ else 0

def translate (a : Fin 4 → B) (r : Pads B) : Pads B :=
  fun j => bump (byColumn a j) (r j)

theorem trace (m : Map B K) (s : FieldSizes B K) (cols : Columns B) (x : K)
    (off : x^65536 - 1 ≠ 0) (coins : List (Pads B))
    (unique : coins.Nodup) (full : ∀ r, r ∈ coins)
    (win : Pads B → Bool) (target : Fin 301 → K)
    (fixes : ∀ r, win r → row m cols r x = target) :
    s.extension.length * coins.countP win ≤ coins.length := by
  rw [s.quartic, ← vectorCount]
  apply copies _ _ _ unique (vectorsDistinct s.distinct 4) full translate
  · intro r t hr ht a b eq
    funext i
    let j : Fin 301 := ⟨i.val, by omega⟩
    have aa : byColumn a j = a i := by simp [byColumn,j,i.isLt]
    have bb : byColumn b j = b i := by simp [byColumn,j,i.isLt]
    have go (v : Fin 4 → B) (u : Pads B) :
        row m cols (translate v u) x j =
          row m cols u x j + (x^65536-1)*m.apply (byColumn v j) := by
      simp only [row,translate,traceView,bumped]
      grind
    have h := congrArg (fun u => row m cols u x j) eq
    change row m cols (translate a r) x j = row m cols (translate b t) x j at h
    rw [go,go,aa,bb,fixes r hr, fixes t ht] at h
    apply m.injective
    have hi := Field.inv_mul_cancel off
    have mul := congrArg (fun z => (x^65536 - 1)⁻¹*z) h
    grind only
  · intro a r t eq
    exact funext fun j => unbump (byColumn a j) (r j) (t j) (congrFun eq j)

omit [Field B] in
/-- Includes subevents that additionally specify both quotient pieces. -/
theorem joined (s : FieldSizes B K) (uniqueK : s.extension.Nodup)
    (x : K) (coins : List (CompositionPad K))
    (unique : coins.Nodup) (full : ∀ r, r ∈ coins)
    (win : CompositionPad K → Bool) (target : K)
    (fixes : ∀ r, win r → padEval identityMap r x = target) :
    s.extension.length * coins.countP win ≤ coins.length := by
  apply copies _ _ _ unique uniqueK full (bump (n := 131071)) _ (fun a r t => unbump a r t)
  intro r t hr ht a b eq
  have h := congrArg (fun u => padEval identityMap u x) eq
  change padEval identityMap (bump a r) x = padEval identityMap (bump b t) x at h
  rw [bumped,bumped,fixes r hr,fixes t ht] at h
  simp only [identityMap] at h
  grind

/-- For a parent, a chain or a later tape address, injectivity of its
framing fixes one earlier raw tape or digest. -/
theorem label {X : Type} (labels : List X) (unique : labels.Nodup)
    (length : 2^256 ≤ labels.length) (win : X → Bool)
    (fixes : ∀ a ∈ labels, ∀ b ∈ labels, win a → win b → a = b) :
    QuerySampler.modulus^4 * labels.countP win ≤ labels.length := by
  have small : labels.countP win ≤ 1 := by
    rw [List.countP_eq_length_filter]
    have h := List.Pairwise.filter win unique
    have aux (ys : List X) (sub : ys ⊆ labels.filter win) (nd : ys.Nodup) : ys.length ≤ 1 := by
      match ys with
      | [] | [_] => simp
      | a::b::tail =>
        obtain ⟨ma,wa⟩ := List.mem_filter.mp (sub (.head _))
        obtain ⟨mb,wb⟩ := List.mem_filter.mp (sub (.tail _ (.head _)))
        have eq := fixes a ma b mb wa wb
        exact False.elim ((List.nodup_cons.mp nd).1 (by simp [eq]))
    exact aux _ (fun _ h => h) h
  exact Nat.le_trans (Nat.mul_le_mul_left _ small) (Nat.le_trans (by decide) length)


open Std Hybrid
attribute [local instance] Semiring.natCast
variable {R : Type} [CommRing R] [LE R] [LT R] [LawfulOrderLT R]
  [IsLinearOrder R] [OrderedRing R]

/-- Bound a specified address by a count in one fresh source. Other uniforms
in the batch can be conditioned on outside this count. -/
structure Count (x : R) where
  draws : Nat
  hits : Nat
  pos : 0 < draws
  event : (draws:R) * x ≤ (hits:R)
  upper : QuerySampler.modulus^4 * hits ≤ draws

theorem preAddress (e : HybridExample.Embedding R) {x : R} (h : Count x) :
    x ≤ e.f HybridExample.rho := by
  have hp : 0 < (h.draws:R) := by
    have q := OrderedRing.natCast_le_natCast_of_le 1 _ h.pos (R := R)
    rw [Semiring.natCast_one] at q
    exact lt_of_lt_of_le OrderedRing.zero_lt_one q
  have bound : (h.hits:Rat) ≤ (h.draws:Rat) * HybridExample.rho := by
    have q := Rat.natCast_le_natCast.mpr h.upper
    rw [Rat.natCast_mul] at q
    have m : 0 < HybridExample.k := by decide +kernel
    apply Rat.le_of_mul_le_mul_right _ m
    unfold HybridExample.rho
    rw [Rat.mul_assoc, Rat.div_mul_cancel (by grind), Rat.mul_one, Rat.mul_comm]
    exact q
  have r := e.le bound
  rw [e.mul,e.natural,e.natural] at r
  have upper := le_trans h.event r
  by_cases bad : e.f HybridExample.rho < x
  · exact False.elim (not_lt_of_ge upper (OrderedRing.mul_lt_mul_of_pos_left bad hp))
  grind

/-- Reuse both comparison circuits, with a pointwise envelope justified
by fresh-source counts. In particular this preserves the two output laws. -/
def certify (e : HybridExample.Embedding R) (c : Comparison R)
    (counts : ∀ y a, Count ((c.edit y).d.avg fun b => mark R ((c.edit y).hit b a))) :
    Comparison R where
  branches := c.branches
  Branch := c.Branch
  edit := c.edit
  envelope := fun _ => e.f HybridExample.rho
  rare := fun y => ⟨by
    have h := e.le (show 0 ≤ HybridExample.rho by decide +kernel)
    have zero : e.f 0 = 0 := by simpa only [Semiring.natCast_zero] using e.natural 0
    rwa [zero] at h, fun a => preAddress e (counts y a)⟩

end Fastpq.Security.Prior
