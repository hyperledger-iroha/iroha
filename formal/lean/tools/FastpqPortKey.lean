import FastpqGrantLookup

/-! Canonical Norito keys of ordinary execution-effect balance ports. The
borrowed view forwards each payload and declares the frame identity of
FastpqExecutionQuantityKeyV1. Its Balance arm includes the incarnation
token and exact scope. AXT's transfer_balance_key is a different type.

The recovery function projects fields of emitted bytes. It is not a
decoder for untrusted input. The theorem holds for all fixed-width field
values, hence in particular for valid accounts, UUIDs and registry tokens.
TODO: derive the registry token and the initial typed ports from node state,
and relate the compiled reserved-buffer writer to the bytes below. -/

-- Rust: crates/fastpq_prover/src/gadgets/public_transfer_statement/execution_effect/funded_preparation.rs::fn keys(
-- Rust: crates/fastpq_prover/src/gadgets/public_transfer_statement/execution_effect/funded_preparation.rs::fn frame<
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect.rs::pub fn execution_quantity_key_v1(
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect.rs::pub struct FastpqExecutionBalanceV1 {
-- Rust: crates/iroha_data_model/src/nexus/axt.rs::pub struct AxtAssetIncarnationV1(Hash);
-- Rust: crates/iroha_crypto/src/hash.rs::impl norito::core::SerializePayload for Hash {

namespace Fastpq.Security.PortKey
open NoritoProof (Bytes)
open SourceAdmission (Hash)
open GrantLookup (Key)
open TransferWire (Definition account definition scope triple untriple splitField
  fixed readAccount readDefinition readScope written)
open StatementBinding (field frame header)
open DecoderRefinement (writeLE)
set_option maxHeartbeats 750000
set_option maxRecDepth 8192

def domain : Bytes := "iroha:fastpq:execution-quantity-key:v1".toUTF8.data.toList ++ [0]

/-- The V1 type-name identifier for iroha_data_model::fastpq::FastpqExecutionQuantityKeyV1. -/
def schema : Bytes := [202,65,71,251,202,184,103,199,14,154,68,210,135,51,187,159]

/-- AxtAssetIncarnationV1 contains a single Hash field. -/
def asset (i : Hash) (d : Definition) : Bytes :=
  field (definition d) ++ field (field i.toList)

def balance (i : Hash) (k : Key) : Bytes :=
  triple (asset i k.definition) (account k.account) (scope k.scope)

def payload (i : Hash) (k : Key) : Bytes := writeLE 4 0 ++ field (balance i k)

def encode (i : Hash) (k : Key) : Bytes := domain ++ frame schema (payload i k)

def read (raw : Bytes) : Hash × Key :=
  let parts := untriple (splitField (((raw.drop domain.length).drop 40).drop 4)).1
  let a := splitField parts.1
  let h := (splitField (splitField a.2).1).1
  (fixed 32 h, ⟨readAccount parts.2.1, readDefinition a.1, readScope parts.2.2⟩)

private theorem header_size (bs : Bytes) : (header schema bs).length = 40 := by
  simp only [header,List.length_append,written]
  rfl

private theorem body (i : Hash) (k : Key) :
    ((((encode i k).drop domain.length).drop 40).drop 4) = field (balance i k) := by
  rw [encode,List.drop_left,frame,← header_size (payload i k),List.drop_left,payload]
  exact List.drop_left (l₁ := writeLE 4 0) (l₂ := field (balance i k))

theorem recover (i : Hash) (k : Key) : read (encode i k) = (i,k) := by
  simp only [read,body,TransferWire.split_single,balance,TransferWire.untriple_eq,
    asset,TransferWire.split_append,TransferWire.fixed_eq,TransferWire.read_account,
    TransferWire.read_definition,TransferWire.read_scope]

theorem encode_eq {i j : Hash} {k l : Key} :
    encode i k = encode j l ↔ i = j ∧ k = l := by
  constructor
  · intro eq
    have h := congrArg read eq
    rwa [recover,recover,Prod.mk.injEq] at h
  · rintro ⟨rfl,rfl⟩
    rfl

/-- A single incarnation is shared by both ports of an ordinary transfer. -/
theorem same {i : Hash} {k l : Key} :
    encode i k = encode i l ↔ k.project = l.project := by
  rw [encode_eq,GrantLookup.key_eq,eq_self,true_and]

private theorem inline_size {bs : Bytes} {n : Nat} (eq : bs.length = n) (small : n < 128) :
    (field bs).length = 1 + n := by
  rw [field,List.length_append,eq,NoritoProof.digits]
  simp only [small,↓reduceIte]
  rfl

private theorem pairs (bs : Bytes) : (bs.flatMap fun b => [1,b]).length = 2*bs.length := by
  induction bs with
  | nil => rfl
  | cons b bs ih => simp [ih]; omega

theorem asset_size (i : Hash) (d : Definition) : (asset i d).length = 67 := by
  have a : (definition d).length = 32 := by rw [definition,pairs]; simp
  have b : i.toList.length = 32 := by simp
  rw [asset,List.length_append,inline_size a (by decide),
    inline_size (inline_size b (by decide)) (by decide)]

theorem balance_size (i : Hash) (k : Key) :
    (balance i k).length = if k.scope.isSome then 142 else 132 := by
  have a : (account k.account).length = 58 := by simp [account,written]
  rw [balance,triple,List.length_append,List.length_append,
    inline_size (asset_size i k.definition) (by decide),inline_size a (by decide)]
  cases k.scope with
  | none => rfl
  | some id =>
    have s : (scope (some id)).length = 14 := by simp [scope,written]
    rw [inline_size s (by decide)]
    rfl

/-- Both compact balance lengths take two bytes. The domain is 39 bytes,
the header 40 and the Balance tag four. -/
theorem size (i : Hash) (k : Key) :
    (encode i k).length = if k.scope.isSome then 227 else 217 := by
  rw [encode,List.length_append,frame,List.length_append,header_size,payload,
    List.length_append,written,field,List.length_append,balance_size]
  split <;> rfl

end Fastpq.Security.PortKey
