import Fastpq.Security.SourceAdmission

/-! Authentication of one external, authority-paid, single-Ed25519
numeric transfer. Use the bare verification path, with no cached receipt.
The canonical payload codec, size and metadata readers, ledger lookups,
hashes, key decoder and Ed25519 primitive are inputs. Neither a signature
verdict for a transaction nor a permission verdict is an input. The
external execution identity and the signed message consume the same bare
payload, with distinct framing. This models the success conditions of
these checks, not error precedence, fee collection or block finality. -/

-- Rust: crates/iroha_core/src/tx.rs::fn validate_common(
-- Rust: crates/iroha_core/src/tx.rs::fn validate_common_envelope(
-- Rust: crates/iroha_core/src/tx.rs::fn reject_retired_heartbeat_metadata(
-- Rust: crates/iroha_core/src/tx.rs::fn pre_signature_checks_with_len<
-- Rust: crates/iroha_core/src/tx.rs::pub(crate) fn ensure_admission_limits(
-- Rust: crates/iroha_core/src/tx.rs::fn ensure_signing_allowed(
-- Rust: crates/iroha_core/src/tx.rs::fn verify_signature_for_check(
-- Rust: crates/iroha_core/src/tx.rs::pub(crate) fn validate_with_now_and_signature_check(
-- Rust: crates/iroha_core/src/tx.rs::pub(crate) fn validate_stateful_admission(
-- Rust: crates/iroha_core/src/tx.rs::pub(crate) fn has_committed_replay_identity(
-- Rust: crates/iroha_core/src/tx.rs::pub(crate) fn has_committed_replay_alias(
-- Rust: crates/iroha_core/src/state/fastpq_source_inventory.rs::fn build_fastpq_source_inventory(
-- Rust: crates/iroha_data_model/src/transaction/signed.rs::pub struct TransactionPayload {
-- Rust: crates/iroha_data_model/src/transaction/signed.rs::pub fn validate(&self) -> Result<(), FeePaymentIntentError>
-- Rust: crates/iroha_data_model/src/transaction/signed.rs::fn validate_metadata(metadata:
-- Rust: crates/iroha_data_model/src/transaction/signed.rs::pub fn bound_authority_witness(
-- Rust: crates/iroha_data_model/src/transaction/signed.rs::match bound.authorizing_keys()? {
-- Rust: crates/iroha_data_model/src/transaction/signed.rs::fn signed_message_hash<
-- Rust: crates/iroha_data_model/src/transaction/signed.rs::fn verify_typed_signature_for_signer<
-- Rust: crates/iroha_data_model/src/transaction/signed.rs::fn compute_entrypoint_hash(
-- Rust: crates/iroha_data_model/src/transaction/signed.rs::impl norito::core::SerializePayload for ExternalEntrypointRef<
-- Rust: crates/iroha_data_model/src/transaction/signed.rs::pub fn execution_call_hash(
-- Rust: crates/iroha_data_model/src/transaction/signed.rs::pub fn canonical_identities(
-- Rust: crates/iroha_data_model/src/transaction/signed.rs::fn intent_of_encoded(
-- Rust: crates/iroha_data_model/src/account/witness.rs::fn witness_public_key(
-- Rust: crates/iroha_data_model/src/account/commitment.rs::fn write_single_key(
-- Rust: crates/iroha_data_model/src/account/commitment.rs::fn assemble(class: AccountClass,
-- Rust: crates/iroha_data_model/src/account/commitment.rs::impl DigestSink {
-- Rust: crates/iroha_data_model/src/account/commitment.rs::pub const fn header(
-- Rust: crates/iroha_data_model/src/account/curve.rs::pub const ED25519:
-- Rust: crates/iroha_crypto/src/lib.rs::fn public_key_structural_envelope_reason(
-- Rust: crates/iroha_crypto/src/lib.rs::pub fn verify_signature_for_admission(
-- Rust: crates/iroha_crypto/src/hash.rs::pub fn try_new(value: &T)
-- Rust: crates/iroha_crypto/src/hash.rs::pub fn prehashed(mut hash:
-- Rust: crates/norito/src/core.rs::pub fn write_enum_tag(
-- Rust: crates/norito/src/core.rs::pub fn write_len_prefixed(

namespace Fastpq.Security.TransactionAuth
open NoritoProof (Bytes digits lengthReader)
open SourceAdmission (Hash)
set_option maxHeartbeats 1000000
set_option maxRecDepth 4096

abbrev Account := Vector UInt8 50

/-- Injective equality atoms for the ledger model. -/
def actorId (a : Account) : Nat := StatementBinding.name a.toList

theorem actor_eq {a b : Account} (h : actorId a = actorId b) : a = b := by
  have eq := StatementBinding.name_eq h
  exact Vector.toList_inj.mp eq

structure Transfer where
  source : TransferPolicy.Asset
  destination : Nat
  quantity : Nat
  deriving DecidableEq

inductive Instruction where
  | transfer (action : Transfer)
  | other (encoding : Bytes)
  deriving DecidableEq

structure Limit where
  kind : Fin 2
  asset : Nat
  amount : Nat
  deriving DecidableEq

/-- Typed projection of an ordinary authority-paid Instructions payload.
The codec retains all metadata values. A missing domain denotes Genesis. -/
structure Payload where
  domain : Option Hash
  authority : Account
  createdMs : UInt64
  instructions : List Instruction
  ttlMs : Option UInt64
  nonce : Option UInt32
  charges : List Limit
  gas : Option UInt64
  metadata : List (String × Bytes)
  attachments : Option Bytes
  deriving DecidableEq

inductive Witness where
  | ed25519 (key : Bytes)
  | other (encoding : Bytes)
  deriving DecidableEq

/-- payloadBytes is the serialization being checked, not an additional
field in the signed wire. The primary signature remains outside the payload. -/
structure Signed where
  payload : Payload
  payloadBytes : Bytes
  witness : Witness
  signature : Bytes
  bundle : Option Bytes

structure Environment where
  encode : Payload → Option Bytes
  decode : Bytes → Option Payload
  frameSize : Signed → Option Nat
  readU64 : Bytes → Option UInt64
  depth : Bytes → Option Nat
  blake256 : Bytes → Hash
  blake384 : Bytes → Bytes → Vector UInt8 48
  decodeEd : Bytes → Option Bytes
  verifyEd : Bytes → Hash → Bytes → Bool
  allowedEd : Bool
  implementedEd : Bool
  maxTxBytes : UInt64
  maxSignatures : Nat
  maxInstructions : Nat
  maxDepth : Nat
  nowNanos : Nat
  driftNanos : Nat
  maxTtlMs : UInt64
  height : UInt64
  requireHeight : Bool
  requireSequence : Bool
  previous : Account → Option UInt64
  seen : Hash → Bool
  registered : Account → Bool
  contract : Account → Bool
  multisigState : Account → Bool

def hash (env : Environment) (bytes : Bytes) : Hash :=
  let h := env.blake256 bytes
  h.set 31 (h[31] ||| 1)

/-- Compact V1 serializes the External tag as a u32, followed by the
compact length and bare payload. Hashing excludes all witness bytes. -/
def external (bytes : Bytes) : Bytes :=
  [0,0,0,0] ++ (digits 10 bytes.length ++ bytes)

theorem external_eq {x y : Bytes} (hx : x.length < 2^64) (hy : y.length < 2^64)
    (h : external x = external y) : x = y := by
  simp only [external,List.append_cancel_left_eq] at h
  have k := congrArg (lengthReader 10) h
  rw [NoritoProof.length_roundtrip _ _ (by decide) (by omega),
      NoritoProof.length_roundtrip _ _ (by decide) (by omega)] at k
  exact (Prod.mk.inj (Option.some.inj k)).2

/-- The account header is 4, the controller tag is 0 and the Ed25519
curve byte is 1. Account commitments use a personalized 48-byte digest. -/
def accountBytes (env : Environment) (key : Bytes) : Bytes :=
  [4,1] ++ (env.blake384 "iroha:acct:id:v1".toUTF8.data.toList
    ([4,0,1,32] ++ key)).toList

def charges : Option (Fin 2) → List Limit → Bool
  | _, [] => true
  | prev, x::xs =>
    decide (0 < x.amount) && prev.all (fun k => decide (k < x.kind)) &&
      charges (some x.kind) xs

theorem charges_iff (prev : Option (Fin 2)) (xs : List Limit) :
    charges prev xs = true ↔ (∀ x ∈ xs, 0 < x.amount) ∧
      (∀ k ∈ prev, ∀ x ∈ xs, k < x.kind) ∧ xs.Pairwise (fun a b => a.kind < b.kind) := by
  induction xs generalizing prev with
  | nil => simp [charges]
  | cons x xs ih =>
    cases prev <;> simp [charges,ih,List.pairwise_cons] <;> grind

/-- Duration comparisons preserve sub-millisecond arrival times.
Two u64 millisecond operands fit in a Duration even at their maxima. -/
def time (env : Environment) (p : Payload) : Bool :=
  decide (p.createdMs.toNat * 1000000 - env.nowNanos ≤ env.driftNanos) &&
  p.ttlMs.any (fun t => decide (t ≠ 0) && decide (t ≤ env.maxTtlMs) &&
    decide (env.nowNanos ≤ (p.createdMs.toNat + t.toNat) * 1000000))

theorem time_iff (env : Environment) (p : Payload) : time env p = true ↔
    p.createdMs.toNat * 1000000 ≤ env.nowNanos + env.driftNanos ∧
    ∃ t, p.ttlMs = some t ∧ t ≠ 0 ∧ t ≤ env.maxTtlMs ∧
      env.nowNanos ≤ (p.createdMs.toNat + t.toNat) * 1000000 := by
  cases h : p.ttlMs <;> simp [time,h,and_assoc,Nat.sub_le_iff_le_add,Nat.add_comm]

/-- none means rejection. A successful inner none leaves the stored
sequence unchanged, including a stale optional sequence. -/
def sequence (required : Bool) (previous offered : Option UInt64) : Option (Option UInt64) :=
  match offered, previous with
  | none, _ => if required then none else some none
  | some n, none => some (some n)
  | some n, some old =>
    if n ≤ old then (if required then none else some none) else some (some n)

theorem sequence_iff (req : Bool) (prev seq : Option UInt64) :
    (sequence req prev seq).isSome = true ↔
    req = false ∨ ∃ n, seq = some n ∧ ∀ old ∈ prev, old < n := by
  cases req <;> cases seq <;> cases prev <;> simp [sequence] <;> grind

theorem sequence_write (req : Bool) (prev seq : Option UInt64) (n : UInt64) :
    sequence req prev seq = some (some n) ↔ seq = some n ∧ ∀ old ∈ prev, old < n := by
  cases req <;> cases seq <;> cases prev <;> simp [sequence] <;> grind

def field (env : Environment) (p : Payload) (name : String) : Option (Option UInt64) :=
  match p.metadata.lookup name with
  | none => some none
  | some bytes => (env.readU64 bytes).map some

def replay (env : Environment) (p : Payload) (entry : Hash) : Bool :=
  !env.seen entry &&
  (field env p "expires_at_height").any (fun expiry =>
    match expiry with
    | none => !env.requireHeight
    | some h => decide (env.height < h)) &&
  (field env p "tx_sequence").any (fun seq =>
    (sequence env.requireSequence (env.previous p.authority) seq).isSome)

def Fresh (env : Environment) (p : Payload) (entry : Hash) : Prop :=
  env.seen entry = false ∧
  ((field env p "expires_at_height" = some none ∧ env.requireHeight = false) ∨
    ∃ h, field env p "expires_at_height" = some (some h) ∧ env.height < h) ∧
  ∃ seq, field env p "tx_sequence" = some seq ∧
    (env.requireSequence = false ∨
      ∃ n, seq = some n ∧ ∀ old ∈ env.previous p.authority, old < n)

theorem replay_iff (env p entry) : replay env p entry = true ↔ Fresh env p entry := by
  have expiry (e : Option (Option UInt64)) :
      e.any (fun k => match k with | none => !env.requireHeight | some h => decide (env.height < h)) =
        true ↔ (e = some none ∧ env.requireHeight = false) ∨
          ∃ h, e = some (some h) ∧ env.height < h := by
    rcases e with _|(_|h) <;> simp
  have sq (s : Option (Option UInt64)) :
      s.any (fun seq => (sequence env.requireSequence (env.previous p.authority) seq).isSome) =
        true ↔ ∃ seq, s = some seq ∧ (env.requireSequence = false ∨
          ∃ n, seq = some n ∧ ∀ old ∈ env.previous p.authority, old < n) := by
    cases s <;> simp [sequence_iff]
  simp only [replay,Fresh,Bool.and_eq_true,Bool.not_eq_true',expiry,sq,and_assoc]

def forbidden : List String :=
  ["sumeragi_heartbeat","fee_sponsor","gas_limit","gas_asset_id"]

def metadata (env : Environment) (p : Payload) : Bool :=
  decide (p.metadata.map Prod.fst).Nodup &&
  forbidden.all (fun k => (p.metadata.lookup k).isNone) &&
  p.metadata.all (fun v => (env.depth v.2).any (fun n => decide (n ≤ env.maxDepth)))

theorem metadata_iff (env p) : metadata env p = true ↔
    (p.metadata.map Prod.fst).Nodup ∧ (∀ k ∈ forbidden, p.metadata.lookup k = none) ∧
    ∀ v ∈ p.metadata, ∃ n, env.depth v.2 = some n ∧ n ≤ env.maxDepth := by
  simp [metadata,and_assoc,Option.any_eq_true]

/-- A decoded public key must re-encode as exactly the key that committed
the authority. Both the key and message passed to verification come from
the transaction. No caller-selected verification target is accepted. -/
def verify (env : Environment) (tx : Signed) : Bool :=
  match tx.witness with
  | .other _ => false
  | .ed25519 key =>
    decide (tx.payload.authority[0] = 4) && tx.bundle.isNone &&
    decide (key.length = 32) && key.any (fun b => decide (b ≠ 0)) &&
    decide (accountBytes env key = tx.payload.authority.toList) &&
    env.allowedEd && env.implementedEd &&
    (env.decodeEd key).any (fun decoded =>
      decide (decoded = key) && env.verifyEd decoded (hash env tx.payloadBytes) tx.signature)

def Verified (env : Environment) (tx : Signed) : Prop :=
  ∃ key, tx.witness = .ed25519 key ∧ tx.payload.authority[0] = 4 ∧
    tx.bundle = none ∧ key.length = 32 ∧ (∃ b ∈ key, b ≠ 0) ∧
    accountBytes env key = tx.payload.authority.toList ∧ env.allowedEd = true ∧
    env.implementedEd = true ∧ env.decodeEd key = some key ∧
    env.verifyEd key (hash env tx.payloadBytes) tx.signature = true

theorem verify_iff (env tx) : verify env tx = true ↔ Verified env tx := by
  cases h : tx.witness with
  | other _ => simp [verify,Verified,h]
  | ed25519 key =>
    have decoded : (env.decodeEd key).any (fun k => decide (k = key) &&
        env.verifyEd k (hash env tx.payloadBytes) tx.signature) = true ↔
        env.decodeEd key = some key ∧ env.verifyEd key (hash env tx.payloadBytes) tx.signature = true := by
      cases env.decodeEd key with
      | none => simp
      | some k => by_cases eq : k = key <;> simp [eq]
    simp only [verify,Verified,h,Witness.ed25519.injEq,exists_eq_left',decoded,
      Bool.and_eq_true,Option.isNone_iff_eq_none,List.any_eq_true,decide_eq_true_eq,and_assoc]

def canonical (env : Environment) (tx : Signed) : Bool :=
  decide (env.encode tx.payload = some tx.payloadBytes) &&
  decide (env.decode tx.payloadBytes = some tx.payload) &&
  decide (tx.payloadBytes.length < 2^64) &&
  (env.frameSize tx).any (fun n => decide (n ≤ env.maxTxBytes.toNat)) &&
  decide (0 < env.maxSignatures) && decide (0 < env.maxInstructions)

def Canonical (env : Environment) (tx : Signed) : Prop :=
  env.encode tx.payload = some tx.payloadBytes ∧
  env.decode tx.payloadBytes = some tx.payload ∧
  tx.payloadBytes.length < 2^64 ∧
  (∃ n, env.frameSize tx = some n ∧ n ≤ env.maxTxBytes.toNat) ∧
  0 < env.maxSignatures ∧ 0 < env.maxInstructions

theorem canonical_iff (env tx) : canonical env tx = true ↔ Canonical env tx := by
  simp only [canonical,Canonical,Bool.and_eq_true,decide_eq_true_eq,Option.any_eq_true,and_assoc]

def check (env : Environment) (tx : Signed) (network entry : Hash)
    (actor : Nat) (action : Transfer) : Bool :=
  let p := tx.payload
  decide (p.domain = some network) && time env p && charges none p.charges &&
  metadata env p && canonical env tx && verify env tx &&
  decide (p.attachments = none) && decide (p.instructions = [.transfer action]) &&
  decide (actorId p.authority = actor) &&
  decide (hash env (external tx.payloadBytes) = entry) &&
  replay env p entry && env.registered p.authority &&
  !env.contract p.authority && !env.multisigState p.authority

/-- All bindings refer to one decoded canonical payload, the same authority
and the same signed transfer. The entry hash identifies the external
execution, while the signature targets the unwrapped payload hash. -/
def Authenticated (env : Environment) (tx : Signed) (network entry : Hash)
    (actor : Nat) (action : Transfer) : Prop :=
  let p := tx.payload
  p.domain = some network ∧
  p.createdMs.toNat * 1000000 ≤ env.nowNanos + env.driftNanos ∧
  (∃ t, p.ttlMs = some t ∧ t ≠ 0 ∧ t ≤ env.maxTtlMs ∧
    env.nowNanos ≤ (p.createdMs.toNat + t.toNat) * 1000000) ∧
  (∀ x ∈ p.charges, 0 < x.amount) ∧
  p.charges.Pairwise (fun a b => a.kind < b.kind) ∧
  (p.metadata.map Prod.fst).Nodup ∧ (∀ k ∈ forbidden, p.metadata.lookup k = none) ∧
  (∀ v ∈ p.metadata, ∃ n, env.depth v.2 = some n ∧ n ≤ env.maxDepth) ∧
  Canonical env tx ∧ Verified env tx ∧
  p.attachments = none ∧ p.instructions = [.transfer action] ∧
  actorId p.authority = actor ∧ hash env (external tx.payloadBytes) = entry ∧
  Fresh env p entry ∧ env.registered p.authority = true ∧
  env.contract p.authority = false ∧ env.multisigState p.authority = false

theorem check_iff (env tx network entry actor action) :
    check env tx network entry actor action = true ↔
      Authenticated env tx network entry actor action := by
  simp only [check,Authenticated,Bool.and_eq_true,decide_eq_true_eq,time_iff,
    charges_iff,metadata_iff,canonical_iff,verify_iff,replay_iff,Bool.not_eq_true',and_assoc]
  simp

/-- Extract the exact verification call. The same authority is read by the
account and replay tables, and is the actor of the ordinary instruction. -/
theorem signed_transfer {env tx network entry actor action}
    (ok : check env tx network entry actor action = true) :
    ∃ key, tx.witness = .ed25519 key ∧
      env.decodeEd key = some key ∧ accountBytes env key = tx.payload.authority.toList ∧
      env.verifyEd key (hash env tx.payloadBytes) tx.signature = true ∧
      env.encode tx.payload = some tx.payloadBytes ∧ env.decode tx.payloadBytes = some tx.payload ∧
      tx.payload.domain = some network ∧ actorId tx.payload.authority = actor ∧
      tx.payload.instructions = [.transfer action] ∧
      hash env (external tx.payloadBytes) = entry ∧ Fresh env tx.payload entry := by
  obtain ⟨domain,_,_,_,_,_,_,_,canon,verified,_,ins,who,id,fresh,_⟩ :=
    (check_iff ..).mp ok
  obtain ⟨key,wit,_,_,_,_,account,_,_,decoded,valid⟩ := verified
  exact ⟨key,wit,decoded,account,valid,canon.1,canon.2.1,domain,who,ins,id,fresh⟩

/-- Equality of the *encoded* external intents fixes both the actor and
instruction without assuming injectivity of either hash. -/
theorem same_intent {env tx tx' network entry actor action network' entry' actor' action'}
    (left : check env tx network entry actor action = true)
    (right : check env tx' network' entry' actor' action' = true)
    (same : external tx.payloadBytes = external tx'.payloadBytes) :
    tx.payload = tx'.payload ∧ network = network' ∧ entry = entry' ∧ actor = actor' ∧ action = action' := by
  obtain ⟨d,_,_,_,_,_,_,_,a,_,_,i,w,h,_⟩ := (check_iff ..).mp left
  obtain ⟨d',_,_,_,_,_,_,_,b,_,_,i',w',h',_⟩ := (check_iff ..).mp right
  have bytes := external_eq a.2.2.1 b.2.2.1 same
  have payload := Option.some.inj (a.2.1.symm.trans ((congrArg env.decode bytes).trans b.2.1))
  rw [payload] at d w i
  rw [same] at h
  exact ⟨payload,Option.some.inj (d.symm.trans d'),h.symm.trans h',w.symm.trans w',
    Instruction.transfer.inj (List.cons.inj (i.symm.trans i')).1⟩

end Fastpq.Security.TransactionAuth
