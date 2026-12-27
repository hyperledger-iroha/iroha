import Fastpq.Security.PayloadWire
import Fastpq.Security.SignedWire
import Fastpq.Security.NestedRuntime
import Fastpq.Security.SymbolNames

/-! Specialize the signed execution game to the concrete transfer wire.
The transaction environment still supplies cryptographic operations, JSON
depth and ledger context. The external message determines both the payload
and its writer, the frame charge and both unsigned replay fields. -/

-- Rust: crates/iroha_data_model/src/transaction/signed/wire_v1_api.rs::pub const fn canonical_frame_len_from_wire_len_v1(
-- Rust: crates/iroha_data_model/src/transaction/signed/wire_v1.rs::pub const SIGNED_TRANSACTION_FRAME_PADDING_BYTES_V1:
-- Rust: crates/iroha_data_model/src/transaction/signed.rs::pub fn canonical_frame_len(
-- Rust: crates/iroha_core/src/tx.rs::fn signed_encoded_len_for_limit_with_prepared(
-- Rust: crates/norito/src/core.rs::pub fn encoded_frame_len<
-- Rust: crates/norito/src/core.rs::pub(crate) fn payload_padding_for<
-- Rust: crates/iroha_data_model/src/transaction/signed.rs::pub struct TransactionPayload {

namespace Fastpq.Security.Payment
open NoritoProof (Bytes)
open TransactionAuth (Environment Signed)
open AuthenticatedExecution (Evidence)
open FieldRealization FixedAirInputs
set_option maxHeartbeats 2400000
set_option maxRecDepth 8192

/-- The compact frame includes a 40-byte header. The alignment of the
measured transaction divides 40. The V1 transport byte is outside the frame. -/
def frame (tx : Signed) : Option Nat := do
  let .ed25519 key := tx.witness | none
  let e : SignedWire.Envelope := ⟨tx.signature,tx.payloadBytes,key⟩
  let n := 40 + ((SignedWire.encode e).length - 1)
  if n < 2^64 then some n else none

theorem frame_iff {env raw tx n} (wire : SignedWire.read env raw = some tx) :
    frame tx = some n ↔ n = 40 + (raw.length - 1) ∧ n < 2^64 := by
  obtain ⟨e,_,rfl,_,bytes,wit,sig,_⟩ := SignedWire.read_iff.mp wire
  unfold frame
  rw [wit,bytes,sig]
  change (if 40 + ((SignedWire.encode e).length - 1) < 2^64 then
    some (40 + ((SignedWire.encode e).length - 1)) else none) = _ ↔ _
  split
  · next h =>
      constructor
      · intro eq; obtain rfl := Option.some.inj eq; exact ⟨rfl,h⟩
      · rintro ⟨rfl,_⟩; rfl
  · next h =>
      constructor
      · intro eq; contradiction
      · rintro ⟨rfl,fit⟩; exact False.elim (h fit)

def environment (raw : Bytes) (base : Environment) : Environment :=
  { base with
    encode := PayloadWire.writer ((SignedWire.decode raw).bind fun e => PayloadWire.parse e.payload)
    decode := PayloadWire.decode
    frameSize := frame
    readU64 := ReplayFields.unsigned }

def specialize (raw : Bytes) (d : Evidence) : Evidence :=
  { d with env := environment raw d.env }

/-- Only extension keys can require a general Unicode normalizer and a
canonical JSON reader. The two replay keys take the checked decimal path. -/
structure Text where
  nfc : String → Bool
  canonicalJSON : Bytes → Bool

def accepts (t : Text) (entry : ReplayFields.Entry) : Bool :=
  if ReplayFields.replayKey entry.1 then ReplayFields.number entry.2
  else (entry.1.toList.all (fun c => c.toNat < 128) || t.nfc entry.1) &&
    t.canonicalJSON entry.2

theorem numeric (t : Text) {k b} (key : ReplayFields.replayKey k = true) :
    accepts t (k,b) = true ↔ ∃ n, ReplayFields.unsigned b = some n ∧
      b = (toString n).toUTF8.data.toList := by
  simp only [accepts,key,↓reduceIte,ReplayFields.number_iff]

theorem independent (t u : Text) {vs : List ReplayFields.Entry}
    (keys : ∀ v ∈ vs, ReplayFields.replayKey v.1 = true) :
    vs.all (accepts t) = vs.all (accepts u) := by
  induction vs with
  | nil => rfl
  | cons v vs ih =>
    simp only [List.forall_mem_cons] at keys
    rw [List.all_cons,List.all_cons,ih keys.2]
    simp [accepts,keys.1]

def admitted (text : Text) (raw : Bytes) (d : Evidence) (x : TransferAdmission.Request)
    (s : StatementBinding.Source) :=
  SignedWire.admitted raw (specialize raw d) x s ∧ d.tx.payload.metadata.all (accepts text) = true

variable {text : Text} {raw : Bytes} {d : Evidence} {x : TransferAdmission.Request}
  {v : Verifier.Profile Base Extension} {p : AirEvaluator.Program n}
  {sheet : ConcreteAir.Sheet} {s : StatementBinding.Source} {r : LedgerRows.Columns}

theorem writer_eq {env raw tx} (wire : SignedWire.read (environment raw env) raw = some tx) :
    (environment raw env).encode tx.payload = some tx.payloadBytes := by
  obtain ⟨e,ok,eq,hp,hb,_⟩ := SignedWire.read_iff.mp wire
  have h := SignedWire.decode_iff.mpr ⟨ok,eq⟩
  change PayloadWire.writer ((SignedWire.decode raw).bind _) _ = _
  rw [h,hb]
  exact PayloadWire.reencode hp

def Message (raw : Bytes) (d : Evidence) (x : TransferAdmission.Request) :=
  ∃ e y, SignedWire.Valid e ∧ raw = SignedWire.encode e ∧
    PayloadWire.Valid y ∧ e.payload = PayloadWire.encode y ∧
    CompactFields.read 9 e.payload = some (PayloadWire.parts y) ∧
    PayloadWire.project y = d.tx.payload ∧
    TransferWire.decode (TransferWire.encode y.call) = some d.action ∧
    y.network = d.origin.tape.source.network ∧ TransactionAuth.actorId y.authority = x.actor ∧
    TransactionAuth.accountBytes d.env e.key = y.authority.toList ∧
    d.env.verifyEd e.key (TransactionAuth.hash d.env (PayloadWire.encode y)) e.signature = true ∧
    TransactionAuth.hash d.env (TransactionAuth.external (PayloadWire.encode y)) =
      d.origin.tape.entry.hash ∧
    40 + (raw.length - 1) ≤ d.env.maxTxBytes.toNat ∧
    TransactionAuth.Fresh (environment raw d.env) (PayloadWire.project y) d.origin.tape.entry.hash

theorem message (g : admitted text raw d x s) : Message raw d x := by
  obtain ⟨wire,pass⟩ := g.1
  have prepared := ((Bool.and_eq_true ..).mp pass).1
  obtain ⟨_,_,_,_,_,_,auth,_⟩ := (AuthenticatedExecution.prepared_iff ..).mp prepared
  obtain ⟨_,_,_,_,_,_,_,_,canon,_⟩ := auth
  obtain ⟨n,measure,limit⟩ := canon.2.2.2.1
  obtain ⟨rfl,_⟩ := (frame_iff wire).mp measure
  obtain ⟨key,hkey,_,account,sig,_,_,domain,actor,ins,entry,fresh,_⟩ :=
    AuthenticatedExecution.authenticated prepared
  obtain ⟨e,ok,eq,hp,bytes,wit,signature,_⟩ := SignedWire.read_iff.mp wire
  change PayloadWire.decode e.payload = some _ at hp
  obtain ⟨y,parsed,proj⟩ := Option.map_eq_some_iff.mp hp
  obtain ⟨_,valid,enc⟩ := PayloadWire.parse_iff.mp parsed
  obtain ⟨fields,call⟩ := PayloadWire.fields parsed ok.2.1
  rw [wit] at hkey
  obtain rfl := TransactionAuth.Witness.ed25519.inj hkey
  rw [bytes,signature,enc] at sig
  rw [bytes,enc] at entry
  rw [← proj] at actor ins account domain fresh
  have action := TransactionAuth.Instruction.transfer.inj (List.cons.inj ins).1
  exact ⟨e,y,ok,eq,valid,enc,fields,proj,action ▸ call,Option.some.inj domain,
    actor,account,sig,entry,limit,fresh⟩

def Corresponds (text : Text) (raw : Bytes) (d : Evidence) (x : TransferAdmission.Request)
    (v : Verifier.Profile Base Extension) (p : AirEvaluator.Program n) (sheet : ConcreteAir.Sheet)
    (s : StatementBinding.Source) (r : LedgerRows.Columns) :=
  SignedWire.Corresponds raw (specialize raw d) x v p sheet s r ∧ Message raw d x ∧
    d.tx.payload.metadata.all (accepts text) = true

theorem every_witness :
    admitted text raw d x s ∧ LedgerRows.Witness v p sheet s.fixed.statement r ↔
      Corresponds text raw d x v p sheet s r :=
  by
    constructor
    · rintro ⟨g,w⟩
      exact ⟨SignedWire.every_witness.mp ⟨g.1,w⟩,message g,g.2⟩
    · rintro ⟨good,_,policy⟩
      obtain ⟨gate,w⟩ := SignedWire.every_witness.mpr good
      exact ⟨⟨gate,policy⟩,w⟩

theorem pointwise (g : admitted text raw d x s) :
    ConcreteAir.Pointwise v p sheet s.fixed.statement ↔ ∃ r, Corresponds text raw d x v p sheet s r := by
  rw [LedgerRows.witness_iff]
  exact exists_congr fun _ => (and_iff_right g).symm.trans every_witness

open Native Implementation in
noncomputable def completed (v : Verifier.Profile Base Extension) (p : Bytes)
    (h : StatementVerifier.Program) (a : Submission) (log : Oracle.Table)
    (l : Codegen.Segment) (m : NativeAdmission.Resources Bytes) :=
  let b := Codegen.submitted a l
  let s := wire p b
  a.env = Runtime.environment m.thread m.layout m.archive m.metered ∧
  Implementation.admission s = true ∧ VerifierPolicy.envelope s.relation = true ∧
  ∃ d, ((s.bytes = NoritoProof.encode d ∧ ProofArrays.preflight d = true ∧
    NoritoProof.limits s.policy.proof d = true) ∧ s.bytes.length - 40 ≤ m.archive ∧
    (NestedRuntime.reserve m.read m.alloc m.thread s.bytes.length s.policy.allocation
      m.start m.layout d).1 = true) ∧ gate v p h b log d = true

theorem completed_iff (v : Verifier.Profile Base Extension) (p : Bytes)
    (h : StatementVerifier.Program) (a : Implementation.Submission) (log : Oracle.Table)
    (l : Codegen.Segment) (m : NativeAdmission.Resources Bytes) :
    completed v p h a log l m ↔ NativeAdmission.accepted v p h a log l m := by
  simp only [completed,NativeAdmission.accepted,NestedRuntime.reserve_iff]

end Fastpq.Security.Payment
