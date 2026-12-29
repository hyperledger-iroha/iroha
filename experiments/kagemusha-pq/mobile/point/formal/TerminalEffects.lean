import TerminalLinear

/-!
Sparse computation of a transcript perturbation. One basis direction
requires only the public pair addressed by the current low bit. The
fold removes that bit. The two branches of an anchored column superpose.
-/
namespace Terminal
open Setup Lean.Grind
variable {E F : Type} [Field E] [Field F]

def localPair (a b u : E) (right : Bool) : E × E :=
  (if right then 0 else u*a, if right then u*(b-a) else -(u*(b-a)))

def factor (x : E) (right : Bool) := if right then x else 1-x

theorem difference (n : Nat) (f g : Table E (n+1)) :
    second n f g = dot n (fun i => f (true,i) - f (false,i))
      (fun i => g (true,i) - g (false,i)) := rfl

theorem packetUnit (n : Nat) (g : Table E (n+1)) (b : Bool) (i : Bits n) (u : E) :
    packet n (unitAt (n+1) (b,i) u) g = localPair (g (false,i)) (g (true,i)) u b := by
  let g₀ := fun j => g (false,j)
  let d := fun j => g (true,j) - g (false,j)
  cases b
  · change (dot n (unitAt n i u) g₀, dot n (fun j => 0-unitAt n i u j) d) = _
    have eq : (fun j => 0-unitAt n i u j) = unitAt n i (-u) := by
      funext j
      simp only [unitValue]
      grind
    rw [eq,dotUnit,dotUnit]
    exact Prod.ext rfl (by simp only [localPair,d,Bool.false_eq_true,if_false]; grind)
  · change (dot n (fun _ => 0) g₀, dot n (fun j => unitAt n i u j-0) d) = _
    have eq : (fun j => unitAt n i u j-0) = unitAt n i u := by
      funext j; grind
    rw [eq,zeroLeft,dotUnit]
    rfl

theorem foldUnit (n : Nat) (x : E) (b : Bool) (i : Bits n) (u : E) :
    fold n x (unitAt (n+1) (b,i) u) = unitAt n i (u * factor x b) := by
  funext j
  cases b <;> simp only [fold,unitAt,factor,Bool.false_eq_true,Bool.true_eq_false,
    if_false,if_true,unitValue] <;> grind

/-- The final output is the remaining low cell of the first table. -/
def effect : (n : Nat) → Bits (1+n) → E → Table E (1+n) → Vec E n → Tape E n
  | 0, (b,_), u, _, _ => if b then (0 : E) else u
  | n+1, (b,i), u, g, (x,r) =>
    (localPair (g (false,i)) (g (true,i)) u b,
      effect n i (u * factor x b) (fold (1+n) x g) r)

theorem sparse (n : Nat) (i : Bits (1+n)) (u : E) (g : Table E (1+n)) (r : Vec E n) :
    emit n (unitAt (1+n) i u) g r = effect n i u g r := by
  induction n generalizing u with
  | zero =>
    obtain ⟨b,t⟩ := i
    cases t
    cases b <;> rfl
  | succ n ih =>
    obtain ⟨b,i⟩ := i
    obtain ⟨x,r⟩ := r
    rw [emit,effect]
    erw [packetUnit (1+n) g b i u,foldUnit (1+n) x b i u]
    rw [ih]

variable (B : Coordinates F E)

def direction (n : Nat) (i : Slot (1+n)) (u : E) (g : Table E (1+n)) (r : Vec E n) :=
  let p := flatten B n (effect n i.1 u g r)
  match i.2 with
  | none => p
  | some a => addV (width n) p (flatten B n (effect n a (-u) g r))

theorem columnValue (n : Nat) (i : Slot (1+n)) (u : E)
    (g : Table E (1+n)) (r : Vec E n) :
    raw B n (column (1+n) i u) g r = direction B n i u g r := by
  obtain ⟨j,b⟩ := i
  cases b with
  | none => simp only [column,direction,raw,sparse]
  | some a =>
    simp only [column,direction]
    rw [rawSum]
    simp only [raw,sparse]

theorem columnStep (n k : Nat) (i : Slot (1+n)) (s : Vec (Slot (1+n)) k)
    (u : F) (z : Vec F k) (g : Table E (1+n)) (r : Vec E n) :
    matrix B n (k+1) (i,s) g r (u,z) =
      addV (width n) (direction B n i (B.up u) g r) (matrix B n k s g r z) := by
  unfold matrix
  change raw B n (fun j => column (1+n) i (B.up u) j + patch B.up (1+n) k s z j) g r = _
  rw [rawSum,columnValue]

#print axioms difference
#print axioms packetUnit
#print axioms foldUnit
#print axioms sparse
#print axioms columnValue
#print axioms columnStep
end Terminal
