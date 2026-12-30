import Iroha.Isi.Account.RekeyBalances

/-!
# Destination stability across maintenance transfers

The gap between `assets_to_move` preflight and rekey writes includes
`retail_fee::prepare_rekey`. Positive balance assignments in `retail_fee::set_balance`
require the recipient account in `precheck_quantity_balance_assignment`. Zero assignments
delete the row. Here every collection is a Core move. The theorem is quantified over any
number, order and amounts of collections. Computing which fees are due is outside this
ledger projection.
-/

namespace Iroha.Isi.Account.Rekey

private theorem move_frame_entry {l l' : Ledger} {s t k : AssetKey} {q : Nat}
    (h : l.move s t q = .ok l') (hs : k ≠ s) (ht : k ≠ t) : l'.bal k = l.bal k := by
  unfold Ledger.move at h
  iterate 7
    split at h
    · cases h
  by_cases heq : s = t
  · simp only [if_pos heq] at h
    split at h; · cases h
    split at h; · cases h
    cases h; simp [Ledger.setBal, ht]
  · simp only [if_neg heq] at h
    split at h; · cases h
    split at h; · cases h
    cases h; simp [Ledger.setBal, Ledger.setDebited, hs, ht]

/-- Even a zero-valued entry cannot be created for an absent account by a successful transfer. -/
theorem move_preserves_absent {l l' : Ledger} {s t k : AssetKey} {q : Nat}
    (h : l.move s t q = .ok l') (ha : l.account k.account = false) (hk : l.bal k = none) :
    l'.account k.account = false ∧ l'.bal k = none := by
  obtain ⟨_,_,hs,ht,_,_,_,ha',_⟩ := Ledger.move_ok h
  refine ⟨ha' ▸ ha, (move_frame_entry h ?_ ?_).trans hk⟩
  · intro e; rw [← e,hk] at hs; cases hs
  · intro e; rw [← e,ha] at ht; cases ht

inductive Collections : Ledger → Ledger → Prop where
  | start : Collections l l
  | collect : Collections l m → m.move s t q = .ok z → Collections l z

theorem Collections.absent_destination {l m : Ledger} (steps : Collections l m)
    (k : AssetKey) (ha : l.account k.account = false) (hk : l.bal k = none) :
    m.account k.account = false ∧ m.bal k = none := by
  induction steps with
  | start => exact ⟨ha,hk⟩
  | collect _ h ih => exact move_preserves_absent h ih.1 ih.2

theorem after_collections_move_exact (before : Ledger) (src dst : AccountId) (hne : src ≠ dst)
    (snap : Snapshot before src) (w : World σ) (steps : Collections before w.ledger)
    (ha : before.account dst = false) (clear : ∀ p ∈ snap.rows, before.bal (p.key dst) = none) :
    ∃ z, (relocateRows src dst snap.rows).run w = .ok ((), z) ∧
      ∀ (p : Partition), (before.bal (p.key src)).isSome →
        z.ledger.bal (p.key src) = none ∧ z.ledger.bal (p.key dst) = w.ledger.bal (p.key src) := by
  apply every_snapshot_balance before src dst hne snap w clear
  intro p hp
  rw [clear p hp]
  exact (steps.absent_destination (p.key dst) ha (clear p hp)).2

end Iroha.Isi.Account.Rekey
