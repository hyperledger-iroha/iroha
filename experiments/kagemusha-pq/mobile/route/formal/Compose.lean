import Late
import MiddleUnique

/-!
Composition for a fixed source, fixed multilinear weights, pad cubics,
pivot and two length-n late vectors, with n = 2^20. We work in the
common field K after embedding the coefficients of the late vectors.

The tests at the three sites force three evaluations of one polynomial.
They do not identify that polynomial. To bound successful site choices
we specify exactly which inputs must be identical as the sites change.
No statement supplies an opening, verifies a seal, or gives a challenge
distribution. In particular, passing at one scalar pair does not imply
the hypothesis that every underlying value is correct.
-/
namespace Gap.Late.Input
open Lean.Grind
variable {F E K : Type} [Field F] [Field E] [Field K]
variable (a : Input F E K)

/-- The original multilinear weights. The reverse in G is applied by
    Gap.weights, so this function itself has the original index order. -/
def basis := chi (PackedImage.r a.first.p.e a.first.p.data) a.first.p.data.k

def pivotValue := a.first.p.e.up a.first.p.y

def vector (x : Nat → E) := words (fun i => a.first.p.e.up (x i)) a.n

def body := Direct.body a.first.p.x a.basis a.n

/-- T X G + L + T^(n+1) R - (U + T^n y + T^(n+1) V). -/
def residual := Direct.residual a.first.L a.first.p.x a.first.R a.basis a.n
  (a.vector a.U) (a.vector a.V) a.pivotValue

theorem vector_bound (xs : Nat → E) : below (a.vector xs) a.n := below_words _ _

private theorem long : 4 < a.n := by rw [a.length]; decide

/-- Even if V has a nonzero final coefficient, the degree is at most 2n. -/
theorem degree : below a.residual (2*a.n+1) :=
  Direct.degree _ _ _ _ _ _ _ _ (Nat.le_of_lt a.long) (a.vector_bound _) (a.vector_bound _)

theorem residual_eval (z : K) :
    ev a.residual z =
      ev a.body z - a.lowValue z - z^a.n*a.pivotValue - z^(a.n+1)*a.highValue z := by
  rw [residual,Direct.evaluate,body,Direct.body,ev_product,ev_shift,Semiring.pow_one]
  simp only [lowValue,highValue,read,vector]
  grind

/-- A split at one arbitrary site and the exact pivot suffice, including
    when the site or a multilinear factor is zero. -/
theorem site (z : K) (pivot : a.pivotValue = dot a.first.p.x a.basis a.n)
    (split : a.splitAt z) : ev a.residual z = 0 := by
  have h := split_eval a.body a.n z
  have middle : coeff a.body a.n = a.pivotValue :=
    (Direct.body_pivot _ _ _).trans pivot.symm
  change a.lowValue z = ev (low a.body a.n) z ∧ a.highValue z = ev (high a.body a.n) z at split
  rw [residual_eval,h,middle,split.1,split.2]
  grind

def allSites : Prop :=
  PackedImage.sites a.first.p.e a.first.p.data (fun z => ev a.residual z = 0)

/-- Exact component agreement is stronger than a single scalar check.
    Once lateOK and complete hold, no additional public equation is
    needed to deduce that the full residual vanishes at u,v,τ. -/
theorem composition (ok : ¬a.wrong) :
    a.pivotValue = dot a.first.p.x a.basis a.n ∧ a.allSites := by
  have good : a.first.p.complete := Classical.byContradiction (fun h => ok (.inl h))
  have late : a.lateOK := Classical.byContradiction (fun h => ok (.inr h))
  have pivot : a.pivotValue = dot a.first.p.x a.basis a.n := by
    unfold pivotValue basis n
    rw [mle_eq]
    exact good.1
  obtain ⟨u,v,t⟩ := (a.split good).mp late
  exact ⟨pivot,a.site _ pivot u,a.site _ pivot v,a.site _ pivot t⟩

/-- Same conclusion stated in the narrow verifier's direct equations. -/
theorem direct (ok : ¬a.wrong) :
    PackedImage.sites a.first.p.e a.first.p.data
      (Direct.passes a.first.L a.first.p.x a.first.R a.basis a.n
        (a.vector a.U) (a.vector a.V) a.pivotValue) := by
  obtain ⟨u,v,t⟩ := (a.composition ok).2
  exact ⟨(Direct.test _ _ _ _ _ _ _ _ _).mpr u,
    (Direct.test _ _ _ _ _ _ _ _ _).mpr v,(Direct.test _ _ _ _ _ _ _ _ _).mpr t⟩

