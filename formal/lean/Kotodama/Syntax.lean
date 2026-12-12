/-!
# Obligations and certificates

The obligation logic of `specs/kotodama_verification.md` section 5, in the form the checker
evaluates. An obligation is a directed acyclic graph: a table of nodes that refer to earlier nodes
by their index, so a subterm that occurs often is written once.

Terms, finite maps and formulas share one index space. Reading a node at the wrong kind gives a
default value (zero, the empty map, falsity), so there is nothing to type check.

Bound variables are numbered. An even number ranges over the integers, an odd one over the
rationals.
-/

namespace Kotodama

/-- Sort of a free constant, a function value or the values of a map. -/
inductive Srt where
  | int
  | rat

/-- A polynomial with integer coefficients. A monomial is a list of term nodes; the empty list does
not occur, the constant has its own constructor. -/
inductive IPoly where
  | const (c : Int)
  | cons (coefficient : Int) (monomial : List Nat) (rest : IPoly)

/-- A polynomial with rational coefficients: `num / (dm + 1)`. `dm` is the denominator minus one,
so a denominator is never zero. -/
structure Poly where
  num : IPoly
  dm : Nat

/-- A term, a finite map or a formula. -/
inductive Node where
  /-- Free constant. -/
  | var (s : Srt) (name : Nat)
  /-- Bound variable. -/
  | bound (v : Nat)
  /-- Uninterpreted function application. The value sort is part of the symbol. -/
  | app (s : Srt) (f : Nat) (args : List Poly)
  /-- Map lookup; absent keys read as zero. -/
  | select (m : Nat) (key : List Poly)
  /-- Sum of all values of a finite map. -/
  | sum (m : Nat)
  /-- Conditional term. -/
  | ite (c : Nat) (t e : Poly)
  /-- Integer quotient truncated toward zero. -/
  | div (a b : Poly)
  /-- Remainder of the truncated quotient. -/
  | rem (a b : Poly)
  /-- The component `v` of a point at which the universal formula `f` fails, if there is one. -/
  | witness (f : Nat) (v : Nat)
  /-- Free map constant; the value sort and nonnegativity are part of its identity. -/
  | mapVar (s : Srt) (nonneg : Bool) (name : Nat)
  /-- The map without entries. -/
  | mapEmpty
  /-- Point update. -/
  | store (m : Nat) (key : List Poly) (value : Poly)
  /-- Conditional map. -/
  | mapIte (c t e : Nat)
  /-- Truth. -/
  | tt
  /-- Falsity. -/
  | ff
  /-- `p ≤ 0`. -/
  | le (p : IPoly)
  /-- `p = 0`. -/
  | eq (p : IPoly)
  /-- Propositional constant. -/
  | bool (name : Nat)
  /-- Uninterpreted predicate application. -/
  | pred (p : Nat) (args : List Poly)
  | not (a : Nat)
  | and (as : List Nat)
  | or (as : List Nat)
  | iff (a b : Nat)
  /-- Universal quantification. -/
  | all (bound : List Nat) (body : Nat)

/-- A total lookup structure. `node mid l r` holds the indices below `mid` in `l` and the others in
`r`. An index outside the table reads some node of it, which is as good as any other. -/
inductive Tree (α : Type) where
  | leaf (a : α)
  | node (mid : Nat) (l r : Tree α)

/-- Assumptions and the goal they must imply, as nodes of a table. `size` is the number of nodes. -/
structure Obligation where
  nodes : Tree Node
  size : Nat
  assumptions : List Nat
  goal : Nat

/-! ## Certificates -/

/-- A literal: a constant, a formula node or its negation. -/
inductive Lit where
  | top
  | bot
  | pos (i : Nat)
  | neg (i : Nat)

/-- How the checker finds the value of a lookup (or sum) in a map: as a node, as the value stored
under that very key, or as zero because the map is empty. -/
inductive Found where
  | node (j : Nat)
  | stored
  | empty

/-- The image of a node under a substitution: the value of a term, or a node of the same kind. -/
inductive Image where
  | val (p : Poly)
  | term (j : Nat)
  | map (j : Nat)
  | prop (j : Nat)

/-- One step of a substitution: node and image. -/
structure Step where
  i : Nat
  image : Image

