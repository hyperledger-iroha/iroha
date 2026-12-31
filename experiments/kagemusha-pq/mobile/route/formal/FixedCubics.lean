import DetachedMask

/-!
Fix both cubic pads before selecting the transcript. In particular, the
early wrapper may retain arbitrary dependence on these eight coefficients.
The selection below can be specialized separately for each such choice.
It must still see the 18 block words only through the common low fold.
For each accepted fold, X and V vary freely. U is then determined.

This is a statement about the honest affine equations and their fibers.
It does not prove that seals are detached, that the commitments admit a
hiding opening, or that the remaining transcript is zero knowledge.
-/
namespace Gap.BlockMask.Selection
open Lean.Grind
open JointMask (Vec)

variable {F E K : Type} [Field F] [Field E] [Field K]
variable (a : Selection F E K)

/-- U(t) is tG(t)X(t) − t^n y − t^(n+1)V(t) + L(t) + t^(n+1)R(t). -/
def determined (b : Vec F) (d : E) (x v : Batch E K) :=
  plus (offset (a.sample d) (a.fixed d) d x v) (combined (a.sample d) b)

theorem determined_eq (m : Masks F) :
    let y := a.selected m
    y.2.2.1 = a.determined m.2 y.1 y.2.1 y.2.2.2 := by
  dsimp only
  change plus (offset (a.sample (a.first m)) (a.fixed (a.first m)) (a.selected m).1
    (a.selected m).2.1 (a.selected m).2.2.2) (combined (a.sample (a.first m)) m.2) = _
  rw [show (a.selected m).1 = a.first m from a.preserves _ m]
  rfl

private theorem cancel_offset (z x y : Batch E K) (h : plus z x = plus z y) : x = y := by
  obtain ⟨x0,x1,x2⟩ := x
  obtain ⟨y0,y1,y2⟩ := y
  simp only [plus, Prod.mk.injEq] at h ⊢
  grind

/-- For a prescribed honest output, any preimage in the 26-word map
    must use the prescribed cubic coefficients. -/
theorem forced (b : Vec F) (d : E) (x v : Batch E K) (m : Masks F)
    (ok : a.valid d) (h : a.selected m = (d,x,a.determined b d x v,v)) :
    m.2 = b := by
  obtain ⟨faithful, _, _, _, ⟨B,h8⟩⟩ := ok
  have u := a.determined_eq m
  dsimp only at u
  rw [h] at u
  exact (pads_bijective (a.sample d) B h8 faithful).1 (cancel_offset _ _ _ u.symm)

/-- There is exactly one choice of the 18 base words for each
    specified delta, X and V. Only the consistent U is included. -/
theorem unique_fixed (b : Vec F) (d : E) (x v : Batch E K) (h : a.valid d) :
    ∃ p : Block F, a.selected (p,b) = (d,x,a.determined b d x v,v) ∧
      ∀ q, a.selected (q,b) = (d,x,a.determined b d x v,v) → q = p := by
  obtain ⟨⟨p,c⟩,hp,unique⟩ := a.unique_selected (d,x,a.determined b d x v,v) h
  have cb : c = b := a.forced b d x v (p,c) h hp
  subst c
  exact ⟨p, hp, fun q hq => congrArg Prod.fst (unique (q,b) hq)⟩

def pairAt (b : Vec F) (d : E) (p : {p : Block F // a.first (p,b) = d}) :
    Batch E K × Batch E K :=
  let y := a.selected (p.val,b)
  (y.2.1,y.2.2.2)

theorem pair_spec (b : Vec F) (d : E) (p : {p : Block F // a.first (p,b) = d})
    (x v : Batch E K) :
    a.pairAt b d p = (x,v) ↔ a.selected (p.val,b) = (d,x,a.determined b d x v,v) := by
  have hd : (a.selected (p.val,b)).1 = d := (a.preserves _ (p.val,b)).trans p.property
  have hu := a.determined_eq (p.val,b)
  dsimp only at hu
  dsimp only [pairAt]
  generalize a.selected (p.val,b) = y at *
  obtain ⟨k,z,u,w⟩ := y
  change k = d at hd
  change u = a.determined b k z w at hu
  subst k
  subst u
  simp only [Prod.mk.injEq]
  grind

/-- Uniform 18-word blocks conditioned on an accepted delta yield
    independent uniform X and V batches over finite fields. All later
    choices may depend on the fixed cubics and delta. The theorem
    makes no assumption that different cubics use a common selection. -/
theorem fixed_bijection (b : Vec F) (d : E) (hd : a.accept d)
    (ok : ∀ e, a.accept e → a.valid e) :
    Function.Injective (a.pairAt b d) ∧ Function.Surjective (a.pairAt b d) := by
  constructor
  · intro p q eq
    let x := (a.pairAt b d q).1
    let v := (a.pairAt b d q).2
    have hq : a.pairAt b d q = (x,v) := rfl
    obtain ⟨r,_,unique⟩ := a.unique_fixed b d x v (ok _ hd)
    have hp := (a.pair_spec b d p x v).mp (eq.trans hq)
    have hq' := (a.pair_spec b d q x v).mp hq
    exact Subtype.ext ((unique p.val hp).trans (unique q.val hq').symm)
  · rintro ⟨x,v⟩
    obtain ⟨p,hp,_⟩ := a.unique_fixed b d x v (ok _ hd)
    have e : a.first (p,b) = d := (a.preserves _ (p,b)).symm.trans (congrArg Prod.fst hp)
    exact ⟨⟨p,e⟩, (a.pair_spec b d ⟨p,e⟩ x v).mpr hp⟩

end Gap.BlockMask.Selection

#print axioms Gap.BlockMask.Selection.determined_eq
#print axioms Gap.BlockMask.Selection.unique_fixed
#print axioms Gap.BlockMask.Selection.fixed_bijection
