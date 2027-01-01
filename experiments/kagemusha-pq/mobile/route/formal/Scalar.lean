import Share
import PairCount

/-!
One scalar for the adjusted equation of one or two fixed parents.
Each Parent includes the entire instance before the scalar is drawn.
The events below evaluate the exact field equalities on those inputs.
The bound for two parents applies when BOTH tests must pass separately
at the same scalar. It does not cover summing the two residuals.

The numerical corollaries count an independent uniform draw from a
specified enumeration of a quartic field. These are conditional
interactive bounds. There is no model of source authentication, hiding,
challenge derivation, retries, Fiat–Shamir, or recursive verification.
-/
namespace Gap.Scalar
open Lean.Grind
open Common (Extension)
open PackedImage (Data sites free unmask)
open Image (Triple)

variable {F E K : Type} [Field F] [Field E] [Field K]

/-- All inputs are fixed independently of the argument of the event. -/
structure Parent (F E K : Type) [Field F] [Field E] [Field K] where
  f : Extension F E
  e : Extension E K
  d : Data E
  x : Nat → K
  A : Nat → F
  D : Nat → F
  seed : Nat → F
  y : E
  packet : Triple E

/-- No list of distinct successes for this event is longer than six. -/
def AtMostSix {α : Type} (event : α → Prop) : Prop :=
  ∀ rs : List α, rs.Nodup → (∀ ρ ∈ rs, event ρ) → rs.length ≤ 6

/-- A finite exception set also exists when the ambient field is
    infinite. The set is chosen once for the event before the draw. -/
theorem support {α : Type} {event : α → Prop} (small : AtMostSix event) :
    ∃ rs : List α, rs.Nodup ∧ rs.length ≤ 6 ∧ ∀ a, a ∈ rs ↔ event a := by
  apply Classical.byContradiction
  intro none
  have grow (k : Nat) : ∃ rs : List α, rs.Nodup ∧ rs.length = k ∧ ∀ a ∈ rs, event a := by
    induction k with
    | zero => exact ⟨[],by simp⟩
    | succ k ih =>
      obtain ⟨rs,nd,len,ok⟩ := ih
      have next : ∃ a, event a ∧ a ∉ rs := by
        apply Classical.byContradiction
        intro stop
        exact none ⟨rs,nd,small rs nd ok,fun a => ⟨ok a,fun ha =>
          Classical.byContradiction (fun out => stop ⟨a,ha,out⟩)⟩⟩
      obtain ⟨a,ha,out⟩ := next
      refine ⟨a::rs,List.nodup_cons.mpr ⟨out,nd⟩,by rw [List.length_cons,len],?_⟩
      intro b mem
      rcases List.mem_cons.mp mem with rfl | hb
      · exact ha
      · exact ok b hb
  obtain ⟨rs,nd,len,ok⟩ := grow 7
  have h := small rs nd ok
  omega

/-- One successful evaluation outside this set forces the fixed claim.
    The claim is a proposition about the instance and does not read ρ. -/
theorem exceptions {α : Type} {event : α → Prop} {claim : Prop}
    (small : ¬claim → AtMostSix event) :
    ∃ rs : List α, rs.Nodup ∧ rs.length ≤ 6 ∧ ∀ a, a ∉ rs → event a → claim := by
  by_cases good : claim
  · exact ⟨[],by simp,Nat.zero_le _,fun _ _ _ => good⟩
  obtain ⟨rs,nd,len,iff⟩ := support (small good)
  exact ⟨rs,nd,len,fun a out ok => False.elim (out ((iff a).mpr ok))⟩

theorem joint {α : Type} {left right : α → Prop}
    (bad : AtMostSix left ∨ AtMostSix right) :
    AtMostSix (fun ρ => left ρ ∧ right ρ) := by
  intro rs nd ok
  rcases bad with h | h
  · exact h rs nd (fun ρ mem => (ok ρ mem).1)
  · exact h rs nd (fun ρ mem => (ok ρ mem).2)

namespace Parent
variable (p : Parent F E K)

def data := OffsetQuery.attach p.f p.d (Share.plus p.A p.D) p.seed

/-- One adjusted equality, using the private A on the left and the
    public D on the right. No assumption that either is authenticated. -/
