import Iroha.Isi.Witness.RegistryBase
import Iroha.Isi.Registry.MetadataPoll

/-! Success witnesses of account metadata setting through the complete handler: an ordinary key
written by the account itself, and the first enrollment of an application poll. The retail tables
are inert on both paths and are given neutral values. -/

namespace Iroha.Isi.Witness.Registry
open Iroha Iroha.Isi.Registry.Metadata Iroha.Isi.Registry.Metadata.Retail

def noTreeCodec : TreeCodec :=
  ⟨0, fun _ _ => 0, fun _ => 0, fun _ => none, fun _ => false, fun _ => false⟩

def retailCodec : Codec :=
  ⟨⟨fun _ => alice, fun _ => none⟩, noTreeCodec, fun _ _ => none, fun _ => none,
   fun _ => none, fun _ => 0, false, fun _ => false, fun _ => false⟩

def retailTables : Tables :=
  ⟨0, 0, retailCodec, fun _ => none, fun _ => none, none, fun _ => false, fun _ => .absent, .absent,
   fun _ => .absent, fun _ => .absent, fun _ => .absent, ⟨.absent, fun _ => .absent⟩,
   ⟨none, fun _ => false, fun _ => 0⟩⟩

/-- One session (7) that opens at 10 and closes at 20, requested with commitment 3. -/
def pollCodec : Poll.Codec :=
  ⟨some, fun v => if v == "ballot" then some ⟨7, 10, 20, 3⟩ else none, fun a => a.id, fun _ => true⟩

def pollTables (enabled : Bool) : Poll.Tables :=
  ⟨enabled, true, some false, false, false, 5, pollCodec, fun _ => .absent⟩

def accountSetWorld (polls : Bool) : World Poll.State :=
  ⟨aliceLedger, emptyAuthz, ⟨⟨⟨⟨5, 3, none⟩, fun _ _ => none⟩, retailTables⟩, pollTables polls⟩⟩

theorem set_account_key_succeeds :
    (Poll.exec alice alice "memo" "\"new\"").succeeds (accountSetWorld true) = true := by decide +kernel

theorem poll_enrollment_succeeds :
    (Poll.exec alice alice Poll.enrollKey "ballot").succeeds (accountSetWorld true) = true := by
  decide +kernel

/-- The ML-DSA owner on an ML-DSA schedule, with or without the executor's mark. -/
def strictPollWorld (direct : Bool) : World Poll.State :=
  let w := accountSetWorld true
  {w with fam := {w.fam with polls := {w.fam.polls with strict := some true, schedule := true, direct}}}

theorem strict_poll_enrollment_succeeds :
    (Poll.exec alice alice Poll.enrollKey "ballot").succeeds (strictPollWorld true) = true := by
  decide +kernel

/-- A nested call has no mark, so the strict owner refuses what the ordinary owner accepts. -/
theorem strict_poll_refuses_without_mark :
    (Poll.exec alice alice Poll.enrollKey "ballot").succeeds (strictPollWorld false) = false := by
  decide +kernel

/-- Neither an unresolved owner nor an ineligible schedule accepts even a marked enrollment. -/
theorem poll_owner_and_schedule_required :
    let w := strictPollWorld true
    let register := Poll.exec alice alice Poll.enrollKey "ballot"
    register.succeeds {w with fam := {w.fam with polls := {w.fam.polls with strict := none}}} = false ∧
    register.succeeds {w with fam := {w.fam with polls := {w.fam.polls with schedule := false}}} = false := by
  decide +kernel

/-- Without the poll addition the same key is ordinary metadata, for any value. -/
theorem poll_key_is_metadata_without_addition :
    (Poll.exec alice alice Poll.enrollKey "\"new\"").succeeds (accountSetWorld false) = true := by
  decide +kernel

witness "iroha.set_key_value" / "Account" := set_account_key_succeeds

end Iroha.Isi.Witness.Registry
