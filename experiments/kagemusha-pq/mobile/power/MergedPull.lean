import EdgePull

/-!
The entire scalar tested by the power reader as one dot product. The
original raw words are embedded in the extension field before reading.
Private mask words use two base coordinates in the agreed basis.
-/
namespace MergedPull
open Lean.Grind AffinePull EdgePull

variable {I J K : Type} [Field K]

structure Pair (I : Type) where
  lo : I
  hi : I

structure Masks (I : Type) where
  a : Nat → Pair I
  b : Nat → Pair I
  pad : Nat → Pair I

/-- The two-dimensional readout is linear on base words after embedding. -/
def ext (x : I → K) (omega : K) (p : Pair I) := x p.lo + omega * x p.hi

/-- Expand the ordinary and sparse mask component of the leaf coefficient.
    Any salt word receives zero coefficient from this component. -/
structure Leaf (I K : Type) where
  word : I
  weight : K
  group : K
  extra : K

def leafValue (x : I → K) (l : Leaf I K) :=
  l.weight * (l.group * x l.word) + l.extra * x l.word

/-- Phases are 0,1,2. Slots 2 through 13 are the ordered root words.
    The slot index 14 is the folded leaf readout. -/
structure Data (I J K : Type) where
  theta : K
  m : Nat → Nat → K
  pages : List (Page I J K)
  root : Nat → Nat → I
  leaves : List (Leaf I K)
  masks : Masks I
  omega : K
  rho : Nat → K
  mix : Nat → K

def product (f : Nat → K) : Nat → K
  | 0 => 1
  | n+1 => product f n * f n

variable (q : Data I J K)

def maskValue (x : I → K) :=
  sum (fun i =>
      ext x q.omega (q.masks.a i) * (q.rho i - (2:K)⁻¹) +
      ext x q.omega (q.masks.b i) * (q.rho i * q.rho i - (2:K)⁻¹)) (List.range 33)
    + sum (fun i =>
      q.mix i * (ext x q.omega (q.masks.pad i) * product q.rho 33)) (List.range 2)

def rootsValue (x : I → K) :=
  sum (fun p => sum (fun j =>
    q.mix (2+4*p+j) * state q.m x (q.root p) j) (List.range 4)) (List.range 3)

variable [DecidableEq I]

def extForm (omega : K) (p : Pair I) :=
  add (slot p.lo) (scale omega (slot p.hi))

def maskForm :=
  add (collect (fun i =>
    add (scale (q.rho i - (2:K)⁻¹) (extForm q.omega (q.masks.a i)))
        (scale (q.rho i * q.rho i - (2:K)⁻¹) (extForm q.omega (q.masks.b i))))
    (List.range 33))
    (collect (fun i => scale (q.mix i * product q.rho 33)
      (extForm q.omega (q.masks.pad i))) (List.range 2))

def rootForm :=
  collect (fun p => collect (fun j =>
    scale (q.mix (2+4*p+j)) (mix q.m (q.root p) j)) (List.range 4)) (List.range 3)

def leafForm (l : Leaf I K) :=
  scale (l.weight * l.group + l.extra) (slot l.word)

theorem leaf (d : Domain I) (x : I → K) (l : Leaf I K) :
    eval d (leafForm l) x = leafValue x l := by
  simp only [leafForm,scaleEval,slotEval,leafValue]
  grind

theorem masks (d : Domain I) (x : I → K) :
    eval d (maskForm q) x = maskValue q x := by
  simp only [maskForm,maskValue,collectEval,extForm,scaleEval,addEval,slotEval,ext]
  congr 2
  · funext i
    grind
  · funext i
    grind

theorem roots (d : Domain I) (x : I → K) :
    eval d (rootForm q) x = rootsValue q x := by
  simp only [rootForm,rootsValue,collectEval,scaleEval,outgoing]

variable [DecidableEq J] (e : Domain J) (ops : List (PowerPull.Act J K))

/-- All activation coefficients, masks and assignments use the same
    raw variables. Local scratch never enters the final dot product. -/
def query :=
  add (maskForm q)
    (add (collect (dual e q.m q.theta ops) q.pages)
         (add (rootForm q) (scale (q.mix 14) (collect leafForm q.leaves))))

/-- Each local page reads its U, V and T contribution with both lane
    coefficients included by the caller. -/
def forward (x : I → K) :=
  maskValue q x + (sum (contribution e q.m q.theta ops x) q.pages +
    (rootsValue q x + q.mix 14 * sum (leafValue x) q.leaves))

theorem transposeAll (d : Domain I) (x : I → K) :
    eval d (query q e ops) x = forward q e ops x := by
  simp only [query,forward,addEval,masks,collectEval,replay,roots,scaleEval,leaf]

theorem merged (d : Domain I) (x : I → K) (answer : K) :
    let f := query q e ops
    dot d f.w x = answer - f.c ↔ forward q e ops x = answer := by
  dsimp only
  rw [← transposeAll q e ops d,eval]
  grind

#print axioms masks
#print axioms roots
#print axioms leaf
#print axioms transposeAll
#print axioms merged
end MergedPull
