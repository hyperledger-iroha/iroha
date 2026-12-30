import Iroha.Core.Catalog

/-!
Numeric suffix of account teardown in `Unregister<Account>`, after the retail closing settlement,
retention checks and permission cleanup. The Rust implementation snapshots the authoritative
`assets_in_account_iter` range and passes each full stored quantity to
`remove_account_asset_with_quantity_candidate`. Its synchronous quantity transition reduces
the total and deletes the balance. This module isolates the ledger projection. The complete
instruction also writes indexes, metadata, permissions, other objects and retail settlement.
-/

namespace Iroha.Isi.Registry.Teardown

/-- Exact ledger after removing a present balance of q units. -/
def eraseBalance (l : Ledger) (k : AssetKey) (q : Nat) :=
  (l.setBal k none).setSupply k.definition (l.supply k.definition - q)

theorem burn_full (l : Ledger) (k : AssetKey) (q : Nat) (present : l.bal k = some q) (l' : Ledger) :
    l.burn k q = .ok l' ↔
      (∃ spec, l.spec k.definition = some spec ∧ spec.admits q = true ∧
        spec.admits (l.supply k.definition) = true) ∧
      q ≤ l.supply k.definition ∧ representable (l.supply k.definition - q) = true ∧
      l' = eraseBalance l k q := by
  cases hs : l.spec k.definition with
  | none => simp [Ledger.burn, hs]
  | some spec =>
    by_cases hq : spec.admits q = true
    · by_cases ht : spec.admits (l.supply k.definition) = true
      · by_cases hle : q ≤ l.supply k.definition
        · cases hr : representable (l.supply k.definition - q) <;>
            simp [Ledger.burn, hs, hq, present, checkedSub, representable_zero,
              ht, hle, hr, Ledger.setDebited, eraseBalance] <;> exact eq_comm
        · simp [Ledger.burn, hs, hq, present, checkedSub, representable_zero, ht, hle]
      · simp [Ledger.burn, hs, hq, present, checkedSub, representable_zero, ht]
    · simp [Ledger.burn, hs, hq]

/-- The absent-asset branch has only a metadata effect. -/
def removeOne (k : AssetKey) : Prog σ Unit := do
  let w ← view
  match w.ledger.bal k with
  | none => pure ()
  | some q => burn k q

def Removed (l : Ledger) (k : AssetKey) : Prop :=
  match l.bal k with
  | none => True
  | some q =>
    (∃ spec, l.spec k.definition = some spec ∧ spec.admits q = true ∧
      spec.admits (l.supply k.definition) = true) ∧
    q ≤ l.supply k.definition ∧ representable (l.supply k.definition - q) = true

def afterOne (l : Ledger) (k : AssetKey) : Ledger :=
  match l.bal k with
  | none => l
  | some q => eraseBalance l k q

theorem removeOne_ok (k : AssetKey) (w w' : World σ) {u : Unit} :
    (removeOne k).run w = .ok (u,w') ↔ Removed w.ledger k ∧ w' = {w with ledger := afterOne w.ledger k} := by
  cases u
  cases h : w.ledger.bal k with
  | none => isi_ok [removeOne, Removed, afterOne, h]
  | some q =>
    isi_ok [removeOne, Removed, afterOne, h, burn_full _ _ _ h]

theorem one_bal (l : Ledger) (k j : AssetKey) :
    (afterOne l k).bal j = if j = k then none else l.bal j := by
  cases h : l.bal k <;> by_cases he : j = k <;>
    simp [afterOne, eraseBalance, Ledger.setSupply, Ledger.setBal, h, he]

theorem one_supply (l : Ledger) (k : AssetKey) (d : AssetDefId) (h : Removed l k) :
    (afterOne l k).supply d + (if k.definition = d then l.amount k else 0) = l.supply d := by
  cases hp : l.bal k with
  | none => simp [afterOne, hp, Ledger.amount]
  | some q =>
    simp only [Removed, hp] at h
    have hq := h.2.1
    by_cases hd : k.definition = d
    · subst d
      simp [afterOne, hp, eraseBalance, Ledger.setSupply, Ledger.amount]; omega
    · simp [afterOne, hp, eraseBalance, Ledger.setSupply, Ledger.setBal, hd, Ne.symm hd]

def removeKeys : List AssetKey → Prog σ Unit
  | [] => pure ()
  | k :: ks => do removeOne k; removeKeys ks

def CanRemove : List AssetKey → Ledger → Prop
  | [], _ => True
  | k :: ks, l => Removed l k ∧ CanRemove ks (afterOne l k)

def afterKeys (ks : List AssetKey) (l : Ledger) : Ledger := ks.foldl afterOne l

theorem removeKeys_ok (ks : List AssetKey) (w w' : World σ) {u : Unit} :
    (removeKeys ks).run w = .ok (u,w') ↔ CanRemove ks w.ledger ∧ w' = { w with ledger := afterKeys ks w.ledger } := by
  cases u
  induction ks generalizing w with
  | nil => isi_ok [removeKeys, CanRemove, afterKeys, List.foldl]
  | cons k ks ih => isi_ok [removeKeys, removeOne_ok, ih, CanRemove, afterKeys, List.foldl]

/-- Supply falls by the sum held in exactly the removed rows, for each definition separately. -/
theorem exact_supply (ks : List AssetKey) (l : Ledger) (d : AssetDefId)
    (nd : ks.Nodup) (g : CanRemove ks l) :
    (afterKeys ks l).supply d + l.total d ks = l.supply d := by
  induction ks generalizing l with
  | nil => simp [afterKeys, Ledger.total]
  | cons k ks ih =>
    have nd' := List.nodup_cons.1 nd
    have one := one_supply l k d g.1
    have rest := ih (afterOne l k) nd'.2 g.2
    have frame : (afterOne l k).total d ks = l.total d ks :=
      Ledger.total_congr (fun j hj _ => by
        have ne : j ≠ k := fun e => nd'.1 (e ▸ hj)
        simp [Ledger.amount, one_bal, ne])
    rw [frame] at rest
    change (afterKeys ks (afterOne l k)).supply d + (_ + _) = _
    omega

theorem exact_bal (ks : List AssetKey) (l : Ledger) (j : AssetKey) :
    (afterKeys ks l).bal j = if j ∈ ks then none else l.bal j := by
  induction ks generalizing l with
  | nil => simp [afterKeys]
  | cons k ks ih =>
    change (afterKeys ks (afterOne l k)).bal j = _
    rw [ih, one_bal]
    by_cases hk : j = k <;> by_cases hm : j ∈ ks <;> simp [hk, hm]

/-- Registering this projection alone as the entire unregister handler would omit its guards.
The `allKeys` argument represents enumeration of a finite `assets` table in storage order. -/
def accountBalances (a : AccountId) (allKeys : List AssetKey) : Prog σ Unit :=
  removeKeys (allKeys.filter (fun k => k.account == a))

theorem account_balance_conservation {a allKeys} {w w' : World σ}
    (h : (accountBalances a allKeys).run w = .ok ((),w')) (nd : allKeys.Nodup)
    (d : AssetDefId) :
    w'.ledger.supply d + w.ledger.total d (allKeys.filter (fun k => k.account == a)) = w.ledger.supply d := by
  obtain ⟨g,rfl⟩ := (removeKeys_ok ..).1 h
  exact exact_supply _ _ _ (nd.filter _) g

theorem account_balance_frame {a allKeys} {w w' : World σ}
    (h : (accountBalances a allKeys).run w = .ok ((),w'))
    (complete : ∀ k, (w.ledger.bal k).isSome → k ∈ allKeys) (j : AssetKey) :
    w'.ledger.bal j = if j.account = a then none else w.ledger.bal j := by
  obtain ⟨_,rfl⟩ := (removeKeys_ok ..).1 h
  rw [exact_bal]
  by_cases own : j.account = a
  · cases hb : w.ledger.bal j with
    | none => simp [own]
    | some q => simp [own, complete j (by simp [hb])]
  · simp [own]

theorem one_backed {l : Ledger} {k : AssetKey} {keys : List AssetKey}
    (g : Removed l k) (nd : keys.Nodup) (hk : k ∈ keys) (hb : l.Backed keys) :
    (afterOne l k).Backed keys := by
  cases hp : l.bal k with
  | none => simpa [afterOne, hp] using hb
  | some q =>
    simp only [Removed, hp] at g
    have ok : (LedgerEvent.burn k q).apply l = .ok (eraseBalance l k q) :=
      (burn_full _ _ _ hp _).2 ⟨g.1, g.2.1, g.2.2, rfl⟩
    simpa [afterOne, hp] using
      (apply_backed ok nd (fun j hj => by simp [LedgerEvent.touched] at hj; exact hj ▸ hk) hb)

theorem keys_backed {l : Ledger} {ks keys : List AssetKey} (g : CanRemove ks l)
    (nd : keys.Nodup) (sub : ∀ k ∈ ks, k ∈ keys) (hb : l.Backed keys) :
    (afterKeys ks l).Backed keys := by
  induction ks generalizing l with
  | nil => exact hb
  | cons k ks ih =>
    exact ih g.2 (fun j hj => sub j (List.mem_cons_of_mem _ hj))
      (one_backed g.1 nd (sub k List.mem_cons_self) hb)

/-- For an account's balance-deletion loop, backing needs only the enumerated table's
uniqueness and initial backing. No assumption about the event trace is needed. -/
theorem account_backed {a allKeys} {w w' : World σ}
    (h : (accountBalances a allKeys).run w = .ok ((),w')) (nd : allKeys.Nodup)
    (hb : w.ledger.Backed allKeys) : w'.ledger.Backed allKeys := by
  obtain ⟨g,rfl⟩ := (removeKeys_ok ..).1 h
  exact keys_backed g nd (fun _ hk => (List.mem_filter.1 hk).1) hb

end Iroha.Isi.Registry.Teardown
