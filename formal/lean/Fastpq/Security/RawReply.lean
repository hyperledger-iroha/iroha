import Fastpq.Security.RawExperiment
import Fastpq.Security.ZeroKnowledge

/-! Appendix C.5, a later read in the retained experiment. The query
chooses among a finite set of possible parent, row or joined-leaf guesses.
The maximum may move to a different index for each batching scalar.
Construct the envelope from the guesses and the conditional populations.
No probability bound or maximising guess is supplied. -/

-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn open_quotient_masks(
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn prepare_parent(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(

namespace Fastpq.Security.RawExperiment
open Std Lean.Grind Hybrid ZeroKnowledge QuerySampler OpeningPrivacy OpeningView FixedView
attribute [local instance] Semiring.natCast
noncomputable section
open scoped Classical
variable {R I B K : Type} [CommRing R] [LE R] [LT R] [LawfulOrderLT R]
  [IsLinearOrder R] [OrderedRing R]

/-- A uniform source carries an event with its exact probability. -/
def source (e : HybridExample.Embedding R) {xs : List I} (pos : 0 < xs.length)
    (unique : xs.Nodup) (f : I → Bool) :
    Sources.Uniform I ((uniform e xs pos).avg fun i => mark R (f i)) where
  law := uniform e xs pos
  unique := unique
  equalWeight _ _ := by
    simp only [uniform,← e.natural,← e.mul]
    have unit := e.natural 1
    simp only [Semiring.natCast_one] at unit
    rw [Rat.mul_comm,Rat.div_mul_cancel (Rat.ne_of_gt (Rat.natCast_pos.mpr pos)),unit]
  hit := f
  event := rfl

omit [OrderedRing R] in
private theorem parent_source (e : HybridExample.Embedding R) {xs : List Nat}
    (pos : 0 < xs.length) (unique : xs.Nodup) (size : xs.length = 2^256) (j : Nat) :
    ∃ d : Sources.Uniform Nat ((uniform e xs pos).avg fun i => mark R (decide (i = j))),
      d.law.atoms.length = 2^256 ∧ ∃ target, ∀ i ∈ d.law.atoms, d.hit i → i = target :=
  ⟨source e pos unique (fun i => decide (i = j)), size, j, fun _ _ h => of_decide_eq_true h⟩

omit [CommRing R] [LT R] [LawfulOrderLT R] [OrderedRing R] in
private theorem maximum (xs : List I) (v : I → R) (init : I) :
    ∃ a, ∀ i ∈ xs, v i ≤ v a := by
  induction xs with
  | nil => exact ⟨init,by simp⟩
  | cons i xs ih =>
    obtain ⟨a,ha⟩ := ih
    rcases (show v i ≤ v a ∨ v a ≤ v i from le_total) with h|h
    · exact ⟨a,fun j hj => (List.mem_cons.mp hj).elim (fun eq => eq.symm ▸ h) (ha j)⟩
    · exact ⟨i,fun j hj => (List.mem_cons.mp hj).elim (fun eq => le_of_eq (congrArg v eq))
        (fun mem => le_trans (ha j mem) h)⟩

variable [Field B] [Field K] [IsCharP B modulus] [IsCharP K modulus]
  [DecidableEq B] [DecidableEq K]

structure Hidden (B K : Type) [Field B] [Field K] [IsCharP B modulus] [IsCharP K modulus]
    [DecidableEq B] [DecidableEq K] where
  a : Retention.Disclosure B K
  indices : List Nat
  width : indices.length ≤ domain
  unseen : ∀ i ∈ indices, a.point i ∉ a.nodes
  possible : 0 < (a.fiber 0).length

inductive Guess (h : Hidden B K) where
  | parent (target : Nat)
  | trace (i : Nat) (mem : i ∈ h.indices) (payload : PrivateRow K)
  | joined (i : Nat) (mem : i ∈ h.indices) (payload : (K × K) × K)

def labels := List.range (2^256)
private theorem positiveLabels : 0 < labels.length := by rw [labels,List.length_range]; decide

variable (e : HybridExample.Embedding R) (s : FieldSizes B K) (h : Hidden B K)

def pads (t : K) := uniform e (h.a.fiber t)
  (by rw [(h.a.independent s t 0).length_eq]; exact h.possible)

def law (t : K) := product (uniform e labels positiveLabels) (pads e s h t)

def Guess.matchAt (t : K) (q : Guess h) (c : Nat × Pads B) : Bool :=
  match q with
  | .parent j => decide (c.1 = j)
  | .trace i _ data => h.a.rowHit (fun _ _ => data) i t c.2
  | .joined i _ data => h.a.joinedHit (fun _ _ => data) i t c.2

def chance (t : K) (q : Guess h) :=
  (law e s h t).avg fun c => mark R (q.matchAt h t c)

def best (options : K → List (Guess h)) (t : K) : Guess h :=
  Classical.choose (maximum (options t) (chance e s h t) (.parent 0))

def envelope (options : K → List (Guess h)) (t : K) :=
  chance e s h t (best e s h options t)

theorem dominates (options : K → List (Guess h)) (t : K) (q : Guess h) (mem : q ∈ options t) :
    chance e s h t q ≤ envelope e s h options t :=
  Classical.choose_spec (maximum (options t) (chance e s h t) (.parent 0)) q mem

set_option maxRecDepth 4096 in
def selection (options : K → List (Guess h)) :
    Retention.Selection h.a (envelope e s h options) := by
  let row := fun (_ : Nat) (t : K) => match best e s h options t with
    | .trace _ _ data => data
    | _ => (fun _ => (0:K))
  let joined := fun (_ : Nat) (t : K) => match best e s h options t with
    | .joined _ _ data => data
    | _ => (((0:K),0),0)
  refine ⟨h.possible,h.indices,h.width,h.unseen,row,joined,?_⟩
  intro t
  have pos : 0 < (h.a.fiber t).length := by
    rw [(h.a.independent s t 0).length_eq]
    exact h.possible
  unfold envelope chance law
  rw [average]
  cases eq : best e s h options t with
  | parent j =>
    left
    have lab : labels.Nodup := List.nodup_range
    simp only [Guess.matchAt]
    have eq : (fun i => (pads e s h t).avg (fun _ => mark R (decide (i = j)))) =
        (fun i => mark R (decide (i = j))) := funext fun _ => Law.const _ _
    rw [eq]
    exact parent_source e positiveLabels lab (by rw [labels,List.length_range]) j
  | trace i mem data =>
    right
    refine ⟨i,mem,.inl ?_⟩
    simp only [Guess.matchAt]
    rw [Law.const]
    let c := source e pos (h.a.support s t).1 (h.a.rowHit (fun _ _ => data) i t)
    have e' : h.a.rowHit row i t = h.a.rowHit (fun _ _ => data) i t := by
      funext x
      simp only [Retention.Disclosure.rowHit,row,eq]
    rw [e']
    exact le_of_eq c.eventCount
  | joined i mem data =>
    right
    refine ⟨i,mem,.inr ?_⟩
    simp only [Guess.matchAt]
    rw [Law.const]
    let c := source e pos (h.a.support s t).1 (h.a.joinedHit (fun _ _ => data) i t)
    have e' : h.a.joinedHit joined i t = h.a.joinedHit (fun _ _ => data) i t := by
      funext x
      simp only [Retention.Disclosure.joinedHit,joined,eq]
    rw [e']
    exact le_of_eq c.eventCount

/-- The classical reply register is XORed by the lookup result. For each
sample this is a permutation of the basis. Work after the read, including
all measurements, is common to both executions. -/
structure Patch (R : Type) [CommRing R] (h : Hidden B K) (t : K) where
  Idx : Type
  Out : Type
  xs : List Idx
  ys : List Out
  state : Idx → R
  unit : mass xs state = 1
  options : List (Guess h)
  key : Idx → {q // q ∈ options}
  pull : Bool → Nat × Pads B → Idx → Idx
  perm : ∀ b c, (xs.map (pull b c)).Perm xs
  changed : ∀ c i, pull false c i ≠ pull true c i →
    ∀ b, (key (pull b c i)).val.matchAt h t c = true
  suffix : Nat × Pads B → Evolution R xs ys
  accept : Out → Bool

omit [LE R] [LT R] [LawfulOrderLT R] [IsLinearOrder R] [OrderedRing R] in
private theorem invariant (xs : List I) (p : I → I) (reorder : (xs.map p).Perm xs)
    (v : I → R) : mass xs (v ∘ p) = mass xs v := by
  have byMap (ys : List I) : mass ys (v ∘ p) = mass (ys.map p) v := by
    unfold mass
    induction ys <;> simp only [List.map_nil,List.map_cons,total, *] <;> rfl
  rw [byMap]
  suffices ∀ as bs : List I, as.Perm bs → mass as v = mass bs v from this _ _ reorder
  intro as bs perm
  unfold mass
  induction perm with
  | nil => rfl
  | cons _ _ ih => rw [total,total,ih]
  | swap => simp only [total]; grind
  | trans _ _ a b => exact a.trans b

variable {h : Hidden B K} {t : K} (p : Patch R h t)

def Patch.outcome (b : Bool) (c : Nat × Pads B) : Evolution R p.xs p.ys where
  run v := (p.suffix c).run (v ∘ p.pull b c)
  add u v j := (p.suffix c).add (u ∘ p.pull b c) (v ∘ p.pull b c) j
  norm v := ((p.suffix c).norm _).trans (invariant _ _ (p.perm b c) v)

def Patch.edit : Edit R where
  Idx := p.Idx
  Out := p.Out
  Coin := Nat × Pads B
  Addr := {q // q ∈ p.options}
  xs := p.xs
  ys := p.ys
  d := law e s h t
  x := p.state
  unit := p.unit
  cells i := [p.key i]
  hit c a := a.val.matchAt h t c
  left := p.outcome false
  right := p.outcome true
  accept := p.accept
  agree c z zero := by
    apply congrArg (p.suffix c).run
    funext i
    simp only [Function.comp_apply]
    by_cases same : p.pull false c i = p.pull true c i
    · rw [same]
    · have both (b : Bool) : z (p.pull b c i) = 0 := by
        apply zero
        simp only [List.any_cons,List.any_nil,Bool.or_false]
        exact p.changed c i same b
      rw [both,both]

structure Reads (R I B K : Type) [CommRing R] [LE R] [Field B] [Field K]
    [IsCharP B modulus] [IsCharP K modulus] [DecidableEq B] [DecidableEq K] where
  prior : Law R I
  hidden : I → Hidden B K
  query : ∀ i t, Patch R (hidden i) t

variable (r : Reads R I B K)

def Reads.score (i : I) := envelope e s (r.hidden i) (fun t => (r.query i t).options)

def Reads.comparison : Comparison R where
  Branch := I × K
  branches := product r.prior (HybridEnvelope.scalars e s)
  edit x := (r.query x.1 x.2).edit e s
  envelope x := r.score e s x.1 x.2
  rare x := by
    refine ⟨?_,fun a => dominates e s (r.hidden x.1) (fun t => (r.query x.1 t).options)
      x.2 a.val a.property⟩
    unfold Reads.score envelope chance
    apply total_nonneg
    intro c
    apply OrderedRing.mul_nonneg ((law e s (r.hidden x.1) x.2).nonneg c)
    exact (show ∀ b, 0 ≤ mark R b from fun b => by cases b <;> simp only [mark,if_true,Bool.false_eq_true,if_false] <;> grind) _

set_option maxRecDepth 7000 in
def Reads.later (nd : s.extension.Nodup) : Later B K e (r.comparison e s) where
  sizes := s
  Y := I
  outer := r.prior
  score := r.score e s
  split := by
    simp only [Reads.comparison, RawExperiment.average]
  distinct := nd
  selection i := .disclosed (r.hidden i).a (RawExperiment.selection e s (r.hidden i) (fun t => (r.query i t).options))

set_option maxRecDepth 7000 in
theorem Reads.bound (nd : s.extension.Nodup) :
    (r.comparison e s).branches.avg (r.comparison e s).envelope ≤ e.f HybridExample.eta := by
  let q := r.later e s nd
  exact HybridEnvelope.postAddress e q.sizes (r.comparison e s) q.outer q.score q.split
    (fun y => AddressCase.witness e q.sizes q.distinct (q.selection y))

end
end Fastpq.Security.RawExperiment
