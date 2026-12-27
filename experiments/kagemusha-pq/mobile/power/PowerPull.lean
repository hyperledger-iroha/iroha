import ScratchPull
import FourPowers

/-!
Two weight patterns for all pages. The page-local scalar coefficients of
the S-box powers do not depend on the address above the low slot bits.
A seventh-power output is read from its own stored word, independently of
the value at the input to the substitution.
-/
namespace PowerPull
open Lean.Grind AffinePull
variable {I K : Type} [Field K]

/-- Local power words, operand and low equality weights. The gamma and
    claimed values select the lane of this substitution. -/
structure Box (I K : Type) where
  input : Form I K
  u : I
  v : I
  w : I
  z : I
  address : K
  point : K
  gamma : K
  claimed : K

variable [DecidableEq I]

/-- The contribution from the U and T forms. -/
def a (t : K) (b : Box I K) : Form I K :=
  scale (b.point * b.address)
    (add (scale (b.gamma * t^2) b.input)
    (add (scale (b.gamma * t - 2*t^5) (slot b.u))
    (add (scale (b.gamma - 2*t^4) (slot b.v))
    (add (scale (-(t^3)) (slot b.w))
         (scale (-1) (slot b.z))))))

/-- The contribution from V does not carry the address equality factor. -/
def bform (t : K) (b : Box I K) : Form I K :=
  scale (b.point * b.claimed)
    (add (scale (2*t^3) b.input)
    (add (scale (-t) (slot b.v)) (slot b.w)))

def direct (d : Domain I) (x : I → K) (t e r : K) (b : Box I K) :=
  let y := eval d b.input x
  let u := x b.u
  let v := x b.v
  let w := x b.w
  let z := x b.z
  (r*b.point) *
    (b.gamma * FourPowers.left (e*b.address) t y u v +
     b.claimed * FourPowers.right t y v w - FourPowers.target (e*b.address) t u v w z)

theorem two (d : Domain I) (x : I → K) (t e r : K) (b : Box I K) :
    direct d x t e r b = r * (e * eval d (a t b) x + eval d (bform t b) x) := by
  simp only [direct, FourPowers.left, FourPowers.right, FourPowers.target,
    a,bform,scaleEval,addEval,slotEval]
  grind

/-- Set permits an arbitrary affine schedule, including lane permutation,
    overwrite, and matrix rows written into separate scratch coordinates.
    A substitution reports its local contribution before writing z. -/
inductive Act (I K : Type) where
  | set (dest : I) (src : Form I K)
  | sub (dest : I) (b : Box I K)

def program (f : Box I K → Form I K) : List (Act I K) → List (Op I K)
  | [] => []
  | .set j src :: rest => .set j src :: program f rest
  | .sub j b :: rest => .report (f b) :: .set j (slot b.z) :: program f rest

def walk (d : Domain I) (t e r : K) : List (Act I K) → (I → K) → Form I K → K
  | [], x, out => eval d out x
  | .set j src :: rest, x, out =>
    walk d t e r rest (write x j (eval d src x)) out
  | .sub j b :: rest, x, out =>
    direct d x t e r b + walk d t e r rest (write x j (x b.z)) out

/-- The remaining outgoing-state contribution, with the local reports muted. -/
def outgoing (ops : List (Act I K)) (out : Form I K) :=
  pull (program (fun _ => const 0) ops) out

def basisA (t : K) (ops : List (Act I K)) := pull (program (a t) ops) (const 0)
def basisB (t : K) (ops : List (Act I K)) := pull (program (bform t) ops) (const 0)

/-- Compute both bases once and combine at the high address and point weights. -/
def page (t e r : K) (ops : List (Act I K)) (out : Form I K) :=
  add (scale r (add (scale e (basisA t ops)) (basisB t ops))) (outgoing ops out)

theorem split (d : Domain I) (t e r : K) (ops : List (Act I K)) (x : I → K)
    (out : Form I K) :
    walk d t e r ops x out =
    r * (e * run d (program (a t) ops) x (const 0) +
             run d (program (bform t) ops) x (const 0)) +
    run d (program (fun _ => const 0) ops) x out := by
  induction ops generalizing x with
  | nil =>
    simp only [walk,program,run,zeroEval]
    grind
  | cons op ops ih =>
    cases op with
    | set j src => simp only [walk,program,run,ih]
    | sub j b =>
      simp only [walk,program,run,slotEval,zeroEval,ih,two]
      grind

theorem transposed (d : Domain I) (t e r : K) (ops : List (Act I K)) (x : I → K)
    (out : Form I K) :
    eval d (page t e r ops out) x = walk d t e r ops x out := by
  rw [split]
  simp only [page,addEval,scaleEval,basisA,basisB,outgoing,pullRun]

#print axioms two
#print axioms split
#print axioms transposed
end PowerPull
