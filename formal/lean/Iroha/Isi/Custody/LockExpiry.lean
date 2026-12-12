import Iroha.Isi.Custody.LockReachable

/-! An ordinary lock can be expired by an arbitrary submitter at the exact deadline.
The witness refunds one canonical quantity unit to the original payer. -/

namespace Iroha.Isi.Custody.Locks

private def expiredRow : Escrow.Row :=
  { id := 7, seller := ⟨1⟩, buyer := some ⟨3⟩, definition := ⟨0⟩, amount := 1, custody := ⟨2⟩,
    status := .locked, kind := .lock, remaining := 1, expires := some 9, created := 0 }

private def expiryState (base : World State) : World State :=
  let s := base.fam.escrow
  let tab := {s.tables with
    rows := fun id => if id = 7 then some expiredRow else none
    sellerIndex := fun a => if a = ⟨1⟩ then [7] else []
    buyerIndex := fun a i => a == (⟨3⟩ : AccountId) && i == 7
    statusIndex := fun st i => st == .locked && i == 7
    incarnation := fun _ => none}
  let runtime := {s.context.runtime with serviceCatalog := fun _ => some none}
  let ctx := {s.context with
    now := 9
    kernel := ⟨fun _ _ _ => some (.global,.global), fun _ _ _ _ => true⟩
    runtime := runtime
    retainedEncoding := fun _ _ _ _ _ _ => true}
  let e := {s with tables := tab, context := ctx, controls := fun _ => none, captures := fun _ => none}
  let l : Ledger := ⟨fun _ => some ⟨none⟩, fun k => if k = Escrow.sourceKey expiredRow ⟨2⟩ then some 1 else none,
    fun d => if d = ⟨0⟩ then 1 else 0, fun _ => true⟩
  ⟨l,⟨fun _ => [],fun _ => [],fun _ => none⟩,
    {base.fam with escrow := e, orderMarker := fun _ => none, channelMarker := fun _ => none
                   pinned := fun _ => false}⟩

/-- Both parties and every third party obtain the same successful expired-row successor with no grants. -/
theorem expire_permissionless (a : AccountId) (base : World State) :
    ∃ w w' r, w.authz.direct a = [] ∧ w.authz.roles a = [] ∧
      (mutate a .ordinary 7 .expire).run w = .ok ((),w') ∧
      rows w' 7 = some r ∧ r.status = .expired ∧ r.remaining = 0 ∧
      w'.ledger.amount (Escrow.sourceKey r r.seller) = 1 := by
  let w := expiryState base
  let leg : Leg := ⟨⟨2⟩,⟨1⟩,1,"NativeEscrowReturn"⟩
  let p : Plan := ⟨expiredRow,[leg]⟩
  let r : Escrow.Row := {expiredRow with remaining := 0, status := .expired, closed := some 9}
  let l := ((w.ledger.setDebited (Escrow.sourceKey expiredRow ⟨2⟩) 0).setBal
    (Escrow.sourceKey expiredRow ⟨1⟩) (some 1))
  let s := {w.fam with escrow := {w.fam.escrow with
    tables := Escrow.publish w.fam.escrow.tables r w.fam.escrow.tables.scopes
    captures := Escrow.put w.fam.escrow.captures r.id none}}
  have hplan : plan w.fam w.ledger a .ordinary 7 .expire = some p := by rfl
  have hm : Moved w.fam.escrow.context.kernel expiredRow.definition [leg] w.ledger l := by
    refine ⟨l,⟨by decide,.global,.global,rfl,rfl,?_⟩,rfl⟩
    have h1 : representable 1 = true := by decide +kernel
    simp [w,expiryState,expiredRow,leg,l,Ledger.move,Escrow.sourceKey,NumericSpec.admits,
      checkedAdd,checkedSub,h1,representable_zero,Ledger.amount]
  have hs : writeRow w.fam r = some s := by rfl
  refine ⟨w,⟨l,w.authz,s⟩,r,rfl,rfl,mutate_ok.mpr ⟨p,hplan,l,hm,r,rfl,s,hs,rfl⟩,?_,rfl,rfl,?_⟩
  · rfl
  · rfl

end Iroha.Isi.Custody.Locks
