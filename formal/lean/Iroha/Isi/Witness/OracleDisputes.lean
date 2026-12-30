import Iroha.Isi.Witness.OracleBase
import Iroha.Isi.Witness.NumericBase
import Iroha.Isi.Finance.OracleDisputes

/-! Success witnesses of the oracle dispute instructions on the numeric oracle state.

Account 5 challenges provider 1 about the retained report of feed `"px"` (slot 1) and posts a
bond of 2 units of asset 0 to the receiver account 6 (which already holds 1 unit). Resolution then
refunds the bond to the challenger; an upheld dispute adds the dispute reward of 1 unit, a frivolous
one pays 1 unit from the receiver to the provider. Slashing amounts of the reduced and upheld cases
are configured as zero, so that leg is skipped (the economics leg of a zero price is a no-op). -/

namespace Iroha.Isi.Witness.Oracle
open Iroha.Isi.Finance.Oracle Iroha.Isi.Finance.Oracle.Money

def challenger : AccountId := ⟨5⟩
def receiver : AccountId := ⟨6⟩
def bondAsset : AssetDefId := ⟨0⟩

def fillCodec : Codec := by repeat' first | exact none | exact [] | exact default | intro _ | constructor
def codec : Codec := {fillCodec with binding := fun _ => some [1], directHash := fun _ _ _ _ _ _ => some 1, disputeId := fun _ _ _ _ _ => 77}

def economics : Economics := ⟨bondAsset, receiver, 0, bondAsset, receiver, 0, 0, 0, bondAsset, 2, 1, 1⟩

def disputeReport : History := ⟨"px", 3, 1, 1, .success ⟨4, 0⟩ [⟨p1, 8, ⟨4, 0⟩, false⟩], 10, []⟩
def reports : String → Option (List History) := fun k => if k = "px" then some [disputeReport] else none

def moneyLedger : Ledger where
  spec _ := some ⟨none⟩
  bal k := if k = ⟨challenger, bondAsset, .global⟩ then some 3 else if k = ⟨receiver, bondAsset, .global⟩ then some 1 else none
  supply d := if d = bondAsset then 4 else 0
  account a := a == challenger || a == receiver || a == p1 || a == p2

def moneyState : Money.State :=
  ⟨{state with history := reports}, numericBig 9, economics, fun _ => none, fun _ => none, fun _ => none⟩

def resolverAuthz : Authz := ⟨fun _ => [⟨"CanResolveOracleDispute", []⟩], fun _ => [], fun _ => none⟩

def moneyWorld : World Money.State := ⟨moneyLedger, resolverAuthz, moneyState⟩

def openArgs : OpenArgs := ⟨"px", 1, 1, p1, [11], "late", none⟩

theorem open_succeeds : (Open.exec codec challenger openArgs).succeeds moneyWorld = true := by
  decide +kernel
witness "iroha.instruction.v1::oracle::OpenOracleDispute" := open_succeeds

/-- The world after the dispute was opened. -/
def opened : World Money.State :=
  match (Open.exec codec challenger openArgs).run moneyWorld with
  | .ok (_, v) => v
  | .error _ => moneyWorld

theorem upheld_succeeds : (ResolveUpheld.exec codec challenger 77).succeeds opened = true := by
  decide +kernel
witness "iroha.instruction.v1::oracle::ResolveOracleDispute" / "Upheld" := upheld_succeeds

theorem reduced_succeeds : (ResolveReduced.exec codec challenger 77).succeeds opened = true := by
  decide +kernel
witness "iroha.instruction.v1::oracle::ResolveOracleDispute" / "Reduced" := reduced_succeeds

theorem frivolous_succeeds : (ResolveFrivolous.exec codec challenger 77).succeeds opened = true := by
  decide +kernel
witness "iroha.instruction.v1::oracle::ResolveOracleDispute" / "Frivolous" := frivolous_succeeds

end Iroha.Isi.Witness.Oracle