/-- One instance of a valid axiom schema, with the literals that state its atoms. -/
inductive Lemma where
  /-- `true`. -/
  | trivial
  /-- `p < 0 ∨ p = 0 ∨ -p < 0`. -/
  | trichotomy (atom : Nat) (below above : Lit)
  /-- A conditional term equals the selected branch. -/
  | ite (t : Nat) (first second : Lit)
  /-- Equal arguments give equal applications, or equal lookups in one map. -/
  | congr (t u : Nat) (args : List Lit) (value : Lit)
  /-- Equal arguments give equivalent predicate applications. -/
  | congrPred (p q : Nat) (args : List Lit)
  /-- A lookup in an updated map. -/
  | selectStore (t : Nat) (same : List Lit) (here : Lit) (old : Found) (there : Lit)
  /-- A lookup in a conditional map. -/
  | selectIte (t : Nat) (a : Found) (first : Lit) (b : Found) (second : Lit)
  /-- A lookup in the empty map. -/
  | selectEmpty (t : Nat) (value : Lit)
  /-- A lookup in a nonnegative map. -/
  | selectNonneg (t : Nat) (value : Lit)
  /-- The sum of an updated map. -/
  | sumStore (t : Nat) (old total : Found) (value : Lit)
  /-- The sum of a conditional map. -/
  | sumIte (t : Nat) (a : Found) (first : Lit) (b : Found) (second : Lit)
  /-- The sum of the empty map. -/
  | sumEmpty (t : Nat) (value : Lit)
  /-- The sum of a nonnegative map. -/
  | sumNonneg (t : Nat) (value : Lit)
  /-- Lookups at distinct keys of a nonnegative map add up to at most its sum. `same` lists the
  equations of the keys of every pair. -/
  | sumBound (m : Nat) (selects : List Nat) (same : List (List Lit)) (sum : Nat) (value : Lit)
  /-- `a ≤ 0` and `b ≤ 0` imply `-ab ≤ 0`. -/
  | product (a b : IPoly) (la lb value : Lit)
  /-- An equation multiplied by a polynomial. -/
  | eqProduct (atom : Nat) (factor : IPoly) (value : Lit)
  /-- Truncated division. -/
  | division (q r : Nat)
      (zero identity leftNonneg remNonneg leftNonpos remNonpos : Lit)
      (positive below1 above1 negative below2 above2 : Lit)
  /-- A universal formula holds at the given values. -/
  | inst (f : Nat) (values : List (Nat × Poly)) (steps : List Step) (g : Nat)
  /-- A universal formula that fails, fails at its witness. -/
  | witness (f : Nat) (values : List (Nat × Nat)) (steps : List Step) (g : Nat)

/-- A linear atom, packed for exact arithmetic on natural numbers. Coefficient `c` of the monomial
in slot `k` contributes `c · 2^(width·k)`; the constant is in slot zero. `pos` and `neg` are the
contributions of positive and negative coefficients, `norm` is the sum of absolute values. -/
inductive Row where
  | none
  /-- `r = 0`. -/
  | eq (atom : Nat) (slots : List Nat) (pos neg norm : Nat)
  /-- `r ≤ 0`; `int` says that `r` is integer valued. -/
  | le (int : Bool) (atom : Nat) (slots : List Nat) (pos neg norm : Nat)

/-- A linear combination of rows. A negative multiplier is only for equations. -/
inductive Comb where
  | nil
  | pos (row mult : Nat) (rest : Comb)
  | neg (row mult : Nat) (rest : Comb)

/-- A refutation. -/
inductive Proof where
  /-- Case distinction on a formula node. -/
  | split (a : Nat) (yes no : Proof)
  /-- The same, with the negative case checked first. -/
  | split' (a : Nat) (no yes : Proof)
  /-- An assumption is false. -/
  | hyp (i : Nat)
  /-- The goal is true. -/
  | goal
  /-- An axiom instance is false. -/
  | lem (k : Nat)
  /-- Decided linear atoms are contradictory. -/
  | farkas (combination : Comb)

/-- A certificate. `ext` continues the table of the obligation with the nodes only the proof
needs. -/
structure Certificate where
  ext : Tree Node
  /-- Nodes to be recognized as integer valued, children first. -/
  ints : List Nat
  /-- Free bound variables of every node, as bit sets. -/
  free : Tree Nat
  lemmas : Tree Lemma
  /-- Bits of a slot. -/
  width : Nat
  /-- Monomial of every slot. -/
  slots : Tree (List Nat)
  rows : Tree Row
  /-- Nesting of formulas. -/
  depth : Nat
  proof : Proof

end Kotodama
