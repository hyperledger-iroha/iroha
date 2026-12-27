import PowerPull

/-!
Transpose affine page inputs. Permutations end with a full replacement
of all twelve lanes, followed by the public linear mixing layer. Hence
an edge from an earlier page reads only its last twelve stored z words.
-/
namespace EdgePull
open Lean.Grind AffinePull
variable {I J H K : Type} [Field K]

def collect (a : H → Form I K) : List H → Form I K
  | [] => const 0
  | j :: js => add (a j) (collect a js)

theorem collectEval (d : Domain I) (x : I → K) (a : H → Form I K) (l : List H) :
    eval d (collect a l) x = sum (fun j => eval d (a j) x) l := by
  induction l with
  | nil => rw [collect,zeroEval,sum]
  | cons j js ih => rw [collect,addEval,ih,sum]

/-- Sum coefficients of all uses of the same raw word. This accounts
    for zero-based lane eight containing a public length tag and for
    the two ordered child digests having distinct first and second uses. -/
def scatter (e : Domain J) (entry : J → Form I K) (q : Form J K) :=
  add (const q.c) (collect (fun j => scale (q.w j) (entry j)) e.keys)

theorem transpose (d : Domain I) (e : Domain J) (entry : J → Form I K)
    (q : Form J K) (x : I → K) :
    eval d (scatter e entry q) x = eval e q (fun j => eval d (entry j) x) := by
  simp only [scatter,addEval,zeroEval,collectEval,scaleEval]
  rfl

variable [DecidableEq I]

/-- Output lane i of a stored substitution page. The final twelve
    substitutions are slots 106 through 117, numbered from zero. -/
def mix (m : Nat → Nat → K) (z : Nat → I) (i : Nat) :=
  collect (fun j => scale (m i j) (slot (z (106+j)))) (List.range 12)

def state (m : Nat → Nat → K) (x : I → K) (z : Nat → I) (i : Nat) :=
  sum (fun j => m i j * x (z (106+j))) (List.range 12)

theorem outgoing (d : Domain I) (m : Nat → Nat → K) (x : I → K) (z : Nat → I)
    (i : Nat) : eval d (mix m z i) x = state m x z i := by
  simp only [mix,collectEval,scaleEval,slotEval,state]

/-- The source of the twelve lanes before the first linear layer. -/
inductive Source (I K : Type) where
  | first (tag : K) (take : Nat) (words : Nat → I)
  | overwrite (prior : Nat → I) (take : Nat) (words : Nat → I)
  | node (left right : Nat → I)

def lane (m : Nat → Nat → K) (i : Nat) : Source I K → Form I K
  | .first tag take words =>
    if i < take then slot (words i) else const (if i = 8 then tag else 0)
  | .overwrite z take words =>
    if i < take then slot (words i) else mix m z i
  | .node left right =>
    if i < 4 then mix m left i else if i < 8 then mix m right (i-4) else const 0

def input (m : Nat → Nat → K) (x : I → K) (i : Nat) : Source I K → K
  | .first tag take words =>
    if i < take then x (words i) else if i = 8 then tag else 0
  | .overwrite z take words =>
    if i < take then x (words i) else state m x z i
  | .node left right =>
    if i < 4 then state m x left i else if i < 8 then state m x right (i-4) else 0

theorem inputEval (d : Domain I) (m : Nat → Nat → K) (x : I → K)
    (i : Nat) (src : Source I K) : eval d (lane m i src) x = input m x i src := by
  cases src with
  | first => simp only [lane,input]; split <;> simp only [slotEval,zeroEval]
  | overwrite => simp only [lane,input]; split <;> simp only [slotEval,outgoing]
  | node =>
    simp only [lane,input]
    split
    · exact outgoing _ _ _ _ _
    · split <;> simp only [zeroEval,outgoing]

/-- The first eight raw words sit ahead of the tag. Only positions
    inside a final partial block are overwritten. -/
theorem lengths : (40+1,11+1,33+1) = (41,12,34) ∧
    (40%8,11%8,33%8) = (0,3,1) ∧ 118-12=106 := by decide

/-- References include all 118*4 local raw coordinates and any
    scratch initializers needed by the linear layers. -/
inductive Ref (I K : Type) where
  | lane (i : Nat)
  | stored (j : I)
  | fixed (v : K)

def enter (m : Nat → Nat → K) (src : Source I K) : Ref I K → Form I K
  | .lane i => lane m i src
  | .stored j => slot j
  | .fixed v => const v

def read (m : Nat → Nat → K) (x : I → K) (src : Source I K) : Ref I K → K
  | .lane i => input m x i src
  | .stored j => x j
  | .fixed v => v

theorem enterEval (d : Domain I) (m : Nat → Nat → K) (x : I → K)
    (src : Source I K) (r : Ref I K) :
    eval d (enter m src r) x = read m x src r := by
  cases r <;> simp only [read,enter,inputEval,slotEval,zeroEval]

structure Page (I J K : Type) where
  e : K
  r : K
  src : Source I K
  refs : J → Ref I K

variable [DecidableEq J]

def dual (localKeys : Domain J) (m : Nat → Nat → K) (t : K)
    (ops : List (PowerPull.Act J K)) (p : Page I J K) :=
  scatter localKeys (fun j => enter m p.src (p.refs j))
    (PowerPull.page t p.e p.r ops (const 0))

def contribution (localKeys : Domain J) (m : Nat → Nat → K) (t : K)
    (ops : List (PowerPull.Act J K)) (x : I → K) (p : Page I J K) :=
  PowerPull.walk localKeys t p.e p.r ops (fun j => read m x p.src (p.refs j)) (const 0)

theorem replay (d : Domain I) (e : Domain J) (m : Nat → Nat → K) (t : K)
    (ops : List (PowerPull.Act J K)) (x : I → K) (p : Page I J K) :
    eval d (dual e m t ops p) x = contribution e m t ops x p := by
  rw [dual,transpose,PowerPull.transposed]
  simp only [enterEval,contribution]

#print axioms transpose
#print axioms outgoing
#print axioms inputEval
#print axioms lengths
#print axioms replay
end EdgePull
