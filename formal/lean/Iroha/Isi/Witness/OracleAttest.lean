import Iroha.Isi.Witness.OracleBase
import Iroha.Isi.Finance.OracleAttest

/-! Success witness of a price attestation. The attestation is a position-domain (3) mark price of
100 bps for position 9, signed by provider 1, citing the retained report of feed `"px"` whose
success value 100 contains an entry of provider 1. The hash is the derived hash of its sources. -/

namespace Iroha.Isi.Witness.Oracle
open Iroha.Isi.Finance.Oracle

def attFields : Fields := fun k =>
  if k = "domain" then some 3 else if k = "position_id" then some 9
  else if k = "oracle_slot" then some 5 else if k = "status_flags" then some 0
  else if k = "attestation_hash" then some 5 else if k = "mark_price_bps" then some 100 else none

def attCodec : AttestationCodec :=
  ⟨fun _ => some [1], fun _ => some [1], fun _ _ _ => true, fun _ => some attFields,
    fun _ _ _ _ _ => 5⟩

def attestation : Attestation :=
  ⟨3, 9, 5, 0, 5, [⟨"px", 1, 1, "mark_price_bps"⟩], p1, 1, [1], [2], [3]⟩

def reportEntry : Entry := ⟨p1, 8, ⟨100, 0⟩, false⟩

def report : History := ⟨"px", 3, 1, 1, .success ⟨100, 0⟩ [reportEntry], 10, []⟩

def attHistory : String → Option (List History) := fun k => if k = "px" then some [report] else none

def attWorld : World State := {world with fam := {state with history := attHistory}}

theorem attest_succeeds : (Attest.exec attCodec p1 attestation).succeeds attWorld = true := by
  decide +kernel
witness "iroha.instruction.v1::oracle::SubmitDefiOracleAttestation" := attest_succeeds

end Iroha.Isi.Witness.Oracle
