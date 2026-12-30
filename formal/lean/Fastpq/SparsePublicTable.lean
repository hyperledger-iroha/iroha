import Fastpq.PeriodicSelectors
import Fastpq.NumeratorDomain

/-! The 49 public SMT columns are evaluated jointly at a canonical point. Every retained
row contributes its complete precombined public value. A column has a polynomial of degree
at most 65,535 on the q77 trace domain, including at retained and omitted subgroup points.
The table contents come from the authenticated public statement. -/

-- Rust: crates/fastpq_prover/src/backend/compact_transfer_air.rs::fn prepare_polynomial_evaluator(
-- Rust: crates/fastpq_prover/src/backend/public_table.rs::fn new_at_rows(
-- Rust: crates/fastpq_prover/src/backend/public_table.rs::fn evaluate<F: PolynomialField>(
-- Rust: crates/fastpq_prover/src/backend/compact_smt_quotient.rs::const FIXED_COLUMN_COUNT:
-- Rust: crates/fastpq_prover/src/backend/compact_smt_quotient.rs::const FIXED_ROW_COUNT:
-- Rust: crates/fastpq_prover/src/backend/compact_smt_quotient.rs::fn new(statement: &PublicStatement)
-- Rust: crates/fastpq_prover/src/backend/compact_smt_quotient.rs::fn evaluate_fixed<F: PolynomialField>(
-- Rust: crates/fastpq_prover/src/backend/compact_smt_quotient.rs::fn numerator_degree_bounds(

namespace Fastpq.SparsePublicTable
open Lean.Grind Fastpq.Algebra.Terminal
open Sumeragi.Availability.Interpolation (evaluate)
attribute [local instance] Semiring.natCast
variable {F : Type} [Field F]

structure Row (F : Type) where
  point : F
  cell : Fin 49 → F

/-- First stored point equal to the full evaluation coordinate. -/
def lookup [DecidableEq F] (x : F) : List (Row F) → Option (Fin 49 → F)
  | [] => none
  | r :: rs => if x = r.point then some r.cell else lookup x rs

omit [Field F] in
private theorem absent [DecidableEq F] (x : F) (rs : List (Row F)) :
    lookup x rs = none ↔ x ∉ rs.map Row.point := by
  induction rs with
  | nil => simp [lookup]
  | cons r rs ih => by_cases eq : x = r.point <;> simp [lookup, eq, ih]

/-- Accumulation on unwinding is the reverse row loop. The list of denominator
inverses is shared by every column, as in the Rust workspace. -/
private def accumulate (common : F) (j : Fin 49) : List (Row F) → List F → F
  | r::rs, inv::ds => accumulate common j rs ds + (common * inv * r.point) * r.cell j
  | _, _ => 0

def table [DecidableEq F] (n : Nat) (rs : List (Row F)) (x : F) : Fin 49 → F :=
  match lookup x rs with
  | some cells => cells
  | none =>
    if x^n - 1 = 0 ∨ rs.isEmpty then fun _ => 0
    else
      let ds := rs.map (fun r => x - r.point)
      let inverses := (PeriodicSelectors.invert ds 1).1
      fun j => accumulate ((x^n - 1) * (n:F)⁻¹) j rs inverses

def weight [DecidableEq F] (n : Nat) (x h : F) : F :=
  if x = h then 1 else ((x^n-1)*(n:F)⁻¹)*(x-h)⁻¹*h

def reference [DecidableEq F] (n : Nat) (x : F) (j : Fin 49) : List (Row F) → F
  | [] => 0
  | r :: rs => reference n x j rs + weight n x r.point * r.cell j

private theorem no_pole [DecidableEq F] {x : F} {rs : List (Row F)}
    (miss : lookup x rs = none) : ∀ d ∈ rs.map (fun r => x-r.point), d ≠ 0 := by
  intro d member
  obtain ⟨r,hr,rfl⟩ := List.mem_map.mp member
  have different : x ≠ r.point := fun eq => (absent x rs).mp miss
    (List.mem_map.mpr ⟨r,hr,eq.symm⟩)
  grind only

theorem batch_denominators [DecidableEq F] {x : F} {rs : List (Row F)}
    (miss : lookup x rs = none) :
    (PeriodicSelectors.invert (rs.map (fun r => x-r.point)) 1).1 =
      rs.map (fun r => (x-r.point)⁻¹) := by
  rw [PeriodicSelectors.invert_correct _ 1 (Ne.symm Field.zero_ne_one) (no_pole miss)]
  simp

private theorem reverse_sum [DecidableEq F] (n : Nat) (x : F) (j) (rs : List (Row F))
    (miss : x ∉ rs.map Row.point) :
    accumulate ((x^n-1)*(n:F)⁻¹) j rs (rs.map (fun r => (x-r.point)⁻¹)) = reference n x j rs := by
  induction rs with
  | nil => rfl
  | cons r rs ih =>
    simp only [List.map_cons, List.mem_cons, _root_.not_or] at miss
    simp only [List.map_cons, accumulate, reference, ih miss.2, weight, if_neg miss.1]

private theorem zero_sum [DecidableEq F] (n : Nat) (x : F) (j) (rs : List (Row F))
    (cycle : x^n=1) (miss : x ∉ rs.map Row.point) : reference n x j rs = 0 := by
  induction rs with
  | nil => rfl
  | cons r rs ih =>
    simp only [List.map_cons, List.mem_cons, _root_.not_or] at miss
    simp [reference, weight, miss.1, cycle, ih miss.2, AddCommGroup.sub_self, Semiring.zero_mul,
      Semiring.add_zero]

private theorem at_stored [DecidableEq F] {n : Nat} (x : F) (j) (rs : List (Row F))
    (cycle : x^n=1) (unique : (rs.map Row.point).Nodup) {cells}
    (found : lookup x rs = some cells) : reference n x j rs = cells j := by
  induction rs with
  | nil => simp [lookup] at found
  | cons r rs ih =>
    obtain ⟨fresh, rest⟩ := List.nodup_cons.mp unique
    by_cases eq : x=r.point
    · subst x
      simp [lookup] at found
      subst cells
      simp [reference, weight, zero_sum _ _ _ _ cycle fresh, Semiring.one_mul, AddCommMonoid.zero_add]
    · simp [lookup, eq] at found
      simp [reference, weight, eq, cycle, ih rest found, AddCommGroup.sub_self,
        Semiring.zero_mul, Semiring.add_zero]

omit [Field F] in
private theorem lookup_member [DecidableEq F] {x : F} {rs : List (Row F)} {cells}
    (found : lookup x rs = some cells) : x ∈ rs.map Row.point := by
  apply Classical.byContradiction
  intro miss
  rw [(absent x rs).mpr miss] at found
  contradiction

theorem table_formula [DecidableEq F] (n : Nat) (rs : List (Row F)) (x : F) (j)
    (roots : ∀ h ∈ rs.map Row.point, h^n=1) (unique : (rs.map Row.point).Nodup) :
    table n rs x j = reference n x j rs := by
  unfold table
  cases found : lookup x rs with
  | some cells => exact (at_stored x j rs (roots _ (lookup_member found)) unique found).symm
  | none =>
    have miss := (absent x rs).mp found
    split
    next short =>
      rcases short with zero | empty
      · have cycle : x^n=1 := by grind only
        exact (zero_sum _ _ _ _ cycle miss).symm
      · cases rs <;> simp_all [reference]
    next =>
      dsimp only
      rw [batch_denominators found]
      exact reverse_sum n x j rs miss

/-- Normalized subgroup Lagrange polynomial in ascending coefficient order. -/
def basis (n : Nat) (h : F) : List F :=
  (List.range n).map fun k => (n:F)⁻¹ * (h⁻¹)^k

private theorem eval_basis [DecidableEq F] {n : Nat} (pos : 0<n) (order : (n:F) ≠ 0)
    {h : F} (root : h^n=1) (x : F) : evaluate (basis n h) x = weight n x h := by
  have hn : h ≠ 0 := by
    intro z
    cases n with
    | zero => contradiction
    | succ k => rw [Semiring.pow_succ, z, Semiring.mul_zero] at root; exact Field.zero_ne_one root
  have hi := Field.inv_mul_cancel hn
  have geom : evaluate (basis n h) x = (n:F)⁻¹ * total n (fun k => (h⁻¹*x)^k) := by
    rw [basis, Butterfly.evalSeries, ← sumScale, total_eq_sum]
    congr 1
    apply List.map_congr_left
    intro k _
    rw [CommSemiring.mul_pow]
    grind only
  rw [geom]
  by_cases eq : x=h
  · subst x
    simp [weight, hi, Semiring.one_pow, sumOnes, Field.inv_mul_cancel order]
  · have hz : x-h ≠ 0 := by grind only
    have cancel := Field.inv_mul_cancel hz
    have factor := geometricSeries n (h⁻¹*x)
    rw [CommSemiring.mul_pow, invPower, root, Field.inv_one, Semiring.one_mul] at factor
    have scaled : (x-h)*total n (fun k => (h⁻¹*x)^k) = (x^n-1)*h := by
      have e := congrArg (h*·) factor
      grind only
    simp only [weight, if_neg eq]
    grind only

def column (n : Nat) (j : Fin 49) : List (Row F) → List F
  | [] => []
  | r::rs => CompositionPolynomial.add (column n j rs) (CompositionPolynomial.scale (r.cell j) (basis n r.point))

theorem extent (n : Nat) (j : Fin 49) (rs : List (Row F)) : (column n j rs).length ≤ n := by
  induction rs with
  | nil => exact Nat.zero_le _
  | cons r rs ih => simp [column, CompositionPolynomial.length_add, CompositionPolynomial.scale, basis, ih]

private theorem column_reference [DecidableEq F] {n : Nat} (pos : 0<n) (order : (n:F) ≠ 0)
    (rs : List (Row F)) (x : F) (j) (roots : ∀ h ∈ rs.map Row.point, h^n=1) :
    evaluate (column n j rs) x = reference n x j rs := by
  induction rs with
  | nil => rfl
  | cons r rs ih =>
    rw [column, CompositionPolynomial.eval_add, CompositionPolynomial.eval_scale, eval_basis pos order
      (roots _ (by simp)), ih (fun h mem => roots _ (by simp [mem])), reference]
    rw [CommSemiring.mul_comm (r.cell j)]

theorem same_polynomial [DecidableEq F] {n : Nat} (pos : 0<n) (order : (n:F) ≠ 0)
    (rs : List (Row F)) (x : F) (j) (roots : ∀ h ∈ rs.map Row.point, h^n=1)
    (unique : (rs.map Row.point).Nodup) : table n rs x j = evaluate (column n j rs) x :=
  (table_formula _ _ _ _ roots unique).trans (column_reference pos order rs x j roots).symm

theorem retained_value [DecidableEq F] {rs : List (Row F)} (n : Nat) {r : Row F}
    (mem : r ∈ rs) (unique : (rs.map Row.point).Nodup) (j : Fin 49) :
    table n rs r.point j = r.cell j := by
  have stored : lookup r.point rs = some r.cell := by
    induction rs with
    | nil => contradiction
    | cons head tail ih =>
      obtain ⟨fresh, rest⟩ := List.nodup_cons.mp unique
      rcases List.mem_cons.mp mem with rfl | later
      · simp [lookup]
      · have different : r.point ≠ head.point := fun e => fresh (List.mem_map.mpr ⟨r,later,e⟩)
        simp [lookup, different, ih later rest]
  simp [table, stored]

theorem omitted_value [DecidableEq F] (n : Nat) (rs : List (Row F)) (x : F)
    (omitted : x ∉ rs.map Row.point) (onDomain : x^n=1) (j : Fin 49) : table n rs x j = 0 := by
  simp [table, (absent x rs).mpr omitted, onDomain, AddCommGroup.sub_self]

open OpeningPrivacy (Map)
variable {B K : Type} [Field B] [Field K]

def Row.map (m : Map B K) (r : Row B) : Row K := ⟨m.apply r.point, m.apply ∘ r.cell⟩

private theorem mapNat (m : Map B K) (n : Nat) : m.apply (n:B) = (n:K) := by
  induction n with
  | zero => simp only [Semiring.natCast_zero, m.zero]
  | succ n ih => simp only [Semiring.natCast_succ, m.add, ih, m.one]

private theorem mapInv (m : Map B K) (b : B) (nz : b ≠ 0) : m.apply b⁻¹ = (m.apply b)⁻¹ := by
  have ni : m.apply b ≠ 0 := fun e => nz (m.injective (e.trans m.zero.symm))
  have ib := m.mul b b⁻¹
  rw [Field.mul_inv_cancel nz, m.one] at ib
  have ik := Field.inv_mul_cancel ni
  grind only

private theorem mapAdd (m : Map B K) (p q : List B) :
    (CompositionPolynomial.add p q).map m.apply =
      CompositionPolynomial.add (p.map m.apply) (q.map m.apply) := by
  match p, q with
  | [], _ => rfl
  | _::_, [] => rfl
  | a::p,b::q => simp [CompositionPolynomial.add, m.add, mapAdd m p q]

private theorem mapBasis (m : Map B K) (n : Nat) (order : (n:B) ≠ 0) (h : B) (nz : h ≠ 0) :
    (basis n h).map m.apply = basis n (m.apply h) := by
  simp [basis, List.map_map, Function.comp_def, m.mul, mapInv m h nz, mapInv m _ order,
    OpeningPrivacy.mapPow, mapNat]

private theorem root_ne {n : Nat} (pos : 0<n) {h : F} (root : h^n=1) : h ≠ 0 := by
  intro eq
  cases n with
  | zero => contradiction
  | succ k => rw [Semiring.pow_succ, eq, Semiring.mul_zero] at root; exact Field.zero_ne_one root

theorem column_map (m : Map B K) {n : Nat} (pos : 0 < n) (order : (n:B) ≠ 0)
    (rs : List (Row B)) (j : Fin 49) (roots : ∀ h ∈ rs.map Row.point, h^n=1) :
    (column n j rs).map m.apply = column n j (rs.map (Row.map m)) := by
  induction rs with
  | nil => rfl
  | cons r rs ih =>
    have b := mapBasis m n order r.point (root_ne pos (roots _ (by simp)))
    rw [List.map_cons, column, column, mapAdd, ih (fun h mem => roots _ (by simp [mem]))]
    simp [Row.map, CompositionPolynomial.scale, ← b, List.map_map, Function.comp_def, m.mul]

/-- An arbitrary extension coordinate uses the base column's coefficient polynomial
after embedding. The statement covers genuine extension openings outside the base field. -/
theorem table_ext_polynomial [DecidableEq K] (m : Map B K) {n : Nat}
    (pos : 0<n) (order : (n:B) ≠ 0) (rs : List (Row B)) (x : K) (j : Fin 49)
    (roots : ∀ h ∈ rs.map Row.point, h^n=1) (unique : (rs.map Row.point).Nodup) :
    table n (rs.map (Row.map m)) x j = evaluate ((column n j rs).map m.apply) x := by
  have keys : (rs.map (Row.map m)).map Row.point = (rs.map Row.point).map m.apply := by
    simp [Row.map, List.map_map, Function.comp_def]
  have order' : (n:K) ≠ 0 := fun e => order (m.injective ((mapNat m n).trans (e.trans m.zero.symm)))
  have roots' : ∀ h ∈ (rs.map (Row.map m)).map Row.point, h^n=1 := by
    rw [keys]
    intro h hh
    obtain ⟨b,hb,rfl⟩ := List.mem_map.mp hh
    rw [← OpeningPrivacy.mapPow, roots _ hb, m.one]
  have unique' : ((rs.map Row.point).map m.apply).Nodup := List.Pairwise.map m.apply (fun _ _ ne eq => ne (m.injective eq)) unique
  rw [column_map m pos order rs j roots]
  exact same_polynomial pos order' _ _ _ roots' (keys ▸ unique')

theorem table_map [DecidableEq B] [DecidableEq K] (m : Map B K) {n : Nat}
    (pos : 0 < n) (order : (n : B) ≠ 0) (rs : List (Row B)) (x : B) (j : Fin 49)
    (roots : ∀ h ∈ rs.map Row.point, h^n = 1) (unique : (rs.map Row.point).Nodup) :
    table n (rs.map (Row.map m)) (m.apply x) j = m.apply (table n rs x j) := by
  rw [table_ext_polynomial m pos order rs _ j roots unique, same_polynomial pos order rs x j roots unique]
  generalize column n j rs = cs
  induction cs with
  | nil => simp [evaluate, m.zero]
  | cons a cs ih => simp only [List.map_cons, evaluate, ih, m.add, m.mul]

open Fastpq.QuerySampler (modulus)

/-- Eleven rows per pair of 512-row hashes. Both hashes contribute import phases
0 through 3 and export phase 407. Only the odd hash contributes padding phase 511. -/
def position (i : Nat) : Nat :=
  let k := i%11
  1024*(i/11) +
    (if k < 4 then k else if k = 4 then 407 else if k < 9 then 507+k else if k = 9 then 919 else 1023)

private theorem position_bounded (i : Nat) (bound : i < 704) : position i < 65536 := by
  unfold position
  dsimp only
  repeat' split
  all_goals omega

private theorem position_increases {i j : Nat} (lt : i < j) : position i < position j := by
  unfold position
  dsimp only
  repeat' split
  all_goals omega

def traceDomain (F : Type) [Field F] [IsCharP F modulus] : Domain F where
  n := 65536
  two_le := by decide
  generator := (Geometry.initialRoot : F)^128
  offset := 1
  offsetNonzero := Ne.symm Field.zero_ne_one
  inverseExists := fun zero => (by decide : 65536 ≠ 0)
    ((IsCharP.natCast_eq_zero_iff_of_lt modulus (by decide : 65536 < modulus)).mp zero)
  order := by rw [powers]; exact Geometry.initial_domain.1
  distinct := by
    intro i j hi hj eq
    simp only [powers] at eq
    have same := NumeratorDomain.initialRootDistinct (128*i) (128*j) (by omega) (by omega) eq
    omega

def profileRows [IsCharP F modulus] (data : Fin 704 → Fin 49 → F) : List (Row F) :=
  List.ofFn fun i => ⟨(traceDomain F).generator^(position i.val),data i⟩

theorem profile_geometry [IsCharP F modulus] (data : Fin 704 → Fin 49 → F) :
    (profileRows data).length = 704 ∧
    (∀ h ∈ (profileRows data).map Row.point, h^65536 = 1) ∧
    ((profileRows data).map Row.point).Nodup := by
  refine ⟨by simp only [profileRows, List.length_ofFn], ?_, ?_⟩
  · intro h mem
    obtain ⟨r,hr,rfl⟩ := List.mem_map.mp mem
    obtain ⟨i,rfl⟩ := List.mem_ofFn.mp hr
    change (((traceDomain F).generator ^ position i.val)^65536) = 1
    rw [swapPowers, show (traceDomain F).generator^65536=1 from (traceDomain F).order, Semiring.one_pow]
  · apply List.pairwise_iff_getElem.mpr
    intro i j hi hj lt eq
    simp only [profileRows, List.length_map, List.length_ofFn] at hi hj
    simp only [profileRows, List.getElem_map, List.getElem_ofFn] at eq
    exact (Nat.ne_of_lt (position_increases lt)) ((traceDomain F).distinct _ _
      (position_bounded i hi) (position_bounded j hj) eq)

/-- The mathematical base IFFT used by prepare_polynomial_evaluator. The prover initializes
every trace index to zero and scatters the authenticated column entries at their given
positions. The inverse transform uses the unshifted generator. Native transform execution
and its later coset FFT are represented by interpolation and polynomial evaluation. -/
def prepared [IsCharP F modulus] [DecidableEq F] (rs : List (Row F)) (x : F) (j : Fin 49) : F :=
  let d := traceDomain F
  let fill := fun (i : Nat) => ((lookup (d.generator^i) rs).map (· j)).getD 0
  evaluate (Butterfly.interpolant d fill) x

theorem prepared_eq_table [IsCharP F modulus] [DecidableEq F] (rs : List (Row F)) (x : F) (j : Fin 49)
    (roots : ∀ h ∈ rs.map Row.point, h^65536 = 1) (unique : (rs.map Row.point).Nodup) :
    prepared rs x j = table 65536 rs x j := by
  let d := traceDomain F
  let fill := fun (i : Nat) => ((lookup (d.generator^i) rs).map (· j)).getD 0
  have ok := same_polynomial (by decide : 0 < 65536) d.inverseExists rs x j roots unique
  rw [ok]
  change evaluate (Butterfly.interpolant d fill) x = evaluate (column 65536 j rs) x
  refine Sumeragi.Availability.Interpolation.uniqueCodeword (nodes := Butterfly.cosetNodes d)
    (p := Butterfly.interpolant d fill) (q := column 65536 j rs) (Butterfly.cosetDistinct d) ?_ ?_ ?_ x
  · simp only [Butterfly.interpolant, Butterfly.cosetNodes, List.length_map, List.length_range, Nat.le_refl]
  · simpa only [Butterfly.cosetNodes, List.length_map, List.length_range] using extent 65536 j rs
  · intro y hy
    obtain ⟨i, hi, rfl⟩ := List.mem_map.mp hy
    have lt := List.mem_range.mp hi
    rw [Butterfly.atNode _ _ _ lt, ← same_polynomial (by decide : 0 < 65536) d.inverseExists rs _ j roots unique]
    change fill i = table 65536 rs (1 * d.generator^i) j
    rw [Semiring.one_mul]
    have root : (d.generator^i)^65536 = 1 := by rw [swapPowers, show d.generator^65536 = 1 from d.order, Semiring.one_pow]
    cases found : lookup (d.generator^i) rs <;> simp [fill, table, found, root, AddCommGroup.sub_self]

end Fastpq.SparsePublicTable
