import Iroha.Isi.Custody.VpnOpen

/-! Complete histories of projected VPN opens (including their automatic refunds), settlements and
public refunds. Every terminal row accounts for the nominal deposit and is permanently retained. -/
namespace Iroha.Isi.Custody.Vpn

inductive Writes (s : State) : State → Prop where
  | refl : Writes s s
  | storeRow {c r t} : Writes s t → Storable c t r → Writes s (write t r)

theorem Writes.trans {s t v} (h : Writes s t) (j : Writes t v) : Writes s v := by
  induction j with
  | refl => exact h
  | storeRow _ g ih => exact .storeRow ih g

theorem refund_writes {ctx a r w w'} (h : Refunded ctx a r w w') : Writes w.fam w'.fam := by
  obtain ⟨_,_,_,_,hs,rfl⟩ := h
  exact .storeRow .refl hs

theorem cleanup_writes {ctx a key w w'} (h : Cleaned ctx a key w w') : Writes w.fam w'.fam := by
  unfold Cleaned at h
  split at h
  · obtain ⟨_,_,hr⟩ := h; exact refund_writes hr
  · rw [h]; exact .refl

@[simp] theorem withCustody_fam (a w) : (withCustody a w).fam = w.fam := by
  unfold withCustody; split <;> rfl

theorem funded_writes {ctx a q w w'} (h : Funded ctx a q w w') : Writes w.fam w'.fam := by
  obtain ⟨_,_,_,_,_,_,_,hs,rfl⟩ := h
  simp only [withCustody_fam] at hs ⊢
  exact .storeRow .refl hs

inductive Step : World State → World State → Prop where
  | opening (h : (openLease ctx a q).run w = .ok ((),v)) : Step w v
  | settling (h : (settle ctx a lease p voucher).run w = .ok ((),v)) : Step w v
  | refunding (h : (refund ctx a lease).run w = .ok ((),v)) : Step w v

theorem step_writes {w v} (h : Step w v) : Writes w.fam v.fam := by
  cases h with
  | opening ho =>
    obtain ⟨_,_,_,_,_,_,_,hc,hc',hf⟩ := (open_ok ..).1 ho
    exact ((cleanup_writes hc).trans (cleanup_writes hc')).trans (funded_writes hf)
  | settling hs =>
    obtain ⟨r,hr,ha,ho,hd,hp,hv,e,t,he,ht,l,hb,hrow,hpost⟩ := (settle_ok ..).1 hs
    rw [hpost]
    exact .storeRow .refl hrow
  | refunding hr =>
    obtain ⟨_,_,h⟩ := (refund_ok ..).1 hr
    exact refund_writes h

theorem Writes.accounted {s t} (h : Writes s t) (hw : WellAccounted s) : WellAccounted t := by
  induction h with
  | refl => exact hw
  | storeRow _ hs ih =>
    intro key rec hrec
    rw [write_leases, put] at hrec
    split at hrec
    · cases hrec; exact projection_accounts hs.2.1
    · exact ih key rec hrec

theorem Writes.final {s t} (h : Writes s t) {id r} (hr : s.leases id = some r) (ht : r.status ≠ .active) :
    t.leases id = some r := by
  induction h with
  | refl => exact hr
  | storeRow _ hs ih =>
    rw [write_leases, put]
    split
    · rename_i eqid
      have tr := hs.2.2.2
      rw [← eqid, ih] at tr
      exact congrArg some (terminal_transition tr ht).symm
    · exact ih

inductive Reach (w : World State) : World State → Prop where
  | refl : Reach w w
  | next : Reach w v → Step v t → Reach w t

theorem reachable_writes {w v} (h : Reach w v) : Writes w.fam v.fam := by
  induction h with
  | refl => exact .refl
  | next _ hs ih => exact ih.trans (step_writes hs)

theorem reachable_accounted {w v} (h : Reach w v) (empty : ∀ key, w.fam.leases key = none) :
    WellAccounted v.fam :=
  (reachable_writes h).accounted (fun key _ hr => by rw [empty] at hr; contradiction)

theorem reachable_final {w v} (h : Reach w v) {id r} (hr : w.fam.leases id = some r)
    (ht : r.status ≠ .active) : v.fam.leases id = some r := (reachable_writes h).final hr ht

theorem reachable_supply {w v} (h : Reach w v) : v.ledger.supply = w.ledger.supply := by
  induction h with
  | refl => rfl
  | next _ step ih =>
    apply Eq.trans _ ih
    cases step with
    | opening ho => exact (open_within ..).supply_eq rfl rfl rfl ho
    | settling hs => exact (settle_within ..).supply_eq rfl rfl rfl hs
    | refunding hr => exact (refund_within ..).supply_eq rfl rfl rfl hr

end Iroha.Isi.Custody.Vpn
