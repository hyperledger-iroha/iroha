import Fastpq.Security.Hybrid
import Fastpq.Security.InteractiveFri
import Fastpq.Security.Sampling

/-! Exact finite probabilities for adaptive challenge trees (Appendix C.2).
The adversary chooses its next subtree after seeing the full response. -/

-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::fn decode(&self)
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::const CONSTRAINTS:
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::const TRACE_ROWS:

namespace Fastpq.Security
open Hybrid
namespace Game
variable {A : Type}

inductive Tree (A : Type) where
  | stop (accept : Bool)
  | read (xs : List A) (positive : 0 < xs.length) (next : A → Tree A)

/-- Each element has weight 1/length, including repeated answers. -/
def prob : Tree A → Rat
  | .stop b => if b then 1 else 0
  | .read xs _ next => total xs (fun x => prob (next x)) / (xs.length : Rat)

private theorem avg_le {a b : Rat} {m : Nat} (h : a ≤ (m : Rat)*b) (pos : 0 < m) :
    a / (m : Rat) ≤ b := by
  have p := Rat.natCast_pos.mpr pos
  apply Rat.le_of_mul_le_mul_left _ p
  rw [Rat.mul_comm _ (a / _), Rat.div_mul_cancel (by grind)]
  exact h

private theorem sum_upper (xs : List A) (f : A → Rat) (b : Rat)
    (le : ∀ x ∈ xs, f x ≤ b) : total xs f ≤ (xs.length : Rat) * b := by
  induction xs with
  | nil => simp [total]
  | cons x xs ih =>
    have ht := ih fun y hy => le y (.tail _ hy)
    have hx := le x (.head _)
    rw [total, List.length_cons, Rat.natCast_add]
    grind

theorem at_most_one (t : Tree A) : prob t ≤ 1 := by
  induction t with
  | stop b => cases b <;> simp [prob] <;> decide +kernel
  | read xs pos next ih =>
    rw [prob]
    exact avg_le (sum_upper _ _ 1 fun x _ => ih x) pos

theorem sum_marks (xs : List A) (bad : A → Bool) :
    total xs (fun x => if bad x then (1:Rat) else 0) = (xs.countP bad : Rat) := by
  induction xs with
  | nil => simp [total]
  | cons x xs ih =>
    rw [total, List.countP_cons, Rat.natCast_add, ih]
    cases bad x <;> simp <;> grind

/-- An exceptional answer consumes the entire remaining probability at
this node. No bound whatsoever is required for its continuation. -/
theorem first {xs : List A} {next : A → Tree A} {bad : A → Bool}
    (pos : 0 < xs.length) {e rest : Rat} (nonneg : 0 ≤ rest)
    (rare : (xs.countP bad : Rat) ≤ (xs.length : Rat) * e)
    (good : ∀ x ∈ xs, bad x = false → prob (next x) ≤ rest) :
    prob (.read xs pos next) ≤ e + rest := by
  rw [prob]
  apply avg_le _ pos
  have mono {u v : A → Rat} (l : List A) (le : ∀ x ∈ l, u x ≤ v x) : total l u ≤ total l v := by
    induction l with
    | nil => exact Rat.le_refl
    | cons x xs ih =>
      have a := le x (.head _)
      have b := ih fun y hy => le y (.tail _ hy)
      rw [total, total]; grind
  have h := mono xs (u := fun x => prob (next x))
    (v := fun x => (if bad x then (1:Rat) else 0) + rest) (by
      intro x hx
      cases k : bad x
      · have h := good x hx k
        simp [k]; grind
      · have := at_most_one (next x)
        simp [k]; grind)
  rw [total_add, sum_marks] at h
  have b := sum_upper xs (fun _ => rest) rest (fun _ _ => Rat.le_refl)
  grind