/-- Coefficient-level correctness of the whole split, as distinct from
    the three site checks. U and V both occupy n coordinates. -/
def full : Prop :=
  a.pivotValue = dot a.first.p.x a.basis a.n ∧
  (∀ j, coeff (a.vector a.U) j = coeff (Direct.left a.first.L a.first.p.x a.basis a.n) j) ∧
  (∀ j, coeff (a.vector a.V) j = coeff (Direct.right a.first.R a.first.p.x a.basis a.n) j)

/-- A coefficientwise zero residual identifies both vectors, by the
    disjoint supports of the lower block, single pivot and upper block. -/
theorem full_of_zero (zero : ∀ j, coeff a.residual j = 0) : a.full := by
  have hu := a.vector_bound a.U
  have hl := (Direct.honest a.first.L a.first.p.x a.first.R a.basis a.n
      (Nat.le_of_lt a.long)).1
  apply MiddleFold.disjoint _ _ _ _ _ _ _ hu hl
  intro j
  have honest := Direct.honest_coeff a.first.L a.first.p.x a.first.R a.basis a.n j
  have got := zero j
  unfold residual at got
  rw [Direct.residual,coeff_append,coeff_neg] at got honest
  grind

theorem nonzero (bad : ¬a.full) : ∃ j, coeff a.residual j ≠ 0 := by
  apply Classical.byContradiction
  intro h
  exact bad (a.full_of_zero (fun j => Classical.byContradiction (fun nz => h ⟨j,nz⟩)))

/-- Consequently any failure anywhere in U,V or the pivot has at most
    2n distinct roots of the fixed residual in the entire common field. -/
theorem roots (bad : ¬a.full) (xs : List K) (nd : xs.Nodup)
    (ok : ∀ z ∈ xs, ev a.residual z = 0) : xs.length ≤ 2*a.n := by
  obtain ⟨j,hj⟩ := a.nonzero bad
  exact roots_bound a.degree hj nd ok

/-- A determining set, if supplied, identifies the split and forces
    the last coefficient of V to zero. No such set is given by a frame. -/
theorem determine (xs : List K) (nd : xs.Nodup) (size : 2*a.n+1 ≤ xs.length)
    (ok : ∀ z ∈ xs, ev a.residual z = 0) :
    a.full ∧ coeff (a.vector a.V) (a.n-1) = 0 := by
  obtain ⟨y,u,v,last⟩ := MiddleFold.direct_unique a.first.p.x a.basis a.first.L a.first.R a.n
    (a.vector a.U) (a.vector a.V) a.pivotValue a.long (a.vector_bound _) (a.vector_bound _)
    xs nd size (fun z hz => (Direct.test _ _ _ _ _ _ _ _ _).mpr (ok z hz))
  exact ⟨⟨y,u,v⟩,last⟩

/-- Freeze exactly the polynomials entering the direct test. The sites,
    packet, offset shares and seed are allowed to vary between tests.
    The number of words is already fixed at 2^20 in every Input. -/
structure Same (b : Input F E K) : Prop where
  source : words a.first.p.x a.n = words b.first.p.x b.n
  reverse : weights a.basis a.n = weights b.basis b.n
  leftPad : words a.first.L 4 = words b.first.L 4
  rightPad : words a.first.R 4 = words b.first.R 4
  lo : a.vector a.U = b.vector b.U
  hi : a.vector a.V = b.vector b.V
  pivot : a.pivotValue = b.pivotValue

theorem same_residual (b : Input F E K) (h : a.Same b) :
    a.residual = b.residual := by
  unfold residual Direct.residual Direct.body
  rw [h.source,h.reverse,h.leftPad,h.rightPad,h.lo,h.hi,h.pivot,a.length.trans b.length.symm]

/-- A single root set suffices for all choices of sites and packets
    with the frozen inputs. Outside it, every fixed packet must satisfy
    Late's scalar exception bound. This is a disjunction of exact events. -/
theorem alternatives (space : Scalar.Quartic K) (bad : ¬a.full) :
    ∃ zs : List K, zs.Nodup ∧ zs.length ≤ 2*a.n ∧
      ∀ b : Input F E K, a.Same b →
        PackedImage.sites b.first.p.e b.first.p.data (fun z => z ∈ zs) ∨
        (∃ rs : List K, rs.Nodup ∧ rs.length ≤ 6 ∧ b.thin rs) := by
  let zs := space.successes (fun z => ev a.residual z = 0)
  have nd : zs.Nodup := List.Pairwise.filter _ space.distinct
  have mem (z : K) : z ∈ zs ↔ ev a.residual z = 0 := space.success_iff _ z
  refine ⟨zs,nd,a.roots bad zs nd (fun z hz => (mem z).mp hz),?_⟩
  intro b fixed
  by_cases wrong : b.wrong
  · obtain ⟨rs,nodup,len,_,thin⟩ := b.bound wrong
    exact Or.inr ⟨rs,nodup,len,thin⟩
  · have transfer (z : K) (h : ev b.residual z = 0) : z ∈ zs :=
      (mem z).mpr (by rw [a.same_residual b fixed,h])
    obtain ⟨u,v,t⟩ := (b.composition wrong).2
    exact Or.inl ⟨transfer _ u,transfer _ v,transfer _ t⟩

