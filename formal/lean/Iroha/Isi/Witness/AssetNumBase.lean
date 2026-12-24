import Iroha.Isi.Witness.AssetBase
import Iroha.Isi.Asset.NumericTransfer
import Iroha.Isi.Asset.NumericMint
import Iroha.Isi.Asset.NumericBurn

/-! Base state of the numeric asset instructions (mint, burn, transfer, transfer batches): every
auxiliary table is neutral (no custody, no routing, no UID policy, no retail day policy), call
hash 7 has an ordinary transcript reservation with ample budget, the clock is at 5. -/

namespace Iroha.Isi.Witness.Asset
open Iroha Iroha.Isi.Asset Iroha.Isi.Asset.Numeric

def admission0 : Admission.State :=
  ⟨.ok none, 0, 0, fun _ => .singleKey (some 0), .ok [0], ⟨0⟩, none, 0, fun _ => false, fun _ => false,
    fun _ => .ok false⟩

def uid0 : Uid.State :=
  ⟨fun _ => alice, fun _ => true, fun _ => .absent, fun _ => .absent, fun _ => .absent,
    fun _ => .absent, fun _ => .absent, fun _ => .absent, [], .empty, fun _ => [], fun _ => false,
    fun _ => none, fun _ => alice, 0, fun _ => false, fun _ => false, fun _ => false,
    fun _ => false, fun _ => false⟩

def activity0 : Uid.ActivityState := ⟨fun _ => [], fun _ => .absent, fun _ => false⟩

def retail0 : RetailDay.Tables :=
  ⟨none, none, fun _ => none, fun _ => false, fun _ => none, 5, fun _ => .absent, [],
    fun _ => false, fun _ => 0, fun _ _ => false⟩

def custody0 : Custody :=
  ⟨fun _ => none, fun _ => false, fun _ => none, fun _ => none, none, [], [], [], .ok [], .ok none,
    fun _ => .ok none, fun _ => .ok none, fun _ => none, .ok none, [], fun _ => 0,
    fun _ => .ok none⟩

def routing0 : Routing.State :=
  { selectorHash := fun _ => 0, deriveSpace := fun _ => none, canonicalName := fun s => some s }

def issuer0 : IssuerUsage.State :=
  ⟨1, fun _ => none, fun _ => false, fun _ => none, fun _ _ => none⟩

def payment0 : Payment.State :=
  ⟨[], false, .ok none, ⟨fun _ => alice, fun _ => none⟩, 1, 5, []⟩

def fi0 : Fi.Observation :=
  { owner := fun _ => alice, global := fun _ => true, fi := fun _ => none, att := fun _ => none,
    links := fun _ => none, binding := fun _ => none, systemOccupied := fun _ => false,
    policy := fun _ => none, escrows := [], enrollment := fun _ => none, staking := .empty,
    incarnation := fun _ => none, anchors := fun _ => none,
    instanceHash := fun _ => none, addressForSubject := fun _ => none,
    subjectForAddress := fun _ => alice, fiSize := fun _ => none, attSize := fun _ => none,
    linkSize := fun _ => none, anchorSize := fun _ => none, scopeKeyEncodes := fun _ => false,
    wordMax := 2 ^ 64, ceiling := 0, height := 1, time := 5, network := 0,
    blockHashes := fun _ => none, receipts := fun _ => none, bindingForAddress := fun _ => none,
    bindingFrameSize := fun _ => none, handshake := none, handshakeDeferred := false,
    addressSpace := fun _ => none, receiptSize := fun _ => none, receiptHash := fun _ => none,
    targetSize := fun _ => none, snapshotSize := fun _ => none, snapshotHash := fun _ => none,
    accountSize := fun _ => none, accountCopies := fun _ => false, addressCopies := fun _ => false,
    policyFrameSize := fun _ => none, offRampFrameSize := fun _ => none,
    policyHash := fun _ => none, instructionHash := fun _ => none,
    purposeEncodes := fun _ _ _ => false, sellerIndex := fun _ => [], appliedTranscripts := fun _ => 0,
    pendingCalls := [] }

def bigUsage : Transcript.Usage := ⟨1000, 1000, 1000, 1000, 1000, 1000⟩

def quota0 : Transcript.Quota :=
  ⟨fun k => if k = .ordinary then
      some ⟨[⟨7, 0, none, {}, false⟩], bigUsage, bigUsage, bigUsage, 1⟩ else none,
    false, none, false, none, false⟩

def transcript0 : Transcript.State :=
  ⟨⟨fun _ => 0, fun _ _ => 0, fun _ => some 1, fun _ _ => some 1⟩, some 7, none, none, none,
    fun _ => none, 0, 1, 0, quota0, fun _ => [], [], .healthy false (fun _ => none)⟩

def num0 : Numeric.State :=
  ⟨maint0, admission0, uid0, activity0, retail0, custody0, routing0, issuer0, payment0, fi0,
    some 7, fun _ => [], fun _ => ⟨.transparent, none⟩, fun _ => .infinitely, fun _ => none, none,
    fun _ _ _ _ => none, fun _ => none, transcript0⟩

def numWorld : World Numeric.State := ⟨ledger0, emptyAuthz, num0⟩

end Iroha.Isi.Witness.Asset
