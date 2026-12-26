import Fastpq.Security.Quantum
import Fastpq.Security.HybridExample

/-! Appendix C.3. Undoing compression at the verifier's recorded cells.
Orthogonal classical records are summed in squared norm. A repeated lookup
contributes one cell. Record selection and the implication from an accepting
false verification to a flagged partial database are explicit interfaces. -/

-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn authenticate(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn prepare_parent(

namespace Fastpq.Security.Quantum
open Std Lean.Grind Hybrid
attribute [local instance] Semiring.natCast
variable {R A : Type} [CommRing R] [LE R] [LT R] [LawfulOrderLT R]
  [IsLinearOrder R] [OrderedRing R]

/-- Seven multiproofs with shared parents, the terminal pair, nine links,
one answer digest and ten tapes. FrontierCount.accepted proves the ceiling. -/
def calls : Nat := 1436 + 1436 + 1128 + 820 + 589 + 358 + 204 + 2 + 9 + 1 + 10
theorem calls_eq : calls = 5993 := by decide

/-- The arguments are the reciprocal alphabet sizes of the distinct
verifier cells. This product is the selected entry of the tensor row. -/
def overlap : List R → R
  | [] => 1
  | s :: ss => (1-s) * overlap ss

theorem loss (ss : List R) {p : R} (valid : ∀ s ∈ ss, 0 ≤ s ∧ s ≤ p) :
    1 - (overlap ss)^2 ≤ 2*(ss.length:R)*p := by
  induction ss with
  | nil => simp [overlap]; grind
  | cons s ss ih =>
    have ⟨_, le⟩ := valid s (.head _)
    specialize ih fun x hx => valid x (.tail _ hx)
    have ub (xs : List R) (h : ∀ s ∈ xs, 0 ≤ s ∧ s ≤ 1) : overlap xs ^ 2 ≤ 1 := by
      induction xs with
      | nil => simp [overlap]; grind
      | cons y ys j =>
        obtain ⟨l,r⟩ := h y (.head _)
        specialize j fun z hz => h z (.tail _ hz)
        have u := OrderedRing.mul_nonneg l (show 0 ≤ 2-y by grind)
        have q := OrderedRing.mul_nonneg u (OrderedRing.sq_nonneg (a := overlap ys))
        rw [overlap]; grind
    by_cases hp : p ≤ 1
    · have bound := ub ss (fun x hx =>
        let g := valid x (.tail _ hx)
        ⟨g.1,le_trans g.2 hp⟩)
      have u := OrderedRing.mul_nonneg (show 0 ≤ s from (valid s (.head _)).1)
        (show 0 ≤ 2-s by grind)
      have q := OrderedRing.mul_nonneg u (show 0 ≤ 1 - overlap ss ^ 2 by grind)
      have := OrderedRing.sq_nonneg (a := s)
      rw [overlap, List.length_cons, Semiring.natCast_succ]
      grind
    · have := OrderedRing.sq_nonneg (a := overlap (s::ss))
      have := OrderedRing.mul_nonneg (show 0 ≤ (ss.length:R) from OrderedRing.natCast_nonneg)
        (show 0 ≤ p by grind)
      rw [List.length_cons, Semiring.natCast_succ]
      grind

/-- One record after also fixing all unselected cells, other workspace
coordinates and the real/imaginary component. Its row is a unit vector
whose selected component is the product of the diagonal entries. -/
structure Record (R A : Type) where
  xs : List A
  input : A → R
  row : A → R
  hit : A → Bool
  index : A
  sizes : List R

structure Valid (p : R) (r : Record R A) : Prop where
  size : r.sizes.length ≤ calls
  width : ∀ s ∈ r.sizes, 0 ≤ s ∧ s ≤ p
  unit : mass r.xs r.row = 1
  index : r.index ∈ r.xs
  selected : r.hit r.index = true
  diagonal : r.row r.index = overlap r.sizes

theorem component (xs : List A) (v : A → R) (i : A) (hi : i ∈ xs) :
    (v i)^2 ≤ mass xs v := by
  induction xs with
  | nil => contradiction
  | cons j js ih =>
    change _ ≤ (v j)^2 + mass js v
    rcases List.mem_cons.mp hi with rfl|h
    · have := positive js v; grind
    · have := OrderedRing.sq_nonneg (a := v j)
      specialize ih h; grind

theorem omitted {p : R} (hp : 0 ≤ p) {r : Record R A} (ok : Valid p r) :
    mass r.xs (part r.hit false r.row) ≤ 2*(calls:R)*p := by
  have h := component r.xs (part r.hit true r.row) _ ok.index
  simp only [part,restrictTo,ok.selected,beq_self_eq_true,if_true,ok.diagonal] at h
  have q := partition r.xs r.hit r.row
  rw [ok.unit] at q
  have b := loss r.sizes ok.width
  have l : (r.sizes.length:R) ≤ (calls:R) := by
    obtain ⟨n,h⟩ := Nat.exists_eq_add_of_le ok.size
    rw [h, Semiring.natCast_add]
    have : 0 ≤ (n:R) := OrderedRing.natCast_nonneg
    grind
  have := OrderedRing.mul_le_mul_of_nonneg_right l hp
  grind

def Record.keep (r : Record R A) := dot r.xs r.row (part r.hit true r.input)
def Record.extra (r : Record R A) := dot r.xs (part r.hit false r.row) r.input
def Record.accept (r : Record R A) := (dot r.xs r.row r.input)^2
def Record.flagged (r : Record R A) := mass r.xs (part r.hit true r.input)

omit [LE R] [LT R] [LawfulOrderLT R] [IsLinearOrder R] [OrderedRing R] in
theorem splitRecord (r : Record R A) : r.accept = (r.keep + r.extra)^2 := by
  simp only [Record.accept, Record.keep, Record.extra, dot, ← total_add]
  congr 2; funext i
  cases h : r.hit i <;> simp [part,restrictTo,h] <;> grind

theorem expand (rs : List (Record R A)) {a b p : R} (hp : 0 ≤ p)
    (ha : 0 ≤ a) (hb : 0 ≤ b) (bound : 2*(calls:R)*p ≤ b^2)
    (ok : ∀ r ∈ rs, Valid p r)
    (input : total rs (fun r => mass r.xs r.input) ≤ 1)
    (marked : total rs Record.flagged ≤ a^2) :
    total rs Record.accept ≤ (a+b)^2 := by
  have left : total rs (fun r => r.keep^2) ≤ a^2 := by
    apply le_trans _ marked
    apply on_support
    intro r hr
    have c := cauchy r.xs r.row (part r.hit true r.input)
    rw [(ok r hr).unit, Semiring.one_mul] at c
    exact c
  have right : total rs (fun r => r.extra^2) ≤ b^2 := by
    have h : total rs (fun r => r.extra^2) ≤
        total rs (fun r => b^2 * mass r.xs r.input) := by
      apply on_support
      intro r hr
      exact le_trans (cauchy r.xs (part r.hit false r.row) r.input)
        (OrderedRing.mul_le_mul_of_nonneg_right (le_trans (omitted hp (ok r hr)) bound)
          (positive _ _))
    rw [total_mul] at h
    have := OrderedRing.mul_le_mul_of_nonneg_left input (OrderedRing.sq_nonneg (a := b))
    grind
  have one (w : Unit → R) : mass [()] w = (w ())^2 := by
    simp only [mass, total, Semiring.add_zero]
  rw [show (Record.accept : Record R A → R) = fun r => (r.keep + r.extra)^2 from funext splitRecord]
  have h := combine rs (fun _ => [()]) (fun r _ => r.keep) (fun r _ => r.extra)
    ha hb (by simpa only [one] using left) (by simpa only [one] using right)
  simpa only [one] using h

theorem soundness {δ q b c p : R} {t : Nat} (rs : List (Record R A))
    (hb : 0 ≤ b) (hc : 0 ≤ c) (hp : 0 ≤ p)
    (perReflection : 2*δ ≤ b^2) (expansion : 2*(calls:R)*p ≤ c^2)
    (run : History R (Option Nat) δ (2*t) q)
    (ok : ∀ r ∈ rs, Valid p r)
    (input : total rs (fun r => mass r.xs r.input) ≤ 1)
    (marked : total rs Record.flagged ≤ q) :
    total rs Record.accept ≤ (((2*t:Nat):R)*b + c)^2 :=
  expand rs hp (OrderedRing.mul_nonneg OrderedRing.natCast_nonneg hb) hc expansion ok input
    (le_trans marked (progress run hb perReflection))

end Fastpq.Security.Quantum