def equality (ρ : K) : Prop :=
  OffsetQuery.functional p.f p.e p.d p.x p.A p.seed ρ =
    Share.adjusted p.f p.e p.d p.D p.seed p.y p.packet ρ

def pivot : Prop := p.e.up p.y = mle (PackedImage.r p.e p.data) p.data.k p.x

/-- X and the strict high part at each of the three sites, after
    subtracting the offsets determined by A + D and the fixed seed. -/
def freeValues : Prop :=
  sites p.e p.data (fun z => unmask p.e p.data p.packet z = free p.e p.data p.x z)

def consistent : Prop := p.pivot ∧ p.freeValues

def publicCheck : Prop := Image.check p.e (PackedImage.query p.e p.d p.y) p.packet

def accepts (ρ : K) : Prop := p.publicCheck ∧ p.equality ρ

def complete : Prop := PackedImage.exactAtAll p.e p.data p.x p.y p.packet

/-- The public check is independent of the two offset fields.
    Attaching the offsets preserves it definitionally. -/
theorem public_attached :
    p.publicCheck ↔ Image.check p.e (PackedImage.query p.e p.data p.y) p.packet := Iff.rfl

theorem equivalent (ρ : K) :
    p.equality ρ ↔ PackedImage.agrees p.e p.data p.x p.y p.packet ρ :=
  Share.equivalent p.f p.e p.d p.x p.A p.D p.seed p.y p.packet ρ

/-- Exact agreement of the seven underlying values implies the adjusted
    equality for every scalar, including zero. -/
theorem honest (h : p.consistent) (ρ : K) : p.equality ρ :=
  (p.equivalent ρ).mpr
    (PackedImage.individual p.e p.data p.x p.y p.packet h.1 h.2 ρ)

/-- For a mismatch in any of the seven values, equality alone has at
    most six successful scalars, without assuming the public checks. -/
theorem free_bound (bad : ¬p.consistent) : AtMostSix p.equality := by
  intro rs nd ok
  apply Nat.le_of_not_lt
  intro size
  exact bad (PackedImage.six p.e p.data p.x p.y p.packet rs size nd
    (fun ρ mem => (p.equivalent ρ).mp (ok ρ mem)))

theorem wrong_pivot_or_free (bad : ¬p.pivot ∨ ¬p.freeValues) : AtMostSix p.equality :=
  p.free_bound (fun h => bad.elim (fun ne => ne h.1) (fun ne => ne h.2))

/-- Assuming the three public equations extends the count to the
    dependent cubic, using the existing PackedImage.at_most_six. -/
theorem checked_bound (check : p.publicCheck) (bad : ¬p.complete) :
    AtMostSix p.equality := by
  intro rs nd ok
  exact PackedImage.at_most_six p.e p.data p.x p.y p.packet rs nd
    (fun ρ mem => (p.equivalent ρ).mp (ok ρ mem)) (p.public_attached.mp check) bad

private theorem from_checked (h : p.publicCheck → AtMostSix p.equality) :
    AtMostSix p.accepts := by
  intro rs nd ok
  cases rs with
  | nil => exact Nat.zero_le _
  | cons ρ rs =>
    have check := (ok ρ (by simp)).1
    exact h check _ nd (fun a mem => (ok a mem).2)

theorem accept_bound (bad : ¬p.complete) : AtMostSix p.accepts :=
  p.from_checked (fun check => p.checked_bound check bad)

/-- For coefficient equality the reference must itself match the same
    fixed source at all sites. Distinct u,v and a non-base third point
    make those three evaluations determine each of the three cubics. -/
def reference (z : Triple E) : Prop :=
  sites p.e p.data (PackedImage.matchesAt p.e p.data p.x z)

def separated : Prop := p.d.u ≠ p.d.v ∧ p.d.b ≠ 0

theorem coefficients (sep : p.separated) (z : Triple E) (ref : p.reference z)
    (bad : ¬p.pivot ∨ p.packet ≠ z) : AtMostSix p.accepts := by
  apply p.from_checked
  intro check rs nd ok
  apply Nat.le_of_not_lt
  intro size
  have eq := PackedImage.coefficients p.e p.data sep.1 sep.2 p.x p.y p.packet z rs
    size nd (fun ρ mem => (p.equivalent ρ).mp (ok ρ mem))
    (p.public_attached.mp check) ref
  exact bad.elim (fun ne => ne eq.1) (fun ne => ne eq.2)

