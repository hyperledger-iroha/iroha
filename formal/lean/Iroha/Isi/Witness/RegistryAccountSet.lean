import Iroha.Isi.Witness.RegistryBase
import Iroha.Isi.Registry.MetadataPoll

/-! Success witnesses of account metadata setting: an ordinary key (not the retail enrollment key)
written by the account itself, and an enrollment in a poll. The retail tables are inert on both
paths and are given neutral values. -/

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

/-- Four ML-DSA seats of this network under NPoS with the PQ beacon. -/
def pollEpoch : Poll.Epoch := ⟨true, true, .pqV1, [true, true, true, true]⟩

/-- Block time 1000 on a root founded with ML-DSA polls. The only readable value asks for a seat in
poll 7, which opens at 2000. -/
def pollTables : Poll.Tables :=
  ⟨true, true, true, true, true, some true, some pollEpoch, ⟨fun v => if v = "seat" then some ⟨7, 2000, 3000, 9⟩ else none, fun a => a.id,
   fun _ => true⟩, 1000, 5, some 20, fun _ => .absent, fun _ => false, .absent, fun _ => .absent,
   .absent, fun _ => .absent⟩

def accountWorld (polls : Poll.Tables) : World Poll.State :=
  ⟨aliceLedger, emptyAuthz, ⟨⟨⟨⟨5, 3, none⟩, fun _ _ => none⟩, retailTables⟩, polls⟩⟩

theorem set_account_key_succeeds :
    (Poll.exec alice alice "memo" "\"new\"").succeeds (accountWorld pollTables) = true ∧
    (Poll.exec alice alice Poll.selector "seat").succeeds (accountWorld pollTables) = true := by
  decide +kernel

/-- An ordinary poll owner asks for no ML-DSA mark. The ML-DSA owner refuses an enrollment without
it, and one in a block whose committee does not vote with ML-DSA keys alone. -/
theorem strict_poll_owner_needs_its_mark_and_schedule :
    (Poll.exec alice alice Poll.selector "seat").succeeds (accountWorld
      {pollTables with strict := false, mldsaDirect := false, epoch := none}) = true ∧
    (Poll.exec alice alice Poll.selector "seat").succeeds
      (accountWorld {pollTables with mldsaDirect := false}) = false ∧
    (Poll.exec alice alice Poll.selector "seat").succeeds
      (accountWorld {pollTables with epoch := none}) = false := by
  decide +kernel

/-- The founding owner accepts each beacon of an NPoS network. It refuses an unresolved owner, a
foreign epoch, permissioned mode, an empty committee and even one seat without an ML-DSA key. The
ordinary ML-DSA owner accepts only the PQ beacon under NPoS, or permissioned mode. -/
theorem poll_schedule_admission :
    let admits := fun (threshold : Option Bool) (epoch : Poll.Epoch) =>
      (Poll.exec alice alice Poll.selector "seat").succeeds
        (accountWorld {pollTables with threshold := threshold, epoch := some epoch})
    let boot := {pollEpoch with beacon := .bootstrap}
    admits (some true) pollEpoch = true ∧
    admits (some true) boot = true ∧
    admits (some true) {boot with beacon := .installed} = true ∧
    admits none pollEpoch = false ∧
    admits (some true) {pollEpoch with sameNetwork := false} = false ∧
    admits (some true) {pollEpoch with npos := false} = false ∧
    admits (some true) {pollEpoch with mldsa := []} = false ∧
    admits (some true) {pollEpoch with mldsa := [true, false, true, true]} = false ∧
    admits (some false) pollEpoch = true ∧
    admits (some false) boot = false ∧
    admits (some false) {boot with npos := false} = true := by
  decide +kernel

/-- All three poll owners allow up to 30 days before opening and 90 days of voting.
The last valid closing time leaves seven days of retention before the maximum timestamp. -/
theorem poll_window_boundaries :
    let admits := fun (t : Poll.Tables) (opens closes : Nat) =>
      (Poll.exec alice alice Poll.selector "seat").succeeds
        (accountWorld {t with
          codec := {t.codec with request := fun _ => some ⟨7, opens, closes, 9⟩}})
    let opens := 1000 + 30 * 86_400_000
    let closes := opens + 90 * 86_400_000
    let lastClose := 2^64 - 1 - 7 * 86_400_000
    let bounds := fun (t : Poll.Tables) =>
      admits t opens closes = true ∧
      admits t (opens + 1) closes = false ∧
      admits t opens (closes + 1) = false ∧
      admits t 1000 1001 = false ∧
      admits t 1001 1001 = false ∧
      admits {t with now := 2^64 - 1} 0 1 = false ∧
      admits {t with now := lastClose - 2} (lastClose - 1) lastClose = true ∧
      admits {t with now := lastClose - 2} (lastClose - 1) (lastClose + 1) = false
    bounds pollTables ∧
    bounds {pollTables with threshold := some false} ∧
    bounds {pollTables with strict := false, threshold := some false} := by
  decide +kernel

/-- Without the mark of a direct instruction, without polls on the root, or for a value that is no
registration, the same key gives no seat. On a root without polls it is ordinary metadata. -/
theorem poll_enrollment_needs_its_way :
    (Poll.exec alice alice Poll.selector "seat").succeeds
      (accountWorld {pollTables with direct := false}) = false ∧
    (Poll.exec alice alice Poll.selector "seat").succeeds
      (accountWorld {pollTables with now := 2000}) = false ∧
    (Poll.exec alice alice Poll.selector "other").succeeds (accountWorld pollTables) = false ∧
    (match (Poll.exec alice alice Poll.selector "seat").run
        (accountWorld {pollTables with selected := false}) with
      | .ok (_, w) => w.fam.base.base.metadata alice Poll.selector == some "seat" &&
          (w.fam.polls.total.read).isNone
      | .error _ => false) = true := by
  decide +kernel

witness "iroha.set_key_value" / "Account" := set_account_key_succeeds

end Iroha.Isi.Witness.Registry
