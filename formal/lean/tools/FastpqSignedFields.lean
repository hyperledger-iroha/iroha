import FastpqSignatureCursor

/-! Compact single-signature envelope. Relate the field readers to the
canonical wire format before interpreting the payload, checking the
Ed25519 point or verifying a signature. -/
-- Rust: crates/iroha_data_model/src/transaction/signed.rs::pub struct TransactionSignature(
-- Rust: crates/iroha_data_model/src/account/witness.rs::pub enum AuthorityWitness {
namespace Fastpq.Security.SignedFields
open NoritoProof (Bytes digits)
open SignedWire (Envelope Valid)
open CompactFields (wrap pack width)
open DecoderRefinement (writeLE)
open SignatureCursor (present unpack)
set_option maxHeartbeats 800000
set_option maxRecDepth 8192

def sigBody (sig : Bytes) := wrap (SignatureCursor.sequence sig)
def keyBody (key : Bytes) := writeLE 4 0 ++ pack [writeLE 4 0,writeLE 8 key.length ++ key]
def bodies (e : Envelope) : List Bytes := [sigBody e.signature,e.payload,[0],keyBody e.key]

theorem geometry {sig : Bytes} (h : sig.length = 64) :
    (SignatureCursor.sequence sig).length = 136 ∧ (sigBody sig).length = 138 := by
  have size : (SignatureCursor.sequence sig).length = 136 := by
    rw [SignatureCursor.sequence,List.length_append,width,SignatureCursor.pairs_length,h]
  exact ⟨size,by rw [sigBody,wrap,List.length_append,size];rfl⟩

def tag : Bytes := writeLE 4 0 ++ wrap (writeLE 4 0) ++ digits 10 40 ++ writeLE 8 32

theorem key_eq {key : Bytes} (h : key.length = 32) :
    keyBody key = tag ++ key := by
  simp only [keyBody,pack,List.flatMap_cons,List.flatMap_nil,List.append_nil,wrap,
    List.length_append,width,h,tag,List.append_assoc]

theorem key_size {key : Bytes} (h : key.length = 32) : (keyBody key).length = 50 := by
  rw [key_eq h,List.length_append,h];rfl

theorem framing {e : Envelope} (h : Valid e) :
    SignedWire.encode e = 1 :: pack (bodies e) := by
  obtain ⟨n,sz⟩ := geometry h.1
  have front : wrap (sigBody e.signature) =
      [138,1,136,1,64,0,0,0,0,0,0,0] ++ SignedWire.pairs e.signature := by
    rw [wrap,sz,sigBody,wrap,n,SignatureCursor.sequence,h.1]
    rfl
  have last : wrap (keyBody e.key) = digits 10 50 ++ (tag ++ e.key) := by
    rw [wrap,key_size h.2.2,key_eq h.2.2]
  simp only [bodies,pack,List.flatMap_cons,List.flatMap_nil,List.append_nil,front,last]
  rw [wrap,List.append_assoc,List.append_assoc (digits 10 e.payload.length)]
  rfl

def signature (limit : Nat) (grant : Nat → Bool) (raw : Bytes) : Option Bytes := do
  let seq ← CompactFields.one raw
  let sig ← unpack limit grant seq
  if sig.length = 64 then some sig else none

theorem signature_iff {limit grant raw sig} :
    signature limit grant raw = some sig ↔ sig.length = 64 ∧
    present sig = true ∧ 0 < limit ∧ grant 64 = true ∧ raw = sigBody sig := by
  constructor
  · intro h
    obtain ⟨seq,one,more⟩ := Option.bind_eq_some_iff.mp h
    obtain ⟨xs,read,done⟩ := Option.bind_eq_some_iff.mp more
    split at done
    · rename_i len
      cases done
      obtain ⟨ok,_,yes,pos,rfl⟩ := SignatureCursor.unpack_iff.mp read
      rw [len] at yes
      exact ⟨len,ok,pos,yes,(CompactFields.one_iff.mp one).2⟩
    · contradiction
  · rintro ⟨len,ok,pos,yes,rfl⟩
    have small : (SignatureCursor.sequence sig).length < 2^64 := by
      rw [(geometry len).1];decide
    unfold signature
    refine Option.bind_eq_some_iff.mpr ⟨_,CompactFields.one_iff.mpr ⟨small,rfl⟩,?_⟩
    exact Option.bind_eq_some_iff.mpr ⟨sig,SignatureCursor.unpack_iff.mpr
      ⟨ok,by omega,by rw [len,yes],pos,rfl⟩,by simp only [len,↓reduceIte]⟩

def witness (raw : Bytes) : Option Bytes :=
  if raw.take tag.length = tag ∧ (raw.drop tag.length).length = 32
    then some (raw.drop tag.length) else none

theorem witness_iff {raw key} : witness raw = some key ↔
    key.length = 32 ∧ raw = keyBody key := by
  unfold witness
  constructor
  · intro h
    split at h
    · rename_i ok
      cases h
      rw [key_eq ok.2]
      exact ⟨ok.2,by simpa only [ok.1] using (List.take_append_drop tag.length raw).symm⟩
    · contradiction
  · rintro ⟨size,rfl⟩
    simp [key_eq size,size]

/-- Exact decomposition of the versioned wire after the child calls.
The additional conditions belong to the signature reader. -/
theorem fields_iff {body limit grant} {e : Envelope} :
    (∃ sig pay multi wit, CompactFields.read 4 body = some [sig,pay,multi,wit] ∧
      signature limit grant sig = some e.signature ∧ e.payload = pay ∧
      multi = [0] ∧ witness wit = some e.key) ↔
    SignedWire.decode (1::body) = some e ∧ present e.signature = true ∧
    0 < limit ∧ grant 64 = true := by
  rw [SignedWire.decode_iff]
  constructor
  · rintro ⟨sig,pay,multi,wit,splitBody,sigOK,rflPay,rfl,witOK⟩
    subst pay
    obtain ⟨sz,ok,pos,yes,rfl⟩ := signature_iff.mp sigOK
    obtain ⟨len,rfl⟩ := witness_iff.mp witOK
    obtain ⟨_,small,rfl⟩ := CompactFields.read_iff.mp splitBody
    have v : Valid e := ⟨sz,small e.payload (by simp),len⟩
    exact ⟨⟨v,(framing v).symm⟩,ok,pos,yes⟩
  · rintro ⟨⟨v,eq⟩,ok,pos,yes⟩
    rw [framing v] at eq
    cases List.cons.inj eq |>.2
    refine ⟨sigBody e.signature,e.payload,[0],keyBody e.key,?_,
      signature_iff.mpr ⟨v.1,ok,pos,yes,rfl⟩,rfl,rfl,witness_iff.mpr ⟨v.2.2,rfl⟩⟩
    refine CompactFields.read_iff.mpr ⟨rfl,?_,rfl⟩
    intro b hb
    simp only [List.mem_cons,List.not_mem_nil,or_false] at hb
    rcases hb with rfl|rfl|rfl|rfl
    · rw [(geometry v.1).2];decide
    · exact v.2.1
    · decide
    · rw [key_size v.2.2];decide

end Fastpq.Security.SignedFields
