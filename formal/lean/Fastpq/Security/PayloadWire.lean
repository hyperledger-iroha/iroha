import Fastpq.Security.ReplayFields
import Fastpq.Security.FeeWire

/-! Canonical non-genesis payment payloads with one transfer, an authority
fee intent, positive TTL and no attachment. The typed view preserves the
original UUIDs, account commitments and normalized decimals. The projection
to transaction policy determines the whole signed message. -/

-- Rust: crates/iroha_data_model/src/transaction/signed.rs::pub enum TransactionDomain {
-- Rust: crates/iroha_data_model/src/transaction/signed.rs::pub struct TransactionPayload {
-- Rust: crates/iroha_data_model/src/transaction/signed.rs::impl<'a> norito::core::DecodeFromSlice<'a> for model::TransactionPayload {
-- Rust: crates/iroha_data_model/src/id.rs::pub struct NetworkId(
-- Rust: crates/iroha_crypto/src/hash.rs::fn is_lsb_1(

namespace Fastpq.Security.PayloadWire
open NoritoProof (Bytes)
open DecoderRefinement (writeLE)
open CompactFields
open TransactionAuth (Payload Account)
open TransferWire (account accountOK)
set_option maxHeartbeats 1800000
set_option maxRecDepth 4096

structure Fields where
  network : SourceAdmission.Hash
  authority : Account
  created : UInt64
  call : TransferWire.Fields
  ttl : UInt64
  nonce : Option UInt32
  fees : FeeWire.Fees
  entries : List ReplayFields.Entry
  deriving DecidableEq

def Valid (x : Fields) :=
  x.network[31].toNat % 2 = 1 ∧ accountOK x.authority ∧ TransferWire.Valid x.call ∧
    x.ttl ≠ 0 ∧ x.nonce ≠ some 0 ∧ x.fees.Valid ∧ (x.entries.map Prod.fst).Pairwise (· < ·)

instance (x) : Decidable (Valid x) := by unfold Valid; infer_instance

def project (x : Fields) : Payload :=
  ⟨some x.network,x.authority,x.created,[.transfer (TransferWire.project x.call)],
    some x.ttl,x.nonce,x.fees.limits.map FeeWire.Charge.limit,x.fees.gas,x.entries,none⟩

def parts (x : Fields) : List Bytes :=
  [[0,0,0,0,32] ++ x.network.toList,account x.authority,writeLE 8 x.created.toNat,
   TransferWire.encode x.call,FeeWire.optionBytes 8 (some x.ttl.toNat),
   FeeWire.optionBytes 4 (x.nonce.map UInt32.toNat),FeeWire.encode x.fees,
   ReplayFields.encode x.entries,[0]]

def encode (x : Fields) := pack (parts x)

def inspect (raw : Bytes) : Option Fields := do
  let [net,auth,time,exe,life,seq,fee,metadata,[0]] ← read 9 raw | none
  let created ← fixed 8 time
  let some ttl ← optional 8 life | none
  let nonce ← optional 4 seq
  let fees ← FeeWire.decode fee
  let entries ← ReplayFields.parse metadata
  return ⟨TransferWire.fixed 32 (net.drop 5),TransferWire.readAccount auth,
    UInt64.ofNat created,TransferWire.extract exe,UInt64.ofNat ttl,
    nonce.map UInt32.ofNat,fees,entries⟩

def parse (raw : Bytes) : Option Fields := do
  let x ← inspect raw
  if Valid x ∧ raw = encode x then some x else none

theorem parse_iff {raw x} : parse raw = some x ↔
    inspect raw = some x ∧ Valid x ∧ raw = encode x := by
  constructor
  · intro h
    obtain ⟨v,hv,r⟩ := Option.bind_eq_some_iff.mp h
    split at r
    · next good =>
      obtain rfl := Option.some.inj r
      exact ⟨hv,good⟩
    · contradiction
  · rintro ⟨hv,good⟩
    exact Option.bind_eq_some_iff.mpr ⟨x,hv,if_pos good⟩

def decode (raw : Bytes) : Option Payload := (parse raw).map project

theorem decode_iff {raw p} : decode raw = some p ↔
    ∃ x, inspect raw = some x ∧ Valid x ∧ raw = encode x ∧ project x = p := by
  simp only [decode,Option.map_eq_some_iff,parse_iff,and_assoc]

theorem fields {raw x} (h : parse raw = some x) (small : raw.length < 2^64) :
    read 9 raw = some (parts x) ∧
    TransferWire.decode (TransferWire.encode x.call) = some (TransferWire.project x.call) := by
  obtain ⟨inspected,ok,rfl⟩ := parse_iff.mp h
  have count : (parts x).length = 9 := rfl
  have sized : Sized (parts x) := by
    intro b hb
    have bound : b.length ≤ (pack (parts x)).length := by
      clear inspected small
      generalize parts x = ys at hb ⊢
      induction ys with
      | nil => cases hb
      | cons c cs ih =>
        simp only [List.mem_cons] at hb
        rw [pack,List.flatMap_cons,List.length_append]
        cases hb with
        | inl same => subst b; simp [wrap]; omega
        | inr rest =>
          have := ih rest
          unfold pack at this
          omega
    have le : (pack (parts x)).length < 2^64 := by
      exact small
    exact Nat.lt_of_le_of_lt bound le
  exact ⟨read_iff.mpr ⟨count,sized,rfl⟩,TransferWire.decode_iff.mpr ⟨_,ok.2.2.1,rfl,rfl⟩⟩

theorem project_eq {a b} (ha : Valid a) (hb : Valid b) (eq : project a = project b) :
    a = b := by
  simp only [project,Payload.mk.injEq,Option.some.injEq,List.cons.injEq,
    TransactionAuth.Instruction.transfer.injEq,and_true] at eq
  obtain ⟨n,t,d,c,l,s,f,g,m⟩ := eq
  have action := TransferWire.project_eq ha.2.2.1 hb.2.2.1 c
  have limits := FeeWire.limits_eq ha.2.2.2.2.2.1.1 hb.2.2.2.2.2.1.1 f
  have fees : a.fees = b.fees := by
    have ext (x y : FeeWire.Fees) (h : x.limits = y.limits) (j : x.gas = y.gas) : x = y := by
      cases x; cases y; simp_all only
    exact ext _ _ limits g
  cases a; cases b; simp_all only

theorem unique {r s p} (hr : decode r = some p) (hs : decode s = some p) : r = s := by
  obtain ⟨a,_,ha,rfl,ea⟩ := decode_iff.mp hr
  obtain ⟨b,_,hb,rfl,eb⟩ := decode_iff.mp hs
  exact congrArg encode (project_eq ha hb (ea.trans eb.symm))

/-- Re-emit from the typed view, checking that the view still describes
the caller's projection. No raw byte slice is retained by this writer. -/
def writer (view : Option Fields) (p : Payload) : Option Bytes := do
  let x ← view
  if project x = p then some (encode x) else none

theorem reencode {raw p} (h : decode raw = some p) : writer (parse raw) p = some raw := by
  obtain ⟨x,hx,rfl⟩ := Option.map_eq_some_iff.mp h
  rw [writer,hx]
  exact if_pos rfl |>.trans (congrArg some (parse_iff.mp hx).2.2.symm)

end Fastpq.Security.PayloadWire
