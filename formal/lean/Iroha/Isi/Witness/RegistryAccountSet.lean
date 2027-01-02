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

/-- The threshold owner accepts both inclusive limits and rejects a one-millisecond excess
on either interval. A request may close at the last timestamp. Ordinary and standard
ML-DSA owners accept longer windows when the owner lookup succeeds. -/
theorem threshold_poll_window_boundaries :
    let w := accountSetWorld true
    let threshold := { (strictPollWorld true).fam.polls with
      threshold := some true, epoch := some {pollEpoch with beacon := .bootstrap} }
    let admits := fun (t : Poll.Tables) (opens closes : UInt64) =>
      let codec := {pollCodec with request := fun _ => some ⟨7, opens, closes, 3⟩}
      (Poll.exec alice alice Poll.enrollKey "ballot").succeeds
        {w with fam := {w.fam with polls := {t with codec}}}
    let opens : UInt64 := 5 + 30 * 86_400_000
    let closes : UInt64 := opens + 90 * 86_400_000
    let last := UInt64.ofNat (2^64 - 1)
    admits threshold opens closes = true ∧
    admits threshold (opens + 1) closes = false ∧
    admits threshold opens (closes + 1) = false ∧
    admits threshold threshold.now (threshold.now + 1) = false ∧
    admits threshold opens opens = false ∧
    admits {threshold with now := last} 0 1 = false ∧
    admits {threshold with now := last - 2} (last - 1) last = true ∧
    admits w.fam.polls (opens + 1) (opens + 2) = true ∧
    admits {w.fam.polls with threshold := none} (opens + 1) (opens + 2) = false ∧
    admits w.fam.polls (opens + 1) (closes + 2) = true ∧
    admits (strictPollWorld true).fam.polls opens (closes + 1) = true := by
  decide +kernel

/-- Without the poll addition the same key is ordinary metadata, for any value. -/
theorem poll_key_is_metadata_without_addition :
    (Poll.exec alice alice Poll.enrollKey "\"new\"").succeeds (accountSetWorld false) = true := by
  decide +kernel

witness "iroha.set_key_value" / "Account" := set_account_key_succeeds

end Iroha.Isi.Witness.Registry