/-- Distinct ordered endpoint pairs whose two coordinates are roots.
    The second list is allowed to depend on the first coordinate. -/
theorem pair_bound (bad : ¬a.full) (xs : List K) (ys : K → List K)
    (nd : xs.Nodup) (first : ∀ z ∈ xs, ev a.residual z = 0)
    (second : ∀ z ∈ xs, z ∉ ys z ∧ (ys z).Nodup ∧ ∀ t ∈ ys z, ev a.residual t = 0) :
    (pairs xs ys).length ≤ (2*a.n)*(2*a.n-1) := by
  obtain ⟨j,hj⟩ := a.nonzero bad
  exact two_tests a.degree hj nd first second

/-- One accepted triple at the component level, with endpoints u,v.
    The two scalars alone do not imply this predicate. -/
def represented (u v : K) : Prop :=
  ∃ b : Input F E K, a.Same b ∧ ¬b.wrong ∧
    b.first.p.e.up b.first.p.data.u = u ∧ b.first.p.e.up b.first.p.data.v = v

theorem represented_roots (u v : K) (h : a.represented u v) :
    ev a.residual u = 0 ∧ ev a.residual v = 0 := by
  obtain ⟨b,fixed,good,rfl,rfl⟩ := h
  rw [a.same_residual b fixed]
  have z := (b.composition good).2
  exact ⟨z.1,z.2.1⟩

/-- The packet and third site may depend on the pair. Empty rows may
    be omitted, as they contribute no ordered pairs. -/
theorem endpoint_pairs (bad : ¬a.full) (xs : List K) (ys : K → List K)
    (nd : xs.Nodup) (rows : ∀ u ∈ xs, ys u ≠ [] ∧ u ∉ ys u ∧ (ys u).Nodup)
    (ok : ∀ u ∈ xs, ∀ v ∈ ys u, a.represented u v) :
    (pairs xs ys).length ≤ (2*a.n)*(2*a.n-1) := by
  apply a.pair_bound bad xs ys nd
  · intro u hu
    obtain ⟨v,hv⟩ := List.exists_mem_of_ne_nil _ (rows u hu).1
    exact (a.represented_roots u v (ok u hu v hv)).1
  · intro u hu
    exact ⟨(rows u hu).2.1,(rows u hu).2.2,
      fun v hv => (a.represented_roots u v (ok u hu v hv)).2⟩

/-- Conditional integer comparison using the existing two-point domain.
    The denominator bound and uniformity of a draw require separate
    justification outside this theorem. -/
theorem endpoint_numerical (bad : ¬a.full) (xs : List K) (ys : K → List K)
    (nd : xs.Nodup) (rows : ∀ u ∈ xs, ys u ≠ [] ∧ u ∉ ys u ∧ (ys u).Nodup)
    (ok : ∀ u ∈ xs, ∀ v ∈ ys u, a.represented u v) (total : Nat)
    (denom : PairCount.domain*(PairCount.domain-2) ≤ total) :
    (pairs xs ys).length * 2^214 < total := by
  have h := a.endpoint_pairs bad xs ys nd rows ok
  rw [a.length] at h
  exact PairCount.count _ _ h denom

end Gap.Late.Input

#print axioms Gap.Late.Input.vector_bound
#print axioms Gap.Late.Input.degree
#print axioms Gap.Late.Input.residual_eval
#print axioms Gap.Late.Input.site
#print axioms Gap.Late.Input.composition
#print axioms Gap.Late.Input.direct
#print axioms Gap.Late.Input.full_of_zero
#print axioms Gap.Late.Input.nonzero
#print axioms Gap.Late.Input.roots
#print axioms Gap.Late.Input.determine
#print axioms Gap.Late.Input.same_residual
#print axioms Gap.Late.Input.alternatives
#print axioms Gap.Late.Input.pair_bound
#print axioms Gap.Late.Input.represented_roots
#print axioms Gap.Late.Input.endpoint_pairs
#print axioms Gap.Late.Input.endpoint_numerical
