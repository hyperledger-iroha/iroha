import Iroha.Isi.Privacy.Pgc
import Iroha.Isi.Privacy.Submission

/-! The retained PGC history is ordered by epoch and root. The first row proves either the
original bootstrap or its exact pruned-prefix anchor. Every encrypted account is tied to the
provenance of the current head, including the action index for a payment. -/
namespace Iroha.Isi.Privacy.PgcSnapshot
open Pgc (Account InvariantRow)

inductive Origin
  | bootstrap (digest proof height : Nat)
  | payment (statement height index : Nat)
  deriving DecidableEq, Inhabited
inductive Provenance
  | bootstrap (digest proof height : Nat)
  | successor (statement height index parentEpoch parentRoot invariant : Nat)
  | other
  deriving DecidableEq, Inhabited

structure Entry where
  epoch : Nat
  root : Nat
  provenance : Provenance
  deriving DecidableEq, Inhabited

structure Head extends Entry where
  anchor : Option (Nat × Nat)
  count : Nat
  deriving DecidableEq, Inhabited

structure Tables where
  invariants : RootGroup → Option InvariantRow
  history : RootGroup → List Entry
  heads : RootGroup → Option Head
  accounts : RootGroup → List (Account × Nat × Origin)

structure Hashes where
  root : RootGroup → Nat → Nat → List Account → Option Nat
  invariant : RootGroup → InvariantRow → Option Nat
  point : Nat → Bool

def ofBootstrap (s : Pgc.State) : Tables where
  invariants := s.invariants
  accounts g := (s.accounts g).map fun (a,e,p) => (a,e,.bootstrap p.bootstrap p.proof p.height)
  history g := (s.roots g).map fun (e,r,p) => ⟨e,r,.bootstrap p.bootstrap p.proof p.height⟩
  heads g := (s.heads g).map fun (e,r,p,a,n) => ⟨⟨e,r,.bootstrap p.bootstrap p.proof p.height⟩,a,n⟩

def invAt (t : Tables) (g : RootGroup) := (t.invariants g).getD ⟨0,0,0,0⟩

def epochValid (n : Nat) := decide (0 < n ∧ n ≤ u64Max)
def Entry.key (e : Entry) := (e.epoch,e.root)

def origin : Provenance → Option Origin
  | .bootstrap b p h => some (.bootstrap b p h)
  | .successor d h i .. => some (.payment d h i)
  | .other => none

def Entry.valid (e : Entry) : Bool := epochValid e.epoch && e.root != 0 &&
  match e.provenance with
  | .bootstrap b p h => b != 0 && p != 0 && epochValid h
  | .successor d h i pe pr inv => d != 0 && epochValid h && decide (i ≤ u32Max) &&
    epochValid pe && pr != 0 && inv != 0
  | .other => false

def headValid (h : Head) : Bool :=
  h.toEntry.valid && decide (0 < h.count ∧ h.count ≤ u32Max) &&
  h.anchor.all (fun (n,r) => epochValid n && r != 0 && decide (n < h.epoch))

def link (inv : Nat) (parent : Nat × Nat) (e : Entry) : Bool :=
  match e.provenance with
  | .successor _ _ _ n r d => d == inv && (n,r) == parent && e.epoch == n+1 && decide (e.epoch ≤ u64Max)
  | _ => false

def chain (v : InvariantRow) (digest : Nat) (anchor : Option (Nat × Nat)) : List Entry → Bool
  | [] => false
  | first :: more =>
    (match first.provenance with
     | .bootstrap b p _ => anchor.isNone && first.epoch == 1 && first.root == v.root &&
         b == v.bootstrap && p == v.proof
     | .successor .. => anchor.any fun a => decide (1 < first.epoch) && link digest a first &&
         (a.1 != 1 || a.2 == v.root)
     | .other => false) &&
    ((first :: more).zip more).all (fun (a,b) => link digest a.key b)

def canonical (c : Hashes) (as : List Account) : Bool :=
  [16,32,64].contains as.length && decide ((as.map Account.key).Pairwise (· < ·)) &&
  as.all fun a => [a.key,a.left,a.right].all (fun x => x != 0 && c.point x)

def checks (c : Hashes) (t : Tables) (g : RootGroup) (cap : Nat) : List (Bool × Err) :=
  let v := invAt t g
  let h := (t.heads g).getD default
  let history := t.history g
  let accounts := t.accounts g
  let as := accounts.map Prod.fst
  [(g.valid && g.protocol == .pgc && cap != 0, .policy), ((t.invariants g).isSome, .notFound),
   (decide (0 < v.supply ∧ v.supply ≤ u32Max) && v.root != 0 && v.bootstrap != 0 && v.proof != 0, .policy),
   ((t.heads g).isSome && headValid h, .policy),
   (decide (history.length ≤ cap) && history.all Entry.valid &&
      decide ((history.map Entry.epoch).Pairwise (· < ·)), .policy),
   ((c.invariant g v).any (fun d => d != 0 && chain v d h.anchor history), .policy),
   (h.count == history.length && history.getLast? == some h.toEntry, .policy),
   (decide (accounts.length ≤ 64) && accounts.all (fun (_,ep,o) => ep == h.epoch && origin h.provenance == some o), .policy),
   ((match h.provenance with | .bootstrap b p _ => b == v.bootstrap && p == v.proof | _ => true), .policy),
   (canonical c as && c.root g h.epoch v.supply as == some h.root, .verification)]

theorem exact_history {c t g cap} (h : ∀ guard ∈ checks c t g cap, guard.1 = true) :
    ((t.heads g).getD default).count = (t.history g).length ∧
    (t.history g).getLast? = some ((t.heads g).getD default).toEntry := by
  have hv := h (_, .policy) (by simp only [checks, List.mem_cons, List.not_mem_nil, or_false]; exact Or.inr (Or.inr (Or.inr (Or.inr (Or.inr (Or.inr (Or.inl rfl)))))))
  simpa only [Bool.and_eq_true, beq_iff_eq] using hv

end Iroha.Isi.Privacy.PgcSnapshot
