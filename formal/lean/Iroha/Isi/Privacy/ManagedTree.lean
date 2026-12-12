import Iroha.Isi.Privacy.ManagedPools

/-! Rebuild the full authoritative FCMP++ frontier for the snapshot loader.
Mixed-radix carries retain all completed left siblings until their branch fills. -/
namespace Iroha.Isi.Privacy.Managed
namespace Tree

def width (i : Nat) := if i % 2 = 0 then 18 else 38

def carry (c : Crypto) : Nat → Nat → List (List Nat) → Nat → Option (List (List Nat))
  | 0, _, _, _ => none
  | fuel+1, i, levels, child => do
    let x ← c.coordinate i child
    let branch := levels.head?.getD [] ++ [x]
    if branch.length < width i then return branch :: levels.tail
    guard (branch.length == width i)
    let parent ← c.curveParent i branch
    return [] :: (← carry c fuel (i+1) levels.tail parent)

def add (c : Crypto) (acc : List Output × List (List Nat)) (o : Output) :
    Option (List Output × List (List Nat)) := do
  guard (c.edwards o.outputKey && c.edwards o.linkingGenerator && c.edwards o.amountCommitment)
  if acc.1.length < 38 then return (acc.1 ++ [o],acc.2)
  let leaf ← c.seleneLeaf acc.1
  return ([o], ← carry c 31 0 acc.2 leaf)

def fcmp (c : Crypto) (os : List Output) : Option FcmpFrontier := do
  guard (!os.isEmpty && decide (os.length ≤ u64Max) && decide (os.map c.outputId).Nodup)
  let (active,levels) ← os.foldlM (add c) ([],[])
  let leaf ← c.seleneLeaf active
  let point ← levels.zipIdx.foldlM (fun child (siblings,i) => do
    let x ← c.coordinate i child
    c.curveParent i (siblings ++ [x])) leaf
  guard (point != 0 && c.rootPoint (levels.length+1) point)
  return ⟨os.length,active,levels,levels.length+1,point⟩

end Tree
end Iroha.Isi.Privacy.Managed
