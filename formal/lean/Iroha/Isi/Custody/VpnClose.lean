import Iroha.Isi.Custody.VpnBatch

/-! Exact VPN refund and settlement sequencing on the balance projection, including revalidation
of the retained evidence and the immutable opening at publication. -/
namespace Iroha.Isi.Custody.Vpn

def Storable (c : Crypto) (s : State) (r : Record) : Prop :=
  quoteProjection c r = true ∧ statusProjection c r = true ∧ claimsFree s r = true ∧
    (s.leases r.lease).all (transition · r) = true

def refundLeg (r : Record) : Leg := ⟨r.custody,r.client,r.asset,r.fee⟩

def refundActive (ctx : Context) (a : AccountId) (r : Record) : Prog State Unit := do
  require (r.status == .active) .policy
  require (deadline r ≤ ctx.now.toNat) .policy
  batch ctx .refund r.lease a [refundLeg r]
  store ctx.crypto (refundRecord r ctx.now)

def Refunded (ctx : Context) (a : AccountId) (r : Record) (w w' : World State) : Prop :=
  r.status = .active ∧ deadline r ≤ ctx.now.toNat ∧
  ∃ l, BatchResult ctx .refund r.lease a [refundLeg r] w l ∧
    Storable ctx.crypto w.fam (refundRecord r ctx.now) ∧
    w' = {w with ledger := l, fam := write w.fam (refundRecord r ctx.now)}

theorem refundActive_ok {ctx a r w w'} {u : Unit} :
    (refundActive ctx a r).run w = .ok (u,w') ↔ Refunded ctx a r w w' := by
  isi_ok [refundActive, Refunded, batch_ok, store_ok, Storable]; grind

theorem refundActive_within {ctx a r e} (hm : e.moves = true) (hf : e.fam = true) :
    (refundActive ctx a r).Within e := by unfold refundActive; effects [batch_within hm,store_within hf]

def refund (ctx : Context) (a : AccountId) (lease : Nat) : Prog State Unit := do
  let w ← view
  let r ← expect (w.fam.leases lease) .notFound
  refundActive ctx a r

theorem refund_ok (ctx a lease w w') : (refund ctx a lease).run w = .ok ((),w') ↔
    ∃ r, w.fam.leases lease = some r ∧ Refunded ctx a r w w' := by
  isi_ok [refund, refundActive_ok]

theorem refund_within (ctx a lease) : (refund ctx a lease).Within Effects.transfers := by
  unfold refund; effects [refundActive_within rfl rfl]

def payouts (r : Record) (earned rest : Nat) : List Leg :=
  (if earned = 0 then [] else [⟨r.custody,r.operator,r.asset,earned⟩]) ++
  (if rest = 0 then [] else [⟨r.custody,r.client,r.asset,rest⟩])

theorem payouts_sum (r : Record) (earned rest : Nat) :
    ((payouts r earned rest).map Leg.amount).sum = earned + rest := by
  by_cases h : earned = 0 <;> by_cases j : rest = 0 <;> simp [payouts, h, j]

def settle (ctx : Context) (a : AccountId) (lease : Nat) (p : Receipt) (v : Voucher) : Prog State Unit := do
  let w ← view
  let r ← expect (w.fam.leases lease) .notFound
  require (r.status == .active) .policy
  require (r.operator == a) .unauthorized
  require (ctx.now.toNat < deadline r) .policy
  require (p.ended ≤ ctx.now && v.issued ≤ ctx.now) .policy
  let earned ← expect (verifyEvidence ctx.crypto r p v) .verification
  let rest ← expect (checkedSub r.fee earned) .arithmetic
  batch ctx .settlement r.lease a (payouts r earned rest)
  store ctx.crypto (settleRecord ctx.crypto r p v earned rest ctx.now)

def Settled (ctx : Context) (a : AccountId) (lease : Nat) (p : Receipt) (v : Voucher)
    (w w' : World State) : Prop :=
  ∃ r, w.fam.leases lease = some r ∧ r.status = .active ∧ r.operator = a ∧
    ctx.now.toNat < deadline r ∧ p.ended ≤ ctx.now ∧ v.issued ≤ ctx.now ∧
    ∃ earned rest, verifyEvidence ctx.crypto r p v = some earned ∧ checkedSub r.fee earned = some rest ∧
      ∃ l, BatchResult ctx .settlement r.lease a (payouts r earned rest) w l ∧
        let row := settleRecord ctx.crypto r p v earned rest ctx.now
        Storable ctx.crypto w.fam row ∧ w' = {w with ledger := l, fam := write w.fam row}

theorem settle_ok (ctx a lease p v w w') : (settle ctx a lease p v).run w = .ok ((),w') ↔
    Settled ctx a lease p v w w' := by
  isi_ok [settle, Settled, batch_ok, store_ok, Storable]; grind

theorem settle_within (ctx a lease p v) : (settle ctx a lease p v).Within Effects.transfers := by
  unfold settle; effects [batch_within rfl,store_within rfl]

theorem settle_authority_and_fee {ctx a lease p v w w'} (h : (settle ctx a lease p v).run w = .ok ((),w')) :
    ∃ r row, w.fam.leases lease = some r ∧ r.operator = a ∧ w'.fam.leases r.lease = some row ∧
      row.status = .settled ∧ row.earned + row.refunded = r.fee ∧
      ((payouts r row.earned row.refunded).map Leg.amount).sum = r.fee := by
  obtain ⟨r,hr,_,ha,_,_,_,e,t,_,ht,l,_,_,rfl⟩ := (settle_ok ..).1 h
  have hs := fee_split ht
  exact ⟨r,settleRecord ctx.crypto r p v e t ctx.now,hr,ha,
    by simp [write_leases, settleRecord],rfl,hs,(payouts_sum r e t).trans hs⟩

theorem refund_returns_fee {ctx a lease w w'} (h : (refund ctx a lease).run w = .ok ((),w')) :
    ∃ r row, w.fam.leases lease = some r ∧ w'.fam.leases r.lease = some row ∧ row.status = .refunded ∧
      (refundLeg r).dst = r.client ∧ (refundLeg r).amount = r.fee ∧ row.refunded = r.fee := by
  obtain ⟨r,hr,_,_,_,_,_,rfl⟩ := (refund_ok ..).1 h
  exact ⟨r,refundRecord r ctx.now,hr,by simp [write_leases, refundRecord],rfl,rfl,rfl,rfl⟩

end Iroha.Isi.Custody.Vpn
