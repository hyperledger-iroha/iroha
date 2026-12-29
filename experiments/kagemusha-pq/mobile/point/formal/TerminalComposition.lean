import TerminalGuards

/-!
Arithmetic composition for one trace check followed by a terminal check
on fresh independent draws. The first 177/Q bound is a hypothesis on
the set of prefixes. It must hold for the same fixed input assignment.
-/
namespace Terminal.Composition
open Setup Lean.Grind
open RoundCount (over)

theorem scaled {A : Type} (a : List A) (f : A → Nat) (k : Nat) :
    over f a * k = over (fun x => f x * k) a := by
  induction a with
  | nil => simp [over]
  | cons x a ih => rw [over,Nat.add_mul,ih,over]

/-- One first-stage transcript can select an entire second-stage
    strategy before any second-stage coins are drawn. -/
structure Instance (E : Type) where
  table : Table E 20
  weights : Table E 20
  target : E
  packet : E × E
  rest : E → Plan E 18
  keep : Vec E 19 → E → Prop

def block := (order-base)*(order-2)^19

variable {E A : Type} [Field E] (firstDraw d : List E)

noncomputable def cost (x : Instance E) :=
  filtered firstDraw d 18 x.table x.weights x.target x.packet x.rest x.keep

/-- Charge every continuation at an outer error. Each remaining prefix
    must imply an incorrect initial terminal claim, before fresh coins. -/
theorem oneCheck (nd1 : firstDraw.Nodup) (nd : d.Nodup)
    (len1 : firstDraw.length = order-base) (len : d.length = order-2)
    (prefixes : List A) (outerError : A → Bool) (next : A → Instance E)
    (initial : prefixes.countP outerError * order ≤ 177 * prefixes.length)
    (wrong : ∀ a, outerError a = false →
      (next a).target ≠ dot 20 (next a).table (next a).weights) :
    over (fun a => if outerError a then block else cost firstDraw d (next a)) prefixes *
        order ≤ 217 * (prefixes.length * block) := by
  let charge := fun a => if outerError a then block else cost firstDraw d (next a)
  have per (a : A) : charge a * order ≤
      40*block + (if outerError a then 1 else 0)*(order*block) := by
    cases h : outerError a with
    | true =>
      simp only [charge,h,if_true,Nat.one_mul]
      rw [Nat.mul_comm block]
      exact Nat.le_add_left _ _
    | false =>
      simp only [charge,h,Bool.false_eq_true,if_false,Nat.zero_mul,Nat.add_zero]
      exact guarded firstDraw d nd1 nd len1 len _ _ _ _ _ _ (wrong a h)
  rw [scaled]
  apply Nat.le_trans (branch prefixes (fun a => charge a * order) outerError _ _ per)
  change prefixes.length * (40*block) + prefixes.countP outerError * (order*block) ≤
    (40+177)*(prefixes.length*block)
  rw [Nat.add_mul,Nat.mul_left_comm prefixes.length,←Nat.mul_assoc (prefixes.countP outerError),
    ←Nat.mul_assoc 177]
  exact Nat.add_le_add (Nat.le_refl _) (Nat.mul_le_mul_right _ initial)

#print axioms scaled
#print axioms oneCheck
end Terminal.Composition