/-- The budget is local to each nonexceptional history. A refusal may
terminate immediately. Honest choices of the next word are never assumed. -/
inductive Safe : Tree A → List Rat → Prop where
  | reject (es) : Safe (.stop false) es
  | step {xs bad e es} {pos : 0 < xs.length} {next : A → Tree A}
      (rate : (xs.countP bad : Rat) ≤ (xs.length : Rat) * e)
      (continueOn : ∀ x ∈ xs, bad x = false → Safe (next x) es) :
      Safe (.read xs pos next) (e :: es)

theorem sound {t : Tree A} {es : List Rat} (safe : Safe t es)
    (positive : ∀ e ∈ es, 0 ≤ e) : prob t ≤ es.sum := by
  have aux (xs : List Rat) (pos : ∀ e ∈ xs, 0 ≤ e) : 0 ≤ xs.sum := by
    induction xs with
    | nil => simp
    | cons x xs ih =>
      rw [List.sum_cons]
      exact Rat.add_nonneg (pos x (.head _)) (ih fun y hy => pos y (.tail _ hy))
  induction safe with
  | reject es => simpa [prob] using aux es positive
  | @step xs bad e es pos next rate _ ih =>
    have pe : ∀ x ∈ es, 0 ≤ x := fun x hx => positive x (.tail _ hx)
    rw [List.sum_cons]
    exact first pos (aux es pe) rate fun x hx h => ih x hx h pe

def p : Nat := QuerySampler.modulus
def k : Nat := p^4
def fieldRate (n : Nat) : Rat := n / (k : Rat)
def costs : List Rat :=
  [0, fieldRate 12, 60*65536 / ((k-p : Nat) : Rat), fieldRate (606*2^43),
    fieldRate (15*2^43), fieldRate (15*2^43), fieldRate (7*2^43),
    fieldRate (7*2^43), fieldRate (3*2^43), 1/6^77]

set_option maxRecDepth 8192 in
set_option maxHeartbeats 2000000 in
theorem rates : (∀ e ∈ costs, 0 ≤ e) ∧ costs.sum < 1/2^198 := by
  constructor
  · intro e he
    simp only [costs, List.mem_cons, List.not_mem_nil, or_false] at he
    rcases he with rfl|rfl|rfl|rfl|rfl|rfl|rfl|rfl|rfl|rfl <;> decide +kernel
  · decide +kernel

theorem interactive {t : Tree A} (safe : Safe t costs) : prob t < 1/2^198 :=
  Std.lt_of_le_of_lt (sound safe rates.1) rates.2

/-- A raw query draw does not require a uniform-subset premise. It suffices
that every start that survives has one representative in the terminal path
multiset, counted with multiplicity. -/
theorem queries {K : Type} [Lean.Grind.Field K] {f : K → K} {paths : List K}
    (far : Far paths 2 f) (line : GraphDegree.Represented 2 f)
    (live : Nat → Bool) (covers : (List.range QuerySampler.domain).countP live ≤ paths.length)
    (next : List Nat → Tree (List Nat))
    (reject : ∀ raw ∈ Sampling.rawTapes 93, Sampling.accepts live raw = false → next raw = .stop false)
    (pos : 0 < (Sampling.rawTapes 93).length) :
    Safe (.read (Sampling.rawTapes 93) pos next) [1/6^77] := by
  have size := terminal_count far line
  have sparse : 6 * (List.range QuerySampler.domain).countP live ≤ QuerySampler.domain :=
    Nat.le_trans (Nat.mul_le_mul_left _ (Nat.le_trans covers size)) (by decide)
  have b := Rat.natCast_le_natCast.mpr (Sampling.raw_soundness live sparse)
  apply Safe.step (bad := Sampling.accepts live)
  · rw [Rat.natCast_mul] at b
    have u : ((6^77 : Nat) : Rat) = 6^77 := by decide +kernel
    rw [u] at b
    apply Rat.le_of_mul_le_mul_left _ (show (0:Rat) < 6^77 by decide)
    rw [Rat.mul_comm _ (_ * (1 / 6^77)), Rat.mul_assoc, Rat.div_mul_cancel (by decide +kernel), Rat.mul_one]
    exact b
  · intro raw mem h
    rw [reject raw mem h]
    exact .reject _

end Game
end Fastpq.Security
