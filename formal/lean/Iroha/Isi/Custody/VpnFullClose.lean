import Iroha.Isi.Custody.VpnFullBatch

/-! Retained VPN settlement and public refund with typed batch execution. The lease and its
indexes publish only after the full numeric batch succeeds. -/
namespace Iroha.Isi.Custody.Vpn.Full

def refundActive (c : Codec) (ctx : Context) (a : AccountId) (r : Record) : Prog Tables Unit := do
  require (r.status == .active) .policy
  require (deadline r ≤ ctx.now.toNat) .policy
  batch c ctx .refund r.lease a [refundLeg r]
  publish ctx.crypto (refundRecord r ctx.now)

def Refunded (c : Codec) (ctx : Context) (a : AccountId) (r : Record) (w v : World Tables) : Prop :=
  r.status = .active ∧ deadline r ≤ ctx.now.toNat ∧ ∃ m, Moved c ctx .refund r.lease a [refundLeg r] w m ∧
    Storable ctx.crypto m.fam.localTables (refundRecord r ctx.now) ∧ v = withRow m (refundRecord r ctx.now)

theorem refundActive_ok {c ctx a r w v} {u : Unit} :
    (refundActive c ctx a r).run w = .ok (u,v) ↔ Refunded c ctx a r w v := by
  isi_ok [refundActive,Refunded,batch_ok,publish_ok]

def refund (c : Codec) (ctx : Context) (a : AccountId) (lease : Nat) : Prog Tables Unit := do
  let w ← view
  let r ← expect (w.fam.localTables.leases lease) .notFound
  refundActive c (ambient ctx w) a r

theorem refund_ok (c ctx a lease w v) : (refund c ctx a lease).run w = .ok ((),v) ↔
    ∃ r, w.fam.localTables.leases lease = some r ∧ Refunded c (ambient ctx w) a r w v := by
  isi_ok [refund,refundActive_ok]

theorem refundActive_within (c ctx a r) : (refundActive c ctx a r).Within Effects.transfers := by
  unfold refundActive; effects [batch_within,publish_within rfl]

theorem refund_within (c ctx a lease) : (refund c ctx a lease).Within Effects.transfers := by
  unfold refund; effects [refundActive_within]

theorem refund_permissionless (c ctx lease w) (a : AccountId) (r : Record)
    (row : w.fam.localTables.leases lease = some r) (live : r.status = .active)
    (elapsed : deadline r ≤ (ambient ctx w).now.toNat) (m : World Tables)
    (numeric : Moved c (ambient ctx w) .refund r.lease a [refundLeg r] w m)
    (publishable : Storable ctx.crypto m.fam.localTables (refundRecord r (ambient ctx w).now)) :
    (refund c ctx a lease).run w = .ok ((),withRow m (refundRecord r (ambient ctx w).now)) :=
  (refund_ok ..).2 ⟨r,row,live,elapsed,m,numeric,publishable,rfl⟩

theorem refundActive_writes {c ctx a r w v} (h : Refunded c ctx a r w v) :
    Writes w.fam.localTables v.fam.localTables := by
  obtain ⟨_,_,m,hm,hs,rfl⟩ := h
  simp only [withRow]
  rw [← batch_frame hm]; exact .storeRow .refl hs

theorem refund_writes {c ctx a lease w v} (h : (refund c ctx a lease).run w = .ok ((),v)) :
    Writes w.fam.localTables v.fam.localTables := by
  obtain ⟨_,_,hr⟩ := (refund_ok ..).1 h; exact refundActive_writes hr

theorem refund_value {c ctx a lease w v} (h : (refund c ctx a lease).run w = .ok ((),v)) :
    ∃ r, w.fam.localTables.leases lease = some r ∧
      v.fam.localTables.leases r.lease = some (refundRecord r (ambient ctx w).now) ∧
      (refundLeg r).dst = r.client ∧ (refundLeg r).amount = r.fee ∧
      (refundRecord r (ambient ctx w).now).refunded = r.fee := by
  obtain ⟨r,hr,_,_,_,_,_,rfl⟩ := (refund_ok ..).1 h
  exact ⟨r,hr,by simp [withRow,write_leases,refundRecord],rfl,rfl,rfl⟩

