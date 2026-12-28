import FastpqFundedIntervals

/-! The recursive interval tree in FundedPaths. Endpoints are natural
numbers with an explicit 32-bit bound in Covers. A node's height is
recomputed from its children. Both rotations move the middle subtree
before attaching the old root. The caller removes observed neighbours
and inserts a fresh start. The total definitions leave missing deletes
and repeated starts alone. The allocation proof excludes those cases.
FundedIndexed relates these edges to the mutable node indices. -/
namespace Fastpq.Security.FundedTree
open FundedIntervals (Table top)

structure Span where
  lo : Nat
  hi : Nat
  deriving Repr, DecidableEq

inductive Tree where
  | nil
  | node (l : Tree) (x : Span) (r : Tree)
  deriving Repr, DecidableEq

def items : Tree → List Span
  | .nil => []
  | .node l x r => items l ++ x :: items r

def Ordered (t : Tree) := (items t).Pairwise (fun x y => x.lo < y.lo)

structure Covers (t : Tree) (a : Table) : Prop where
  ordered : Ordered t
  bounds : ∀ x ∈ items t, x.lo ≤ x.hi ∧ x.hi ≤ top
  start : ∀ x ∈ items t, x.lo = 0 ∨ a.raw (x.lo - 1) = none
  stop : ∀ x ∈ items t, ∀ p, x.lo ≤ p → p ≤ x.hi → a.raw p ≠ none ∧ a.stop p = x.hi
  complete : ∀ p, a.raw p ≠ none → ∃ x ∈ items t, x.lo ≤ p ∧ p ≤ x.hi

def height : Tree → Nat
  | .nil => 0
  | .node l _ r => max (height l) (height r) + 1

def rotL : Tree → Tree
  | .node a x (.node b y c) => .node (.node a x b) y c
  | t => t

def rotR : Tree → Tree
  | .node (.node a x b) y c => .node a x (.node b y c)
  | t => t

def rebalance (l : Tree) (x : Span) (r : Tree) : Tree :=
  if height r + 1 < height l then
    match l with
    | .nil => .node l x r
    | .node a _ b =>
      if height a < height b then rotR (.node (rotL l) x r)
      else rotR (.node l x r)
  else if height l + 1 < height r then
    match r with
    | .nil => .node l x r
    | .node a _ b =>
      if height b < height a then rotL (.node l x (rotR r))
      else rotL (.node l x r)
  else .node l x r

def add : Tree → Span → Tree
  | .nil, x => .node .nil x .nil
  | .node l y r, x =>
    if x.lo < y.lo then rebalance (add l x) y r
    else if x.lo = y.lo then .node l y r
    else rebalance l y (add r x)

def minimum : Tree → Option Span
  | .nil => none
  | .node l x _ => (minimum l).or (some x)

def erase : Tree → Nat → Tree
  | .nil, _ => .nil
  | .node l x r, k =>
    if k < x.lo then rebalance (erase l k) x r
    else if x.lo < k then rebalance l x (erase r k)
    else
      match l, minimum r with
      | .nil, _ => r
      | _, none => l
      | _, some y => rebalance l y (erase r y.lo)

end Fastpq.Security.FundedTree
