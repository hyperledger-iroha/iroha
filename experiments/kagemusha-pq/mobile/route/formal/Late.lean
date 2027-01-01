import PanelQuery

/-!
One fixed early table Y and two fixed late vectors U,V per parent.
The combined check uses E(ρ)+σ L(ρ), with degree at most six in ρ
and affine dependence on σ. E uses the actual PanelQuery inner product.
L checks the two translated late evaluations at each of the same sites.

All claims concern exact field equalities for inputs fixed before ρ,σ.
They do not prove an opening of either seal, hiding, challenge sampling
or recursive verification. Agreement at the three sites alone does not
identify all the coefficients of the two long late vectors.
-/
namespace Gap.Late
open Lean.Grind
open PackedImage (Seven poly sites)
open Common (eval point)
open Scalar (AtMostSix)

variable {F E K : Type} [Field F] [Field E] [Field K]

/-- The two arrays are read only through their first 2^20 positions.
    The pads, offset shares, seed and packet come from the early claim. -/
structure Input (F E K : Type) [Field F] [Field E] [Field K] where
  first : PanelQuery.Claim F E K
  U : Nat → E
  V : Nat → E

private theorem six_zeros (s : Seven K) (rs : List K) (nd : rs.Nodup)
    (enough : 6 < rs.length) (zeros : ∀ ρ ∈ rs, ev (poly s) ρ = 0) :
    s.u = (0,0) ∧ s.v = (0,0) ∧ s.t = (0,0) := by
  have h := vanish (show below (poly s) 7 by simp [below,poly]) enough nd zeros
  have h1 := h 1
  have h2 := h 2
  have h3 := h 3
  have h4 := h 4
  have h5 := h 5
  have h6 := h 6
  simp [coeff,poly] at h1 h2 h3 h4 h5 h6
  refine ⟨Prod.ext ?_ ?_,Prod.ext ?_ ?_,Prod.ext ?_ ?_⟩ <;> grind

