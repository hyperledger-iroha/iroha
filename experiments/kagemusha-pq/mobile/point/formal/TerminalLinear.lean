import TerminalSplit

/-!
Product-sumcheck messages at a fixed path are additive in the first
table. The extension coordinates are additive over the base field.
No assumption on the vanishing or invertibility of any weight is
required for this map, which precedes the final denominator check.
-/
namespace Terminal
open Setup Lean.Grind
variable {F E : Type} [Field F] [Field E]

structure Coordinates (F E : Type) [Field F] [Field E] where
  up : F → E
  lo : E → F
  hi : E → F
  up_add : ∀ x y, up (x+y) = up x + up y
  lo_add : ∀ x y, lo (x+y) = lo x + lo y
  hi_add : ∀ x y, hi (x+y) = hi x + hi y
  joint : ∀ x y, lo x = lo y → hi x = hi y → x = y

/-- Count both base coordinates in each of the 2n+1 extension words. -/
def width : Nat → Nat
  | 0 => 2
  | n+1 => width n + 4

theorem dimensions (n : Nat) : width n = 2*(2*n+1) := by
  induction n with
  | zero => rfl
  | succ n ih => rw [width,ih]; omega

variable (B : Coordinates F E)

def flatten : (n : Nat) → Tape E n → Vec F (width n)
  | 0, u => (B.lo u,B.hi u,PUnit.unit)
  | n+1, ((c,q),m) => (B.lo c,B.hi c,B.lo q,B.hi q,flatten n m)

theorem inject (n : Nat) (u v : Tape E n) :
    flatten B n u = flatten B n v ↔ u = v := by
  constructor
  · induction n with
    | zero =>
      intro h
      change (B.lo u,B.hi u,PUnit.unit) = (B.lo v,B.hi v,PUnit.unit) at h
      obtain ⟨a,b,_⟩ := Prod.mk.inj h |>.imp_right (fun e => Prod.mk.inj e)
      exact B.joint u v a b
    | succ n ih =>
      obtain ⟨⟨a,b⟩,u⟩ := u
      obtain ⟨⟨x,y⟩,v⟩ := v
      intro h
      rw [flatten,flatten] at h
      obtain ⟨al,tail⟩ := Prod.mk.inj h
      obtain ⟨ah,tail⟩ := Prod.mk.inj tail
      obtain ⟨bl,tail⟩ := Prod.mk.inj tail
      obtain ⟨bh,tail⟩ := Prod.mk.inj tail
      rw [B.joint a x al ah,B.joint b y bl bh,ih _ _ tail]
  · rintro rfl; rfl

theorem firstSum (n : Nat) (f h g : Table E (n+1)) :
    first n (fun i => f i + h i) g = first n f g + first n h g := by
  unfold first
  rw [←total_add]
  congr 1
  funext i
  grind

theorem secondSum (n : Nat) (f h g : Table E (n+1)) :
    second n (fun i => f i + h i) g = second n f g + second n h g := by
  unfold second
  rw [←total_add]
  congr 1
  funext i
  grind

theorem foldSum (n : Nat) (t : E) (f h : Table E (n+1)) :
    fold n t (fun i => f i + h i) = fun i => fold n t f i + fold n t h i := by
  funext i
  unfold fold
  grind

def raw (n : Nat) (f g : Table E (1+n)) (r : Vec E n) := flatten B n (emit n f g r)

theorem rawSum (n : Nat) (f h g : Table E (1+n)) (r : Vec E n) :
    raw B n (fun i => f i+h i) g r = addV (width n) (raw B n f g r) (raw B n h g r) := by
  unfold raw
  induction n with
  | zero =>
    simp only [emit,flatten,B.lo_add,B.hi_add,width,addV]
  | succ n ih =>
    obtain ⟨x,r⟩ := r
    simp only [emit,packet,flatten,width,addV]
    erw [firstSum (1+n) f h g,secondSum (1+n) f h g,foldSum (1+n) x f h]
    rw [ih,B.lo_add,B.lo_add,B.hi_add,B.hi_add]

def matrix (n m : Nat) (s : Vec (Slot (1+n)) m) (g : Table E (1+n)) (r : Vec E n) :
    Vec F m → Vec F (width n) :=
  fun z => raw B n (patch B.up (1+n) m s z) g r

theorem additive (n m : Nat) (s : Vec (Slot (1+n)) m) (g : Table E (1+n)) (r : Vec E n) :
    Additive (matrix B n m s g r) := by
  intro u v
  have e := funext (additivePatch B.up B.up_add (1+n) m s u v)
  unfold matrix
  rw [e,rawSum]

theorem affine (n m : Nat) (s : Vec (Slot (1+n)) m)
    (f g : Table E (1+n)) (r : Vec E n) (z : Vec F m) :
    raw B n (encoded B.up (1+n) m s f z) g r =
      addV (width n) (matrix B n m s g r z) (raw B n f g r) := by
  unfold matrix encoded
  exact rawSum B n _ _ _ _

#print axioms dimensions
#print axioms inject
#print axioms firstSum
#print axioms secondSum
#print axioms foldSum
#print axioms rawSum
#print axioms additive
#print axioms affine
end Terminal
