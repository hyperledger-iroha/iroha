import Iroha.Isi.Witness.OracleBase
import Iroha.Isi.Witness.NumericBase
import Iroha.Isi.Finance.OracleAggregate
import Iroha.Isi.Finance.OracleObservationVariants

/-! Success witnesses of observation submission (value and error variants) and feed aggregation.

Feed `"px"` (version 3, cadence 10) has the single provider 1. Observations carry slot 10. The
validation-fee policy registry is not installed (`Fee.active` answers none), so submissions retain no
fee reference. Aggregation of the window holding provider 1's value 7 rewards the inlier with the
configured unit from the pool account 6; the one provider means the (well-founded) sorts of
`aggregateOutcome` and `classes` see at most one element. -/

namespace Iroha.Isi.Witness.Oracle
open Iroha.Isi.Finance.Oracle Iroha.Isi.Finance.Oracle.Money

def pool : AccountId := ⟨6⟩
def unitAsset : AssetDefId := ⟨0⟩

def fillCodec' : Money.Codec := by repeat' first | exact none | exact [] | exact default | intro _ | constructor
def moneyCodec : Money.Codec :=
  {fillCodec' with binding := fun _ => some [1], directHash := fun _ _ _ _ _ _ => some 1, encodedLength := fun _ => some 1}

def rewards : Economics := ⟨unitAsset, pool, 1, unitAsset, pool, 0, 0, 0, unitAsset, 2, 1, 1⟩
def feed1 : Feed := {feed with providers := [p1], minSigners := 1, committee := 1}
def oracle1 : Iroha.Isi.Finance.Oracle.State := {state with feeds := fun k => if k = "px" then some feed1 else none}

def obs : Observation := ⟨"px", 3, 10, p1, "conn", 1, 1, .inl ⟨7, 0⟩, none, []⟩
def win : Window := ⟨3, 1, 10, [(p1, obs)]⟩
def winKey : WindowKey := ⟨"px", 3, 10, 1⟩

def poolLedger : Ledger where
  spec _ := some ⟨none⟩
  bal k := if k = ⟨pool, unitAsset, .global⟩ then some 1 else none
  supply d := if d = unitAsset then 1 else 0
  account a := a == pool || a == p1 || a == p2

def windowed : Money.State :=
  ⟨oracle1, numericBig 9, rewards, fun _ => none, fun _ => none, fun k => if k = winKey then some win else none⟩

theorem aggregate_succeeds :
    (Aggregate.exec true moneyCodec p1 ⟨"px", 10, 1, [12]⟩).succeeds
      ⟨poolLedger, ⟨fun _ => [], fun _ => [], fun _ => none⟩, windowed⟩ = true := by decide +kernel
witness "iroha.instruction.v1::oracle::AggregateOracleFeed" := aggregate_succeeds

/-! ### Observation submission -/

def fillFee : Fee.State := by repeat' first | exact none | exact [] | exact default | intro _ | constructor
def fillFeeCodec : Fee.Codec := by repeat' first | exact none | exact [] | exact default | intro _ | constructor

def crypto : ObservationCrypto := ⟨fun _ => some [1], fun _ _ _ => true⟩

def empty : Money.State :=
  ⟨oracle1, numericBig 9, rewards, fun _ => none, fun _ => none, fun _ => none⟩

def fullWorld : World FullState :=
  ⟨poolLedger, ⟨fun _ => [], fun _ => [], fun _ => none⟩, ⟨empty, fillFee⟩⟩

def fields : ObservationFields := ⟨"px", 3, 10, p1, "conn", 1, 1, none, [1]⟩

theorem observeValue_succeeds :
    (ObserveValue.exec moneyCodec crypto fillFeeCodec p1 fields ⟨7, 0⟩).succeeds fullWorld = true := by
  decide +kernel
witness "iroha.instruction.v1::oracle::SubmitOracleObservation" / "Value" := observeValue_succeeds

theorem observeError_succeeds :
    (ObserveError.exec moneyCodec crypto fillFeeCodec p1 fields .timeout).succeeds fullWorld = true := by
  decide +kernel
witness "iroha.instruction.v1::oracle::SubmitOracleObservation" / "Error" := observeError_succeeds

end Iroha.Isi.Witness.Oracle
