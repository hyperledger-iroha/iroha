import Fastpq.AirEvaluator
import Fastpq.CompositionPolynomial

/-! Soundness of the exclusive degree interpreter for a topologically ordered
hash AIR graph. Each register receives coefficients of a polynomial which
agrees everywhere with the field evaluator. The word limit is explicit so the
checked product covers either supported address width. -/

-- Rust: crates/fastpq_prover/src/backend/air_degree.rs::fn evaluate_node_degrees(
-- Rust: crates/fastpq_prover/src/backend/air_degree.rs::const fn constant(value:
-- Rust: crates/fastpq_prover/src/backend/air_degree.rs::fn sum(self, other:
-- Rust: crates/fastpq_prover/src/backend/air_degree.rs::fn product(self, other:
-- Rust: crates/fastpq_prover/src/backend/air_expression.rs::enum Node
-- Rust: crates/fastpq_prover/src/backend/compact_hash_quotient.rs::fn evaluate_masks_with_scratch<

namespace Fastpq.GraphDegree
open Lean.Grind Fastpq.AirEvaluator
open Fastpq.CompositionPolynomial (add scale eval_add eval_scale length_add)
open Sumeragi.Availability.Interpolation (evaluate)
attribute [local instance] Semiring.natCast
variable {F : Type u} [Field F]

/-- Exclusive bound for multiplication. Both natural-number arguments count
coefficients. The Rust implementation subtracts before its checked addition. -/
def productWidth (a b : Nat) : Nat :=
  if a = 0 ∨ b = 0 then 0 else (a-1)+b

def checkedProduct (maxWord a b : Nat) : Option Nat :=
  let w := productWidth a b
  if w ≤ maxWord then some w else none

theorem checkedProduct_ok {limit a b w : Nat} :
    checkedProduct limit a b = some w ↔ productWidth a b = w ∧ w ≤ limit := by
  by_cases h : productWidth a b ≤ limit
  · simp [checkedProduct, h]
    omega
  · simp [checkedProduct, h]
    omega

theorem productWidth_mono {a b c d : Nat} (ha : a ≤ c) (hb : b ≤ d) :
    productWidth a b ≤ productWidth c d := by
  unfold productWidth
  split <;> split <;> omega

/-- Ordinary convolution, keeping both empty-list annihilator cases exact. -/
def multiply : List F → List F → List F
  | [], _ => []
  | _ :: _, [] => []
  | a :: p, b :: q => add (scale a (b :: q)) (0 :: multiply p (b :: q))

theorem multiply_eval (p q : List F) (x : F) :
    evaluate (multiply p q) x = evaluate p x * evaluate q x := by
  induction p with
  | nil => simp [multiply, evaluate, Semiring.zero_mul]
  | cons a p ih =>
    cases q with
    | nil => simp [multiply, evaluate, Semiring.mul_zero]
    | cons b q =>
      rw [multiply, eval_add, eval_scale]
      change a * evaluate (b :: q) x + (0 + x * evaluate (multiply p (b :: q)) x) =
        (a + x * evaluate p x) * evaluate (b :: q) x
      rw [ih]
      grind

theorem multiply_length (p q : List F) :
    (multiply p q).length = productWidth p.length q.length := by
  induction p with
  | nil => simp [multiply, productWidth]
  | cons a p ih =>
    cases q with
    | nil => simp [multiply, productWidth]
    | cons b q =>
      rw [multiply, length_add]
      simp only [scale, List.length_map, List.length_cons, ih, productWidth]
      split <;> split <;> omega

/-- Build an explicit representative even if addition or subtraction cancels
leading coefficients. A literal zero has the empty representative. -/
private def polyStep (inputs : Fin 620 → List F) (prev : Fin n → List F) : Node n → List F
  | .constant w => if w = 0 then [] else [(w.toNat:F)]
  | .input i => inputs i
  | .add a b => add (prev a) (prev b)
  | .sub a b => add (prev a) (scale (-1) (prev b))
  | .mul a b => multiply (prev a) (prev b)

def coefficients (inputs : Fin 620 → List F) : {n : Nat} → Program n → Fin n → List F
  | _, .empty => Fin.elim0
  | _, .emit p node =>
    let prev := coefficients inputs p
    Fin.lastCases (polyStep inputs prev node) prev

private theorem coefficients_denote (inputs : Fin 620 → List F) (p : Program n) (i : Fin n) (x : F) :
    evaluate (coefficients inputs p i) x = Program.denote (fun j => evaluate (inputs j) x) p i := by
  induction p with
  | empty => exact i.elim0
  | emit p node ih =>
    let v := Program.denote (fun j => evaluate (inputs j) x) p
    induction i using Fin.lastCases with
    | cast j => simpa only [coefficients, Program.denote, Fin.lastCases_castSucc] using ih j
    | last =>
      simp only [coefficients, Program.denote, Fin.lastCases_last]
      cases node with
      | constant w =>
        change evaluate (if w = 0 then [] else [(w.toNat:F)]) x = (w.toNat:F)
        split
        · rename_i h; subst w; exact Semiring.natCast_zero.symm
        · simp [evaluate, Semiring.mul_zero, Semiring.add_zero]
      | input j => rfl
      | add a b =>
        change evaluate (add _ _) _ = v a + v b
        rw [eval_add, ih, ih]
      | sub a b =>
        change evaluate (add _ (scale (-1) _)) _ = v a - v b
        rw [eval_add, eval_scale, ih, ih]
        change v a + -1 * v b = v a - v b
        grind
      | mul a b =>
        change evaluate (multiply _ _) _ = v a * v b
        rw [multiply_eval, ih, ih]

def degreeStep (maxWord : Nat) (inputs : Fin 620 → Nat) (prev : Fin n → Nat) :
    Node n → Option Nat
  | .constant w => some (if w = 0 then 0 else 1)
  | .input i => some (inputs i)
  | .add a b | .sub a b => some (max (prev a) (prev b))
  | .mul a b => checkedProduct maxWord (prev a) (prev b)

/-- Bound vector returned by a successful Rust pass. Typed node references and
input indices express the two index checks in evaluate_node_degrees. -/
def evaluateDegrees (maxWord : Nat) (inputs : Fin 620 → Nat) :
    {n : Nat} → Program n → Option (Fin n → Nat)
  | _, .empty => some Fin.elim0
  | _, .emit p node => do
    let prev ← evaluateDegrees maxWord inputs p
    let w ← degreeStep maxWord inputs prev node
    pure (Fin.lastCases w prev)

private theorem step_length (limit : Nat) (inputs : Fin 620 → List F) (bounds : Fin 620 → Nat)
    (prev : Fin n → List F) (widths : Fin n → Nat) (node : Node n) {w : Nat}
    (hs : ∀ j, (inputs j).length ≤ bounds j) (hp : ∀ j, (prev j).length ≤ widths j)
    (ok : degreeStep limit bounds widths node = some w) : (polyStep inputs prev node).length ≤ w := by
  cases node with
  | constant k =>
    by_cases h : k = 0 <;> simp_all [degreeStep, polyStep]
  | input i =>
    simp only [degreeStep, Option.some.injEq] at ok
    exact ok ▸ hs i
  | add a b =>
    simp only [degreeStep, Option.some.injEq] at ok
    rw [polyStep, length_add, ← ok]
    have ha := hp a
    have hb := hp b
    omega
  | sub a b =>
    simp only [degreeStep, Option.some.injEq] at ok
    rw [polyStep, length_add, scale, List.length_map, ← ok]
    have ha := hp a
    have hb := hp b
    omega
  | mul a b =>
    rw [polyStep, multiply_length, ← (checkedProduct_ok.mp ok).1]
    exact productWidth_mono (hp a) (hp b)

theorem coefficients_length (limit : Nat) (inputs : Fin 620 → List F) (bounds : Fin 620 → Nat)
    (p : Program n) {widths : Fin n → Nat} (hs : ∀ j, (inputs j).length ≤ bounds j)
    (ok : evaluateDegrees limit bounds p = some widths) (i : Fin n) :
    (coefficients inputs p i).length ≤ widths i := by
  induction p with
  | empty => exact i.elim0
  | emit p node ih =>
    cases hp : evaluateDegrees limit bounds p with
    | none => simp [evaluateDegrees, hp] at ok
    | some prev =>
      cases hw : degreeStep limit bounds prev node with
      | none => simp [evaluateDegrees, hp, hw] at ok
      | some w =>
        simp [evaluateDegrees, hp, hw] at ok
        subst widths
        induction i using Fin.lastCases with
        | cast j => simpa only [coefficients, Fin.lastCases_castSucc] using ih hp j
        | last =>
          simp only [coefficients, Fin.lastCases_last]
          exact step_length limit inputs bounds _ prev node hs (ih hp) hw

/-- For each register, the checked exclusive width bounds the actual constructed
coefficient vector and its evaluations are those of the optimized interpreter. -/
theorem graph_sound (limit : Nat) (inputs : Fin 620 → List F) (bounds : Fin 620 → Nat)
    (p : Program n) {widths : Fin n → Nat} (hs : ∀ j, (inputs j).length ≤ bounds j)
    (ok : evaluateDegrees limit bounds p = some widths) (i : Fin n) :
    (coefficients inputs p i).length ≤ widths i ∧
    ∀ x, evaluate (coefficients inputs p i) x = Program.execute (fun j => evaluate (inputs j) x) p i :=
  ⟨coefficients_length limit inputs bounds p hs ok i, fun x =>
    (coefficients_denote inputs p i x).trans (graph_correct _ _ _).symm⟩

/-- A polynomial representative of a column or graph register, with leading
zeroes and cancellations allowed inside the declared coefficient width. -/
def Represented (width : Nat) (value : F → F) : Prop :=
  ∃ cs : List F, cs.length ≤ width ∧ ∀ x, evaluate cs x = value x

/-- In functional form, register bounds apply to any inputs with coefficient
representatives, even when those inputs were produced by a separate column owner. -/
theorem represented_graph (limit : Nat) (input : Fin 620 → F → F) (bounds : Fin 620 → Nat)
    (p : Program n) {widths : Fin n → Nat} (hs : ∀ j, Represented (bounds j) (input j))
    (ok : evaluateDegrees limit bounds p = some widths) (i : Fin n) :
    Represented (widths i) (fun x => Program.execute (fun j => input j x) p i) := by
  let cs j := Classical.choose (hs j)
  have bound j : (cs j).length ≤ bounds j := (Classical.choose_spec (hs j)).1
  obtain ⟨size, atPoint⟩ := graph_sound limit cs bounds p bound ok i
  refine ⟨_, size, fun x => (atPoint x).trans ?_⟩
  have h : (fun j => evaluate (cs j) x) = (fun j => input j x) :=
    funext (fun j => (Classical.choose_spec (hs j)).2 x)
  rw [h]

end Fastpq.GraphDegree
