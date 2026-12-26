import Fastpq.Security.PrivacyAverage

/-! Construction of the translation action on the private trace pads. To hide
x outside the query set, reserve one unrevealed next row y. Interpolation at
x and the other closure points avoids any 163rd evaluation requirement. -/

-- Rust: crates/fastpq_prover/src/backend/deep_masked_replay.rs::fn coefficient(&self, column:
-- Rust: crates/fastpq_prover/src/backend/compact_transfer_air.rs::fn evaluate_into(
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::const TRACE_MASK_COEFFICIENTS:

namespace Fastpq.Security
open Lean.Grind Fastpq.OpeningPrivacy Fastpq.FixedView Fastpq.OpeningView
open Sumeragi.Availability.Interpolation (evaluate)
variable {B K : Type} [Field B] [Field K]

/-- Geometry of the closure with the one hidden next point removed.
The list can also contain just the distinct points needed as zeroes. -/
structure HiddenGeometry (m : Map B K) (σ : Map K K) (x : B) (rot z y : K)
    (nodes : List K) where
  zeros : List K
  unique : zeros.Nodup
  budget : zeros.length ≤ 161
  hidden : m.apply x ∉ zeros
  offTrace : (m.apply x)^65536 - 1 ≠ 0
  closed : ∀ v ∈ zeros, ∃ u ∈ zeros, σ.apply u = v
  current : ∀ u ∈ z :: nodes, u ∈ zeros
  next : ∀ u ∈ z :: nodes, rot*u ∈ zeros ∨ rot*u = y
  ood : rot*z ∈ zeros

/-- Construct the polynomial normalized by Z_H(x) h(x) = 1. The coefficients
are in the base field even for an OOD orbit of length two. -/
theorem hiddenPad (m : Map B K) (σ : Map K K)
    (fixed : ∀ t, σ.apply t = t ↔ ∃ b, m.apply b = t)
    {x : B} {rot z y : K} {nodes : List K} (g : HiddenGeometry m σ x rot z y nodes) :
    ∃ h : Fin 162 → B, (m.apply x ^ 65536 - 1) * padEval m h (m.apply x) = 1 ∧
      ∀ u ∈ g.zeros, padEval m h u = 0 := by
  classical
  let X := m.apply x
  let sample := fun v => if v = X then (1:K)/(X^65536 - 1) else 0
  have fixX : σ.apply X = X := (fixed X).2 ⟨_,rfl⟩
  have compatible (v : K) (_ : v ∈ X :: g.zeros) :
      σ.apply (sample v) = sample (σ.apply v) := by
    by_cases e : v = X
    · rw [e, fixX]
      simp only [sample, if_pos rfl]
      have nz : X^65536-1 ≠ 0 := g.offTrace
      rw [mapDiv σ _ _ nz, mapSub, mapPow, fixX, σ.one]
    · have ne : σ.apply v ≠ X := fun eq => e (σ.injective (eq.trans fixX.symm))
      simp only [sample, if_neg e, if_neg ne, σ.zero]
  have back (v) (hv : v ∈ X :: g.zeros) : ∃ u ∈ X :: g.zeros, σ.apply u = v := by
    rcases List.mem_cons.mp hv with hv | hv
    · exact ⟨_, .head _, fixX.trans hv.symm⟩
    obtain ⟨u,hu,eq⟩ := g.closed v hv
    exact ⟨u, .tail _ hu, eq⟩
  obtain ⟨p, bound, eval⟩ := interpolateOverBase m σ (fun v => (fixed v).1) (X :: g.zeros)
    (List.nodup_cons.mpr ⟨g.hidden,g.unique⟩) back sample compatible
  have width := g.budget
  obtain ⟨h,hh⟩ := padExtend m p 162 (by rw [List.length_cons] at bound; omega)
  refine ⟨h,?_,?_⟩
  · change (X^65536-1) * padEval m h X = 1
    rw [hh, eval _ (.head _)]
    simp only [sample, if_pos rfl, Field.div_eq_mul_inv, Semiring.one_mul]
    exact Field.mul_inv_cancel g.offTrace
  · intro u hu
    have ne : u ≠ X := fun e => g.hidden (show X ∈ g.zeros from e ▸ hu)
    rw [hh, eval u (.tail _ hu)]
    exact if_neg ne

private theorem evalPadScale (m : Map B K) {n : Nat} (h : Fin n → B) (a : B) (x : K) :
    padEval m (fun i => h i * a) x = padEval m h x * m.apply a := by
  induction n with
  | zero => simp only [padEval, List.ofFn_zero, List.map_nil, evaluate, Semiring.zero_mul]
  | succ n ih =>
    have eq := ih (fun j => h j.succ)
    simp only [padEval] at eq
    simp only [padEval, List.ofFn_succ, List.map_cons, evaluate, m.mul, eq]
    grind only

def shiftPads (h : Fin 162 → B) (w : PrivateRow B) (r : Pads B) : Pads B :=
  fun j i => r j i + h i * w j

def baseTrace (cols : Columns B) (x : B) (r : Pads B) (j : Fin 301) : B :=
  evaluate (cols j) x + (x^65536 - 1) * evaluate (List.ofFn (r j)) x

theorem baseTraceEq (m : Map B K) (cols : Columns B) (x : B) (r : Pads B) (j : Fin 301) :
    m.apply (baseTrace cols x r j) = row m cols r (m.apply x) j := by
  simp only [baseTrace, row, traceView, padEval, m.add, m.mul, mapSub, mapPow, m.one, mapEval]

theorem shiftRow (m : Map B K) (cols : Columns B) (h : Fin 162 → B) (w : PrivateRow B)
    (r : Pads B) (u : K) :
    row m cols (shiftPads h w r) u =
      fun j => row m cols r u j + ((u^65536-1)*padEval m h u) * m.apply (w j) := by
  funext j
  have hs : shiftPads h w r j = (fun i => r j i + h i * w j) := rfl
  simp only [row, traceView, hs, evalPadAdd, evalPadScale]
  grind only

/-- The only constraints on the trace pads after separating high answers and f.
The fixed current rows include z. One extra row is supplied at rot*z. -/
def retained (m : Map B K) (cols : Columns B) (air : Air K) (nodes : List K)
    (rot z : K) (known : K → PrivateRow K) (total : K → K) (r : Pads B) : Prop :=
  row m cols r (rot*z) = known (rot*z) ∧
  ∀ u ∈ z :: nodes, row m cols r u = known u ∧
    air u (known u) (row m cols r (rot*u)) = (u^65536-1)*total u

/-- The private-next grading obligation concerns the one mixed AIR value whose
next point is y. The linear response may depend on the fixed current row.
No particular rank, nonzero coefficient or distribution of that row is needed. -/
def nextAffine (m : Map B K) (air : Air K) (nodes : List K) (rot z y : K)
    (known : K → PrivateRow K) (c : RowCheck m) : Prop :=
  ∀ u ∈ z :: nodes, rot*u = y → ∀ (v : PrivateRow K) (d : K) (w : PrivateRow B),
    air u (known u) (fun j => v j + d * m.apply (w j)) =
      air u (known u) v + d * c.read w

/-- Realize the abstract conditional fiber by explicit translations of the
original 301 by 162 trace pads. The input list enumerates exactly the pads
consistent with the current, OOD and quotient disclosures. -/
noncomputable def traceFiber (m : Map B K) (σ : Map K K)
    (fixed : ∀ t, σ.apply t = t ↔ ∃ b, m.apply b = t)
    {x : B} {rot z y : K} {nodes : List K} (g : HiddenGeometry m σ x rot z y nodes)
    (cols : Columns B) (air : Air K) (known : K → PrivateRow K) (total : K → K)
    (c : RowCheck m) (affine : nextAffine m air nodes rot z y known c)
    (coins : List (Pads B)) (unique : coins.Nodup)
    (support : ∀ r, r ∈ coins ↔ retained m cols air nodes rot z known total r) :
    Fiber m c (Pads B) := by
  let h := Classical.choose (hiddenPad m σ fixed g)
  have unit : (m.apply x ^ 65536 - 1) * padEval m h (m.apply x) = 1 :=
    (Classical.choose_spec (hiddenPad m σ fixed g)).1
  have zeros (u) (hu : u ∈ g.zeros) : padEval m h u = 0 :=
    (Classical.choose_spec (hiddenPad m σ fixed g)).2 u hu
  have unchanged (w r u) (hu : u ∈ g.zeros) :
      row m cols (shiftPads h w r) u = row m cols r u := by
    rw [shiftRow, zeros _ hu]
    simp only [Semiring.mul_zero, Semiring.zero_mul, Semiring.add_zero]
  refine ⟨coins, unique, baseTrace cols x, shiftPads h, ?_, ?_, ?_⟩
  · intro w hw r hr
    obtain ⟨oz,rows⟩ := (support r).mp hr
    apply (support _).mpr
    refine ⟨(unchanged _ _ _ g.ood).trans oz, ?_⟩
    intro u hu
    obtain ⟨curr,eq⟩ := rows u hu
    refine ⟨(unchanged _ _ _ (g.current _ hu)).trans curr, ?_⟩
    rcases g.next u hu with hzero | hy
    · rw [unchanged _ _ _ hzero,eq]
    · rw [shiftRow, affine u hu hy, hw, Semiring.mul_zero, Semiring.add_zero,eq]
  · intro w _ r _ j
    apply m.injective
    rw [baseTraceEq, m.add, baseTraceEq, shiftRow, unit]
    simp only [Semiring.one_mul]
  · intro w _ r _ t _ eq
    funext j i
    have e := congrFun (congrFun eq j) i
    simp only [shiftPads] at e
    grind only

open Fastpq.QuerySampler
attribute [local instance] Semiring.natCast

omit [Field K] in
private theorem supportList (xs : List K) :
    ∃ ys : List K, ys.Nodup ∧ ys.length ≤ xs.length ∧ ∀ x, x ∈ ys ↔ x ∈ xs := by
  classical
  induction xs with
  | nil => exact ⟨[], .nil, Nat.le_refl 0, fun _ => Iff.rfl⟩
  | cons a xs ih =>
    obtain ⟨ys, unique, size, mem⟩ := ih
    by_cases h : a ∈ ys
    · refine ⟨ys, unique, by simp; omega, fun x => ?_⟩
      simp only [List.mem_cons, ← mem]
      grind
    · exact ⟨a :: ys, List.nodup_cons.mpr ⟨h, unique⟩, Nat.succ_le_succ size,
        fun x => by simp only [List.mem_cons, mem]⟩

/-- In the exact q77 geometry, at least one of the 77 next coordinates can
be left out of the list of zeroes. If that coordinate was already current,
the resulting extra zero is automatic. No disjointness assumption is used. -/
theorem hiddenGeometryQ77 [IsCharP B modulus] (m : Map B K) (σ : Map K K)
    (frobenius : ∀ x, σ.apply x = x^modulus)
    (fixed : ∀ x, σ.apply x = x ↔ ∃ b, m.apply b = x)
    (period : ∀ x, σ.apply (σ.apply (σ.apply (σ.apply x))) = x)
    {tape indices : List Nat} (decoded : decode tape = some indices)
    (z : K) (ood : ¬ ∃ b, m.apply b = z) (i : Nat) :
    let nodes := indices.map fun j => m.apply (queryPoint j)
    let rot := m.apply ((Geometry.initialRoot : B)^128)
    let x := (queryPoint i : B)
    m.apply x ∉ nodes → ∃ y, Nonempty (HiddenGeometry m σ x rot z y nodes) := by
  classical
  intro nodes rot x hidden
  let X := m.apply x
  let shifted := nodes.map fun u => rot*u
  have count : nodes.length = 77 := (List.length_map _).trans (accepted_geometry decoded).1
  have countNext : shifted.length = 77 := (List.length_map _).trans count
  obtain ⟨y, hy, picked⟩ : ∃ y ∈ shifted, X ∈ shifted → y = X := by
    by_cases h : X ∈ shifted
    · exact ⟨X,h,fun _ => rfl⟩
    obtain ⟨u,hu⟩ := List.length_pos_iff_exists_mem.mp (by omega : 0 < shifted.length)
    exact ⟨u,hu,fun e => False.elim (h e)⟩
  let rest := shifted.filter fun u => decide (u ≠ y)
  have small : rest.length < shifted.length :=
    List.length_filter_lt_length_iff_exists.mpr ⟨y,hy,by simp⟩
  let a := frobeniusBlock σ period z
  let b := frobeniusBlock σ period (rot*z)
  let raw := (nodes ++ rest) ++ (a.points ++ b.points)
  obtain ⟨zeros, unique, bound, mem⟩ := supportList raw
  have width : zeros.length ≤ 161 := by
    simp only [raw, List.length_append] at bound
    have := a.bound
    have := b.bound
    omega
  have fixX : σ.apply X = X := (fixed X).2 ⟨_,rfl⟩
  have apart (u : K) (ne : X ≠ u) : X ∉ orbitList σ u := by
    intro hx
    have back (v : K) (eq : X = σ.apply v) : X = v := σ.injective (fixX.trans eq)
    rcases orbitConjugates _ _ _ hx with eq | eq | eq | eq
    · exact ne eq
    · exact ne (back _ eq)
    · exact ne (back _ (back _ eq))
    · exact ne (back _ (back _ (back _ eq)))
  have nz := (CompositionView.nonsingular m z ood).2 x
  have absent : X ∉ zeros := by
    intro h
    rcases List.mem_append.mp ((mem X).mp h) with base | ext
    · rcases List.mem_append.mp base with cur | rot
      · exact hidden cur
      obtain ⟨p,q⟩ := List.mem_filter.mp rot
      exact (_root_.of_decide_eq_true q) (picked p).symm
    · rcases List.mem_append.mp ext with h | h
      · exact apart z nz.1 h
      · exact apart (rot*z) nz.2 h
  have off := offTraceOnCoset m σ frobenius fixed [i] z ood X
    (List.mem_append_left _ (List.mem_map.mpr ⟨x, List.mem_append_left _ (.head _), rfl⟩))
  have nodeFix (u) (hu : u ∈ nodes) : σ.apply u = u := by
    obtain ⟨j,_,rfl⟩ := List.mem_map.mp hu
    exact (fixed _).2 ⟨_,rfl⟩
  have close (u : K) (hu : u ∈ zeros) : ∃ v ∈ zeros, σ.apply v = u := by
    rcases List.mem_append.mp ((mem _).mp hu) with base | ext
    · refine ⟨u,hu,?_⟩
      rcases List.mem_append.mp base with h | h
      · exact nodeFix u h
      obtain ⟨v,hv,rfl⟩ := List.mem_map.mp (List.mem_filter.mp h).1
      have fixRot : σ.apply rot = rot := (fixed _).2 ⟨_,rfl⟩
      rw [σ.mul,fixRot,nodeFix v hv]
    · rcases List.mem_append.mp ext with h | h
      · obtain ⟨v,hv,eq⟩ := a.previous _ h
        exact ⟨v,(mem v).mpr (List.mem_append_right _ (List.mem_append_left _ hv)),eq⟩
      · obtain ⟨v,hv,eq⟩ := b.previous _ h
        exact ⟨v,(mem v).mpr (List.mem_append_right _ (List.mem_append_right _ hv)),eq⟩
  have oz : rot*z ∈ zeros :=
    (mem _).mpr (List.mem_append_right _ (List.mem_append_right _ b.inside))
  refine ⟨y, ⟨⟨zeros,unique,width,absent,off,close,?_,?_,oz⟩⟩⟩
  · intro u hu
    apply (mem _).mpr
    rcases List.mem_cons.mp hu with rfl | h
    · exact List.mem_append_right _ (List.mem_append_left _ a.inside)
    · exact List.mem_append_left _ (List.mem_append_left _ h)
  · intro u hu
    rcases List.mem_cons.mp hu with rfl | h
    · exact .inl oz
    by_cases eq : rot*u = y
    · exact .inr eq
    have hit : rot*u ∈ rest := List.mem_filter.mpr
      ⟨List.mem_map.mpr ⟨u,h,rfl⟩,_root_.decide_eq_true eq⟩
    exact .inl ((mem _).mpr (List.mem_append_left _ (List.mem_append_right _ hit)))

set_option exponentiation.threshold 320 in
/-- Conditional event counts at any unopened q77 coset point. The same
retained rows and totals and independent composition polynomial are held
fixed throughout the sum over every batching scalar. The caller supplies
the structural next-row linearity of its AIR, and a complete enumeration
of the conditional fiber. Both predicates may be any subevents of successful
guesses. There is no requirement to reveal the auxiliary shifted rows. -/
theorem q77HiddenBounds [IsCharP B modulus] (m : Map B K) (σ : Map K K)
    (sizes : FieldSizes B K) (distinct : sizes.extension.Nodup)
    (frobenius : ∀ x, σ.apply x = x^modulus)
    (fixed : ∀ x, σ.apply x = x ↔ ∃ b, m.apply b = x)
    (period : ∀ x, σ.apply (σ.apply (σ.apply (σ.apply x))) = x)
    {tape indices : List Nat} (decoded : decode tape = some indices)
    (z : K) (ood : ¬ ∃ b, m.apply b = z) (i : Nat)
    (cols : Columns B) (air : Air K) (known : K → PrivateRow K) (total : K → K)
    (coins : List (Pads B)) (unique : coins.Nodup)
    (answers : OodAnswers K) (composition : CompositionPad K)
    (rowWin : Pads B → Bool) (rowGuessValue : PrivateRow K)
    (joinedWin : K → Pads B → Bool) (guess : K → (K × K) × K) :
    let nodes := indices.map fun j => m.apply (queryPoint j)
    let rot := m.apply ((Geometry.initialRoot : B)^128)
    let x := m.apply (queryPoint i)
    x ∉ nodes →
    (∀ y, ∃ c : RowCheck m, nextAffine m air nodes rot z y known c) →
    (∀ r, r ∈ coins ↔ retained m cols air nodes rot z known total r) →
    (∀ r ∈ coins, rowWin r → row m cols r x = rowGuessValue) →
    (∀ t r, r ∈ coins → joinedWin t r →
      (guess t).2 + CompositionView.batched z (rot*z) t x (row m cols r x)
        (guess t).1 answers = padEval identityMap composition x) →
    modulus^297 * coins.countP rowWin ≤ coins.length ∧
      (sizes.extension.map (fun t => coins.countP (joinedWin t))).sum ≤ 39 * coins.length := by
  intro nodes rot x hx linear support rowOK joinedOK
  obtain ⟨y,⟨g⟩⟩ := hiddenGeometryQ77 m σ frobenius fixed period decoded z ood i hx
  obtain ⟨c,aff⟩ := linear y
  let f := traceFiber m σ fixed g cols air known total c aff coins unique support
  have rowAt (r) : (fun j => m.apply (f.row r j)) = row m cols r x :=
    funext (baseTraceEq m cols (queryPoint i) r)
  constructor
  · apply rowGuess sizes f rowWin
    intro a ha b hb wa wb
    funext j
    apply m.injective
    exact congrFun ((rowAt a).trans ((rowOK a ha wa).trans
      ((rowOK b hb wb).symm.trans (rowAt b).symm))) j
  · obtain ⟨first,second⟩ := (CompositionView.nonsingular m z ood).2 (queryPoint i)
    apply joinedLeafBound sizes f σ fixed period distinct x z (rot*z) first second
      answers composition guess joinedWin
    intro t r hr win
    rw [rowAt]
    exact joinedOK t r hr win

end Fastpq.Security
