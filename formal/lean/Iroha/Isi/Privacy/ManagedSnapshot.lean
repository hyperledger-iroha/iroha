import Iroha.Isi.Privacy.ManagedTree
import Iroha.Isi.Privacy.Submission

/-! Restore the managed namespace from config, ordered commitment provenance, retained history
and committed head. Foreign record roles project to the invalid constructor. Values and keys
are distinct, including the content-derived key of an FCMP++ tuple. -/
namespace Iroha.Isi.Privacy.Managed.Snapshot

structure Batch where
  statement : Nat
  height : Nat
  action : Nat
  inputs : Nat
  outputs : Nat
  deriving DecidableEq, Inhabited

def Batch.valid (b : Batch) (p : Protocol) := b.statement != 0 && b.height != 0 &&
  decide (b.height ≤ u64Max ∧ b.action ≤ u32Max ∧ 0 < b.inputs ∧ b.inputs ≤ 2 ∧
    0 < b.outputs ∧ b.outputs ≤ (if p = .fcmp then 4 else 2))

inductive Origin where
  | bootstrap (height : Nat)
  | verified (epoch outputIndex : Nat) (batch : Batch)
  | invalid
  deriving DecidableEq, Inhabited

structure Item where
  key : Nat
  tuple : Option Output
  digest : Nat
  position : Nat
  origin : Origin
  deriving DecidableEq, Inhabited

structure Link where
  epoch : Nat
  root : Nat
  deriving DecidableEq, Inhabited

inductive Provenance where
  | bootstrap (height : Nat)
  | verified (parent : Link) (batch : Batch)
  | invalid
  deriving DecidableEq, Inhabited

structure Root extends Link where
  digest : Nat
  protocol : Protocol
  source : Provenance
  deriving DecidableEq, Inhabited

structure Head where
  latest : Root
  count : Nat
  anchor : Option Link
  deriving DecidableEq, Inhabited

structure Config extends Managed.Config where
  /-- The persisted accumulator carries a copy of both namespace and bootstrap digest. -/
  frontierGroup : RootGroup
  frontierDigest : Nat

structure Tables where
  config : RootGroup → Option Config
  notes : RootGroup → List Item
  fcmp : RootGroup → List Item
  history : RootGroup → List Root
  heads : RootGroup → Option Head
  /-- Capacity at each explicit try_reserve_exact in the snapshot loader. -/
  slots : Nat

def ordered (t : Tables) (g : RootGroup) :=
  (if g.protocol = .fcmp then t.fcmp g else t.notes g).mergeSort (fun a b => a.position ≤ b.position)

def genesisCount (p : Payload) := match p with
  | .fcmp _ _ os => os.length
  | .ivm _ _ _ ns | .masp _ _ ns => ns.length

def sizeBound (cf : Config) (epoch size : Nat) : Bool :=
  let genesis := genesisCount cf.bootstrap
  let steps := epoch-1
  let maximum := genesis + steps * (if cf.bootstrap.group.protocol = .fcmp then 4 else 2)
  decide (0 < epoch ∧ genesis+steps ≤ size ∧ size ≤ maximum ∧ maximum ≤ u64Max)

def restored (c : Crypto) (g : RootGroup) (rows : List Item) : Option Frontier :=
  if g.protocol = .fcmp then do
    let os ← rows.mapM Item.tuple
    return .fcmp (← Tree.fcmp c os)
  else do return .note (← noteFrontier c g (rows.map Item.key))

/-- The first item of each batch suffices to reconstruct its full identity. Compare expansion
against every individual persisted row, including its position, index, count and epoch. -/
def batches (rs : List Item) : List Batch := rs.filterMap fun r => match r.origin with
  | .verified _ 0 b => some b
  | _ => none

def expanded (bs : List Batch) : List Origin :=
  bs.zipIdx.flatMap fun (b,i) => (List.range b.outputs).map fun j => .verified (i+2) j b

def validItems (c : Crypto) (cf : Config) (g : RootGroup) (rs : List Item) : Bool :=
  let n := genesisCount cf.bootstrap
  let bs := batches (rs.drop n)
  let canonical := match cf.bootstrap with
    | .fcmp _ _ os => (rs.take n).map Item.tuple == os.map some
    | .ivm _ _ _ ns | .masp _ _ ns => (rs.take n).map Item.key == ns
  canonical && decide (n ≤ rs.length ∧ rs.length ≤ u64Max) &&
    (rs.map Item.key).length == (rs.map Item.key).eraseDups.length &&
    rs.zipIdx.all (fun (r,i) =>
      r.key != 0 && r.digest == cf.digest && r.position == i &&
      (if g.protocol = .fcmp then r.tuple.any (fun o => c.outputId o == r.key) else r.tuple.isNone)) &&
    (rs.take n).all (fun r => r.origin == .bootstrap cf.height) &&
    bs.all (·.valid g.protocol) && decide (bs.map (fun b => (b.statement,b.height,b.action))).Nodup &&
    (rs.drop n).map Item.origin == expanded bs

def linked (cf : Config) (p : Protocol) (bs : List Batch) (prior : Option Link) (r : Root) : Bool :=
  r.epoch != 0 && decide (r.epoch ≤ u64Max) && r.root != 0 && r.digest == cf.digest && r.protocol == p &&
  match r.source with
  | .invalid => false
  | .bootstrap h => prior.isNone && h == cf.height && r.epoch == 1 && r.root == cf.initialRoot
  | .verified parent b => prior == some parent && parent.epoch != 0 && parent.root != 0 &&
    decide (parent.epoch+1 = r.epoch) && (parent.epoch != 1 || parent.root == cf.initialRoot) &&
    (bs[r.epoch-2]?) == some b

def historyValid (cf : Config) (g : RootGroup) (rs : List Item) (h : Head) (hist : List Root) (cap : Nat) :=
  let bs := batches (rs.drop (genesisCount cf.bootstrap))
  let prev := [h.anchor] ++ hist.map (fun r => some r.toLink)
  !hist.isEmpty && decide (hist.length ≤ cap ∧ h.count ≤ u32Max) && h.count == hist.length &&
    (hist.zip prev).all (fun (r,prior) => linked cf g.protocol bs prior r) &&
    hist.getLast? == some h.latest && h.latest.epoch == bs.length+1

structure View where
  config : Config
  head : Head
  rows : List Item
  history : List Root

def load (c : Crypto) (t : Tables) (g : RootGroup) (cap : Nat) : Option View := do
  guard (g.valid && cap != 0)
  let cf ← t.config g
  guard (cf.bootstrap.group == g && validPayload c cf.bootstrap && cf.height != 0 &&
    cf.digest != 0 && c.digest cf.bootstrap == some cf.digest)
  let origin ← build c cf.bootstrap
  guard (cf.initialRoot != 0 && origin.historyRoot c == cf.initialRoot)
  let rs := ordered t g
  guard ((if g.protocol = .fcmp then t.notes g else t.fcmp g).isEmpty && decide (rs.length ≤ t.slots))
  guard (validItems c cf g rs)
  let head ← t.heads g
  let hist := t.history g
  guard (historyValid cf g rs head hist cap)
  guard (cf.frontierGroup == g && cf.frontierDigest == cf.digest && cf.epoch == head.latest.epoch &&
    cf.accumulator.historyRoot c == head.latest.root && sizeBound cf cf.epoch rs.length &&
    (cf.epoch != 1 || cf.accumulator == origin))
  guard (restored c g rs == some cf.accumulator)
  return ⟨cf,head,rs,hist⟩

end Iroha.Isi.Privacy.Managed.Snapshot
