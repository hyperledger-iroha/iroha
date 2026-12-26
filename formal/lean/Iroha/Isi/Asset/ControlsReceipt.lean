import Iroha.Isi.Asset.ControlsMonthly

/-! Protected receipt, ordinal, wallet head and compressed SMT branch writes. The hash functions
denote the corresponding domain-separated canonical hashes. A table read can carry a codec error. -/
namespace Iroha.Isi.Asset.Maintenance

structure Head where
  wallet : AccountId
  account : AccountId
  seq : Nat
  previous : Option Nat
  height : Nat
structure NativeReceipt where
  id : Nat
  account : AccountId
  wallet : AccountId
  sequence : Nat
  prev : Option Nat
  body : Receipt
  policyHash : Nat
  height : Nat
structure Node where
  path : Nat
  depth : Nat
  hash : Nat
structure Tree where
  root : Except Err (Option Node)
  nodes : Nat × Nat → Except Err (Option (Node × Node))
structure Evidence where
  walletId : AccountId → Except Err (Option AccountId)
  heads : AccountId → Except Err (Option Head)
  /-- Receipt state keys for maintenance include the account and the exact receipt id. -/
  receipts : AccountId × Nat → Option NativeReceipt
  ordinals : AccountId × Nat → Option (AccountId × Nat)
  tree : Tree
structure Hashes where
  empty : Nat
  node : Nat → Nat → Nat
  walletPath : AccountId → Except Err (BitVec 256)
  headLeaf : Head → Except Err Nat
  receiptId : AccountId → Nat → Nat → Except Err Nat
  chain : NativeReceipt → Except Err Nat

def expand (hs : Hashes) (n : Node) (d : Nat) : Except Err Nat := do
  check (d ≤ n.depth && n.depth ≤ 256)
  return ((List.range (n.depth - d)).reverse).foldl (fun h j =>
    if n.path.testBit (d+j) then hs.node hs.empty h else hs.node h hs.empty) n.hash

def storeBranch (hs : Hashes) (t : Tree) (path depth : Nat) (l r : Node) :
    Except Err (Tree × Node) := do
  let h := hs.node (← expand hs l (depth+1)) (← expand hs r (depth+1))
  let pref := path % (2^depth)
  return ({t with nodes := replace t.nodes (depth,pref) (.ok (some (l,r)))}, ⟨pref,depth,h⟩)

def descend (hs : Hashes) (leaf : Node) : Nat → Tree → Node → Except Err (Tree × Node)
  | 0, _, _ => .error .policy
  | fuel+1,t,n => do
    check (n.depth ≤ 256)
    let common := ((List.range n.depth).find? (fun bit => n.path.testBit bit != leaf.path.testBit bit)).getD n.depth
    if common < n.depth then
      if leaf.path.testBit common then return ← storeBranch hs t leaf.path common n leaf
      else return ← storeBranch hs t leaf.path common leaf n
    if n.depth == 256 then return (t,leaf)
    let divisor := 2^n.depth
    check (n.path % divisor == n.path)
    let (l,r) ← lookup (← t.nodes (n.depth,n.path))
    check (n.depth < l.depth && n.depth < r.depth && l.path % divisor == n.path &&
      r.path % divisor == n.path && !l.path.testBit n.depth && r.path.testBit n.depth)
    let hash := hs.node (← expand hs l (n.depth+1)) (← expand hs r (n.depth+1))
    check (hash == n.hash) .verification
    if leaf.path.testBit n.depth then
      let (t,r) ← descend hs leaf fuel t r
      storeBranch hs t n.path n.depth l r
    else
      let (t,l) ← descend hs leaf fuel t l
      storeBranch hs t n.path n.depth l r

def writeHead (hs : Hashes) (s : Evidence) (h : Head) : Except Err Evidence := do
  check (h.height != 0 && ((h.seq == 0) == h.previous.isNone))
  let leaf := Node.mk (← hs.walletPath h.wallet).toNat 256 (← hs.headLeaf h)
  let (t,root) ← match ← s.tree.root with
    | none => pure (s.tree,leaf)
    | some root => descend hs leaf 257 s.tree root
  return {s with tree := {t with root := .ok (some root)}, heads := replace s.heads h.wallet (.ok (some h))}

def storeReceipt (hs : Hashes) (s : Evidence) (height : Nat) (p : Policy) (a : AccountId)
    (r : Receipt) : Except Err Evidence := do
  let id ← hs.receiptId a r.start r.effective
  let k := (a,id)
  check (s.receipts k).isNone .alreadyExists
  let wallet := (← s.walletId a).getD a
  let (s,h) ← match ← s.heads wallet with
    | some h => pure (s,h)
    | none => do
      let h := Head.mk wallet a 0 none height
      let s ← writeHead hs s h
      pure (s,h)
  check (h.account == a)
  let seq := h.seq + 1
  check (seq < 2^64) .arithmetic
  check (s.ordinals (h.wallet,seq)).isNone .alreadyExists
  let native := NativeReceipt.mk id a h.wallet seq h.previous r p.policyHash height
  let hash ← hs.chain native
  let s := {s with
    receipts := replace s.receipts k (some native)
    ordinals := replace s.ordinals (h.wallet,seq) (some k)}
  writeHead hs s {h with seq, previous := some hash, height}

end Iroha.Isi.Asset.Maintenance