def settle (c : Codec) (ctx : Context) (a : AccountId) (lease : Nat) (p : Receipt) (v : Voucher) : Prog Tables Unit := do
  let w ← view
  let ctx := ambient ctx w
  let r ← expect (w.fam.localTables.leases lease) .notFound
  require (r.status == .active) .policy
  require (r.operator == a) .unauthorized
  require (ctx.now.toNat < deadline r) .policy
  require (p.ended ≤ ctx.now && v.issued ≤ ctx.now) .policy
  let earned ← expect (verifyEvidence ctx.crypto r p v) .verification
  let rest ← expect (checkedSub r.fee earned) .arithmetic
  batch c ctx .settlement r.lease a (payouts r earned rest)
  publish ctx.crypto (settleRecord ctx.crypto r p v earned rest ctx.now)

def Settled (c : Codec) (ctx : Context) (a : AccountId) (lease : Nat) (p : Receipt) (v : Voucher) (w t : World Tables) : Prop :=
  ∃ r, w.fam.localTables.leases lease = some r ∧ r.status = .active ∧ r.operator = a ∧
    ctx.now.toNat < deadline r ∧ p.ended ≤ ctx.now ∧ v.issued ≤ ctx.now ∧
    ∃ earned rest, verifyEvidence ctx.crypto r p v = some earned ∧ checkedSub r.fee earned = some rest ∧
      ∃ m, Moved c ctx .settlement r.lease a (payouts r earned rest) w m ∧
        let row := settleRecord ctx.crypto r p v earned rest ctx.now
        Storable ctx.crypto m.fam.localTables row ∧ t = withRow m row

theorem settle_ok (c ctx a lease p v w t) : (settle c ctx a lease p v).run w = .ok ((),t) ↔
    Settled c (ambient ctx w) a lease p v w t := by
  isi_ok [settle,Settled,batch_ok,publish_ok]

theorem settle_within (c ctx a lease p v) : (settle c ctx a lease p v).Within Effects.transfers := by
  unfold settle; effects [batch_within,publish_within rfl]

theorem settle_writes {c ctx a lease p v w t} (h : (settle c ctx a lease p v).run w = .ok ((),t)) :
    Writes w.fam.localTables t.fam.localTables := by
  obtain ⟨_,_,_,_,_,_,_,_,_,_,_,m,hm,hs,rfl⟩ := (settle_ok ..).1 h
  simp only [withRow]
  rw [← batch_frame hm]; exact .storeRow .refl hs

theorem settle_authority {c ctx a lease p v w t} (h : (settle c ctx a lease p v).run w = .ok ((),t)) :
    ∃ r, w.fam.localTables.leases lease = some r ∧ r.operator = a := by
  obtain ⟨r,hr,_,ha,_⟩ := (settle_ok ..).1 h; exact ⟨r,hr,ha⟩

theorem settle_value {c ctx a lease p v w t} (h : (settle c ctx a lease p v).run w = .ok ((),t)) :
    ∃ r row, w.fam.localTables.leases lease = some r ∧ t.fam.localTables.leases r.lease = some row ∧
      row.status = .settled ∧ row.earned + row.refunded = r.fee ∧
      ((payouts r row.earned row.refunded).map Leg.amount).sum = r.fee := by
  obtain ⟨r,hr,_,_,_,_,_,e,n,_,hn,_,_,_,rfl⟩ := (settle_ok ..).1 h
  exact ⟨r,settleRecord (ambient ctx w).crypto r p v e n (ambient ctx w).now,hr,by simp [withRow,write_leases,settleRecord],rfl,fee_split hn,(payouts_sum r e n).trans (fee_split hn)⟩

end Iroha.Isi.Custody.Vpn.Full