variable (q : Parent F E K)

/-- The same scalar feeds two separate equalities with independently
    specified instances. No independence assumption on the parents. -/
theorem two_free (bad : ¬p.consistent ∨ ¬q.consistent) :
    AtMostSix (fun ρ => p.equality ρ ∧ q.equality ρ) :=
  joint (bad.imp p.free_bound q.free_bound)

theorem two_checked (bad : ¬p.complete ∨ ¬q.complete) :
    AtMostSix (fun ρ => p.accepts ρ ∧ q.accepts ρ) :=
  joint (bad.imp p.accept_bound q.accept_bound)

theorem two_coefficients (sp : p.separated) (sq : q.separated)
    (z w : Triple E) (rp : p.reference z) (rq : q.reference w)
    (bad : (¬p.pivot ∨ p.packet ≠ z) ∨ (¬q.pivot ∨ q.packet ≠ w)) :
    AtMostSix (fun ρ => p.accepts ρ ∧ q.accepts ρ) :=
  joint (bad.imp (p.coefficients sp z rp) (q.coefficients sq w rq))

end Parent

set_option exponentiation.threshold 320

/-- p is the same Goldilocks modulus as in the two-point count.
    The independent scalar ranges over the entire quartic, including 0. -/
def quarticSize : Nat := PairCount.p ^ 4

/-- Explicit finite model for a uniform draw. Every scalar occurs once.
    A proof of the sampler or the field's cardinality is not assumed
    from the abstract Field typeclass. -/
structure Quartic (α : Type) where
  outcomes : List α
  distinct : outcomes.Nodup
  exhaustive : ∀ a, a ∈ outcomes
  cardinal : outcomes.length = quarticSize

namespace Quartic
variable {α : Type} (space : Quartic α)

noncomputable def successes (event : α → Prop) : List α := by
  classical
  exact space.outcomes.filter (fun a => decide (event a))

theorem success_iff (event : α → Prop) (a : α) :
    a ∈ space.successes event ↔ event a := by
  classical
  simp [successes,space.exhaustive]

theorem count {event : α → Prop} (small : AtMostSix event) :
    (space.successes event).length ≤ 6 := by
  apply small
  · exact List.Pairwise.filter _ space.distinct
  · exact fun a mem => (space.success_iff event a).mp mem

/-- Probability here is the exact fraction for one uniform draw. -/
noncomputable def probability (event : α → Prop) : Rat :=
  ((space.successes event).length : Rat) / (space.outcomes.length : Rat)

theorem numerical :
    PairCount.p = 2^64 - 2^32 + 1 ∧
    (6 : Rat) / (quarticSize : Rat) < (1 : Rat) / ↑(2^253 : Nat) := by
  decide +kernel

theorem bound {event : α → Prop} (small : AtMostSix event) :
    space.probability event ≤ (6 : Rat) / (quarticSize : Rat) ∧
    (6 : Rat) / (quarticSize : Rat) < (1 : Rat) / ↑(2^253 : Nat) := by
  refine ⟨?_,numerical.2⟩
  have pos : 0 < quarticSize := by decide +kernel
  rw [probability,space.cardinal,Rat.div_def,Rat.div_def]
  exact Rat.mul_le_mul_of_nonneg_right (Rat.natCast_le_natCast.mpr (space.count small))
    (Rat.le_of_lt (Rat.inv_pos.mpr (Rat.natCast_pos.mpr pos)))

end Quartic

variable (space : Quartic K) (p q : Parent F E K)

/-- For this fixed parent there is a single set of at most six scalars
    outside which one successful equality forces every free value. -/
theorem outside :
    ∃ rs : List K, rs.Nodup ∧ rs.length ≤ 6 ∧
      ∀ ρ, ρ ∉ rs → p.equality ρ → p.consistent :=
  exceptions p.free_bound

theorem outside_two :
    ∃ rs : List K, rs.Nodup ∧ rs.length ≤ 6 ∧
      ∀ ρ, ρ ∉ rs → p.accepts ρ ∧ q.accepts ρ → p.complete ∧ q.complete := by
  apply exceptions
  intro bad
  apply p.two_checked q
  by_cases h : p.complete
  · exact Or.inr (fun h' => bad ⟨h,h'⟩)
  · exact Or.inl h

