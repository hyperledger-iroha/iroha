import Iroha.Isi.Privacy.OrchardFrontier

/-! Exact retained Orchard and Ironwood root windows. Bootstrap state and successor records
share a pool digest. The anchor identifies the last pruned row and lies outside the window
from which a spend can select its proof anchor. -/
namespace Iroha.Isi.Privacy.Orchard

inductive Origin
  | bootstrap (digest height : Nat)
  | proof (digest statement height index previousEpoch previousRoot : Nat)
  | other
  deriving DecidableEq, Inhabited

structure Entry where
  epoch : Nat
  root : Nat
  origin : Origin
  deriving DecidableEq, Inhabited

structure Head extends Entry where
  anchor : Option (Nat × Nat)
  count : Nat
  deriving DecidableEq, Inhabited

inductive Spent
  | verified (digest statement height index : Nat)
  | other
  deriving DecidableEq

structure Tables where
  row : RootGroup → Option Pools.StateRow
  history : RootGroup → List Entry
  heads : RootGroup → Option Head
  spent : RootGroup → Nat → Option Spent

def Entry.key (e : Entry) := (e.epoch,e.root)

def Origin.digest : Origin → Nat
  | .bootstrap d _ | .proof d .. => d
  | .other => 0

def Origin.valid : Origin → Bool
  | .bootstrap d h => d != 0 && h != 0
  | .proof d s h _ ep r => d != 0 && s != 0 && h != 0 && ep != 0 && r != 0
  | .other => false

def Entry.valid (e : Entry) := decide (0 < e.epoch ∧ e.epoch ≤ u64Max) && e.root != 0 && e.origin.valid

def Head.valid (h : Head) := h.toEntry.valid && decide (0 < h.count ∧ h.count ≤ u32Max) &&
  h.anchor.all fun (e,r) => decide (0 < e ∧ e < h.epoch) && r != 0

def child (d : Nat) (parent : Nat × Nat) (e : Entry) : Bool :=
  match e.origin with
  | .proof dig _ _ _ ep r => dig == d && (ep,r) == parent && e.epoch == ep+1 && decide (e.epoch ≤ u64Max)
  | _ => false

def chain (d emptyRoot : Nat) (anchor : Option (Nat × Nat)) : List Entry → Bool
  | [] => false
  | first :: rest =>
    (match first.origin with
     | .bootstrap digest _ => digest == d && anchor.isNone && first.key == (1,emptyRoot)
     | .proof .. => decide (1 < first.epoch) && anchor.any (fun a => child d a first && (a.1 != 1 || a.2 == emptyRoot))
     | .other => false) &&
    ((first :: rest).zip rest).all (fun (a,b) => child d a.key b)

def rowAt (t : Tables) (g : RootGroup) := (t.row g).getD ⟨0,default,0,0,0,none,[]⟩

def group (k : Pools.Kind) (pool : Nat) : RootGroup := ⟨k.protocol,.pool pool,.note⟩

def snapChecks (c : Hashes) (k : Pools.Kind) (pool cap : Nat) (t : Tables) : List (Bool × Err) :=
  let g := group k pool
  let row := rowAt t g
  let h := (t.heads g).getD default
  let hist := t.history g
  [(g.valid && cap != 0, .policy), ((t.row g).isSome, .notFound), (valid c row, .policy),
   (c.bootstrap k ⟨pool,row.reserve⟩ == some row.digest, .policy), ((t.heads g).isSome && h.valid, .policy),
   (decide (hist.length ≤ cap) && hist.all Entry.valid && decide ((hist.map Entry.epoch).Pairwise (· < ·)), .policy),
   (chain row.digest (empty c 32) h.anchor hist, .policy), (h.count == hist.length, .policy),
   (hist.getLast? == some h.toEntry && (row.epoch,row.root) == h.toEntry.key && h.origin.digest == row.digest, .policy)]

def retained (t : Tables) (g : RootGroup) (ep root : Nat) :=
  (t.history g).any (fun e => e.key == (ep,root))

def fromBootstrap (s : Pools.State) : Tables where
  row := s.pools
  history g := (s.history g).map fun e => ⟨e.epoch,e.root,.bootstrap e.provenance.digest e.provenance.height⟩
  heads g := (s.heads g).map fun h => ⟨⟨h.epoch,h.root,.bootstrap h.provenance.digest h.provenance.height⟩,h.anchor,h.count⟩
  spent g n := if (s.nullifiers g).contains n then some .other else none

theorem origin_has_no_spent (h : (Pools.exec k c a b).run w = .ok ((),out)) (n : Nat) :
    (fromBootstrap out.fam).spent (Pools.group k b) n = none := by
  obtain ⟨hv,rfl⟩ := (Pools.ok_iff ..).1 h
  have hvac := hv ((w.fam.pools (Pools.group k b)).isNone && (w.fam.history (Pools.group k b)).isEmpty &&
    (w.fam.nullifiers (Pools.group k b)).isEmpty,.policy) (by simp [Pools.checks])
  simp only [Bool.and_eq_true,List.isEmpty_iff] at hvac
  simp [fromBootstrap,Pools.after,hvac.2]

end Iroha.Isi.Privacy.Orchard
