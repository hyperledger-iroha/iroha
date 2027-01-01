import IndependentMask

/-!
Selection after the low fold. Fix all other inputs, including the two
seals as independent strings and the first five challenges. The remaining
choices and all rejection decisions can depend arbitrarily on delta.
They cannot otherwise depend on the 26 mask words. These hypotheses do
not describe the actual hashes of the masked data. No random oracle or
quantum security assertion follows from this counting result.
-/
namespace Gap.BlockMask
open Lean.Grind
open JointMask (Sample)

variable {F E K : Type} [Field F] [Field E] [Field K]

def delta (up : F → E) (w : Nat → E) (m : Masks F) :=
  sum all (fun j => w j.val * up (m.1 j))

/-- The selected sample, fixed contributions and decision depend only
on the earlier fold. The embedding, low weights and previous transcript
are held fixed when the mask vector varies. -/
structure Selection (F E K : Type) [Field F] [Field E] [Field K] where
  up : F → E
  lift : E → K
  weights : Nat → E
  sample : E → Sample F E K
  fixed : E → Fixed E K
  accept : E → Prop
  common : ∀ d, (sample d).toE = up

namespace Selection
variable (a : Selection F E K)

def first (m : Masks F) := delta a.up a.weights m

def atFold (d : E) : Masks F → View E K :=
  observe (a.sample d) (a.fixed d) a.weights a.lift

def selected (m : Masks F) := a.atFold (a.first m) m

def valid (d : E) :=
  let s := a.sample d
  let c := a.fixed d
  Function.Injective s.coords ∧ nz c.shift ∧ nz c.top ∧
  pivots (matrix s a.weights a.lift) all ∧
  (∃ B, JointMask.checked s.matrix B)

theorem preserves (d : E) (m : Masks F) : (a.atFold d m).1 = a.first m := by
  change delta (a.sample d).toE a.weights m = delta a.up a.weights m
  rw [a.common]

/-- This equality on the entire fiber lets us count without assuming
that the later draws are uniform or independent of the low fold. -/
theorem fiber (m : Masks F) (y : View E K) :
    a.selected m = y ↔ a.atFold y.1 m = y := by
  constructor
  · intro h
    have k : y.1 = a.first m := (congrArg Prod.fst h).symm.trans (a.preserves _ m)
    rw [k]
    exact h
  · intro h
    have k : y.1 = a.first m := (congrArg Prod.fst h).symm.trans (a.preserves _ m)
    unfold selected
    rw [← k]
    exact h

theorem unique_selected (y : View E K) (h : a.valid y.1) :
    ∃ m, a.selected m = y ∧ ∀ z, a.selected z = y → z = m := by
  obtain ⟨d,x,u,v⟩ := y
  obtain ⟨faithful, hs, ha, h18, ⟨B,h8⟩⟩ := h
  obtain ⟨m,hm,unique⟩ := unique_preimage (a.sample d) (a.fixed d) a.weights a.lift
    B h18 h8 faithful hs ha d x u v
  exact ⟨m, (a.fiber m _).mpr hm, fun z hz => unique z ((a.fiber z _).mp hz)⟩

def restricted (m : {m // a.accept (a.first m)}) : {y : View E K // a.accept y.1} :=
  ⟨a.selected m.val, by
    change a.accept (a.atFold _ m.val).1
    rw [a.preserves]
    exact m.property⟩

/-- Conditional on acceptance of the fold, each allowed delta and each
triple of batches occur for exactly one input. An empty acceptance set
leaves both subtypes empty. No statement about acceptance rate is needed. -/
theorem accepted_bijection (ok : ∀ d, a.accept d → a.valid d) :
    Function.Injective a.restricted ∧ Function.Surjective a.restricted := by
  constructor
  · intro m n eq
    let y := a.restricted n
    obtain ⟨x,_,hu⟩ := a.unique_selected y.val (ok _ y.property)
    have hm : a.selected m.val = y.val := congrArg Subtype.val eq
    apply Subtype.ext
    exact (hu m.val hm).trans (hu n.val rfl).symm
  · intro y
    obtain ⟨m,hm,_⟩ := a.unique_selected y.val (ok _ y.property)
    have k : y.val.1 = a.first m := (congrArg Prod.fst hm).symm.trans (a.preserves _ m)
    exact ⟨⟨m, k ▸ y.property⟩, Subtype.ext hm⟩
end Selection
end Gap.BlockMask

#print axioms Gap.BlockMask.Selection.unique_selected
#print axioms Gap.BlockMask.Selection.accepted_bijection
