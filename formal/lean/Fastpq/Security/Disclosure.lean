import Fastpq.Security.Goldilocks
import Fastpq.Security.Retention
import Fastpq.Security.PrivacyAffine
import Fastpq.Security.HybridEnvelope
import Fastpq.Security.Sources

/-! Turn the compiled producer's full coin space into the conditional
distributions in Appendix C.4. The scalar is sampled after disclosure.
The guesses can depend on that scalar, including the choice of index. -/

-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn open_quotient_masks(
-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn commit_ood_composition<
-- Rust: crates/fastpq_prover/src/backend/compact_transfer_air.rs::fn combined_slots<
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn prepare_parent(

namespace Fastpq.Security.Retention
open Std Lean.Grind OpeningPrivacy OpeningView FixedView QuerySampler
attribute [local instance] Semiring.natCast
noncomputable section
open scoped Classical

variable {R B K : Type} [CommRing R] [LE R] [LT R] [LawfulOrderLT R]
  [IsLinearOrder R] [OrderedRing R]
  [Field B] [Field K] [IsCharP B modulus] [IsCharP K modulus]
  [DecidableEq B] [DecidableEq K]

structure Disclosure (B K : Type) [Field B] [Field K] [IsCharP B modulus]
    [IsCharP K modulus] [DecidableEq B] [DecidableEq K] where
  m : Map B K
  tape : List Nat
  indices : List Nat
  decoded : decode tape = some indices
  z : K
  ood : ¬ ∃ b, m.apply b = z
  d : FixedAirInputs.PublicData K
  limit : Nat
  checked : checkNextHash limit d.ledger
  w : FixedAirInputs.Witness m d
  all : List (Coins B K)
  unique : all.Nodup
  full : ∀ c, c ∈ all
  v : View K

namespace Disclosure
variable (a : Disclosure B K)
def point (i : Nat) := a.m.apply (queryPoint i)
def nodes := a.indices.map a.point
def rot := a.m.apply ((Geometry.initialRoot : B)^128)
def src (t : K) := MaskedCoefficients.source a.m a.w.divided.masked a.z (a.rot*a.z) t
  (CompositionView.nonsingular a.m a.z a.ood).1
def fiber (t : K) := population a.m (a.src t) a.nodes a.rot a.z a.v a.all
def answers : OodAnswers K := ⟨a.v.known a.z,a.v.known (a.rot*a.z),a.v.pieces a.z⟩

theorem honest (t : K) (js : List Nat) :
    (a.src t).Honest a.m (js.map a.point) a.rot a.z (a.d.air a.m)
      (CompositionView.batched a.z (a.rot*a.z) t) := by
  obtain ⟨prep⟩ := MaskedCoefficients.prepared a.m a.w.divided.masked a.rot a.z t
    (CompositionView.nonsingular a.m a.z a.ood).1
  exact CompositionView.honestOfPrepared a.m _ js a.z t a.ood _ prep
    (fun r x _ => (AirQuotientView.split_identity a.w.divided r x).trans (a.w.opens r x))

theorem support (sizes : FieldSizes B K) (t : K) :
    (a.fiber t).Nodup ∧ (∀ r, r ∈ a.fiber t ↔
      retained a.m a.w.trace (a.d.air a.m) a.nodes a.rot a.z a.v.known a.v.total r) :=
  uniform a.m (Goldilocks.sigma a.m sizes) (fun _ => rfl) (Goldilocks.fixed a.m sizes)
    a.decoded a.z a.ood (a.src t) a.v
    a.all a.unique a.full (a.honest t a.indices)

/-- Equal mass and equal trace-pad distribution at every batching scalar,
including zero. No division by a possibly empty fiber is used. -/
theorem independent (sizes : FieldSizes B K) (t u : K) : (a.fiber t).Perm (a.fiber u) := by
  apply List.perm_iff_count.mpr
  intro r
  simp only [(a.support sizes t).1.count, (a.support sizes u).1.count,
    (a.support sizes t).2, (a.support sizes u).2]

def rowHit (guess : Nat → K → PrivateRow K) (i : Nat) (t : K) (r : Pads B) : Bool :=
  decide (row a.m a.w.trace r (a.point i) = guess i t)

def joinedHit (guess : Nat → K → (K × K) × K) (i : Nat) (t : K) (r : Pads B) : Bool :=
  decide (∃ c, Shows a.m (a.src t) a.nodes a.rot a.z a.v c ∧ c.trace = r ∧
    ((a.src t).query a.m c (a.point i)).quotient = (guess i t).1 ∧
    ((a.src t).query a.m c (a.point i)).mask = (guess i t).2)

/-- A guess fixes the actual quotient pair and independent mask value.
The all-point DEEP identity converts it into the scalar equation, even
though the guessed point is outside the 77 queried rows. -/
theorem joined (guess : Nat → K → (K × K) × K) (i : Nat) (t : K) (r : Pads B)
    (hit : a.joinedHit guess i t r) :
    (guess i t).2 + CompositionView.batched a.z (a.rot*a.z) t (a.point i)
      (row a.m a.w.trace r (a.point i)) (guess i t).1 a.answers =
        padEval identityMap a.v.polynomial (a.point i) := by
  unfold joinedHit at hit
  obtain ⟨c,⟨next,opened,poly⟩,rfl,pieces,mask⟩ := _root_.of_decide_eq_true hit
  obtain ⟨cur,part⟩ := opened a.z (.head _)
  have oo : (a.src t).ood a.m c.trace c.quotient a.z (a.rot*a.z) = a.answers := by
    rw [Source.ood,cur,next,part]
    rfl
  have deep := (a.honest t [i]).deep c.trace c.quotient (a.point i) (.head _)
  dsimp only [Source.query] at pieces mask
  rw [← poly,evalPadAdd,deep,oo,pieces,mask]
  exact congrArg (fun w => (guess i t).2 + CompositionView.batched a.z (a.rot*a.z) t
    (a.point i) (row a.m w c.trace (a.point i)) (guess i t).1 a.answers)
    (show a.w.trace = (a.src t).witness from rfl)

end Disclosure

/-- A hidden parent specifies one uniform digest. A leaf specifies an
index and a payload. The implementation must identify the address and
its probability in the measured comparison experiment. -/
structure Selection (a : Disclosure B K) (score : K → R) where
  positive : 0 < (a.fiber 0).length
  hidden : List Nat
  width : hidden.length ≤ domain
  unseen : ∀ i ∈ hidden, a.point i ∉ a.nodes
  rowGuess : Nat → K → PrivateRow K
  joinedGuess : Nat → K → (K × K) × K
  selected : ∀ t,
    (∃ d : Sources.Uniform Nat (score t), d.law.atoms.length = 2^256 ∧
      ∃ target, ∀ j ∈ d.law.atoms, d.hit j → j = target) ∨
    ∃ i ∈ hidden, ((a.fiber t).length:R)*score t ≤
      ((a.fiber t).countP (a.rowHit rowGuess i t) : R) ∨
      ((a.fiber t).length:R)*score t ≤ ((a.fiber t).countP (a.joinedHit joinedGuess i t) : R)

theorem parent (e : HybridExample.Embedding R) {x : R}
    (d : Sources.Uniform Nat x) (size : d.law.atoms.length = 2^256)
    (target : Nat) (h : ∀ j ∈ d.law.atoms, d.hit j → j = target) :
    x ≤ e.f (1/2^256) := by
  have hits : d.law.atoms.countP d.hit ≤ 1 := by
    rw [List.countP_eq_length_filter]
    have nd := List.Pairwise.filter d.hit d.unique
    have small (ys : List Nat) (sub : ys ⊆ d.law.atoms.filter d.hit) (hn : ys.Nodup) :
        ys.length ≤ 1 := by
      match ys with
      | [] | [_] => simp
      | i::j::_ =>
        obtain ⟨hi,wi⟩ := List.mem_filter.mp (sub (.head _))
        obtain ⟨hj,wj⟩ := List.mem_filter.mp (sub (.tail _ (.head _)))
        have eq := (h i hi wi).trans (h j hj wj).symm
        exact False.elim ((List.nodup_cons.mp hn).1 (by simp [eq]))
    exact small _ (fun _ hx => hx) nd
  have q := OrderedRing.natCast_le_natCast_of_le _ _ hits (R:=R)
  rw [← d.eventCount,size,Semiring.natCast_one] at q
  have eq : (((2^256:Nat):R))*e.f (1/2^256) = 1 := by
    rw [← e.natural,← e.mul,show (((2^256:Nat):Rat))*(1/2^256) = 1 by decide +kernel]
    simpa only [Semiring.natCast_one] using e.natural 1
  have pos : 0 < ((2^256:Nat):R) := by
    have h' := OrderedRing.natCast_le_natCast_of_le 1 (2^256) (by decide) (R:=R)
    rw [Semiring.natCast_one] at h'
    exact lt_of_lt_of_le OrderedRing.zero_lt_one h'
  by_cases bad : e.f (1/2^256) < x
  · have := OrderedRing.mul_lt_mul_of_pos_left bad pos
    grind
  grind

def Selection.witness {e : HybridExample.Embedding R} {a : Disclosure B K} {score : K → R}
    (sel : Selection a score) (sizes : FieldSizes B K) (distinct : sizes.extension.Nodup) :
    HybridEnvelope.Witness e sizes score := by
  refine HybridEnvelope.q77Witness e a.m (Goldilocks.sigma a.m sizes) sizes distinct
    (fun _ => rfl) (Goldilocks.fixed a.m sizes) (Goldilocks.period a.m sizes distinct)
    a.decoded a.z a.ood a.w.trace (a.d.air a.m) a.v.known a.v.total (a.fiber 0)
    (a.support sizes 0).1 sel.positive a.answers a.v.polynomial (a.rowHit sel.rowGuess) sel.rowGuess
    (a.joinedHit sel.joinedGuess) sel.joinedGuess sel.hidden sel.width score ?_ sel.unseen
    (compiledNextAffine a.m a.d (checkNextHash_sound a.limit _ a.checked) a.v.known a.nodes a.z)
    (a.support sizes 0).2 ?_ ?_
  · intro t
    rcases sel.selected t with ⟨d,size,j,h⟩|⟨i,mem,h⟩
    · exact .inl (parent e d size j h)
    · have perm := a.independent sizes t 0
      rw [perm.length_eq,perm.countP_eq,perm.countP_eq] at h
      exact .inr ⟨i,mem,h⟩
  · intro i _ t r _ h
    exact _root_.of_decide_eq_true h
  · intro i _ t r _ h
    exact a.joined sel.joinedGuess i t r h

end
end Fastpq.Security.Retention
