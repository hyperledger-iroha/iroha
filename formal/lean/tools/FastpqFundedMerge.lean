import FastpqFundedSearch
import FastpqFundedContents

/-! The two neighbour removals and final insertion of FundedPaths::allocate.
A key at the last 32-bit index cannot join the span at zero. The first
key of each physical interval is the tree's search key. -/
namespace Fastpq.Security.FundedMerge
open FundedTree FundedSearch
open FundedIntervals (Table Valid top upper)
set_option maxHeartbeats 1800000
set_option maxRecDepth 8192

def before (t : Tree) (p : Nat) :=
  (predecessor t p false).filter fun x => decide (x.hi+1 = p)

def after (t : Tree) (p : Nat) :=
  (successor t p).filter fun x => decide (p+1 = x.lo)

def cut (t : Tree) : Option Span → Tree
  | none => t
  | some x => erase t x.lo

def remaining (t : Tree) (p : Nat) := cut (cut t (before t p)) (after t p)

def merged (t : Tree) (p : Nat) : Span :=
  ⟨((before t p).map Span.lo).getD p, ((after t p).map Span.hi).getD p⟩

def coalesce (t : Tree) (p : Nat) := add (remaining t p) (merged t p)

end Fastpq.Security.FundedMerge
