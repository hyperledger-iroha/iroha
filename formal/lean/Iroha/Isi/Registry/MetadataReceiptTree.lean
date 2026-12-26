import Iroha.Isi.Registry.MetadataCommon

/-! Protected compressed sparse receipt-head tree. Canonical decode outcomes distinguish absence,
malformation and a retained value. Path hashing, binary node hashes and encoding are opaque.
Prefix masking, traversal, branch shape, path consistency and writes are computed. -/
namespace Iroha.Isi.Registry.Metadata.Retail

inductive Cell (α : Type) where
  | absent
  | malformed
  | value (x : α)
  deriving Inhabited, DecidableEq

def Cell.present : Cell α → Bool | .absent => false | _ => true

structure Head where
  wallet : AccountId
  current : AccountId
  sequence : UInt64
  previous : Option Nat
  height : UInt64
  deriving DecidableEq

abbrev Path := BitVec 256

structure Node where
  path : Path
  depth : Nat
  hash : Nat
  deriving DecidableEq

structure Branch where
  left : Node
  right : Node
  deriving DecidableEq

structure TreeCodec where
  emptyHash : Nat
  nodeHash : Nat → Nat → Nat
  pathHash : AccountId → Path
  headHash : Head → Option Nat
  encodeNode : Node → Bool
  encodeBranch : Branch → Bool

structure Tree where
  root : Cell Node
  nodes : Nat × Path → Cell Branch

def rightBit (p : Path) (k : Nat) : Bool := p.toNat.testBit k

def leading (p : Path) (d : Nat) : Path := BitVec.ofNat 256 (p.toNat % 2^d)

def expand (c : TreeCodec) (n : Node) (d : Nat) : Option Nat := do
  guard (d ≤ n.depth ∧ n.depth ≤ 256)
  return ((List.range (n.depth-d)).reverse).foldl (fun h off =>
    if rightBit n.path (d+off) then c.nodeHash c.emptyHash h else c.nodeHash h c.emptyHash) n.hash

def readBranch (c : TreeCodec) (t : Tree) (n : Node) : Option Branch := do
  guard (n.depth < 256 ∧ leading n.path n.depth = n.path)
  let .value b := t.nodes (n.depth,n.path) | none
  guard (n.depth < b.left.depth ∧ n.depth < b.right.depth ∧
    leading b.left.path n.depth = n.path ∧ leading b.right.path n.depth = n.path ∧
    !rightBit b.left.path n.depth ∧ rightBit b.right.path n.depth)
  let l ← expand c b.left (n.depth+1)
  let r ← expand c b.right (n.depth+1)
  guard (c.nodeHash l r = n.hash)
  return b

def storeBranch (c : TreeCodec) (t : Tree) (path : Path) (depth : Nat) (b : Branch) :
    Option (Tree × Node) := do
  let l ← expand c b.left (depth+1)
  let r ← expand c b.right (depth+1)
  let n : Node := ⟨leading path depth, depth, c.nodeHash l r⟩
  guard (c.encodeBranch b)
  return ({t with nodes := put t.nodes (n.depth,n.path) (.value b)},n)

/-- A successful descent follows a strictly deeper child, and finishes at or before depth 256. -/
def updateNode (c : TreeCodec) (t : Tree) (node leaf : Node) : Option (Tree × Node) := do
  guard (node.depth ≤ 256)
  let common := ((List.range node.depth).find? (fun bit => rightBit node.path bit != rightBit leaf.path bit)).getD node.depth
  if common < node.depth then
    let b := if rightBit leaf.path common then Branch.mk node leaf else Branch.mk leaf node
    return ← storeBranch c t leaf.path common b
  if node.depth = 256 then return (t, leaf)
  let b ← readBranch c t node
  let descendRight := rightBit leaf.path node.depth
  let child := if descendRight then b.right else b.left
  -- readBranch has already proved the depth inequalities. This redundant guard makes them
  -- available to Lean's termination checker for both successful branches.
  if _h : node.depth < child.depth ∧ node.depth < 256 then
    let (t', n) ← updateNode c t child leaf
    return ← storeBranch c t' node.path node.depth
      (if descendRight then {b with right := n} else {b with left := n})
  else none
termination_by 257 - node.depth
decreasing_by
  simp_all [child, descendRight]
  split <;> rename_i hs <;> simp_all <;> omega

def updateTree (c : TreeCodec) (t : Tree) (h : Head) : Option Tree := do
  guard (h.height != 0 && ((h.sequence == 0) == h.previous.isNone))
  let hv ← c.headHash h
  let leaf : Node := ⟨c.pathHash h.wallet,256,hv⟩
  let (t', root) ← match t.root with
    | .absent => some (t,leaf)
    | .malformed => none
    | .value n => updateNode c t n leaf
  guard (c.encodeNode root)
  return {t' with root := .value root}

theorem empty_tree_insert (c : TreeCodec) (t : Tree) (h : Head) (hash : Nat)
    (hr : t.root = .absent) (height : h.height ≠ 0) (seq0 : h.sequence = 0)
    (prev : h.previous = none) (hh : c.headHash h = some hash)
    (enc : c.encodeNode ⟨c.pathHash h.wallet,256,hash⟩ = true) :
    updateTree c t h = some {t with root := .value ⟨c.pathHash h.wallet,256,hash⟩} := by
  simp [updateTree, hr, height, seq0, prev, hh, enc, guard]

end Iroha.Isi.Registry.Metadata.Retail
