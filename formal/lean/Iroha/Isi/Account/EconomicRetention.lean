import Iroha.Isi.Account.AliasDirectory

/-! The account guard in producer_finance/bindings.rs. The digest and exact World reads
are inputs. The authenticated owner census reconstructs the reverse counts at restore.
Neither unaccepted nominations nor quotes that lost the competition are obligations. -/
namespace Iroha.Isi.Account.EconomicRetention

structure Attempt where
  id : Nat
  /-- None for every non-economic proposal. -/
  proposer : Option AccountId
  /-- Citizenship-bond retention on the attempt at this cut. -/
  bound : AccountId → Bool

structure State where
  /-- The stored positive-count index. Presence alone blocks a rekey or removal. -/
  present : AccountId → Bool
  due : List Nat
  read : Nat → Option Attempt

def pending (s : State) (a : AccountId) (key : Nat) : Bool :=
  match s.read key with
  | none => true
  | some row => row.id != key || row.proposer.any (fun signer => signer == a || row.bound a)

def retained (s : State) (a : AccountId) : Bool :=
  s.present a || decide (s.due.length > 16) || s.due.any (pending s a)

theorem indexed {s : State} {a} (h : s.present a = true) : retained s a = true := by
  simp [retained,h]

theorem pending_signer {s : State} {a key row} (due : key ∈ s.due)
    (hit : s.read key = some row) (signer : row.proposer = some a) :
    retained s a = true := by
  have h : s.due.any (pending s a) = true :=
    List.any_eq_true.mpr ⟨key,due,by simp [pending,hit,signer]⟩
  simp [retained,h]

/-- Local subtraction precedes addition, with no saturation at either boundary. -/
def adjust (total before after : Nat) : Option Nat :=
  if before ≤ total ∧ total - before + after < 2^64 then some (total - before + after) else none

theorem other_owners_keep_their_hold {total before after n}
    (ok : adjust total before after = some n) (other : before < total) : 0 < n := by
  unfold adjust at ok
  split at ok
  · injection ok
    omega
  · contradiction

end Iroha.Isi.Account.EconomicRetention
