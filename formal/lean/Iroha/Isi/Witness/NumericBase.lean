import Iroha.Core.Witness
import Iroha.Isi.Custody.LockNativeFixture

/-! The numeric asset state shared by the custody witnesses. Every table the witnesses do not read is
filled with an empty value; `Iroha.Isi.Custody.NumericFixture.numeric` then installs the one-unit
unenrolled payment fixture (no fees, no reserve obligations, an ordinary transcript reservation with
sufficient quota) at a given block time. -/

namespace Iroha.Isi.Witness
open Iroha.Isi

/-- All-empty numeric state: `none`, `[]`, absent cells, `default` and constant functions. -/
def fillNumeric : Asset.Numeric.State := by
  repeat' first
    | exact none | exact [] | exact .absent | exact .ok none | exact .ok [] | exact default
    | intro _ | constructor

/-- The fixture state at block time `now`, with the given VPN custody pairs. -/
def numericAt (now : UInt64) (vpn : List (AssetDefId × AccountId) := []) : Asset.Numeric.State :=
  Custody.NumericFixture.numeric fillNumeric now vpn

/-- The fixture with a larger transcript quota, for programs that move value several times. -/
def numericBig (now : UInt64) : Asset.Numeric.State :=
  let n := numericAt now
  let big : Asset.Transcript.Usage := ⟨16, 16, 16, 4096, 4096, 4096⟩
  {n with transcript := {n.transcript with quota := {n.transcript.quota with
    pools := fun _ => some ⟨[⟨1, 1, none, {}, false⟩], big, big, big, 2⟩}}}

end Iroha.Isi.Witness
