import FastpqDeployAliasStore

/-! SNS feeds BLAKE3 one version byte, the two bytes of the suffix
in network order and the complete UTF-8 label. Storage paths print
the suffix in decimal. Injectivity below is only for the byte string. -/
-- Rust: crates/iroha_data_model/src/sns/mod.rs::pub fn name_hash(&self) -> [u8; 32] {
namespace Fastpq.Security.DeploySelector
open Iroha.Isi.Asset.Routing (Selector)
open DeployAliasStore (Record Read Store)
open NoritoProof (Bytes)
open SourceAdmission (Hash)
set_option maxRecDepth 16384

def preimage (version : UInt8) (suffix : UInt16) (label : String) : Bytes :=
  version :: (suffix.toNat / 256).toUInt8 :: suffix.toNat.toUInt8 :: label.toUTF8.data.toList

theorem injective {a b i j l r} (same : preimage a i l = preimage b j r) :
    a = b ∧ i = j ∧ l = r := by
  simp only [preimage,List.cons.injEq] at same
  obtain ⟨v,high,low,body⟩ := same
  refine ⟨v,UInt16.toNat_inj.mp ?_,String.toByteArray_inj.mp (ByteArray.ext (Array.toList_inj.mp body))⟩
  have li := i.toNat_lt
  have lj := j.toNat_lt
  rw [← UInt8.toNat_inj] at high low
  simp only [Nat.toUInt8,UInt8.toNat_ofNat'] at high low
  omega

structure Directory where
  blake3 : Bytes → Hash
  rows : List (String × Read)

def bytes (s : Selector) := preimage s.version.toUInt8 s.suffix.toUInt16 s.label
def store (x : Directory) : Store := ⟨fun s => x.blake3 (bytes s),x.rows⟩

theorem record (x : Directory) (r : Record) :
    (store x).hash r.selector = x.blake3 (preimage r.version r.suffix r.label) := by
  simp [store,Record.selector,bytes]

theorem account (x : Directory) (label : String) :
    (store x).hash ⟨1,0x1001,label⟩ = x.blake3 (1 :: 16 :: 1 :: label.toUTF8.data.toList) := by
  have digits : (bytes ⟨1,0x1001,""⟩).take 3 = [1,16,1] := by decide
  simp only [bytes,preimage,List.take_succ_cons,List.take_zero,List.cons.injEq,and_true] at digits
  simp only [store,bytes,preimage,digits.1,digits.2.1,digits.2.2]

theorem space (x : Directory) (label : String) :
    (store x).hash ⟨1,0x1003,label⟩ = x.blake3 (1 :: 16 :: 3 :: label.toUTF8.data.toList) := by
  have digits : (bytes ⟨1,0x1003,""⟩).take 3 = [1,16,3] := by decide
  simp only [bytes,preimage,List.take_succ_cons,List.take_zero,List.cons.injEq,and_true] at digits
  simp only [store,bytes,preimage,digits.1,digits.2.1,digits.2.2]

#print axioms injective
#print axioms record
#print axioms account
#print axioms space
end Fastpq.Security.DeploySelector
