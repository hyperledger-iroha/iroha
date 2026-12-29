import FastpqPortKey

/-! Full quantity-key projection of `funded_preparation.rs::keys`.
Supply and lifecycle each contain one complete definition/incarnation
pair. The two arms use different four-byte tags in the same V1 frame.
Recovery below projects emitted bytes, without validating arbitrary input. -/
namespace Fastpq.Security.FundedKey
open NoritoProof (Bytes)
open SourceAdmission (Hash)
open GrantLookup (Key)
open TransferWire (Definition splitField readDefinition fixed written)
open StatementBinding (field frame header)
open DecoderRefinement (writeLE)
set_option maxHeartbeats 950000
set_option maxRecDepth 8192

structure Asset where
  definition : Definition
  token : Hash
  deriving DecidableEq

inductive Port where
  | balance (i : Hash) (k : Key)
  | supply (a : Asset)
  | lifecycle (a : Asset)
  deriving DecidableEq

def Port.asset : Port → Asset
  | .balance i k => ⟨k.definition,i⟩
  | .supply a | .lifecycle a => a

def name (a : Asset) : Bytes := PortKey.asset a.token a.definition

def encode : Port → Bytes
  | .balance i k => PortKey.encode i k
  | .supply a => PortKey.domain ++ frame PortKey.schema (writeLE 4 1 ++ field (name a))
  | .lifecycle a => PortKey.domain ++ frame PortKey.schema (writeLE 4 2 ++ field (name a))

def readName (raw : Bytes) : Asset :=
  let a := splitField raw
  let h := (splitField (splitField a.2).1).1
  ⟨readDefinition a.1,fixed 32 h⟩

theorem name_recover (a : Asset) : readName (name a) = a := by
  simp only [readName,name,PortKey.asset,TransferWire.split_append,
    TransferWire.split_single,TransferWire.fixed_eq,TransferWire.read_definition]

theorem name_eq {a b : Asset} : name a = name b ↔ a = b := by
  constructor
  · intro eq
    simpa only [name_recover] using congrArg readName eq
  · rintro rfl
    rfl

private theorem header_size (body : Bytes) : (header PortKey.schema body).length = 40 := by
  simp only [header,List.length_append,written]
  rfl

def parts (raw : Bytes) : Nat × Bytes :=
  let b := (raw.drop PortKey.domain.length).drop 40
  (DecoderRefinement.little (b.take 4),(splitField (b.drop 4)).1)

private theorem stripped (j : Nat) (x : Bytes) (fit : j < 256^4) :
    parts (PortKey.domain ++ frame PortKey.schema (writeLE 4 j ++ field x)) = (j,x) := by
  let b := writeLE 4 j ++ field x
  have front : b.take 4 = writeLE 4 j :=
    written 4 j ▸ List.take_left (l₁ := writeLE 4 j) (l₂ := field x)
  have back : b.drop 4 = field x :=
    written 4 j ▸ List.drop_left (l₁ := writeLE 4 j) (l₂ := field x)
  have body : (frame PortKey.schema b).drop 40 = b := by
    rw [frame,← header_size b,List.drop_left]
  change parts (PortKey.domain ++ frame PortKey.schema b) = (j,x)
  simp only [parts,List.drop_left,body,front,back,TransferWire.load _ _ fit,TransferWire.split_single]

def read (raw : Bytes) : Port :=
  let (tag,body) := parts raw
  if tag = 1 then .supply (readName body)
  else if tag = 2 then .lifecycle (readName body)
  else .balance (PortKey.read raw).1 (PortKey.read raw).2

theorem recover (p : Port) : read (encode p) = p := by
  cases p with
  | balance i k =>
    have eq : parts (encode (.balance i k)) = (0,PortKey.balance i k) :=
      stripped 0 _ (by decide)
    rw [read,eq,encode,PortKey.recover]
    rfl
  | supply a =>
    have eq : parts (encode (.supply a)) = (1,name a) := stripped 1 _ (by decide)
    simp [read,eq,name_recover]
  | lifecycle a =>
    have eq : parts (encode (.lifecycle a)) = (2,name a) := stripped 2 _ (by decide)
    simp [read,eq,name_recover]

theorem encode_eq {p q : Port} : encode p = encode q ↔ p = q := by
  constructor
  · intro eq
    simpa only [recover] using congrArg read eq
  · rintro rfl
    rfl

theorem disjoint (i : Hash) (k : Key) (a b : Asset) :
    PortKey.encode i k ≠ encode (.supply a) ∧
    PortKey.encode i k ≠ encode (.lifecycle b) ∧
    encode (.supply a) ≠ encode (.lifecycle b) := by
  change encode (.balance i k) ≠ _ ∧ encode (.balance i k) ≠ _ ∧ _
  simp [Ne,encode_eq]

def sizeOfKey : Port → Nat
  | .balance _ k => if k.scope.isSome then 227 else 217
  | .supply _ | .lifecycle _ => 151

theorem name_size (a : Asset) : (name a).length = 67 :=
  PortKey.asset_size a.token a.definition

theorem size (p : Port) : (encode p).length = sizeOfKey p := by
  cases p with
  | balance i k => exact PortKey.size i k
  | supply a | lifecycle a =>
    rw [encode,List.length_append,frame,List.length_append,header_size,
      List.length_append,written,field,List.length_append,name_size]
    rfl

end Fastpq.Security.FundedKey
