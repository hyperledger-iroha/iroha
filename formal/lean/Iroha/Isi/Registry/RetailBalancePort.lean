import Iroha.Isi.Registry.Backing

/-! The physical balance-assignment port used by retail_fee::set_balance on account reopening,
closing and controller rekey. This is a pure ledger projection of the missing operation.
The Rust owner also maintains metadata, holder indexes and its mutation counter. This
projection is not a new Prog primitive. The equalities identify the exact aggregate condition
needed to interpret the whole batch of assignments as a conserving Core operation. -/

namespace Iroha.Isi.Registry.RetailBalancePort

def write (l : Ledger) (k : AssetKey) (q : Nat) := l.setBal k (if q = 0 then none else some q)

def minorUnit := 10^26

def precheck (l : Ledger) (k : AssetKey) (n : UInt64) : Except Err Unit := do
  if n = 0 then return ()
  let some spec := l.spec k.definition | throw .notFound
  if !l.account k.account then throw .notFound
  if !spec.admits (n.toNat * minorUnit) then throw .spec
  if !(l.bal k).all spec.admits then throw .spec
  return ()

def assign (l : Ledger) (k : AssetKey) (n : UInt64) : Except Err Ledger := do
  precheck l k n
  return write l k (n.toNat * minorUnit)

theorem exact (l : Ledger) (k : AssetKey) (q : Nat) (j : AssetKey) :
    (write l k q).amount j = if j = k then q else l.amount j := by
  by_cases h : q = 0 <;> by_cases hj : j = k <;> simp [write,h,hj]

theorem total_write {ks : List AssetKey} (l : Ledger) (k : AssetKey) (q : Nat)
    (nd : ks.Nodup) (hk : k ∈ ks) (d : AssetDefId) :
    (write l k q).total d ks + (if k.definition = d then l.amount k else 0) =
      l.total d ks + (if k.definition = d then q else 0) := by
  by_cases hd : k.definition = d
  · simpa [hd,exact] using (Ledger.total_update (l := l) (l' := write l k q) hd nd hk
      (fun j _ other _ => by simp [exact,other]))
  · have frame : (write l k q).total d ks = l.total d ks := Ledger.total_congr
      (fun j _ hj => by have ne : j ≠ k := fun h => hd (h ▸ hj); simp [exact, ne])
    simp [frame,hd]

/-- Gross assigned and overwritten quantities count repeated writes at their actual prior value. -/
def batch (l : Ledger) : List (AssetKey × Nat) → Ledger
  | [] => l
  | (k,q) :: rest => batch (write l k q) rest

def overwritten (d : AssetDefId) (l : Ledger) : List (AssetKey × Nat) → Nat
  | [] => 0
  | (k,q) :: rest => (if k.definition = d then l.amount k else 0) + overwritten d (write l k q) rest

def assigned (d : AssetDefId) (xs : List (AssetKey × Nat)) :=
  (xs.map (fun (k,q) => if k.definition = d then q else 0)).sum

theorem batch_accounting {ks : List AssetKey} (nd : ks.Nodup) (xs : List (AssetKey × Nat))
    (covered : ∀ e ∈ xs, e.1 ∈ ks) (l : Ledger) (d : AssetDefId) :
    (batch l xs).total d ks + overwritten d l xs = l.total d ks + assigned d xs := by
  induction xs generalizing l with
  | nil => simp [batch,overwritten,assigned]
  | cons x xs ih =>
    rcases x with ⟨k,q⟩
    have head := total_write l k q nd (covered _ List.mem_cons_self) d
    have tail := ih (fun e he => covered e (List.mem_cons_of_mem _ he)) (write l k q)
    simp only [batch,overwritten,assigned,List.map_cons,List.sum_cons] at *
    omega

theorem batch_supply (xs : List (AssetKey × Nat)) (l : Ledger) :
    (batch l xs).supply = l.supply := by
  induction xs generalizing l with
  | nil => rfl
  | cons x xs ih => exact ih (write l x.1 x.2)

theorem totals_backed_iff {ks : List AssetKey} (nd : ks.Nodup) (xs : List (AssetKey × Nat))
    (covered : ∀ e ∈ xs, e.1 ∈ ks) (l : Ledger) (d : AssetDefId)
    (backed : l.total d ks = l.supply d) :
    (batch l xs).total d ks = (batch l xs).supply d ↔ assigned d xs = overwritten d l xs := by
  have h := batch_accounting nd xs covered l d
  rw [batch_supply, ← backed]
  omega

end Iroha.Isi.Registry.RetailBalancePort
