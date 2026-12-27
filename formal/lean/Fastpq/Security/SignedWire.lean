import Fastpq.Security.NativeAdmission

/-! Compact versioned SignedTransaction. On the single Ed25519 path,
the signature tuple contains a sequence of individually framed bytes.
The final AuthorityWitness uses a byte vector. A canonical re-encoding
check validates all fixed fields, the length representation and EOF.
The payload itself is decoded with the transaction environment. -/

-- Rust: crates/iroha_data_model/src/transaction/signed.rs::pub struct SignedTransaction {
-- Rust: crates/iroha_data_model/src/transaction/signed.rs::pub struct TransactionSignature(
-- Rust: crates/iroha_data_model/src/account/witness.rs::pub enum AuthorityWitness {
-- Rust: crates/iroha_data_model/src/transaction/signed.rs::fn signed_message_hash<
-- Rust: crates/iroha_data_model/src/transaction/signed.rs::fn compute_entrypoint_hash(
-- Rust: crates/norito/src/core.rs::fn write_len_prefixed(
-- Rust: crates/norito/src/core.rs::fn write_element_sequence<
-- Rust: crates/norito/src/core.rs::fn write_byte_slice(

namespace Fastpq.Security.SignedWire
open NoritoProof (Bytes digits lengthReader length_roundtrip)
open TransactionAuth (Environment Signed external)
open AuthenticatedExecution (Evidence)
set_option maxRecDepth 4096
set_option maxHeartbeats 1600000

structure Envelope where
  signature : Bytes
  payload : Bytes
  key : Bytes
  deriving DecidableEq

def Valid (e : Envelope) :=
  e.signature.length = 64 ∧ e.payload.length < 2^64 ∧ e.key.length = 32

instance (e : Envelope) : Decidable (Valid e) := by unfold Valid; infer_instance

/-- Version, field length 138, tuple length 136, u64 sequence count 64. -/
def header : Bytes := [1,138,1,136,1,64,0,0,0,0,0,0,0]

/-- Absent multisig, 50-byte Single, Ed25519 and u64 key length 32. -/
def footer : Bytes := [1,0,50,0,0,0,0,4,0,0,0,0,40,32,0,0,0,0,0,0,0]

def pairs (bs : Bytes) := bs.flatMap fun b => [1,b]

def encode (e : Envelope) :=
  header ++ (pairs e.signature ++ (digits 10 e.payload.length ++
    (e.payload ++ (footer ++ e.key))))

def signature : Nat → Bytes → Option (Bytes × Bytes)
  | 0, bs => some ([],bs)
  | _+1, [] | _+1, [_] => none
  | n+1, _::b::bs => (signature n bs).map fun p => (b::p.1,p.2)

theorem signature_eq (bs r : Bytes) :
    signature bs.length (pairs bs ++ r) = some (bs,r) := by
  induction bs with
  | nil => rfl
  | cons b bs ih =>
    change (signature bs.length (pairs bs ++ r)).map _ = _
    rw [ih]; rfl

def project (raw : Bytes) : Option Envelope := do
  let (sig,tail) ← signature 64 (raw.drop header.length)
  let (n,body) ← lengthReader 10 tail
  return ⟨sig,body.take n,(body.drop n).drop footer.length⟩

theorem project_encode (e : Envelope) (ok : Valid e) : project (encode e) = some e := by
  have len := signature_eq e.signature
  rw [ok.1] at len
  unfold project encode
  rw [List.drop_left,len]
  simp only [bind,Option.bind]
  rw [length_roundtrip _ _ (by decide) (by have := ok.2.1; omega)]
  simp only [List.take_left,List.drop_left,pure]

def decode (raw : Bytes) : Option Envelope :=
  (project raw).bind fun e => if Valid e ∧ raw = encode e then some e else none

theorem decode_iff {raw e} : decode raw = some e ↔ Valid e ∧ raw = encode e := by
  constructor
  · unfold decode
    intro h
    obtain ⟨v,_,hv⟩ := Option.bind_eq_some_iff.mp h
    split at hv
    · obtain rfl := Option.some.inj hv
      assumption
    · contradiction
  · rintro ⟨ok,rfl⟩
    simp [decode,project_encode e ok,ok]

theorem unique {x y : Envelope} (hx : Valid x) (hy : Valid y) (same : encode x = encode y) :
    x = y := by
  exact Option.some.inj ((decode_iff.mpr ⟨hx,rfl⟩).symm.trans (decode_iff.mpr ⟨hy,same⟩))

def read (env : Environment) (raw : Bytes) : Option Signed := do
  let e ← decode raw
  let p ← env.decode e.payload
  return ⟨p,e.payload,.ed25519 e.key,e.signature,none⟩

theorem read_iff {env raw tx} : read env raw = some tx ↔
    ∃ e, Valid e ∧ raw = encode e ∧ env.decode e.payload = some tx.payload ∧
      tx.payloadBytes = e.payload ∧ tx.witness = .ed25519 e.key ∧
      tx.signature = e.signature ∧ tx.bundle = none := by
  constructor
  · intro h
    obtain ⟨e,he,rest⟩ := Option.bind_eq_some_iff.mp h
    obtain ⟨p,hp,done⟩ := Option.bind_eq_some_iff.mp rest
    obtain rfl := Option.some.inj done
    exact ⟨e,(decode_iff.mp he).1,(decode_iff.mp he).2,hp,rfl,rfl,rfl,rfl⟩
  · rintro ⟨e,ok,rfl,hp,hb,hw,hs,hc⟩
    have hd : decode (encode e) = some e := decode_iff.mpr ⟨ok,rfl⟩
    cases tx
    simp_all [read]

open AuthenticatedExecution in
theorem signed_call {raw} {d : Evidence} {x} (wire : read d.env raw = some d.tx) (h : prepared d x = true) :
    ∃ e, Valid e ∧ raw = encode e ∧
      d.env.verifyEd e.key (TransactionAuth.hash d.env e.payload) e.signature = true ∧
      TransactionAuth.hash d.env (external e.payload) = d.origin.tape.entry.hash ∧
      d.tx.payload.instructions = [.transfer d.action] ∧
      TransactionAuth.actorId d.tx.payload.authority = x.actor := by
  obtain ⟨e,ok,bytes,_,p,w,s,_⟩ := read_iff.mp wire
  obtain ⟨key,k,_,_,sig,_,_,_,actor,ins,entry,_⟩ := authenticated h
  rw [w] at k
  obtain rfl := TransactionAuth.Witness.ed25519.inj k
  rw [p,s] at sig
  rw [p] at entry
  exact ⟨e,ok,bytes,sig,entry,ins,actor⟩

open FieldRealization FixedAirInputs

def admitted (raw : Bytes) (d : Evidence) (x : TransferAdmission.Request)
    (s : StatementBinding.Source) :=
  read d.env raw = some d.tx ∧ AuthenticatedExecution.gate d x s = true

def Corresponds (raw : Bytes) (d : Evidence) (x : TransferAdmission.Request)
    (v : Verifier.Profile Base Extension) (p : AirEvaluator.Program n) (sheet : ConcreteAir.Sheet)
    (s : StatementBinding.Source) (r : LedgerRows.Columns) :=
  read d.env raw = some d.tx ∧ AuthenticatedExecution.Corresponds d x v p sheet s r ∧
    ∃ e, Valid e ∧ raw = encode e ∧
      d.env.verifyEd e.key (TransactionAuth.hash d.env e.payload) e.signature = true ∧
      TransactionAuth.hash d.env (external e.payload) = d.origin.tape.entry.hash ∧
      d.tx.payload.instructions = [.transfer d.action] ∧
      TransactionAuth.actorId d.tx.payload.authority = x.actor

variable {raw : Bytes} {d : Evidence} {x : TransferAdmission.Request}
  {v : Verifier.Profile Base Extension} {p : AirEvaluator.Program n}
  {sheet : ConcreteAir.Sheet} {s : StatementBinding.Source} {r : LedgerRows.Columns}

theorem every_witness :
    admitted raw d x s ∧ LedgerRows.Witness v p sheet s.fixed.statement r ↔
      Corresponds raw d x v p sheet s r := by
  constructor
  · rintro ⟨⟨wire,pass⟩,w⟩
    exact ⟨wire,AuthenticatedExecution.every_witness.mp ⟨pass,w⟩,
      signed_call wire ((Bool.and_eq_true ..).mp pass).1⟩
  · rintro ⟨wire,good,_⟩
    obtain ⟨pass,w⟩ := AuthenticatedExecution.every_witness.mpr good
    exact ⟨⟨wire,pass⟩,w⟩

theorem pointwise (g : admitted raw d x s) :
    ConcreteAir.Pointwise v p sheet s.fixed.statement ↔ ∃ r, Corresponds raw d x v p sheet s r := by
  rw [LedgerRows.witness_iff]
  exact exists_congr fun _ => (and_iff_right g).symm.trans every_witness

end Fastpq.Security.SignedWire