theorem affine (a b σ τ : K) (ne : σ ≠ τ)
    (h : a + σ*b = 0) (h' : a + τ*b = 0) : a = 0 ∧ b = 0 := by
  have z := cancel_product (show σ-τ ≠ 0 by grind) (show (σ-τ)*b = 0 by grind)
  exact ⟨by grind,z⟩

namespace Input
variable (a : Input F E K)

def early (ρ : K) :=
  let p := a.first.p
  dot a.first.source (a.first.weight ρ) (2^20) -
    Share.adjusted p.f p.e p.d p.D p.seed p.y p.packet ρ

def earlyPoly : Polynomial K :=
  let p := a.first.p
  poly (PackedImage.original p.e p.data p.x) ++
    neg (poly (PackedImage.claimed p.e p.data p.y p.packet))

private theorem shifted (p : Scalar.Parent F E K) (ρ : K) :
    OffsetQuery.functional p.f p.e p.d p.x p.A p.seed ρ -
      Share.adjusted p.f p.e p.d p.D p.seed p.y p.packet ρ =
    OffsetQuery.functional p.f p.e p.d p.x (Share.plus p.A p.D) p.seed ρ -
      OffsetQuery.target p.e p.d p.y p.packet ρ := by
  rw [Share.shift,Share.adjusted]
  grind

private theorem expanded (p : Scalar.Parent F E K) (ρ : K) :
    OffsetQuery.functional p.f p.e p.d p.x (Share.plus p.A p.D) p.seed ρ -
      OffsetQuery.target p.e p.d p.y p.packet ρ =
    ev (poly (PackedImage.original p.e p.data p.x)) ρ +
      -ev (poly (PackedImage.claimed p.e p.data p.y p.packet)) ρ := by
  rw [OffsetQuery.functional,OffsetQuery.offset_dot,← PackedImage.expansion,OffsetQuery.subtract]
  change PackedImage.packed p.e p.d p.x ρ +
    OffsetQuery.contribution p.e p.d ρ p.data.dx p.data.dv -
    OffsetQuery.target p.e p.d p.y p.packet ρ =
      PackedImage.packed p.e p.d p.x ρ +
      -(OffsetQuery.target p.e p.d p.y p.packet ρ -
        OffsetQuery.contribution p.e p.d ρ p.data.dx p.data.dv)
  grind

/-- Identity of residuals for all ρ, including nonzero residuals. -/
theorem early_eq (ρ : K) : a.early ρ = ev a.earlyPoly ρ := by
  dsimp only [early,earlyPoly]
  rw [a.first.value,shifted,expanded,ev_append,ev_neg]

theorem early_pass (ρ : K) :
    a.first.pass ρ ↔ a.first.p.publicCheck ∧ a.early ρ = 0 := by
  dsimp only [PanelQuery.Claim.pass,early]
  grind

def n := 2^a.first.p.data.k

theorem length : a.n = 2^20 := congrArg (fun i : Nat => 2^i) a.first.size

def read (u : Nat → E) (z : K) :=
  ev (words (fun i => a.first.p.e.up (u i)) a.n) z

/-- Remove the same private pads stored in the source panel. -/
def lowValue (z : K) := a.read a.U z - ev (words a.first.L 4) z
def highValue (z : K) := a.read a.V z - ev (words a.first.R 4) z

/-- The two offsets in p.data are precisely dx(A+D), dv(A+D).
    The scale is z G(z), and the shift of the high part is z^(n+1). -/
def residuals (z : K) : K × K :=
  let p := a.first.p
  let dx := eval p.e p.data.dx z
  let dv := eval p.e p.data.dv z
  (a.lowValue z + PackedImage.scale p.e p.data z * dx -
      z^(a.n+1) * dv - eval p.e p.packet.u z,
   a.highValue z + dv - eval p.e p.packet.v z)

def lateOK : Prop :=
  sites a.first.p.e a.first.p.data (fun z => a.residuals z = (0,0))

/-- Zero constant coefficient, then the U and V residuals at u,v,τ. -/
def six : Seven K :=
  let p := a.first.p
  ⟨0,a.residuals (p.e.up p.data.u),a.residuals (p.e.up p.data.v),
   a.residuals (point p.e p.data.a p.data.b)⟩

def late (ρ : K) := ev (poly a.six) ρ

theorem late_eq (ρ : K) :
    a.late ρ =
      ρ*a.six.u.1 + ρ^(2:Nat)*a.six.u.2 +
      ρ^(3:Nat)*a.six.v.1 + ρ^(4:Nat)*a.six.v.2 +
      ρ^(5:Nat)*a.six.t.1 + ρ^(6:Nat)*a.six.t.2 := by
  have h : a.six.y = 0 := rfl
  simp only [late,poly,ev,h,Semiring.pow_one]
  grind

theorem degrees : below a.earlyPoly 7 ∧ below (poly a.six) 7 := by
  simp [earlyPoly,below,poly,neg]

/-- With a correct early packet the six tests compare U and V at
    the three sites with the low and strict high parts of T X G. -/
def splitAt (z : K) : Prop :=
  let p := a.first.p
  let body := Direct.body p.x (chi (PackedImage.r p.e p.data) p.data.k) a.n
  a.lowValue z = ev (low body a.n) z ∧ a.highValue z = ev (high body a.n) z

private theorem split_site (z : K)
    (ok : PackedImage.matchesAt a.first.p.e a.first.p.data a.first.p.x a.first.p.packet z) :
    a.residuals z = (0,0) ↔ a.splitAt z := by
  dsimp only [residuals,splitAt,n,PackedImage.matchesAt] at ok ⊢
  rw [ok.2.2,ok.2.1,Prod.mk.injEq]
  grind

theorem split (good : a.first.p.complete) :
    a.lateOK ↔ sites a.first.p.e a.first.p.data a.splitAt := by
  obtain ⟨_,hu,hv,ht⟩ := good
  dsimp only [lateOK,sites]
  rw [a.split_site _ hu,a.split_site _ hv,a.split_site _ ht]

theorem late_bound (bad : ¬a.lateOK) : AtMostSix (fun ρ => a.late ρ = 0) := by
  intro rs nd zeros
  exact Nat.le_of_not_lt (fun enough => bad (six_zeros a.six rs nd enough zeros))

theorem late_zero (good : a.lateOK) (ρ : K) : a.late ρ = 0 := by
  have h : a.six.u = (0,0) ∧ a.six.v = (0,0) ∧ a.six.t = (0,0) := good
  rw [a.late_eq,h.1,h.2.1,h.2.2]
  dsimp only
  grind

/-- One parent, with two scalar arguments and a separate public check. -/
def pass (ρ σ : K) : Prop :=
  a.first.p.publicCheck ∧ a.early ρ + σ*a.late ρ = 0

def common (ρ : K) : Prop := a.first.pass ρ ∧ a.late ρ = 0

def wrong : Prop := ¬a.first.p.complete ∨ ¬a.lateOK

theorem all_sigma (ρ : K) (both : a.common ρ) (σ : K) : a.pass ρ σ := by
  obtain ⟨check,ep⟩ := (a.early_pass ρ).mp both.1
  exact ⟨check,by rw [ep,both.2]; grind⟩

theorem honest (ok : a.first.p.consistent) (check : a.first.p.publicCheck)
    (good : a.lateOK) (ρ σ : K) : a.pass ρ σ :=
  a.all_sigma ρ ⟨a.first.correct ok check ρ,a.late_zero good ρ⟩ σ

theorem two_sigma (ρ σ τ : K) (ne : σ ≠ τ)
    (one : a.pass ρ σ) (two : a.pass ρ τ) : a.common ρ := by
  obtain ⟨e,l⟩ := affine _ _ _ _ ne one.2 two.2
  exact ⟨(a.early_pass ρ).mpr ⟨one.1,e⟩,l⟩

/-- Common zeros lie in the success set of whichever check is wrong.
    The exceptional ρ count does not sum the two degree bounds. -/
theorem common_bound (bad : a.wrong) : AtMostSix a.common :=
  Scalar.joint (bad.imp a.first.miss a.late_bound)

def thin (rs : List K) : Prop :=
  ∀ ρ, ρ ∉ rs → ∀ σ τ, a.pass ρ σ → a.pass ρ τ → σ = τ

private theorem classify (small : AtMostSix a.common) :
    ∃ rs : List K, rs.Nodup ∧ rs.length ≤ 6 ∧
      (∀ ρ ∈ rs, ∀ σ, a.pass ρ σ) ∧ a.thin rs := by
  obtain ⟨rs,nd,len,mem⟩ := Scalar.support small
  refine ⟨rs,nd,len,fun ρ h => a.all_sigma ρ ((mem ρ).mp h),?_⟩
  intro ρ out σ τ one two
  exact Classical.byContradiction (fun ne => out ((mem ρ).mpr (a.two_sigma ρ σ τ ne one two)))

/-- At most six exceptional ρ values permit all σ. At every other ρ
    there is at most one accepting σ, possibly none. -/
theorem bound (bad : a.wrong) :
    ∃ rs : List K, rs.Nodup ∧ rs.length ≤ 6 ∧
      (∀ ρ ∈ rs, ∀ σ, a.pass ρ σ) ∧ a.thin rs :=
  a.classify (a.common_bound bad)

/-- The same result for any discrepancy among the twelve packet
    coefficients relative to a correctly evaluated reference triple. -/
theorem coefficients (sep : a.first.p.separated) (z : Image.Triple E)
    (ref : a.first.p.reference z)
    (bad : (¬a.first.p.pivot ∨ a.first.p.packet ≠ z) ∨ ¬a.lateOK) :
    ∃ rs : List K, rs.Nodup ∧ rs.length ≤ 6 ∧
      (∀ ρ ∈ rs, ∀ σ, a.pass ρ σ) ∧ a.thin rs :=
  a.classify (Scalar.joint (bad.imp (a.first.coefficients sep z ref) a.late_bound))

variable (space : Scalar.Quartic K)

private theorem row_length (ρ : K) (h : ¬a.common ρ) :
    (space.successes (a.pass ρ)).length ≤ 1 := by
  have nd : (space.successes (a.pass ρ)).Nodup := List.Pairwise.filter _ space.distinct
  have ok : ∀ σ ∈ space.successes (a.pass ρ), a.pass ρ σ :=
    fun σ m => (space.success_iff _ σ).mp m
  generalize space.successes (a.pass ρ) = xs at nd ok ⊢
  match xs with
  | [] => exact Nat.zero_le _
  | [_] => exact Nat.le_refl _
  | σ::τ::rest =>
    have ne : σ ≠ τ := fun eq => (List.nodup_cons.mp nd).1 (by simp [eq])
    exact False.elim (h (a.two_sigma ρ σ τ ne (ok σ (by simp)) (ok τ (by simp))))

private theorem count_rows (xs : List K) (tag : K → Bool)
    (yes : ∀ ρ, tag ρ = true ↔ a.common ρ) :
    (pairs xs (fun ρ => space.successes (a.pass ρ))).length ≤
      xs.length + (xs.filter tag).length * space.outcomes.length := by
  induction xs with
  | nil => simp [pairs]
  | cons ρ xs ih =>
    simp only [pairs,List.flatMap_cons,List.length_append,List.length_map,List.length_cons] at ih ⊢
    cases h : tag ρ with
    | false =>
      have le := a.row_length space ρ (fun ok => by have := (yes ρ).mpr ok; simp [h] at this)
      simp only [List.filter_cons,h,Bool.false_eq_true,if_false]
      omega
    | true =>
      have le : (space.successes (a.pass ρ)).length ≤ space.outcomes.length :=
        List.length_filter_le _ _
      simp only [List.filter_cons,h,if_true,List.length_cons,Nat.succ_mul]
      omega

/-- The numerator of the success fraction if the two scalars are drawn
    uniformly from the entire Cartesian product, including zero. -/
noncomputable def successes :=
  pairs space.outcomes (fun ρ => space.successes (a.pass ρ))

set_option exponentiation.threshold 320 in
/-- For a fixed incorrect instance, at most 7q out of q² ordered pairs
    pass. This gives an interactive fraction at most 7/q, below 2^(-253)
    for the Goldilocks quartic. No transcript sampler is assumed here. -/
theorem uniform_pairs (bad : a.wrong) :
    (a.successes space).length ≤ 7*Scalar.quarticSize ∧
    (a.successes space).length * 2^253 < Scalar.quarticSize * Scalar.quarticSize := by
  classical
  have le : (a.successes space).length ≤ space.outcomes.length +
      (space.successes a.common).length * space.outcomes.length :=
    a.count_rows space space.outcomes (fun ρ => decide (a.common ρ)) (fun _ => decide_eq_true_iff)
  rw [space.cardinal] at le
  have sz := Nat.mul_le_mul_right Scalar.quarticSize (space.count (a.common_bound bad))
  have h : (a.successes space).length ≤ 7*Scalar.quarticSize := by omega
  exact ⟨h,Nat.lt_of_le_of_lt (Nat.mul_le_mul_right _ h) (by decide +kernel)⟩

end Input

/-- Both slots must pass, each under its own pair of scalars. -/
def joint (a b : Input F E K) (s t : K × K) := a.pass s.1 s.2 ∧ b.pass t.1 t.2

/-- The restriction belongs to one parent even if the other parent's
    scalar pair varies arbitrarily between the two successes. -/
theorem separate (a b : Input F E K) (bad : a.wrong ∨ b.wrong) :
    ∃ rs : List K, rs.Nodup ∧ rs.length ≤ 6 ∧
      ((∀ ρ, ρ ∉ rs → ∀ σ τ s t, joint a b (ρ,σ) s → joint a b (ρ,τ) t → σ = τ) ∨
       (∀ ρ, ρ ∉ rs → ∀ σ τ s t, joint a b s (ρ,σ) → joint a b t (ρ,τ) → σ = τ)) := by
  rcases bad with h|h
  · obtain ⟨rs,nd,len,_,thin⟩ := a.bound h
    exact ⟨rs,nd,len,Or.inl (fun ρ out σ τ _ _ one two => thin ρ out σ τ one.1 two.1)⟩
  · obtain ⟨rs,nd,len,_,thin⟩ := b.bound h
    exact ⟨rs,nd,len,Or.inr (fun ρ out σ τ _ _ one two => thin ρ out σ τ one.2 two.2)⟩

end Gap.Late

#print axioms Gap.Late.affine
#print axioms Gap.Late.Input.early_eq
#print axioms Gap.Late.Input.early_pass
#print axioms Gap.Late.Input.length
#print axioms Gap.Late.Input.late_eq
#print axioms Gap.Late.Input.degrees
#print axioms Gap.Late.Input.split
#print axioms Gap.Late.Input.late_bound
#print axioms Gap.Late.Input.late_zero
#print axioms Gap.Late.Input.all_sigma
#print axioms Gap.Late.Input.honest
#print axioms Gap.Late.Input.two_sigma
#print axioms Gap.Late.Input.common_bound
#print axioms Gap.Late.Input.bound
#print axioms Gap.Late.Input.coefficients
#print axioms Gap.Late.Input.uniform_pairs
#print axioms Gap.Late.separate
