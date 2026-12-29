import RoundCount

/-!
A product query on a table of dimension 1+n. Each ordinary round sends
two extension-field coefficients. The last round sends one endpoint of
the folded first table. Its other endpoint follows from the dot product
and the folded public table when the second public weight is nonzero.
-/
namespace Terminal
open Setup Lean.Grind
variable {E : Type} [Field E]

/-- k ordinary rounds and a final scalar. -/
def Tape (E : Type) : Nat → Type
  | 0 => E
  | n+1 => (E × E) × Tape E n

abbrev low : Bits 1 := (false,PUnit.unit)
abbrev high : Bits 1 := (true,PUnit.unit)

def quad (y : E) (p : E × E) (t : E) :=
  (1-t)*p.1 + t*(y-p.1) + t*(t-1)*p.2

theorem polynomial (y : E) (p : E × E) (t : E) :
    quad y p t = update y p.1 p.2 t ∧ quad y p t = PadRounds.foldAt y p t := by
  unfold quad update PadRounds.foldAt
  grind

theorem ends (y : E) (p : E × E) : quad y p 0 + quad y p 1 = y := by
  unfold quad
  grind

def packet (k : Nat) (f g : Table E (k+1)) : E × E :=
  (first k f g,second k f g)

theorem next (k : Nat) (f g : Table E (k+1)) (t : E) :
    quad (dot (k+1) f g) (packet k f g) t = dot k (fold k t f) (fold k t g) := by
  rw [(polynomial _ _ _).1]
  exact honest k f g t

def recover (g : Table E 1) (y u : E) := (y - g low*u) / g high

theorem lastDot (f g : Table E 1) : dot 1 f g = g low*f low + g high*f high := by
  simp only [dot,total,low,high]
  grind

theorem unique (g : Table E 1) (y u v : E) (ok : g high ≠ 0) :
    recover g y u = v ↔ g low*u + g high*v = y := by
  unfold recover
  have inv := Field.mul_inv_cancel ok
  grind

def line (u v t : E) := (1-t)*u+t*v

theorem leaf (f : Table E 1) (t : E) :
    mle 1 f (t,PUnit.unit) = line (f low) (f high) t := by
  simp only [mle,dot,chi,total,low,high,line,Bool.false_eq_true,if_false,if_true]
  grind

def admissible : (n : Nat) → Table E (1+n) → Vec E n → Prop
  | 0, g, _ => g high ≠ 0
  | n+1, g, (x,r) => admissible n (fold (1+n) x g) r

/-- The last draw is made after the entire tape is fixed. -/
def emit : (n : Nat) → Table E (1+n) → Table E (1+n) → Vec E n → Tape E n
  | 0, f, _, _ => f low
  | n+1, f, g, (x,r) =>
    (packet (1+n) f g,emit n (fold (1+n) x f) (fold (1+n) x g) r)

def reader : (n : Nat) → Table E (1+n) → E → Tape E n → Vec E n → E → E
  | 0, g, y, u, _, t => line u (recover g y u) t
  | n+1, g, y, (p,m), (x,r), t =>
    reader n (fold (1+n) x g) (quad y p x) m r t

theorem complete (n : Nat) (f g : Table E (1+n)) (r : Vec E n) (t : E)
    (ok : admissible n g r) :
    reader n g (dot (1+n) f g) (emit n f g r) r t =
      mle (1+n) f (plus 1 n r (t,PUnit.unit)) := by
  induction n with
  | zero =>
    have h := (unique g (dot 1 f g) (f low) (f high) ok).mpr (lastDot f g).symm
    rw [emit,reader,h,plus,leaf]
  | succ n ih =>
    obtain ⟨x,r⟩ := r
    rw [admissible] at ok
    rw [emit,reader]
    have h : quad (dot (1+(n+1)) f g) (packet (1+n) f g) x =
        dot (1+n) (fold (1+n) x f) (fold (1+n) x g) := next (1+n) f g x
    rw [h,ih _ _ _ ok,fold_mle,plus]
    rfl

theorem terminal20 (f g : Table E 20) (r : Vec E 19) (t : E)
    (ok : admissible 19 g r) :
    reader 19 g (dot 20 f g) (emit 19 f g r) r t =
      mle 20 f (plus 1 19 r (t,PUnit.unit)) :=
  complete 19 f g r t ok

theorem geometry :
    983704+92 ≤ 2^20 ∧ 2^20-983704-92 = 64780 ∧
    2*19+1 = 39 ∧ 2*39 = 78 ∧ 92-78 = 14 ∧ 39*16 = 624 := by decide

#print axioms polynomial
#print axioms ends
#print axioms next
#print axioms lastDot
#print axioms unique
#print axioms leaf
#print axioms complete
#print axioms terminal20
#print axioms geometry
end Terminal
