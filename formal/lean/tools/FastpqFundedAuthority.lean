import FastpqFundedBinding

/-! The selected payment's authority commitment. The preimage is the V1
domain followed by the bare compact account payload. Its count occupies
eight bytes and the account occupies fifty. The witness supplies the
Ed25519 key. The statement below concerns the modeled codecs and hashes. -/

-- Rust: crates/iroha_data_model/src/block/proofs.rs::pub fn fastpq_authority_digest_v1(
-- Rust: crates/iroha_data_model/src/account.rs::impl norito::SerializePayload for AccountId {
-- Rust: crates/norito/src/lib.rs::pub fn encode_adaptive<
namespace Fastpq.Security.FundedAuthority
open NoritoProof (Bytes)
open TransactionAuth (Account actorId)
open SourceAdmission (Hash)
open IteratorExecution (Request)
open FundedBinding (Signed)
set_option maxHeartbeats 1800000
set_option maxRecDepth 16384

def domain : Bytes := "iroha:fastpq:v1:authority|".toUTF8.data.toList

def digest (a : Account) : Hash :=
  HashWriter.new PaymentDigest.payment (domain ++ TransferWire.account a)

theorem chunks (a : Account) :
    HashWriter.newFromChunks PaymentDigest.payment [domain,TransferWire.account a] = digest a := by
  rw [HashWriter.marked]
  simp only [List.flatten_cons,List.flatten_nil,List.append_nil,digest]

theorem size (a : Account) : (domain ++ TransferWire.account a).length = 84 := by
  simp only [List.length_append,TransferWire.account,TransferWire.written,Vector.length_toList]
  rfl

/-- Inverse of the ledger's base-256 equality atom at a known width. -/
def bytes : Nat → Nat → Bytes
  | 0,_ => []
  | n+1,m => (m-1).toUInt8 :: bytes n ((m-1)/256)

theorem read_name (bs : Bytes) : bytes bs.length (StatementBinding.name bs) = bs := by
  induction bs with
  | nil => rfl
  | cons x xs ih =>
    rw [List.length_cons,StatementBinding.name,bytes]
    have val := x.toNat_lt
    have head : (x.toNat + 1 + 256 * StatementBinding.name xs - 1).toUInt8 = x := by
      apply UInt8.toNat_inj.mp
      rw [Nat.toUInt8,UInt8.toNat_ofNat']
      omega
    rw [head,show (x.toNat + 1 + 256 * StatementBinding.name xs - 1) / 256 =
      StatementBinding.name xs by omega,ih]

def authority (actor : Nat) : Hash := digest (TransferWire.fixed 50 (bytes 50 actor))

theorem actor (a : Account) : authority (actorId a) = digest a := by
  have read : bytes 50 (actorId a) = a.toList := by
    simpa only [Vector.length_toList,actorId] using read_name a.toList
  rw [authority,read,TransferWire.fixed_eq]

/-- Replace the whole authority map. All other request data is retained. -/
def specialize (q : Request) : Request :=
  {q with ctx := {q.ctx with selection := {q.ctx.selection with authority := authority}}}

/-- Recover the account from the signed payload and check the actor and
controller against that same wire before installing the concrete map. -/
def install (q : Request) : Option Request := do
  let e ← SignedWire.decode q.signedBytes
  let p ← PayloadWire.decode e.payload
  if PaymentDigest.identity e.key = p.authority.toList ∧ actorId p.authority = q.ctx.request.actor
    then some (specialize q) else none

theorem installed {q r} (made : install q = some r) :
    r = specialize q ∧ ∃ e p, SignedWire.decode q.signedBytes = some e ∧
    PayloadWire.decode e.payload = some p ∧ PaymentDigest.identity e.key = p.authority.toList ∧
    actorId p.authority = q.ctx.request.actor := by
  obtain ⟨e,wire,tail⟩ := Option.bind_eq_some_iff.mp made
  obtain ⟨p,payload,check⟩ := Option.bind_eq_some_iff.mp tail
  split at check
  · next good => exact ⟨(Option.some.inj check).symm,e,p,wire,payload,good⟩
  · contradiction

theorem selected {q t lim b d} (signed : Signed (specialize q) t lim b d) :
    b.effect.authority = digest d.tx.payload.authority := by
  exact signed.2.2.2.1.trans (actor _)

theorem bound {q r t lim b d} (made : install q = some r) (signed : Signed r t lim b d) :
    b.effect.authority = digest d.tx.payload.authority :=
  selected ((installed made).1 ▸ signed)

end Fastpq.Security.FundedAuthority
