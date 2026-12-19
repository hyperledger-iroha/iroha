import Iroha.Isi.Privacy.Pools

/-! Compact depth-32 Orchard frontier used by both pool protocols. The ommers run from
the leaf upward, occupying exactly the set bits of the last leaf's position. Appending a
leaf carries through completed left subtrees. Only field decoding and the level-specific
cryptographic hash are parameters. -/
namespace Iroha.Isi.Privacy.Orchard

structure Hashes where
  emptyLeaf : Nat
  parent : Nat → Nat → Nat → Nat
  canonical : Nat → Bool
  bootstrap : Pools.Kind → Pools.Bootstrap → Option Nat

def empty (c : Hashes) (level : Nat) : Nat :=
  (List.range level).foldl (fun x i => c.parent i x x) c.emptyLeaf

structure Frontier where
  size : Nat
  leaf : Option Nat
  ommers : List Nat
  deriving DecidableEq, Inhabited

def climb (c : Hashes) (pos : Nat) (acc : Nat × List Nat) (level : Nat) : Option (Nat × List Nat) := do
  let (x,rest) := acc
  if pos.testBit level then
    let left ← rest.head?
    return (c.parent level left x,rest.tail)
  else return (c.parent level x (empty c level),rest)

def root (c : Hashes) (f : Frontier) : Option Nat := do
  guard (decide (f.size ≤ 2^32))
  if f.size == 0 then
    guard (f.leaf.isNone && f.ommers.isEmpty)
    return empty c 32
  let x ← f.leaf
  guard (c.canonical x && f.ommers.all c.canonical)
  let (r,rest) ← (List.range 32).foldlM (climb c (f.size-1)) (x,f.ommers)
  guard rest.isEmpty
  return r

def carry (c : Hashes) (position : Nat) (level : Nat) (x : Nat) : List Nat → Option (List Nat)
  | [] => if position.testBit level then none else some [x]
  | left :: more => if position.testBit level
    then carry c position (level+1) (c.parent level left x) more
    else some (x :: left :: more)

def append (c : Hashes) (f : Frontier) (x : Nat) : Option Frontier :=
  if c.canonical x && decide (f.size < 2^32) then
    let rest := match f.leaf with
      | none => some []
      | some last => carry c (f.size-1) 0 last f.ommers
    rest.map fun os => ⟨f.size+1,some x,os⟩
  else none

def parts (r : Pools.StateRow) : Frontier := ⟨r.treeSize,r.leaf,r.ommers⟩

def valid (c : Hashes) (r : Pools.StateRow) : Bool :=
  r.digest != 0 && r.reserve.scope != .dataspace ⟨0⟩ && r.epoch != 0 && r.root != 0 &&
  (r.treeSize == 0) == (r.epoch == 1) &&
  decide (r.epoch - 1 ≤ r.treeSize ∧ r.treeSize ≤ (r.epoch - 1)*2 ∧ (r.epoch - 1)*2 ≤ u64Max) &&
  root c (parts r) == some r.root

def advance (c : Hashes) (r : Pools.StateRow) (xs : List Nat) : Option Pools.StateRow := do
  guard (valid c r)
  let next ← xs.foldlM (append c) (parts r)
  let nr ← root c next
  guard (decide (r.treeSize < next.size ∧ next.size ≤ r.treeSize+2 ∧ r.epoch < u64Max) && nr != r.root)
  let out := {r with treeSize := next.size, leaf := next.leaf, ommers := next.ommers, root := nr, epoch := r.epoch+1}
  guard (valid c out)
  return out

theorem append_size (h : append c f x = some out) : out.size = f.size+1 := by
  unfold append at h
  split at h
  · obtain ⟨os,_,rfl⟩ := Option.map_eq_some_iff.mp h
    rfl
  · cases h

end Iroha.Isi.Privacy.Orchard
