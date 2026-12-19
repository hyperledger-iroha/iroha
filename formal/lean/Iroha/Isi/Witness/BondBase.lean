import Iroha.Core.Witness
import Iroha.Isi.Finance.BondTerms
import Iroha.Isi.Finance.BondRegister
import Iroha.Isi.Finance.BondServicing
import Iroha.Isi.Finance.BondRecordPage

/-! Shared fixture of the bond witnesses: issuer 1, paying agent 2, a prospective agent 3, a holder 4
and the derived vault 5. Bond definition 100 has whole-unit precision and the payment asset 101 is
unrestricted. The issuer holds the whole supply of 10 bond units (a unit is `10^28` counts).
`terms` is a valid zero-coupon bond; `couponTerms` is a semi-annual coupon bond with an issuer call. -/

namespace Iroha.Isi.Witness.Bond
open Iroha.Isi.Finance.Bond

def U : Nat := 10 ^ 28
def issuer : AccountId := ⟨1⟩
def agent : AccountId := ⟨2⟩
def newAgent : AccountId := ⟨3⟩
def holder : AccountId := ⟨4⟩
def vault : AccountId := ⟨5⟩
def d : AssetDefId := ⟨100⟩
def pay : AssetDefId := ⟨101⟩

def ledger : Ledger where
  spec x := if x = d then some ⟨some 0⟩ else if x = pay then some ⟨none⟩ else none
  bal k := if k = ⟨issuer, d, .global⟩ then some (10 * U) else none
  supply x := if x = d then 10 * U else 0
  account a := a == issuer || a == agent || a == newAgent || a == holder

def authz : Authz := ⟨fun _ => [], fun _ => [], fun _ => none⟩

def idents : Identifiers := ⟨none, none, none, "v1", none⟩

/-- Zero coupon: one redemption of one unit at maturity. -/
def terms : Terms :=
  ⟨issuer, agent, pay, U, 0, 0, 0, 1000, 9000, 10000, 10, none, [⟨0, .redemption, 8000, 9000, U⟩],
    idents, 7⟩

def coupon : Nat := U / 40

/-- Three semi-annual coupons then the redemption; callable from date 3000. -/
def couponTerms : Terms :=
  ⟨issuer, agent, pay, U, 500, 2, 0, 1000, 9000, 10000, 10, some ⟨3000, 10100, 100⟩,
    [⟨0, .coupon, 1500, 2000, coupon⟩, ⟨1, .coupon, 2500, 3000, coupon⟩,
     ⟨2, .coupon, 3500, 4000, coupon⟩, ⟨3, .redemption, 8000, 9000, U⟩], idents, 7⟩

def s0 : State where
  now := 1000
  bonds := []
  vaults := fun _ => none
  entitlements := fun _ _ _ => none
  globalPolicy := fun _ => true
  owner := fun _ => issuer
  deriveVault := fun _ => vault
  assetIndex := fun _ => []
  escrows := []
  gameCustody := fun _ => none
  amxCustody := none
  repoByCounterparty := fun _ => []
  repoByCustodian := fun _ => []
  agreements := fun _ => none

def world : World State := ⟨ledger, authz, s0⟩

/-- The world after registering `t` at time `now`. -/
def registered (t : Terms) (now : Nat) : World State :=
  {world with fam := Register.after {s0 with now := now} d t (10 * U)}

end Iroha.Isi.Witness.Bond
