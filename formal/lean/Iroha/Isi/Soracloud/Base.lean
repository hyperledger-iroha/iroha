import Iroha.Core.Catalog

/-!
# Soracloud: shared vocabulary

Names, versions, peers and hashes are natural-number identifiers. Canonical text and digest checks
appear as Boolean `…Ok` fields of an argument (stored text passed the same checks when it was
admitted); every bound, counter, height and status is explicit.
-/

namespace Iroha.Isi.Soracloud

def maxU16 : Nat := 2 ^ 16 - 1
def maxU32 : Nat := 2 ^ 32 - 1
def maxU64 : Nat := 2 ^ 64 - 1
def maxU128 : Nat := 2 ^ 128 - 1

/-- `CanManageSoracloud` with its unit payload. -/
def manage : Perm := ⟨"CanManageSoracloud", []⟩
/-- `CanGovernSoracloudFhe` scoped to one service and policy. -/
def governFhe (service policy : Nat) : Perm := ⟨"CanGovernSoracloudFhe", [service, policy]⟩

/-- Function update of one table row. -/
def upd {κ β : Type} [DecidableEq κ] (f : κ → Option β) (k : κ) (v : Option β) : κ → Option β :=
  fun k' => if k' = k then v else f k'

@[simp] theorem upd_same {κ β : Type} [DecidableEq κ] (f : κ → Option β) (k : κ) (v : Option β) :
    upd f k v k = v := if_pos rfl

theorem upd_other {κ β : Type} [DecidableEq κ] (f : κ → Option β) {k k' : κ} (v : Option β)
    (h : k' ≠ k) : upd f k v k' = f k' := if_neg h

/-- `checked_add` on an unsigned machine word with maximum `m`. -/
def addMax (m a b : Nat) : Option Nat := if a + b ≤ m then some (a + b) else none

theorem addMax_eq_some {m a b c : Nat} : addMax m a b = some c ↔ a + b ≤ m ∧ c = a + b := by
  unfold addMax
  by_cases h : a + b ≤ m <;> simp [h, eq_comm]

/-- `checked_mul` on an unsigned machine word with maximum `m`. -/
def mulMax (m a b : Nat) : Option Nat := if a * b ≤ m then some (a * b) else none

theorem mulMax_eq_some {m a b c : Nat} : mulMax m a b = some c ↔ a * b ≤ m ∧ c = a * b := by
  unfold mulMax
  by_cases h : a * b ≤ m <;> simp [h, eq_comm]

/-- `Quantity::try_mul_decimal` by an integer factor. -/
def checkedMul (q n : Nat) : Option Nat := if representable (q * n) then some (q * n) else none

theorem checkedMul_eq_some {q n c : Nat} :
    checkedMul q n = some c ↔ representable (q * n) = true ∧ c = q * n := by
  unfold checkedMul
  by_cases h : representable (q * n) = true <;> simp [h, eq_comm]

/-- `div_ceil`. -/
def ceilDiv (a b : Nat) : Nat := (a + b - 1) / b

/-- One active public-lane validator record, as the soracloud authority checks see it. Tenure and
lane activity belong to the staking and lane-catalog families and are read only here. -/
structure ValidatorRow where
  account : AccountId
  peer : Nat
  /-- `public_lane_validator_record_matches_key`. -/
  keyed : Bool
  /-- `validator_election_eligible_at_height`. -/
  eligibleAt : Nat → Bool
  /-- `is_lane_active_for_authority` for the record's lane. -/
  laneActive : Bool

/-- Approved SoraFS pin row as read by uploaded-model admission. -/
structure Pin where
  /-- `PinStatus::Approved`. -/
  approved : Bool
  digest : Nat
  contentLength : Nat

/-- Everything a handler reads that no soracloud instruction writes. -/
structure Env where
  height : Nat
  /-- The governed service permission is selected and unrestricted on this root. -/
  servicePermissionActive : Bool
  /-- Outcome of `inrou_watermarks_enabled` on the executing root's host advert binding.
  The projection assumes the catalog's active interface, owner and services checks.
  Ordinary owners give `some false`, the selected watermark owner gives `some true`,
  and an inconsistent or unsupported selection gives `none`. -/
  inrouWatermarks : Option Bool
  /-- `block_unix_timestamp_ms`. -/
  rawMs : Nat
  /-- `current_tx_hash`. -/
  txHash : Option Nat
  validators : List ValidatorRow
  /-- Fee asset and fee sink of `execution_custody_policy`; `none` when it is refused. -/
  feePolicy : Option (AssetDefId × AccountId)
  scopeOf : AssetDefId → Scope
  /-- Admission of a nested user transfer and the settlement movements it applies first. The nested
  transfer is the registered `iroha.transfer` instruction and is modelled in the asset family. -/
  transferPlan : AccountId → AssetDefId → Nat → AccountId →
    Option (List (AssetKey × AssetKey × Nat))
  /-- `nexus.hf_shared_leases.drain_grace` in milliseconds. -/
  drainGraceMs : Nat
  maxPlaintextBytes : Nat
  maxChunks : Nat
  pins : Nat → Option Pin
  /-- `parse_asset_definition_literal_with_world` at this block. -/
  resolveAsset : Nat → Option AssetDefId
  /-- `inrou_replica_selection_digest service version slot validator`. -/
  placementDigest : Nat → Nat → Nat → AccountId → Nat
  /-- Placement incarnation hash of one transaction, revision, lease, slot and host. -/
  incarnationHash : Nat → Nat × Nat → Nat × Nat → AccountId × Nat × Nat → Nat

/-- `block_unix_timestamp_ms().max(1)`. -/
def Env.nowMs (e : Env) : Nat := max e.rawMs 1

/-- `is_active_public_lane_validator`. -/
def Env.activeValidator (e : Env) (a : AccountId) : Bool :=
  e.validators.any fun v => v.keyed && v.account == a && v.eligibleAt e.height && v.laneActive

/-- `soracloud_validator_has_active_peer_binding`. -/
def Env.peerBound (e : Env) (a : AccountId) (peer : Nat) : Bool :=
  e.validators.any fun v =>
    v.keyed && v.account == a && v.eligibleAt e.height && v.peer == peer && v.laneActive

theorem Env.peerBound_active {e : Env} {a : AccountId} {p : Nat} (h : e.peerBound a p = true) :
    e.activeValidator a = true := by
  simp only [Env.peerBound, Env.activeValidator, List.any_eq_true, Bool.and_eq_true] at *
  obtain ⟨v, hv, ⟨⟨⟨h1, h2⟩, h3⟩, _⟩, h5⟩ := h
  exact ⟨v, hv, ⟨⟨h1, h2⟩, h3⟩, h5⟩

end Iroha.Isi.Soracloud
