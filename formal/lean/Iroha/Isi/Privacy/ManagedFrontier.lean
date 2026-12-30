import Iroha.Isi.Privacy.Pools

/-! The three proof-managed origins. A bounded bootstrap has at most 4096 entries. Its FCMP++
tree can therefore need only three of the 32 supported layers: branches have widths 38, 18 and
38. The SHA tree has depth 32. Digests used for ordering denote big-endian wire words. -/
namespace Iroha.Isi.Privacy.Managed

structure Output where
  outputKey : Nat
  linkingGenerator : Nat
  amountCommitment : Nat
  deriving DecidableEq, Inhabited
inductive Payload where
  | fcmp (pool : Nat) (asset : AssetDefId) (outputs : List Output)
  | ivm (pool program : Nat) (reserve : AssetKey) (notes : List Nat)
  | masp (pool : Nat) (asset : AssetDefId) (notes : List Nat)
  deriving DecidableEq, Inhabited

def Payload.group : Payload → RootGroup
  | .fcmp p .. => ⟨.fcmp,.pool p,.output⟩
  | .ivm p i .. => ⟨.ivm,.program p i,.program⟩
  | .masp p .. => ⟨.masp,.pool p,.note⟩

def Payload.asset : Payload → AssetDefId
  | .fcmp _ a _ | .masp _ a _ => a
  | .ivm _ _ a _ => a.definition

def Payload.reserve : Payload → Option AssetKey
  | .ivm _ _ a _ => some a
  | _ => none

structure Crypto where
  bytes : Payload → Option Nat
  digest : Payload → Option Nat
  material : Protocol → Bool
  reserveDigest : AssetKey → Option Nat
  outputId : Output → Nat
  /-- Canonical Edwards, torsion-free, nonidentity. -/
  edwards : Nat → Bool
  /-- Selene leaf hash of the six converted coordinates of each tuple. -/
  seleneLeaf : List Output → Option Nat
  /-- X coordinate of the decoded Selene (even layer index) or Helios child. -/
  coordinate : Nat → Nat → Option Nat
  /-- Alternating Helios/Selene hash of the ordered field elements. -/
  curveParent : Nat → List Nat → Option Nat
  rootPoint : Nat → Nat → Bool
  curveHistoryHash : Nat → Nat → Nat
  emptyLeaf : Nat
  noteLeaf : RootGroup → Nat → Option Nat
  noteParent : Nat → Nat → Nat → Nat

structure FcmpFrontier where
  size : Nat
  active : List Output
  levels : List (List Nat)
  rootLayers : Nat
  point : Nat
  deriving DecidableEq, Inhabited
structure NoteFrontier where
  size : Nat
  leaf : Option Nat
  ommers : List Nat
  root : Nat
  deriving DecidableEq, Inhabited
inductive Frontier where
  | fcmp (f : FcmpFrontier)
  | note (f : NoteFrontier)
  deriving DecidableEq, Inhabited

def strict (ids : List Nat) : Bool := decide (ids.Pairwise (· < ·))

def validPayload (c : Crypto) (p : Payload) : Bool :=
  (p.reserve.all (fun a => a.scope != .dataspace ⟨0⟩)) && p.group.valid &&
  match p with
  | .fcmp _ _ os => !os.isEmpty && decide (os.length ≤ 4096) && os.all (fun o =>
      o.outputKey != 0 && o.linkingGenerator != 0 && o.amountCommitment != 0) &&
      strict (os.map c.outputId)
  | .ivm _ _ _ ns | .masp _ _ ns => !ns.isEmpty && decide (ns.length ≤ 4096) &&
      ns.all (· != 0) && strict ns

def chunks {α : Type} (width count : Nat) (xs : List α) :=
  (List.range count).map fun j => (xs.drop (width*j)).take width

def curveFrontier (c : Crypto) (os : List Output) : Option FcmpFrontier := do
  guard (!os.isEmpty && decide (os.length ≤ 4096))
  guard (os.all (fun o => c.edwards o.outputKey && c.edwards o.linkingGenerator && c.edwards o.amountCommitment))
  let whole := (os.length - 1) / 38
  let active := os.drop (whole*38)
  let completed ← (chunks 38 whole os).mapM fun branch => do
    let point ← c.seleneLeaf branch
    c.coordinate 0 point
  let leaf ← c.seleneLeaf active
  let high := whole / 18
  let lowSiblings := completed.drop (high*18)
  let upperSiblings ← (chunks 18 high completed).mapM fun xs => do
    let point ← c.curveParent 0 xs
    c.coordinate 1 point
  let levels := if whole == 0 then [] else if high == 0 then [lowSiblings] else [lowSiblings,upperSiblings]
  let root ← levels.zipIdx.foldlM (fun root (siblings, i) => do
    let x ← c.coordinate i root
    c.curveParent i (siblings ++ [x])) leaf
  let layers := levels.length + 1
  guard (root != 0 && c.rootPoint layers root)
  return ⟨os.length,active,levels,layers,root⟩

structure Layer where
  nodes : List Nat
  empty : Nat
  ommers : List Nat

def ascend (c : Crypto) (layer : Layer) (level : Nat) : Layer :=
  let nodes := layer.nodes
  let n := nodes.length
  let hashes := (List.range ((n+1)/2)).map fun j =>
    c.noteParent level (nodes[2*j]?.getD layer.empty) (nodes[2*j+1]?.getD layer.empty)
  let ommers := if n % 2 == 0 then layer.ommers ++ (nodes[n-2]?).toList else layer.ommers
  ⟨hashes,c.noteParent level layer.empty layer.empty,ommers⟩

def noteFrontier (c : Crypto) (g : RootGroup) (ns : List Nat) : Option NoteFrontier := do
  guard (!ns.isEmpty && decide (ns.length ≤ 2^32))
  let leaves ← ns.mapM (c.noteLeaf g)
  let top := (List.range 32).foldl (ascend c) ⟨leaves,c.emptyLeaf,[]⟩
  let root ← top.nodes.head?
  return ⟨ns.length,leaves.getLast?,top.ommers,root⟩

def build (c : Crypto) (p : Payload) : Option Frontier :=
  match p with
  | .fcmp _ _ os => (curveFrontier c os).map .fcmp
  | .ivm _ _ _ ns | .masp _ _ ns => (noteFrontier c p.group ns).map .note

def Frontier.historyRoot (c : Crypto) : Frontier → Nat
  | .fcmp f => c.curveHistoryHash f.rootLayers f.point
  | .note f => f.root

end Iroha.Isi.Privacy.Managed
