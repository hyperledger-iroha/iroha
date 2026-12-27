import Fastpq.Security.PrivacyFiber
import Fastpq.Security.HybridExample

/-! Appendix C.4 to C.5. Conditional event counts at a fixed retained
disclosure, then the expected envelope for a later quantum query. The
winning address may be chosen after seeing the entire batching scalar.
Only the unseen-pad fiber is held fixed across those scalar choices. -/

-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn open_quotient_masks(
-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn open_fri_rounds(
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn prepare_parent(
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::const LDE_ROWS:

namespace Fastpq.Security.HybridEnvelope
open Std Lean.Grind Hybrid Fastpq.QuerySampler
attribute [local instance] Semiring.natCast
variable {I B K C R : Type}

set_option exponentiation.threshold 320 in
/-- The count on the left of the row part of q77HiddenBounds is per guess.
We can apply it separately at every scalar, then sum without requiring
one scalar-independent guess. -/
theorem row_sum (sizes : FieldSizes B K) (coins : List C) (win : K → C → Bool)
    (bound : ∀ t, modulus^297 * coins.countP (win t) ≤ coins.length) :
    (sizes.extension.map fun t => coins.countP (win t)).sum ≤ coins.length := by
  have aux (xs : List K) :
      modulus^297 * (xs.map fun t => coins.countP (win t)).sum ≤ xs.length*coins.length := by
    induction xs with
    | nil => simp
    | cons t xs ih =>
      rw [List.map_cons,List.sum_cons,List.length_cons,Nat.succ_mul,Nat.mul_add,Nat.add_comm]
      exact Nat.add_le_add ih (bound t)
  let hits := (sizes.extension.map fun t => coins.countP (win t)).sum
  have small : sizes.extension.length ≤ modulus^297 := by
    rw [sizes.quartic, sizes.baseCount]
    exact Nat.pow_le_pow_right (show 0 < modulus by decide) (by decide)
  apply Nat.le_of_mul_le_mul_left _ (show 0 < sizes.extension.length from by
    rw [sizes.quartic, sizes.baseCount]; decide)
  exact Nat.le_trans (Nat.mul_le_mul_right hits small) (aux _)

variable [CommRing R]

private theorem cast_sum (xs : List K) (f : K → Nat) :
    total xs (fun t => (f t : R)) = ((xs.map f).sum : Nat) := by
  induction xs with
  | nil => simp only [total,List.map_nil,List.sum_nil,Semiring.natCast_zero]
  | cons t xs ih => rw [total,List.map_cons,List.sum_cons,Semiring.natCast_add,ih]

variable [LE R] [LT R] [LawfulOrderLT R] [IsLinearOrder R] [OrderedRing R]

private theorem bound_sum (xs : List I) (f : I → R) (b : R) (h : ∀ i ∈ xs, f i ≤ b) :
    total xs f ≤ (xs.length:R)*b := by
  induction xs with
  | nil => rw [total,List.length_nil,Semiring.natCast_zero]; grind
  | cons i xs ih =>
    have hi := h i (.head _)
    specialize ih fun j hj => h j (.tail _ hj)
    rw [total,List.length_cons,Semiring.natCast_succ]
    grind

private theorem member_le (xs : List I) (f : I → R) (nn : ∀ i, 0 ≤ f i)
    (i : I) (mem : i ∈ xs) : f i ≤ total xs f := by
  induction xs with
  | nil => contradiction
  | cons j xs ih =>
    rw [total]
    rcases List.mem_cons.mp mem with h|h
    · rw [h]; have := total_nonneg xs nn; grind
    · have := ih h; have := nn j; grind

/-- A single selected address, possibly a different one on each branch,
has either a hidden-parent probability bound or a per-index leaf witness.
The score can be the largest conditional address probability. -/
def Covered (indices : List I) (coins : List C) (r j : I → K → C → Bool)
    (parent : R) (score : K → R) : Prop :=
  ∀ t, score t ≤ parent ∨ ∃ i ∈ indices,
    (coins.length:R)*score t ≤ (coins.countP (r i t) : R) ∨
    (coins.length:R)*score t ≤ (coins.countP (j i t) : R)

theorem aggregate (indices : List I) (coins : List C) (nonempty : 0 < coins.length)
    (r j : I → K → C → Bool) (law : Law R K)
    {parent rho : R} (hp : 0 ≤ parent) (uniform : ∀ t, law.w t = rho)
    (score : K → R) (covers : Covered indices coins r j parent score)
    (rows : ∀ i ∈ indices, (law.atoms.map fun t => coins.countP (r i t)).sum ≤ coins.length)
    (joined : ∀ i ∈ indices, (law.atoms.map fun t => coins.countP (j i t)).sum ≤ 39*coins.length)
    (hr : 0 ≤ rho) :
    law.avg score ≤ parent + (indices.length:R)*(40*rho) := by
  let n : R := (coins.length:R)
  let w := fun t i => (coins.countP (r i t):R) + (coins.countP (j i t):R)
  have nn : 0 ≤ n := OrderedRing.natCast_nonneg
  have pos : 0 < n := by
    have h := OrderedRing.natCast_le_natCast_of_le 1 _ nonempty (R:=R)
    rw [Semiring.natCast_one] at h
    exact Std.lt_of_lt_of_le OrderedRing.zero_lt_one h
  have dom (t : K) : n*score t ≤ n*parent + total indices (w t) := by
    have wn i : 0 ≤ w t i := by
      have h : 0 ≤ (coins.countP (r i t):R) := OrderedRing.natCast_nonneg
      have h' : 0 ≤ (coins.countP (j i t):R) := OrderedRing.natCast_nonneg
      unfold w; grind
    rcases covers t with h|⟨i,hi,h⟩
    · have := total_nonneg indices wn
      have := OrderedRing.mul_le_mul_of_nonneg_left h nn
      grind
    · have hw := member_le indices (w t) wn i hi
      have h₁ : 0 ≤ (coins.countP (r i t):R) := OrderedRing.natCast_nonneg
      have h₂ : 0 ≤ (coins.countP (j i t):R) := OrderedRing.natCast_nonneg
      have := OrderedRing.mul_nonneg nn hp
      change n*score t ≤ _ ∨ n*score t ≤ _ at h
      change (coins.countP (r i t):R) + (coins.countP (j i t):R) ≤ _ at hw
      grind
  have per (i : I) (hi : i ∈ indices) : law.avg (fun t => w t i) ≤ rho*(40*n) := by
    unfold Law.avg
    simp only [uniform, total_mul]
    apply OrderedRing.mul_le_mul_of_nonneg_left _ hr
    have h₁ := OrderedRing.natCast_le_natCast_of_le _ _ (rows i hi) (R:=R)
    have h₂ := OrderedRing.natCast_le_natCast_of_le _ _ (joined i hi) (R:=R)
    rw [Semiring.natCast_mul, show ((39:Nat):R) = 39 from
      (Semiring.ofNat_eq_natCast _).symm] at h₂
    unfold w n
    rw [total_add,cast_sum,cast_sum]
    grind
  have step := law.mono (f := fun t => n*score t)
    (g := fun t => n*parent + total indices (w t)) dom
  rw [law.scale, law.add, law.const, law.sum] at step
  have h := bound_sum indices _ _ per
  by_cases hgt : parent + (indices.length:R)*(40*rho) < law.avg score
  · have := OrderedRing.mul_lt_mul_of_pos_left hgt pos
    grind
  grind


omit [OrderedRing R] in
private theorem nonneg (e : HybridExample.Embedding R) {x : Rat} (h : 0 ≤ x) : 0 ≤ e.f x := by
  have a := e.le h
  have z := e.natural 0
  simp only [Semiring.natCast_zero] at z
  rw [z] at a
  exact a

/-- Uniform scalar law on the enumerated quartic field. -/
def scalars (e : HybridExample.Embedding R) (sizes : FieldSizes B K) : Law R K where
  atoms := sizes.extension
  w := fun _ => e.f HybridExample.rho
  nonneg := fun _ => nonneg e (by decide +kernel)
  normalized := by
    have h (xs : List K) : total xs (fun _ => e.f HybridExample.rho) =
        (xs.length:R)*e.f HybridExample.rho := by
      induction xs with
      | nil => rw [total,List.length_nil,Semiring.natCast_zero]; grind
      | cons t xs ih => rw [total,ih,List.length_cons,Semiring.natCast_succ]; grind
    rw [h, sizes.quartic,sizes.baseCount,←e.natural,←e.mul]
    have one := e.natural 1
    simp only [Semiring.natCast_one] at one
    rw [show ((modulus^4 : Nat):Rat)*HybridExample.rho = 1 by decide +kernel,one]

/-- The parent term uses just one child label of the selected parent. It
does not incur a union over possible parents. -/
theorem constants (e : HybridExample.Embedding R) {n : Nat} (hn : n ≤ domain) :
    e.f (1/2^256) + (n:R)*(40*e.f HybridExample.rho) ≤ e.f HybridExample.eta := by
  have h := e.le (show (1/2^256 : Rat) + (domain:Rat)*(40*HybridExample.rho) ≤
    HybridExample.eta by decide +kernel)
  rw [e.add,e.mul,e.mul,e.natural] at h
  have forty := e.natural 40
  simp only [← Semiring.ofNat_eq_natCast] at forty
  rw [forty] at h
  have hr : 0 ≤ e.f HybridExample.rho := nonneg e (by decide +kernel)
  have h₁ := OrderedRing.mul_le_mul_of_nonneg_right
    (OrderedRing.natCast_le_natCast_of_le _ _ hn) hr
  grind

set_option exponentiation.threshold 320 in
/-- At one fixed disclosure, instantiate the two event counts in
q77HiddenBounds at every hidden leaf. The row guess can vary with t.
The joined count is already summed over t. -/
theorem fixed (e : HybridExample.Embedding R) (sizes : FieldSizes B K)
    (indices : List I) (width : indices.length ≤ domain)
    (coins : List C) (nonempty : 0 < coins.length)
    (r j : I → K → C → Bool) (score : K → R)
    (cover : Covered indices coins r j (e.f (1/2^256)) score)
    (rows : ∀ i ∈ indices, ∀ t, modulus^297 * coins.countP (r i t) ≤ coins.length)
    (joined : ∀ i ∈ indices,
      (sizes.extension.map fun t => coins.countP (j i t)).sum ≤ 39*coins.length) :
    (scalars e sizes).avg score ≤ e.f HybridExample.eta := by
  apply Std.le_trans _ (constants e width)
  exact aggregate indices coins nonempty r j (scalars e sizes) (nonneg e (by decide +kernel))
    (fun _ => rfl) score cover (fun i hi => row_sum sizes coins _ (rows i hi)) joined
    (nonneg e (by decide +kernel))

set_option exponentiation.threshold 320 in
/-- Evidence at one disclosure excluding the independent batching scalar.
Count witnesses can be subevents, e.g. a guess made only at certain t. -/
structure Witness (e : HybridExample.Embedding R) (sizes : FieldSizes B K)
    (score : K → R) where
  Coin : Type
  indices : List Nat
  width : indices.length ≤ domain
  coins : List Coin
  nonempty : 0 < coins.length
  row : Nat → K → Coin → Bool
  joined : Nat → K → Coin → Bool
  cover : Covered indices coins row joined (e.f (1/2^256)) score
  rows : ∀ i ∈ indices, ∀ t, modulus^297 * coins.countP (row i t) ≤ coins.length
  joins : ∀ i ∈ indices,
    (sizes.extension.map fun t => coins.countP (joined i t)).sum ≤ 39*coins.length

/-- Supply the exact postAddress field in Hybrid.Reply by averaging over
the retained disclosures. The disintegration and the conditional coverage
are explicit. Neither follows from pointwise entropy without a coupling. -/
theorem postAddress (e : HybridExample.Embedding R) (sizes : FieldSizes B K)
    (c : Comparison R) {Y : Type} (outer : Law R Y)
    (score : Y → K → R)
    (split : c.branches.avg c.envelope =
      outer.avg (fun y => (scalars e sizes).avg (score y)))
    (evidence : ∀ y, Witness e sizes (score y)) :
    c.branches.avg c.envelope ≤ e.f HybridExample.eta := by
  rw [split]
  rw [← outer.const (e.f HybridExample.eta)]
  apply outer.mono
  intro y
  obtain ⟨C,indices,width,coins,n,r,j,cover,rows,joins⟩ := evidence y
  exact fixed e sizes indices width coins n r j _ cover rows joins


open Fastpq.OpeningPrivacy Fastpq.FixedView Fastpq.OpeningView
variable [Field B] [Field K]

set_option exponentiation.threshold 320 in
/-- Convert the actual q77 event inclusions to the evidence consumed by
postAddress. The first guess may change with t, and each event may vanish
when the highest-probability address lies at another index or tree.
The caller identifies the conditional pad population and states which
addresses are encoded by each guess. -/
def q77Witness [IsCharP B modulus] (e : HybridExample.Embedding R)
    (m : Map B K) (σ : Map K K)
    (sizes : FieldSizes B K) (distinct : sizes.extension.Nodup)
    (frobenius : ∀ x, σ.apply x = x^modulus)
    (fixedField : ∀ x, σ.apply x = x ↔ ∃ b, m.apply b = x)
    (period : ∀ x, σ.apply (σ.apply (σ.apply (σ.apply x))) = x)
    {tape indices : List Nat} (decoded : decode tape = some indices)
    (z : K) (ood : ¬ ∃ b, m.apply b = z)
    (cols : Columns B) (air : Air K) (known : K → PrivateRow K) (totals : K → K)
    (coins : List (Pads B)) (unique : coins.Nodup) (positive : 0 < coins.length)
    (answers : OodAnswers K) (composition : CompositionPad K)
    (rowWin : Nat → K → Pads B → Bool) (rowGuess : Nat → K → PrivateRow K)
    (joinedWin : Nat → K → Pads B → Bool) (guess : Nat → K → (K × K) × K)
    (hidden : List Nat) (width : hidden.length ≤ domain) (score : K → R)
    (cover : Covered hidden coins rowWin joinedWin (e.f (1/2^256)) score) :
    let nodes := indices.map fun j => m.apply (queryPoint j)
    let rot := m.apply ((Geometry.initialRoot : B)^128)
    let x := fun i => m.apply (queryPoint i)
    (∀ i ∈ hidden, x i ∉ nodes) →
    (∀ y, ∃ c : RowCheck m, nextAffine m air nodes rot z y known c) →
    (∀ r, r ∈ coins ↔ retained m cols air nodes rot z known totals r) →
    (∀ i ∈ hidden, ∀ t r, r ∈ coins → rowWin i t r →
      row m cols r (x i) = rowGuess i t) →
    (∀ i ∈ hidden, ∀ t r, r ∈ coins → joinedWin i t r →
      (guess i t).2 + CompositionView.batched z (rot*z) t (x i) (row m cols r (x i))
        (guess i t).1 answers = padEval identityMap composition (x i)) →
    Witness e sizes score := by
  intro nodes rot x unseen affine support rowOK joinedOK
  refine ⟨Pads B,hidden,width,coins,positive,rowWin,joinedWin,cover,?_,?_⟩
  · intro i hi t
    exact (q77HiddenBounds m σ sizes distinct frobenius fixedField period decoded z ood i
      cols air known totals coins unique answers composition (rowWin i t) (rowGuess i t)
      (joinedWin i) (guess i) (unseen i hi) affine support (rowOK i hi t) (joinedOK i hi)).1
  · intro i hi
    exact (q77HiddenBounds m σ sizes distinct frobenius fixedField period decoded z ood i
      cols air known totals coins unique answers composition (rowWin i z) (rowGuess i z)
      (joinedWin i) (guess i) (unseen i hi) affine support (rowOK i hi z) (joinedOK i hi)).2

end Fastpq.Security.HybridEnvelope
