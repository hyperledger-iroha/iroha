import Std

/-!
A pair (a,b) represents a+bT modulo (T−u)(T−v). This algebra need not
be a field. Evaluation at the two roots gives separate field coordinates.
-/
namespace Twin
open Lean.Grind
variable {E : Type} [Field E]

abbrev Rem (E : Type) := E × E

def scalar (a : E) : Rem E := (a,0)
def X : Rem E := (0,1)
def add (p q : Rem E) : Rem E := (p.1+q.1,p.2+q.2)
def sub (p q : Rem E) : Rem E := (p.1-q.1,p.2-q.2)
def scale (a : E) (p : Rem E) : Rem E := (a*p.1,a*p.2)
def mul (u v : E) (p q : Rem E) : Rem E :=
  (p.1*q.1 - u*v*(p.2*q.2),p.1*q.2+p.2*q.1+(u+v)*(p.2*q.2))

def atRoot (t : E) (p : Rem E) := p.1 + t*p.2

def both (u v : E) (p : Rem E) := (atRoot u p,atRoot v p)

def interpolate (u v : E) (ab : E × E) : Rem E :=
  let slope := (ab.2-ab.1)/(v-u)
  (ab.1-u*slope,slope)

theorem at_scalar (t a : E) : atRoot t (scalar a) = a := by
  simp only [atRoot,scalar]; grind

theorem at_X (t : E) : atRoot t X = t := by
  simp only [atRoot,X]; grind

theorem at_add (t : E) (p q : Rem E) : atRoot t (add p q) = atRoot t p + atRoot t q := by
  simp only [atRoot,add]; grind

theorem at_sub (t : E) (p q : Rem E) : atRoot t (sub p q) = atRoot t p - atRoot t q := by
  simp only [atRoot,sub]; grind

theorem at_scale (t a : E) (p : Rem E) : atRoot t (scale a p) = a*atRoot t p := by
  simp only [atRoot,scale]; grind

theorem product_law (u v t : E) (p q : Rem E) :
    atRoot t p * atRoot t q =
      atRoot t (mul u v p q) + (t-u)*(t-v)*(p.2*q.2) := by
  simp only [atRoot,mul]
  grind

theorem at_mul (u v t : E) (ht : t=u ∨ t=v) (p q : Rem E) :
    atRoot t (mul u v p q) = atRoot t p * atRoot t q := by
  rw [product_law u v]
  rcases ht with rfl | rfl <;> grind

theorem both_interpolate (u v : E) (hd : u ≠ v) (ab : E × E) :
    both u v (interpolate u v ab) = ab := by
  have := Field.mul_inv_cancel (show v-u ≠ 0 by grind)
  simp only [both,interpolate,atRoot,Field.div_eq_mul_inv]
  apply Prod.ext <;> dsimp <;> grind

theorem interpolate_both (u v : E) (hd : u ≠ v) (p : Rem E) :
    interpolate u v (both u v p) = p := by
  have := Field.mul_inv_cancel (show v-u ≠ 0 by grind)
  simp only [both,interpolate,atRoot,Field.div_eq_mul_inv]
  apply Prod.ext <;> dsimp <;> grind

theorem equal_iff (u v : E) (hd : u ≠ v) (p q : Rem E) :
    p=q ↔ atRoot u p=atRoot u q ∧ atRoot v p=atRoot v q := by
  constructor
  · intro h; rw [h]; exact ⟨rfl,rfl⟩
  · rintro ⟨h1,h2⟩
    have h : both u v p = both u v q := Prod.ext h1 h2
    exact Eq.trans (interpolate_both u v hd p).symm
      (Eq.trans (congrArg (interpolate u v) h) (interpolate_both u v hd q))

theorem associative (u v : E) (p q r : Rem E) :
    mul u v (mul u v p q) r = mul u v p (mul u v q r) := by
  apply Prod.ext <;> simp only [mul] <;> grind

theorem commutative (u v : E) (p q : Rem E) : mul u v p q = mul u v q p := by
  apply Prod.ext <;> simp only [mul] <;> grind

theorem distributes (u v : E) (p q r : Rem E) :
    mul u v p (add q r) = add (mul u v p q) (mul u v p r) := by
  apply Prod.ext <;> simp only [mul,add] <;> grind

theorem identity (u v : E) (p : Rem E) : mul u v p (scalar 1) = p := by
  apply Prod.ext <;> simp only [mul,scalar] <;> grind

theorem quadratic (u v : E) : mul u v X X = (-u*v,u+v) := by
  apply Prod.ext <;> simp only [mul,X] <;> grind

def power (u v : E) : Nat → Rem E
  | 0 => scalar 1
  | k+1 => mul u v (power u v k) X

theorem at_power (u v t : E) (ht : t=u ∨ t=v) (k : Nat) :
    atRoot t (power u v k) = t^k := by
  induction k with
  | zero => rw [power,at_scalar,Semiring.pow_zero]
  | succ k ih => rw [power,at_mul u v t ht,ih,at_X,Semiring.pow_succ]

/-- One step of the descending loop. Coefficients are supplied constant first. -/
def step (u v a : E) (p : Rem E) : Rem E := (a-u*v*p.2,p.1+(u+v)*p.2)

theorem step_eq (u v a : E) (p : Rem E) :
    step u v a p = add (scalar a) (mul u v X p) := by
  apply Prod.ext <;> simp only [step,add,scalar,mul,X] <;> grind

def horner (u v : E) (xs : List E) := xs.foldr (step u v) (scalar 0)

def evaluate (z : E) (xs : List E) := xs.foldr (fun a r => a+z*r) 0

def quotientValue (u v z : E) : List E → E
  | [] => 0
  | _ :: xs => (horner u v xs).2 + z * quotientValue u v z xs

theorem horner_law (u v z : E) (xs : List E) :
    evaluate z xs = atRoot z (horner u v xs) + (z-u)*(z-v)*quotientValue u v z xs := by
  induction xs with
  | nil => simp only [evaluate,horner,List.foldr_nil,at_scalar,quotientValue]; grind
  | cons a xs ih =>
    change a + z * evaluate z xs = atRoot z (step u v a (horner u v xs)) + _
    rw [ih,quotientValue]
    simp only [atRoot,step]
    grind

theorem at_horner (u v t : E) (ht : t=u ∨ t=v) (xs : List E) :
    atRoot t (horner u v xs) = evaluate t xs := by
  rw [horner_law u v]
  rcases ht with rfl | rfl <;> grind

theorem array_iff (u v : E) (hd : u ≠ v) (xs : Array E) (target : Rem E) :
    horner u v xs.toList = target ↔
      evaluate u xs.toList = atRoot u target ∧ evaluate v xs.toList = atRoot v target := by
  rw [equal_iff u v hd,at_horner u v u (.inl rfl),at_horner u v v (.inr rfl)]

end Twin
