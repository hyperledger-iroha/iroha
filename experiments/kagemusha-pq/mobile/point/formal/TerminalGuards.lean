import TerminalCount

/-!
A first draw from the extension outside the base field, then 19 draws
excluding zero and one. Any further pathwise rejection can only lower
the count relative to this product space. No renormalization after rank
rejection and no repeated attempts are included.
-/
namespace Terminal
open Setup Lean.Grind
open RoundCount (over)
open scoped Classical
variable {E : Type} [Field E]

theorem monotone {A : Type} (s : List A) (a b : A → Nat)
    (le : ∀ x, a x ≤ b x) : over a s ≤ over b s := by
  induction s with
  | nil => exact Nat.le_refl _
  | cons x s ih => rw [over,over]; exact Nat.add_le_add (le x) ih

omit [Field E] in
theorem restrict (d : List E) (n : Nat) (a b : Vec E n → E → Prop)
    (sub : ∀ r x, a r x → b r x) : count d n a ≤ count d n b := by
  induction n with
  | zero =>
    rw [count,count]
    induction d with
    | nil => exact Nat.le_refl _
    | cons x xs ih =>
      rw [List.countP_cons,List.countP_cons]
      apply Nat.add_le_add ih
      have h := sub PUnit.unit x
      simp only [decide_eq_true_eq]
      split <;> split <;> grind
  | succ n ih =>
    rw [count,count]
    exact monotone d _ _ (fun x => ih _ _ (fun r t => sub (x,r) t))

variable (firstDraw d : List E)

noncomputable def filtered (n : Nat) (f g : Table E (1+(n+1))) (y : E)
    (p : E × E) (more : E → Plan E n) (keep : Vec E (n+1) → E → Prop) :=
  over (fun x => count d n (fun r t => keep (x,r) t ∧
    agrees (n+1) f g y (.send p more) (x,r) t)) firstDraw

theorem mixed (nd1 : firstDraw.Nodup) (nd : d.Nodup) (n : Nat)
    (f g : Table E (1+(n+1))) (y : E) (p : E × E) (more : E → Plan E n)
    (keep : Vec E (n+1) → E → Prop) (bad : y ≠ dot (1+(n+1)) f g) :
    filtered firstDraw d n f g y p more keep ≤
      firstDraw.length*((2*n+1)*d.length^n) + 2*d.length^(n+1) := by
  let F := fun x => fold (1+n) x f
  let G := fun x => fold (1+n) x g
  let v := fun x => wins d n (F x) (G x) (quad y p x) (more x)
  let hit := fun x => decide (quad y p x = dot (1+n) (F x) (G x))
  have trim : filtered firstDraw d n f g y p more keep ≤ over v firstDraw := by
    apply monotone
    intro x
    apply restrict
    exact fun r t h => (recur _ _ _ _ _ _ _ _ _).mp h.2
  have col (x : E) : v x ≤ (2*n+1)*d.length^n +
      (if hit x then 1 else 0)*d.length^(n+1) := by
    by_cases ok : quad y p x = dot (1+n) (F x) (G x)
    · simp only [hit,ok,decide_true,if_true,Nat.one_mul]
      exact Nat.le_trans (size d n _) (Nat.le_add_left _ _)
    · simp only [hit,decide_eq_true_eq,ok,if_false,Nat.zero_mul,Nat.add_zero]
      exact sound d nd n _ _ _ _ ok
  have few : firstDraw.countP hit ≤ 2 := collision firstDraw nd1 (1+n) f g y p bad
  apply Nat.le_trans trim
  apply Nat.le_trans (branch firstDraw v hit _ _ col)
  exact Nat.add_le_add_left (Nat.mul_le_mul_right _ few) _

def base : Nat := 0xffffffff00000001
def order : Nat := base^2

theorem guarded (nd1 : firstDraw.Nodup) (nd : d.Nodup)
    (len1 : firstDraw.length = order-base) (len : d.length = order-2)
    (f g : Table E 20) (y : E) (p : E × E) (more : E → Plan E 18)
    (keep : Vec E 19 → E → Prop) (bad : y ≠ dot 20 f g) :
    filtered firstDraw d 18 f g y p more keep * order ≤
      40*((order-base)*(order-2)^19) := by
  apply Nat.le_trans (Nat.mul_le_mul_right _ (mixed firstDraw d nd1 nd 18 f g y p more keep bad))
  rw [len1,len]
  decide +kernel

#print axioms monotone
#print axioms restrict
#print axioms mixed
#print axioms guarded
end Terminal
