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
  ⟨enabled, true, some false, false, some false, none, 5, pollCodec, fun _ => .absent⟩

def accountSetWorld (polls : Bool) : World Poll.State :=
  ⟨aliceLedger, emptyAuthz, ⟨⟨⟨⟨5, 3, none⟩, fun _ _ => none⟩, retailTables⟩, pollTables polls⟩⟩

theorem set_account_key_succeeds :
    (Poll.exec alice alice "memo" "\"new\"").succeeds (accountSetWorld true) = true := by decide +kernel

theorem poll_enrollment_succeeds :
    (Poll.exec alice alice Poll.enrollKey "ballot").succeeds (accountSetWorld true) = true := by
  decide +kernel

/-- An ordinary enrollment still needs the separate foundation lookup to succeed. -/
theorem poll_enrollment_requires_foundation :
    let w := accountSetWorld true
    (Poll.exec alice alice Poll.enrollKey "ballot").succeeds
      {w with fam := {w.fam with polls := {w.fam.polls with threshold := none}}} = false := by
  decide +kernel

def pollEpoch : Poll.Epoch := ⟨true, true, .pqV1, [true, true, true, true]⟩

/-- The standard ML-DSA owner on a PQ schedule, with or without the executor's mark. -/
def strictPollWorld (direct : Bool) : World Poll.State :=
  let w := accountSetWorld true
  {w with fam := {w.fam with polls := {w.fam.polls with
    strict := some true, direct, threshold := some false, epoch := some pollEpoch}}}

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
    register.succeeds {w with fam := {w.fam with polls := {w.fam.polls with threshold := none}}} = false ∧
    register.succeeds {w with fam := {w.fam with polls := {w.fam.polls with epoch := none}}} = false := by
  decide +kernel

/-- The threshold branch admits both threshold bindings and rejects a foreign epoch,
permissioned mode, the PQ beacon, an empty committee or even one non-ML-DSA seat. -/
theorem threshold_poll_admission :
    let w := strictPollWorld true
    let admits := fun (threshold : Bool) (epoch : Poll.Epoch) =>
      (Poll.exec alice alice Poll.enrollKey "ballot").succeeds
        {w with fam := {w.fam with polls := {w.fam.polls with
          threshold := some threshold, epoch := some epoch}}}
    let boot := {pollEpoch with beacon := .bootstrap}
    admits true boot = true ∧
    admits true {boot with beacon := .installed} = true ∧
    admits true {boot with sameNetwork := false} = false ∧
    admits true {boot with npos := false} = false ∧
    admits true pollEpoch = false ∧
    admits true {boot with mldsa := []} = false ∧
    admits true {boot with mldsa := [true, false, true, true]} = false ∧
    admits false boot = false ∧
    admits false {boot with npos := false} = true := by
  decide +kernel

/-- Block time is 5 ms. Check both inclusive limits and the first millisecond outside
each, then check that the ordinary ML-DSA owner still accepts the longer window. -/
theorem threshold_poll_window_boundaries :
    let w := strictPollWorld true
    let admits := fun (threshold : Bool) (opens closes : UInt64) =>
      let codec := {pollCodec with request := fun _ => some ⟨7, opens, closes, 3⟩}
      let epoch := if threshold then {pollEpoch with beacon := .bootstrap} else pollEpoch
      (Poll.exec alice alice Poll.enrollKey "ballot").succeeds
        {w with fam := {w.fam with polls := {w.fam.polls with
          threshold := some threshold, epoch := some epoch, codec}}}
    let opens : UInt64 := 5 + 30 * 86_400_000
    let closes : UInt64 := opens + 90 * 86_400_000
    admits true opens closes = true ∧
    admits true (opens + 1) closes = false ∧
    admits true opens (closes + 1) = false ∧
    admits true 5 6 = false ∧
    admits true 6 6 = false ∧
    admits false opens (closes + 1) = true := by
  decide +kernel

/-- The threshold owner includes both upper bounds and rejects an extra millisecond on either
interval. A request can close at the maximum timestamp without wrapping. -/
theorem threshold_poll_window :
    let w := strictPollWorld true
    let admits := fun (now opens closes : UInt64) =>
      let codec := {pollCodec with request := fun _ => some ⟨7, opens, closes, 3⟩}
      (Poll.exec alice alice Poll.enrollKey "ballot").succeeds
        {w with fam := {w.fam with polls := {w.fam.polls with
          now, codec, threshold := some true, epoch := some {pollEpoch with beacon := .bootstrap}}}}
    let day : UInt64 := 86_400_000
    let last : UInt64 := 18_446_744_073_709_551_615
    admits 0 (30 * day) (120 * day) = true ∧
    admits 0 (30 * day + 1) (120 * day) = false ∧
    admits 0 (30 * day) (120 * day + 1) = false ∧
    admits 1 1 2 = false ∧ admits 1 3 3 = false ∧
    admits last 0 1 = false ∧ admits (last - 2) (last - 1) last = true := by
  decide +kernel

/-- Even the ordinary owner must resolve the threshold lookup. Its schedule has no 30-day cap. -/
theorem ordinary_poll_window :
    let w := accountSetWorld true
    let opens := w.fam.polls.now + 30 * 86_400_000 + 1
    let admits := fun (owner : Option Bool) =>
      let codec := {pollCodec with request := fun _ => some ⟨7, opens, opens + 1, 3⟩}
      (Poll.exec alice alice Poll.enrollKey "ballot").succeeds
        {w with fam := {w.fam with polls := {w.fam.polls with codec, threshold := owner}}}
    admits (some false) = true ∧ admits none = false := by
  decide +kernel

/-- Without the poll addition the same key is ordinary metadata, for any value. -/
theorem poll_key_is_metadata_without_addition :
    (Poll.exec alice alice Poll.enrollKey "\"new\"").succeeds (accountSetWorld false) = true := by
  decide +kernel

witness "iroha.set_key_value" / "Account" := set_account_key_succeeds

end Iroha.Isi.Witness.Registry
