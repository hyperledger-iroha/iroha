import FastpqInvSteps

/-! Integer matrices for the verifier's divsteps. A matrix describes
the unshifted signed multipliers. After n steps, multiplying either input
row by this matrix gives 2^n times the corresponding result. -/
namespace Fastpq.Security.InvMatrix
open InvSteps
set_option maxHeartbeats 1400000

structure Row where
  a : Int
  b : Int
  deriving Repr, DecidableEq

structure Mat where
  x : Row
  y : Row
  deriving Repr, DecidableEq

def dot (r : Row) (a b : Int) := r.a*a + r.b*b
def times (r : Row) (m : Mat) : Row := ⟨dot r m.x.a m.y.a,dot r m.x.b m.y.b⟩
def compose (n m : Mat) : Mat := ⟨times n.x m,times n.y m⟩
def one : Mat := ⟨⟨1,0⟩,⟨0,1⟩⟩
def twice (r : Row) : Row := ⟨2*r.a,2*r.b⟩
def update (m : Mat) : Dir → Mat
  | .even => ⟨twice m.x,m.y⟩
  | .plus => ⟨twice m.x,⟨m.y.a+m.x.a,m.y.b+m.x.b⟩⟩
  | .swap => ⟨twice m.y,⟨m.y.a-m.x.a,m.y.b-m.x.b⟩⟩

def matrix (s : State) : Nat → Mat
  | 0 => one
  | n+1 => update (matrix s n) (pick (run s n))

theorem product (m t : Mat) (k : Dir) :
    update (compose t m) k = compose (update t k) m := by
  cases k <;> simp [update,compose,times,dot,twice,Int.add_mul,Int.sub_mul,
    Int.mul_add,Int.mul_assoc] <;> grind

theorem append (s : State) (n k : Nat) :
    matrix s (n+k) = compose (matrix (run s n) k) (matrix s n) := by
  induction k with
  | zero => simp [matrix,compose,times,one,dot]
  | succ k ih => rw [← Nat.add_assoc,matrix,ih,InvSteps.append,product,matrix]

/-- Both coordinate directions lie in the closed diamond. The two
negative tips are excluded, and the second coefficient after a step
is strictly below the positive tip. -/
def Size (r : Row) (m : Int) : Prop :=
  r.a.natAbs + r.b.natAbs ≤ m.toNat ∧ -m < r.a ∧ -m < r.b ∧ r.a ≤ m ∧ r.b ≤ m

def Fits (t : Mat) (m : Int) : Prop :=
  Size t.x m ∧ Size t.y m ∧ (t.x.b < m ∨ t.y.b < m) ∧ (1 < m → t.y.b < m)

theorem fit (s : State) (n : Nat) : Fits (matrix s n) (2^n) := by
  induction n with
  | zero => simp [matrix,Fits,Size,one]
  | succ n ih =>
    rw [matrix,Int.pow_succ]
    have pos : (0 : Int) < 2^n := Int.pow_pos (by decide)
    unfold Fits Size at ih ⊢
    cases pick (run s n) <;> simp only [update,twice] <;> omega

def Evaluates (a b : State) (t : Mat) (c : Int) : Prop :=
  dot t.x a.f a.g = c*b.f ∧ dot t.y a.f a.g = c*b.g

theorem next (a b : State) (t : Mat) (c : Int) (ok : Odd b) (h : Evaluates a b t c) :
    Evaluates a (step b) (update t (pick b)) (c*2) := by
  obtain ⟨x,y⟩ := h
  unfold step pick
  unfold Odd at ok
  unfold Evaluates
  unfold dot at x y
  split
  · have : 2*(b.g/2) = b.g := by omega
    simp only [move,update,dot,twice]
    constructor <;> grind
  · split
    · have : 2*((b.g-b.f)/2) = b.g-b.f := by omega
      simp only [move,update,dot,twice]
      constructor <;> grind
    · have : 2*((b.g+b.f)/2) = b.g+b.f := by omega
      simp only [move,update,dot,twice]
      constructor <;> grind

theorem result (s : State) (o : Odd s) (n : Nat) :
    Evaluates s (run s n) (matrix s n) (2^n) := by
  induction n with
  | zero => simp [run,matrix,Evaluates,one,dot]
  | succ n ih =>
    rw [matrix,run,Int.pow_succ]
    exact next s _ _ _ (odd s o n) ih

end Fastpq.Security.InvMatrix
