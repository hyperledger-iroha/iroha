import Fastpq.Security.NoritoProofCodec
import Fastpq.Security.ProofArrays
import Sumeragi.NoritoChecksum

/-! Compact q77 proof bytes through decoded, shape-checked proof arrays.
Fields have compact lengths. Every ordinary vector starts with an eight-byte
count. The retained base row and the compressed FRI values use their own
fixed binary representations. Limits here govern the wire and sequence
sizes. The host separately charges allocations and decoder stack depth. -/

-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::struct DeepProof {
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::struct OodAnswers {
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::struct RowOpening {
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::struct QuotientMaskOpening {
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::struct FriRound {
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::struct FriGroup {
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::impl DecodedProof {
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::fn decode_limits_with_allocation(
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::const MAX_TOTAL_ELEMENTS:
-- Rust: crates/fastpq_prover/src/backend/deep_proof/row_values.rs::fn try_deserialize(
-- Rust: crates/fastpq_prover/src/backend/deep_proof/fri_values.rs::fn try_deserialize(
-- Rust: crates/fastpq_prover/src/field.rs::fn from_le_bytes(
-- Rust: crates/iroha_data_model/src/fastpq/commitment.rs::fn try_deserialize(
-- Rust: crates/norito/src/core.rs::fn write_element_sequence<
-- Rust: crates/norito/src/core.rs::struct Header {
-- Rust: crates/norito/src/core.rs::fn schema_hash_with_domain(
-- Rust: crates/norito/src/core.rs::const TYPE_NAME_SCHEMA_HASH_DOMAIN:
-- Rust: crates/norito/src/lib.rs::fn decode_canonical_with_limits_into_slot<
-- Rust: crates/norito/src/lib.rs::fn decode_canonical_with_scopes_into_slot<

namespace Fastpq.Security.NoritoProof
open FieldRealization ProofArrays DecoderRefinement
noncomputable section

def digest := Codec.number 32
def index := Codec.number 4
def scalar := Codec.raw DeepPayload.quartic
def retained := Codec.raw DeepPayload.row

def row : Codec RowOpening :=
  (index.field.pair retained.field).convert
    (fun r => (r.index,r.values)) (fun p => ⟨p.1,p.2⟩) (fun _ => rfl)

def quotient : Codec QuotientMaskOpening :=
  (index.field.pair (scalar.field.pair (scalar.field.pair scalar.field))).convert
    (fun q => (q.index,q.low,q.high,q.mask))
    (fun p => ⟨p.1,p.2.1,p.2.2.1,p.2.2.2⟩) (fun _ => rfl)

def ood : Codec (FixedView.OodAnswers Extension) :=
  let columns := (scalar.array 301 0).field
  let halves := (scalar.array 2 0).field
  (columns.pair (columns.pair halves)).convert
    (fun o => (o.current,o.next,fun i => if i.val = 0 then o.quotient.1 else o.quotient.2))
    (fun p => ⟨p.1,p.2.1,p.2.2 0,p.2.2 1⟩) (fun _ => rfl)

/-- The arity byte counts the omitted coordinate as well. There are
no length prefixes on the following three, seven or fifteen scalars. -/
def fiberCount : Codec Nat where
  put n := [(n+1).toUInt8]
  read
    | [] => none
    | a::rest => if a.toNat = 4 ∨ a.toNat = 8 ∨ a.toNat = 16 then
        some (a.toNat-1,rest) else none
  valid n := decide (n = 3 ∨ n = 7 ∨ n = 15)
  inverse n h r := by
    rcases of_decide_eq_true h with rfl|rfl|rfl <;> rfl

def fiber := Codec.sequence fiberCount scalar

def group : Codec FriGroup :=
  (index.field.pair fiber.field).convert
    (fun g => (g.index,g.values)) (fun p => ⟨p.1,p.2⟩) (fun _ => rfl)

def friRound : Codec FriRound :=
  (group.vector.field.pair digest.vector.field).convert
    (fun r => (r.groups,r.siblings)) (fun p => ⟨p.1,p.2⟩) (fun _ => rfl)

/-- Exactly ten fields in the order of the DeepProof declaration.
The terminal vector is separate from the five opening rounds. -/
def payload : Codec DeepProof :=
  let roots := digest.field.pair (digest.field.pair digest.vector.field)
  let openings := row.vector.field.pair quotient.vector.field
  let siblings := digest.vector.field.pair digest.vector.field
  let last := friRound.vector.field.pair (scalar.array 128 0).field
  (roots.pair (ood.field.pair (openings.pair (siblings.pair last)))).convert
    (fun d => ((d.rowRoot,d.pairRoot,d.friRoots),d.ood,(d.rows,d.quotients),
      (d.rowSiblings,d.pairSiblings),d.rounds,d.terminal))
    (fun p => ⟨p.1.1,p.1.2.1,p.1.2.2,p.2.1,p.2.2.1.1,p.2.2.1.2,
      p.2.2.2.1.1,p.2.2.2.1.2,p.2.2.2.2.1,p.2.2.2.2.2⟩)
    (fun _ => rfl)

/-- First sixteen bytes of SHA-256 over the Norito type-name domain
(including its final zero) and the declared frame identity
fastpq_prover::deep_compact::Sha3MaskedCompositionProofV1. -/
def schema : Bytes :=
  [125,120,67,39,245,184,15,203,4,184,119,204,139,181,56,198]

def header (body : Bytes) : Bytes :=
  [78,82,84,48,0,0] ++ schema ++ [0] ++ writeLE 8 body.length ++
    writeLE 8 (Sumeragi.NoritoChecksum.crc64 body).toNat ++ [2]

def frame (body : Bytes) := header body ++ body

theorem header_width (body : Bytes) : (header body).length = 40 := by
  have size (k n : Nat) : (writeLE k n).length = k := by
    induction k generalizing n <;> simp [writeLE, *]
  simp only [header,List.length_append,size]
  rfl

theorem body_of_frame (body : Bytes) : (frame body).drop 40 = body := by
  rw [frame,← header_width body,List.drop_left]

def encode (d : DeepProof) := frame (payload.put d)

/-- The row and fiber buffers have no vector charge. The two 301-element
OOD vectors, quotient pair and 128-element terminal have fixed counts. -/
def elements (d : DeepProof) :=
  d.friRoots.length + 301 + 301 + 2 + d.rows.length + d.quotients.length +
  d.rowSiblings.length + d.pairSiblings.length + d.rounds.length +
  (d.rounds.map (fun r => r.groups.length + r.siblings.length)).sum + 128

def limits (caller : Nat) (d : DeepProof) : Bool :=
  decide ((encode d).length ≤ min caller 500084) &&
    decide (elements d ≤ 6182) && payload.valid d

/-- The frame and its checksum are checked before field decoding.
Exact re-encoding enforces the version, layout flags and the shortest
representation of every nested length prefix. -/
def decode (caller : Nat) (bs : Bytes) : Option DeepProof :=
  if bs.length ≤ min caller 500084 then
    let body := bs.drop 40
    if bs = frame body then
      (payload.finish body).bind fun d =>
        if preflight d && limits caller d && decide (bs = encode d) then some d else none
    else none
  else none

theorem accepted {caller : Nat} {bs : Bytes} {d : DeepProof}
    (h : decode caller bs = some d) :
    bs = encode d ∧ preflight d = true ∧ limits caller d = true := by
  unfold decode at h
  split at h
  · dsimp only at h
    split at h
    · cases hp : payload.finish (bs.drop 40) with
      | none => rw [hp] at h; contradiction
      | some p =>
        rw [hp,Option.bind_some] at h
        split at h
        · next ok =>
          cases h
          obtain ⟨both,bytes⟩ := Bool.and_eq_true_iff.mp ok
          exact ⟨of_decide_eq_true bytes,Bool.and_eq_true_iff.mp both⟩
        · contradiction
    · contradiction
  · contradiction

theorem roundtrip (caller : Nat) (d : DeepProof)
    (shape : preflight d = true) (bounded : limits caller d = true) :
    decode caller (encode d) = some d := by
  obtain ⟨budget,ok⟩ := Bool.and_eq_true_iff.mp bounded
  have max := of_decide_eq_true (Bool.and_eq_true_iff.mp budget).1
  have drop : (encode d).drop 40 = payload.put d := body_of_frame _
  simp only [decode,if_pos max,drop,show frame (payload.put d) = encode d from rfl,
    if_true,payload.complete _ ok,Option.bind_some,shape,bounded,Bool.true_and,decide_true]

theorem exact (caller : Nat) (bs : Bytes) (d : DeepProof) :
    decode caller bs = some d ↔
      bs = encode d ∧ preflight d = true ∧ limits caller d = true := by
  constructor
  · exact accepted
  · rintro ⟨rfl,h,l⟩
    exact roundtrip caller d h l

theorem unique {caller : Nat} {xs ys : Bytes} {d : DeepProof}
    (x : decode caller xs = some d) (y : decode caller ys = some d) : xs = ys :=
  (accepted x).1.trans (accepted y).1.symm

end
end Fastpq.Security.NoritoProof
