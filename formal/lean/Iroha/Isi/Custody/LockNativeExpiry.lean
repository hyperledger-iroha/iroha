import Iroha.Isi.Custody.LockNative
import Iroha.Isi.Custody.LockNativeFixture

/-! A full typed ordinary expiry has a successful execution for every signing identity.
The expired lock has one unit of principal, one custody row, and an ordinary transaction
reservation with sufficient transcript quota. -/
namespace Iroha.Isi.Custody.Locks.Native

private def expired : Escrow.Row :=
  {id := 7, seller := ⟨1⟩, buyer := some ⟨3⟩, definition := ⟨0⟩, amount := 1,
   custody := ⟨2⟩, status := .locked, kind := .lock, remaining := 1,
   expires := some 9, created := 0}

private def fixture (base : World State) : World State := Id.run do
  let e := base.fam.native.escrow
  let tables := {e.tables with
    rows := fun k => if k = 7 then some expired else none
    rowKeys := [7]
    incarnation := fun _ => none
    sellerIndex := fun a => if a = ⟨1⟩ then [7] else []
    buyerIndex := fun a k => a == (⟨3⟩ : AccountId) && k == 7
    statusIndex := fun status k => status == .locked && k == 7}
  let e := {e with
    tables
    controls := fun _ => none
    captures := fun _ => none
    context := {e.context with runtime := {e.context.runtime with serviceCatalog := fun _ => some none}}}
  let n := NumericFixture.numeric base.fam.native.numeric 9 []
  let codec := {base.fam.native.codec with encRetained := fun _ _ _ _ _ _ => some [1]}
  let fam := {base.fam with
    native := ⟨e,n,codec⟩
    orderMarker := fun _ => none
    channelMarker := fun _ => none
    pinned := fun _ => false}
  return ⟨NumericFixture.ledger,⟨fun _ => [],fun _ => [],fun _ => none⟩,fam⟩

private def refunded (s : Except Err (Unit × World State)) : Bool :=
  match s with
  | .error _ => false
  | .ok (_,v) =>
    (v.fam.native.escrow.tables.rows 7).any (fun r => r.status == .expired && r.remaining == 0) &&
    v.ledger.amount (Escrow.sourceKey expired expired.seller) == 1

set_option exponentiation.threshold 1024 in
set_option maxRecDepth 20000 in
set_option maxHeartbeats 400000 in
theorem expire_permissionless (a : AccountId) (base : World State) :
    ∃ w v, w.authz.direct a = [] ∧ w.authz.roles a = [] ∧
      (mutate a .ordinary 7 .expire).run w = .ok ((),v) ∧
      v.ledger.amount ⟨⟨1⟩,⟨0⟩,.global⟩ = 1 := by
  let w := fixture base
  have ok : refunded ((mutate a .ordinary 7 .expire).run w) = true := by
    with_unfolding_all rfl
  cases hs : (mutate a .ordinary 7 .expire).run w with
  | error e => simp [hs,refunded] at ok
  | ok pair =>
    obtain ⟨u,v⟩ := pair
    cases u
    refine ⟨w,v,rfl,rfl,hs,?_⟩
    simp only [hs,refunded,Bool.and_eq_true,beq_iff_eq] at ok
    exact ok.2

end Iroha.Isi.Custody.Locks.Native
