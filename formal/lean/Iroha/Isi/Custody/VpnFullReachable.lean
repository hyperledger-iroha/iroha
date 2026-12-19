import Iroha.Isi.Custody.VpnFullOpen

/-! Histories of all three VPN instructions running their complete numeric batches. An opening
may automatically refund older leases before charging the new quote. Every such refund is
included in the lease-table write history used by these theorems. -/
namespace Iroha.Isi.Custody.Vpn.Full

inductive Step : World Tables → World Tables → Prop where
  | opened (h : (openLease c ctx a q).run w = .ok ((),v)) : Step w v
  | settled (h : (settle c ctx a lease p voucher).run w = .ok ((),v)) : Step w v
  | refunded (h : (refund c ctx a lease).run w = .ok ((),v)) : Step w v

theorem Step.writes {w v} (h : Step w v) : Vpn.Writes w.fam.localTables v.fam.localTables := by
  cases h with
  | opened h => exact open_writes h
  | settled h => exact settle_writes h
  | refunded h => exact refund_writes h

inductive Reachable (w : World Tables) : World Tables → Prop where
  | initial : Reachable w w
  | next {u v} : Reachable w u → Step u v → Reachable w v

theorem Reachable.writes {w v} (h : Reachable w v) : Vpn.Writes w.fam.localTables v.fam.localTables := by
  induction h with
  | initial => exact .refl
  | next _ s ih => exact ih.trans s.writes

theorem Reachable.accounted {w v} (h : Reachable w v) (initial : WellAccounted w.fam.localTables) :
    WellAccounted v.fam.localTables := h.writes.accounted initial

theorem Reachable.empty_accounted {w v} (h : Reachable w v)
    (empty : ∀ key, w.fam.localTables.leases key = none) : WellAccounted v.fam.localTables :=
  h.accounted (by intro key rec hr; rw [empty] at hr; contradiction)

theorem Reachable.terminal_final {w v id rec} (h : Reachable w v)
    (read : w.fam.localTables.leases id = some rec) (terminal : rec.status ≠ .active) :
    v.fam.localTables.leases id = some rec := h.writes.final read terminal

/-- Every row that has reached either terminal status pays its earned amount plus the refund
exactly equal to the quoted fee. This includes automatic expiry cleanup inside openLease. -/
theorem Reachable.terminal_budget {w v id rec} (h : Reachable w v)
    (initial : WellAccounted w.fam.localTables) (read : v.fam.localTables.leases id = some rec)
    (terminal : rec.status ≠ .active) : rec.earned + rec.refunded = rec.fee := by
  simpa [Accounted,terminal] using h.accounted initial id rec read

theorem Reachable.conserves_supply {w v} (h : Reachable w v) : v.ledger.supply = w.ledger.supply := by
  induction h with
  | initial => rfl
  | next _ s ih =>
    apply Eq.trans _ ih
    cases s with
    | opened h => exact (open_within ..).supply_eq rfl rfl rfl h
    | settled h => exact (settle_within ..).supply_eq rfl rfl rfl h
    | refunded h => exact (refund_within ..).supply_eq rfl rfl rfl h

end Iroha.Isi.Custody.Vpn.Full
