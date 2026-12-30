import Iroha.Isi.Finance.OracleTypes

/-! ABI price attestations. JSON decoding exposes object members accepted by Norito's integer
accessors. Key decoding, the signature and the BLAKE3 input tuple are explicit boundaries.
The emitted attestation event repeats the stored payload. -/

namespace Iroha.Isi.Finance.Oracle

abbrev Fields := String → Option Int

structure AttestationCodec where
  singleController : AccountId → Option (List UInt8)
  parseEd25519 : List UInt8 → Option (List UInt8)
  signatureValid : List UInt8 → List UInt8 → List UInt8 → Bool
  decodeObject : List UInt8 → Option Fields
  hash : UInt32 → UInt64 → UInt64 → UInt32 → List Source → Digest

def payloadU64 (fields : Fields) (k : String) : Option Nat := do
  let n ← fields k
  guard (0 ≤ n ∧ n < 2^64)
  return n.toNat

def subjectField (domain : UInt32) : Option String :=
  if domain = 1 then some "market_id" else if domain = 2 then some "series_id"
  else if domain = 3 then some "position_id" else if domain = 4 then some "policy_id" else none

def neededFields (domain : UInt32) : List String :=
  if domain = 1 then ["mark_price_bps", "index_price_bps", "confidence_bps"]
  else if domain = 2 then ["final_mark", "final_quote_mark"]
  else if domain = 3 then ["mark_price_bps"] else ["observed_price"]

def derivedHash (c : AttestationCodec) (t : Attestation) :=
  max 1 ((c.hash t.domain t.subject t.slot t.flags t.sources).val % (2^63))

def validShape (c : AttestationCodec) (t : Attestation) : Option Fields := do
  guard (subjectField t.domain).isSome
  guard (!t.payload.isEmpty)
  guard (!t.signature.isEmpty)
  let fields ← c.decodeObject t.payload
  guard (payloadU64 fields "domain" == some t.domain.toNat)
  let key ← subjectField t.domain
  guard (payloadU64 fields key == some t.subject.toNat)
  guard (payloadU64 fields "oracle_slot" == some t.slot.toNat)
  guard (payloadU64 fields "status_flags" == some t.flags.toNat)
  guard (payloadU64 fields "attestation_hash" == some t.hash.toNat)
  guard (t.hash != 0)
  guard (t.sources.isEmpty || t.hash.toNat == derivedHash c t)
  guard ((neededFields t.domain).all (fun k => (payloadU64 fields k).isSome))
  return fields

def integerValue (v : Value) : Option Nat := do
  guard (0 ≤ v.mantissa)
  -- 10^38 is the last power of ten representable by a signed 128-bit integer.
  guard (v.scale ≤ 38)
  let divisor := 10 ^ v.scale.toNat
  guard (v.mantissa.toNat % divisor == 0)
  let n := v.mantissa.toNat / divisor
  guard (n < 2^64)
  return n

def validSource (s : State) (provider : AccountId) (fields : Fields) (src : Source) : Bool :=
  (do
    guard (!src.field.isEmpty)
    let feed ← s.feeds src.feed
    guard (feed.providers.contains provider)
    let history ← s.history src.feed
    let recd ← history.find? fun r => r.slot == src.slot && r.request == src.request
    let .success v entries := recd.outcome | none
    guard (entries.any fun e => e.provider == provider)
    let expected ← payloadU64 fields src.field
    let actual ← integerValue v
    guard (actual == expected)
    some () : Option Unit).isSome

def Attestation.key (t : Attestation) := (t.domain, t.subject)

def freshAttestation (s : State) (t : Attestation) : Bool :=
  ((s.attestations t.key).getD []).getLast?.all (fun prev => prev.slot < t.slot)

def storeAttestation (s : State) (t : Attestation) : State :=
  let retained := ((s.attestations t.key).getD []) ++ [t]
  { s with attestations := put s.attestations t.key (some (retained.drop (retained.length - s.depth.val.toNat))) }

def Attest.exec (c : AttestationCodec) (a : AccountId) (t : Attestation) : Prog State Unit := do
  require (t.provider == a) .unauthorized
  require (t.scheme == 1) .malformed
  let provider ← expect (c.singleController t.provider) .unauthorized
  let key ← expect (c.parseEd25519 t.publicKey) .malformed
  require (key == provider) .unauthorized
  require (c.signatureValid key t.signature t.payload) .verification
  let fields ← expect (validShape c t) .malformed
  let w ← view
  require (t.sources.all (validSource w.fam t.provider fields)) .policy
  require (freshAttestation w.fam t) .policy
  setFam (storeAttestation w.fam t)

theorem Attest.ok_iff (c a t w w') :
    (Attest.exec c a t).run w = .ok ((), w') ↔ t.provider = a ∧ t.scheme = 1 ∧
    ∃ provider, c.singleController t.provider = some provider ∧
      ∃ key, c.parseEd25519 t.publicKey = some key ∧ key = provider ∧
        c.signatureValid key t.signature t.payload ∧ ∃ fields, validShape c t = some fields ∧
        t.sources.all (validSource w.fam t.provider fields) ∧ freshAttestation w.fam t ∧
        w' = {w with fam := storeAttestation w.fam t} := by isi_ok [Attest.exec]

theorem Attest.within (c a t) : (Attest.exec c a t).Within Effects.tables := by unfold Attest.exec; effects
theorem Attest.authority {c a t w w'} (h : (Attest.exec c a t).run w = .ok ((), w')) :
    t.provider = a ∧ ∃ key, c.singleController a = some key ∧
      c.parseEd25519 t.publicKey = some key ∧ c.signatureValid key t.signature t.payload := by
  obtain ⟨rfl, _, p, hp, k, hk, rfl, sig, _⟩ := (ok_iff ..).1 h
  exact ⟨rfl, _, hp, hk, sig⟩

theorem Attest.newer {c a t w w'} (h : (Attest.exec c a t).run w = .ok ((), w')) {old}
    (hl : ((w.fam.attestations t.key).getD []).getLast? = some old) : old.slot < t.slot := by
  obtain ⟨_, _, _, _, _, _, _, _, _, _, _, hnew, _⟩ := (ok_iff ..).1 h
  simpa [freshAttestation, hl] using hnew

theorem Attest.bounded {c a t w w'} (h : (Attest.exec c a t).run w = .ok ((), w')) :
    ((w'.fam.attestations t.key).getD []).length ≤ w.fam.depth.val.toNat := by
  obtain ⟨_, _, _, _, _, _, _, _, _, _, _, _, rfl⟩ := (ok_iff ..).1 h
  simp [storeAttestation]
  omega

isi "iroha.instruction.v1::oracle::SubmitDefiOracleAttestation" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/oracle.rs::impl Execute for SubmitDefiOracleAttestation",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::fn verify_defi_oracle_signature(",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::fn parse_defi_oracle_signer_public_key(",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::fn payload_u64(",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::fn checked_observation_integer(",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::fn find_retained_source_event",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::fn derive_defi_attestation_hash(",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::fn validate_defi_payload_shape(",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::fn validate_defi_sources(",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::fn ensure_provider_allowed(",
           "crates/iroha_data_model/src/oracle/mod.rs::pub const fn subject_field(",
           "crates/iroha_data_model/src/oracle/mod.rs::pub const fn has_supported_domain("]
  model := Attest.exec
  characterization := [Attest.ok_iff]
  effects := [Attest.within]
  authority := [Attest.authority]
  invariant := [Attest.newer, Attest.bounded]

end Iroha.Isi.Finance.Oracle
