import Tensor
/-!
The two-parent fixed setup check. Bit order is degree, column, then role.
The width parameter is 47 for the monetary panel. Use all 64 column
positions for the inherited weight even when the panel is zero padded.
-/
namespace Setup
open Lean.Grind
variable {K : Type u} [Field K]
variable {m n : Nat}

abbrev Panel (K : Type u) (m n : Nat) := Bool → Bits m → Table K n

/-- Each predecessor has its own role, polynomial point, column weights,
    carry coin and inherited endpoint. -/
structure Parent (K : Type u) (m n : Nat) where
  active : Bool
  z : K
  coins : Table K m
  carry : K
  old : Vec K (1+m+n)

def bit (b : Bool) : K := if b then 1 else 0

def gate (b : Bool) : Table K 1 :=
  fun r => if r.1 = b then 1 else 0

theorem role_dot (f : Table K 1) (b : Bool) (x : K) :
    dot 1 f (fun r => x * gate b r) = x * f (b,PUnit.unit) := by
  cases b <;> simp only [dot,total,gate] <;> grind

theorem role_mle (b : Bool) (x : K) :
    mle 1 (gate b) (x,PUnit.unit) = eqBit (bit b) x := by
  cases b <;> simp only [mle,dot,total,chi,gate,bit,eqBit] <;> grind

def array (a : Panel K m n) : Table K (1+m+n) :=
  block (1+m) n (fun d => block 1 m (fun j r => a r.1 j d))

def pad (width : Nat) (a : Panel K m n) : Panel K m n :=
  fun b j d => if number m j < width then a b j d else 0

def coin (width : Nat) (p : Parent K m n) : Table K m :=
  fun j => if number m j < width then p.coins j else 0

def raw (width : Nat) (p : Parent K m n) : Table K (1+m+n) :=
  block (1+m) n (fun d => block 1 m
    (fun j r => ((p.z ^ number n d) * coin width p j) * gate p.active r))

def carry (p : Parent K m n) := bit p.active * p.carry

def weight (width : Nat) (p : Parent K m n) : Table K (1+m+n) :=
  fun x => raw width p x + carry p * chi (1+m+n) p.old x

/-- Polynomial evaluations at z, one per column. -/
def evaluations (a : Panel K m n) (p : Parent K m n) : Table K m :=
  fun j => total n (fun d => p.z ^ number n d * a p.active j d)

/-- The same linear form can be applied to claimed values or to actual ones. -/
def rhs (width : Nat) (p : Parent K m n) (ys : Table K m) (v : K) :=
  total m (fun j => coin width p j * ys j) + carry p * v

def trueRhs (width : Nat) (a : Panel K m n) (p : Parent K m n) :=
  rhs width p (evaluations a p) (mle (1+m+n) (array a) p.old)

theorem raw_dot (width : Nat) (a : Panel K m n) (p : Parent K m n) :
    dot (1+m+n) (array a) (raw width p) =
      total m (fun j => coin width p j * evaluations a p j) := by
  unfold array raw evaluations
  rw [block_dot]
  simp only [block_dot, role_dot]
  rw [total_swap]
  congr 1
  funext j
  rw [← total_scale]
  congr 1
  funext d
  grind

theorem weighted (width : Nat) (a : Panel K m n) (p : Parent K m n) :
    dot (1+m+n) (array a) (weight width p) = trueRhs width a p := by
  unfold weight trueRhs rhs mle
  rw [dot_add, raw_dot, dot_scale]

def pair (width : Nat) (p q : Parent K m n) : Table K (1+m+n) :=
  fun x => weight width p x + weight width q x

theorem aggregate (width : Nat) (a : Panel K m n) (p q : Parent K m n) :
    dot (1+m+n) (array a) (pair width p q) = trueRhs width a p + trueRhs width a q := by
  unfold pair
  rw [dot_add, weighted, weighted]

def point (d : Vec K n) (j : Vec K m) (t : K) : Vec K (1+m+n) :=
  plus (1+m) n d (plus 1 m j (t,PUnit.unit))

def atParent (width : Nat) (p : Parent K m n) (d : Vec K n) (j : Vec K m) (t : K) :=
  mle m (coin width p) j * geometric n p.z d * eqBit (bit p.active) t +
    carry p * eqPoint (1+m+n) p.old (point d j t)

theorem raw_mle (width : Nat) (p : Parent K m n) (d : Vec K n) (j : Vec K m) (t : K) :
    mle (1+m+n) (raw width p) (point d j t) =
      mle m (coin width p) j * geometric n p.z d * eqBit (bit p.active) t := by
  unfold raw point
  rw [mle_block]
  simp only [mle_block, mle_scale, role_mle]
  have inner : ∀ h : Bits n,
      mle m (fun k => (p.z ^ number n h * coin width p k) * eqBit (bit p.active) t) j =
      (mle m (coin width p) j * eqBit (bit p.active) t) * p.z ^ number n h := by
    intro h
    have move : (fun k => (p.z ^ number n h * coin width p k) * eqBit (bit p.active) t) =
        (fun k => (p.z ^ number n h * eqBit (bit p.active) t) * coin width p k) := by
      funext k
      grind
    rw [move, mle_scale]
    grind
  simp only [inner, mle_scale, mle_power]
  grind

theorem weighted_mle (width : Nat) (p : Parent K m n) (d : Vec K n) (j : Vec K m) (t : K) :
    mle (1+m+n) (weight width p) (point d j t) = atParent width p d j t := by
  unfold weight atParent
  rw [mle_add, raw_mle, mle_scale, mle_chi]

/-- End-to-end honest reduction from direct evaluations and the inherited
    panel endpoints to a single public panel evaluation. -/
theorem reducePair (width : Nat) (a : Panel K m n) (p q : Parent K m n)
    (d : Vec K n) (j : Vec K m) (t : K) :
    replay (1+m+n) (trueRhs width a p + trueRhs width a q)
      (messages (1+m+n) (array a) (pair width p q) (point d j t)) (point d j t) =
      mle (1+m+n) (array a) (point d j t) *
      (atParent width p d j t + atParent width q d j t) := by
  rw [← aggregate, endpoint]
  unfold pair
  rw [mle_add, weighted_mle, weighted_mle]

/-- Monetary specialization with both independent predecessors, a zero
    padded 47-column panel, 15 degree bits and exactly 22 rounds. -/
theorem monetary (a : Panel K 6 15) (p q : Parent K 6 15)
    (d : Vec K 15) (j : Vec K 6) (t : K) :
    let a' := pad 47 a
    replay 22 (trueRhs 47 a' p + trueRhs 47 a' q)
      (messages 22 (array a') (pair 47 p q) (point d j t)) (point d j t) =
      mle 22 (array a') (point d j t) *
      (atParent 47 p d j t + atParent 47 q d j t) :=
  reducePair 47 (pad 47 a) p q d j t

#print axioms role_dot
#print axioms raw_dot
#print axioms aggregate
#print axioms raw_mle
#print axioms weighted_mle
#print axioms reducePair
#print axioms monetary
end Setup