/-- The same exceptional set size covers all twelve coefficients per
    parent relative to two correctly evaluated reference triples. -/
theorem outside_coefficients (sp : p.separated) (sq : q.separated)
    (z w : Triple E) (rp : p.reference z) (rq : q.reference w) :
    ∃ rs : List K, rs.Nodup ∧ rs.length ≤ 6 ∧
      ∀ ρ, ρ ∉ rs → p.accepts ρ ∧ q.accepts ρ →
        (p.pivot ∧ p.packet = z) ∧ (q.pivot ∧ q.packet = w) := by
  apply exceptions
  intro bad
  apply p.two_coefficients q sp sq z w rp rq
  by_cases a : p.pivot
  · by_cases b : p.packet = z
    · by_cases c : q.pivot
      · exact Or.inr (Or.inr (fun d => bad ⟨⟨a,b⟩,⟨c,d⟩⟩))
      · exact Or.inr (Or.inl c)
    · exact Or.inl (Or.inr b)
  · exact Or.inl (Or.inl a)

theorem uniform_one (bad : ¬p.consistent) :
    space.probability p.equality ≤ (6 : Rat) / (quarticSize : Rat) ∧
    (6 : Rat) / (quarticSize : Rat) < (1 : Rat) / ↑(2^253 : Nat) :=
  space.bound (p.free_bound bad)

theorem uniform_two_free (bad : ¬p.consistent ∨ ¬q.consistent) :
    space.probability (fun ρ => p.equality ρ ∧ q.equality ρ) ≤
      (6 : Rat) / (quarticSize : Rat) ∧
    (6 : Rat) / (quarticSize : Rat) < (1 : Rat) / ↑(2^253 : Nat) :=
  space.bound (p.two_free q bad)

theorem uniform_two (bad : ¬p.complete ∨ ¬q.complete) :
    space.probability (fun ρ => p.accepts ρ ∧ q.accepts ρ) ≤
      (6 : Rat) / (quarticSize : Rat) ∧
    (6 : Rat) / (quarticSize : Rat) < (1 : Rat) / ↑(2^253 : Nat) :=
  space.bound (p.two_checked q bad)

theorem uniform_coefficients (sp : p.separated) (sq : q.separated)
    (z w : Triple E) (rp : p.reference z) (rq : q.reference w)
    (bad : (¬p.pivot ∨ p.packet ≠ z) ∨ (¬q.pivot ∨ q.packet ≠ w)) :
    space.probability (fun ρ => p.accepts ρ ∧ q.accepts ρ) ≤
      (6 : Rat) / (quarticSize : Rat) ∧
    (6 : Rat) / (quarticSize : Rat) < (1 : Rat) / ↑(2^253 : Nat) :=
  space.bound (p.two_coefficients q sp sq z w rp rq bad)

end Gap.Scalar

#print axioms Gap.Scalar.support
#print axioms Gap.Scalar.exceptions
#print axioms Gap.Scalar.joint
#print axioms Gap.Scalar.Parent.public_attached
#print axioms Gap.Scalar.Parent.equivalent
#print axioms Gap.Scalar.Parent.honest
#print axioms Gap.Scalar.Parent.free_bound
#print axioms Gap.Scalar.Parent.wrong_pivot_or_free
#print axioms Gap.Scalar.Parent.checked_bound
#print axioms Gap.Scalar.Parent.accept_bound
#print axioms Gap.Scalar.Parent.coefficients
#print axioms Gap.Scalar.Parent.two_free
#print axioms Gap.Scalar.Parent.two_checked
#print axioms Gap.Scalar.Parent.two_coefficients
#print axioms Gap.Scalar.Quartic.success_iff
#print axioms Gap.Scalar.Quartic.count
#print axioms Gap.Scalar.Quartic.numerical
#print axioms Gap.Scalar.Quartic.bound
#print axioms Gap.Scalar.outside
#print axioms Gap.Scalar.outside_two
#print axioms Gap.Scalar.outside_coefficients
#print axioms Gap.Scalar.uniform_one
#print axioms Gap.Scalar.uniform_two_free
#print axioms Gap.Scalar.uniform_two
#print axioms Gap.Scalar.uniform_coefficients
