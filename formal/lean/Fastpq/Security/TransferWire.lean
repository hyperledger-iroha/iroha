import Fastpq.Security.TransactionAuth

/-! The compact Executable for a singleton TransferBox::Asset. Decode
the nested fields, then reconstruct the complete bytes, including the
instruction identifier, schema, CRC64 and compact lengths. The account
and UUID labels use the same injective byte numbering as the actor. -/

-- Rust: crates/iroha_data_model/src/transaction/executable.rs::pub enum Executable {
-- Rust: crates/iroha_data_model/src/isi/mod.rs::impl norito::core::SerializePayload for InstructionBox {
-- Rust: crates/iroha_data_model/src/isi/mod.rs::fn write_instruction_pair_prefix<
-- Rust: crates/iroha_data_model/src/isi/transfer.rs::pub enum TransferBox {
-- Rust: crates/iroha_data_model/src/isi/transfer.rs::pub struct Transfer<
-- Rust: crates/iroha_data_model/src/asset/id.rs::impl SerializePayload for AssetId {
-- Rust: crates/iroha_data_model/src/asset/id.rs::impl SerializePayload for AssetDefinitionId {
-- Rust: crates/iroha_data_model/src/asset/id.rs::fn is_uuid_v4_bytes(
-- Rust: crates/iroha_data_model/src/asset/id.rs::pub enum AssetBalanceScope {
-- Rust: crates/iroha_model_base/src/topology.rs::pub struct DataSpaceId(u64);
-- Rust: crates/iroha_data_model/src/account.rs::impl norito::SerializePayload for AccountId {
-- Rust: crates/iroha_data_model/src/account/commitment.rs::pub fn parse(bytes: &[u8])
-- Rust: crates/iroha_data_model/src/account/commitment.rs::fn header_class(
-- Rust: crates/iroha_primitives/src/numeric.rs::impl SerializePayload for Quantity {
-- Rust: crates/iroha_primitives/src/numeric.rs::pub fn try_new<T: Into<BigInt>>
-- Rust: crates/iroha_primitives/src/bigint.rs::impl SerializePayload for BigInt {
-- Rust: crates/iroha_primitives/src/bigint.rs::pub fn twos_byte_len(
-- Rust: crates/norito/src/core.rs::pub fn write_enum_tag(
-- Rust: crates/norito/src/core.rs::pub fn write_element_sequence<
-- Rust: crates/norito/src/core.rs::pub fn write_len_prefixed(
-- Rust: crates/norito/src/core.rs::struct Header {

namespace Fastpq.Security.TransferWire
open NoritoProof (Bytes digits lengthReader length_roundtrip)
open DecoderRefinement (little writeLE)
open StatementBinding (field frame header name)
open TransactionAuth (Account Transfer actorId)
set_option maxHeartbeats 1500000
set_option maxRecDepth 6144

theorem written (n x : Nat) : (writeLE n x).length = n := by
  induction n generalizing x <;> simp [writeLE, *]

theorem load (n x : Nat) (h : x < 256^n) : little (writeLE n x) = x := by
  induction n generalizing x with
  | zero => simp [little,writeLE]; simp at h; omega
  | succ n ih =>
    rw [Nat.pow_succ] at h
    rw [writeLE,little,ih _ (by omega),Nat.toUInt8,UInt8.toNat_ofNat']
    omega

theorem enough (n : Nat) : n < 128^(n+1) := by
  induction n with
  | zero => decide
  | succ n ih => rw [Nat.pow_succ]; omega

theorem extend {n k j : Nat} (lt : n < 128^k) (pos : 0 < k) (more : k ≤ j) :
    digits k n = digits j n := by
  induction k generalizing n j with
  | zero => omega
  | succ k ih =>
    cases j with
    | zero => omega
    | succ j =>
      rw [digits,digits]
      split
      · rfl
      · rw [Nat.pow_succ] at lt
        have h : 0 < k := by
          cases k with
          | zero => simp at lt; omega
          | succ => omega
        rw [ih (n := n/128) (j := j) (by omega) h (by omega)]

/-- Total projections. Only a successful full re-encoding can expose
the result of a projection to a caller. -/
def splitField (raw : Bytes) : Bytes × Bytes :=
  match lengthReader (raw.length+1) raw with
  | none => ([],[])
  | some (n,body) => (body.take n,body.drop n)

theorem split_append (x r : Bytes) : splitField (field x ++ r) = (x,r) := by
  let k := (field x ++ r).length + 1
  have h : x.length + 1 ≤ k := by simp [k,field]; omega
  have read : lengthReader k (field x ++ r) = some (x.length,x ++ r) := by
    rw [field,List.append_assoc,extend (enough x.length) (by omega) h]
    exact length_roundtrip _ _ (by omega)
      (Nat.lt_of_lt_of_le (enough _) (Nat.pow_le_pow_right (by decide) h)) _
  unfold splitField
  rw [read]
  simp only [List.take_left,List.drop_left]

theorem split_single (x : Bytes) : splitField (field x) = (x,[]) := by
  simpa only [List.append_nil] using split_append x []

def triple (a b c : Bytes) := field a ++ (field b ++ field c)

def untriple (raw : Bytes) : Bytes × Bytes × Bytes :=
  let x := splitField raw
  let y := splitField x.2
  (x.1,y.1,(splitField y.2).1)

theorem untriple_eq (a b c : Bytes) : untriple (triple a b c) = (a,b,c) := by
  simp only [untriple,triple,split_append,split_single]

def fixed (n : Nat) (b : Bytes) : Vector UInt8 n :=
  if h : b.length = n then ⟨b.toArray,by simp [h]⟩ else Vector.replicate n 0

theorem fixed_eq {n} (v : Vector UInt8 n) : fixed n v.toList = v := by
  apply Vector.toList_inj.mp
  simp [fixed]

def accountOK (a : Account) : Prop :=
  (a[0] = 4 ∧ a[1] ≠ 0) ∨ ((a[0] = 12 ∨ a[0] = 20) ∧ a[1] = 0)

instance (a) : Decidable (accountOK a) := by unfold accountOK; infer_instance

def account (a : Account) : Bytes := writeLE 8 50 ++ a.toList

def readAccount (raw : Bytes) : Account := fixed 50 (raw.drop 8)

theorem read_account (a : Account) : readAccount (account a) = a := by
  exact fixed_eq a

abbrev Definition := Vector UInt8 16

def uuid (d : Definition) : Prop :=
  d[6].toNat / 16 = 4 ∧ d[8].toNat / 64 = 2

instance (d) : Decidable (uuid d) := by unfold uuid; infer_instance

def unpair : Bytes → Bytes
  | _::b::bs => b :: unpair bs
  | _ => []

theorem unpair_eq (bs : Bytes) : unpair (bs.flatMap fun b => [1,b]) = bs := by
  induction bs with
  | nil => rfl
  | cons b bs ih => exact congrArg (List.cons b) ih

def definition (d : Definition) : Bytes := d.toList.flatMap fun b => [1,b]

def readDefinition (raw : Bytes) : Definition := fixed 16 (unpair raw)

theorem read_definition (d : Definition) : readDefinition (definition d) = d := by
  rw [readDefinition,definition,unpair_eq,fixed_eq]

def assetDefinition (raw : Bytes) : Option Nat :=
  let d := readDefinition raw
  if uuid d ∧ raw = definition d then some (name d.toList) else none

theorem assetDefinition_iff {raw id} : assetDefinition raw = some id ↔
    ∃ d, uuid d ∧ raw = definition d ∧ name d.toList = id := by
  constructor
  · unfold assetDefinition; dsimp only
    split
    · next ok => exact fun eq => ⟨_,ok.1,ok.2,Option.some.inj eq⟩
    · intro h; contradiction
  · rintro ⟨d,ok,rfl,rfl⟩
    simp only [assetDefinition,read_definition,ok,true_and,↓reduceIte]

/-- A nonnegative signed BigInt has no bytes for zero. At positive
width w, its first sign bit must be zero and w−1 bytes must not suffice.
Insignificant decimal zeros are omitted before serialization. -/
structure Decimal where
  width : Nat
  mantissa : Nat
  scale : Nat
  deriving DecidableEq

def Decimal.Valid (d : Decimal) : Prop :=
  d.width ≤ 64 ∧ d.scale ≤ 28 ∧
  (d.scale = 0 ∨ d.mantissa % 10 ≠ 0) ∧
  ((d.mantissa = 0 ∧ d.width = 0) ∨
    (0 < d.width ∧ 256^(d.width-1) ≤ 2*d.mantissa ∧ 2*d.mantissa < 256^d.width))

instance (d) : Decidable (Decimal.Valid d) := by unfold Decimal.Valid; infer_instance

theorem decimal_bound {d : Decimal} (ok : d.Valid) :
    d.mantissa < 256^d.width ∧ d.scale < 256^4 := by
  obtain ⟨_,s,_,⟨zero,width⟩|⟨_,_,lt⟩⟩ := ok
  · rw [zero,width]; omega
  · omega

def Decimal.units (d : Decimal) := d.mantissa * 10^(28-d.scale)

def decimal (d : Decimal) :=
  field (writeLE 4 d.width ++ writeLE d.width d.mantissa) ++ field (writeLE 4 d.scale)

def readDecimal (raw : Bytes) : Decimal :=
  let body := splitField raw
  let digits := body.1.drop 4
  ⟨digits.length,little digits,little (splitField body.2).1⟩

theorem read_decimal {d : Decimal} (ok : d.Valid) : readDecimal (decimal d) = d := by
  have drop : (writeLE 4 d.width ++ writeLE d.width d.mantissa).drop 4 =
      writeLE d.width d.mantissa :=
    written 4 d.width ▸ List.drop_left (l₁ := writeLE 4 d.width) (l₂ := writeLE d.width d.mantissa)
  obtain ⟨m,s⟩ := decimal_bound ok
  simp only [readDecimal,decimal,split_append,split_single,drop,written,load _ _ m,load _ _ s]

def quantity (raw : Bytes) : Option Nat :=
  let d := readDecimal raw
  if d.Valid ∧ raw = decimal d then some d.units else none

theorem quantity_iff {raw q} : quantity raw = some q ↔
    ∃ d : Decimal, d.Valid ∧ raw = decimal d ∧ d.units = q := by
  constructor
  · unfold quantity; dsimp only
    split
    · next ok => exact fun eq => ⟨_,ok.1,ok.2,Option.some.inj eq⟩
    · intro h; contradiction
  · rintro ⟨d,ok,rfl,rfl⟩
    simp only [quantity,read_decimal ok,ok,true_and,↓reduceIte]

/-- None is global. A scoped balance carries enum tag 1 and nested
lengths 9 and 8 around the little-endian data space identifier. -/
def scope : Option UInt64 → Bytes
  | none => [0,0,0,0]
  | some d => [1,0,0,0,9,8] ++ writeLE 8 d.toNat

def readScope (raw : Bytes) : Option UInt64 :=
  if raw = [0,0,0,0] then none else some (little (raw.drop 6)).toUInt64

theorem read_scope (s : Option UInt64) : readScope (scope s) = s := by
  cases s with
  | none => rfl
  | some d =>
    have h : scope (some d) ≠ [0,0,0,0] := by simp [scope]
    simp only [readScope,h,↓reduceIte]
    change some (little (writeLE 8 d.toNat)).toUInt64 = _
    rw [load _ _ d.toNat_lt]
    simp

structure Fields where
  source : Account
  definition : Definition
  scope : Option UInt64
  amount : Decimal
  destination : Account
  deriving DecidableEq

def Valid (x : Fields) : Prop :=
  accountOK x.source ∧ uuid x.definition ∧ x.amount.Valid ∧ accountOK x.destination

instance (x) : Decidable (Valid x) := by unfold Valid; infer_instance

def project (x : Fields) : Transfer :=
  ⟨⟨actorId x.source,name x.definition.toList,x.scope⟩,actorId x.destination,x.amount.units⟩

def transfer (x : Fields) : Bytes :=
  let key := triple (account x.source) (definition x.definition) (scope x.scope)
  triple key (decimal x.amount) (account x.destination)

def readTransfer (raw : Bytes) : Fields :=
  let body := untriple raw
  let key := untriple body.1
  ⟨readAccount key.1,readDefinition key.2.1,readScope key.2.2,
    readDecimal body.2.1,readAccount body.2.2⟩

theorem read_transfer {x : Fields} (ok : Valid x) : readTransfer (transfer x) = x := by
  simp only [readTransfer,transfer,untriple_eq,read_account,read_definition,read_scope,
    read_decimal ok.2.2.1]

/-- The transfer box frame uses variant 2 and the fixed schema of the
registered transfer instruction. Its 40-byte header carries CRC64. -/
def schema : Bytes := [164,23,76,120,214,52,31,143,152,252,42,218,232,237,103,185]

def boxed (body : Bytes) := frame schema ([2,0,0,0] ++ field body)

def readBox (raw : Bytes) := (splitField ((raw.drop 40).drop 4)).1

theorem read_box (body : Bytes) : readBox (boxed body) = body := by
  let b := [2,0,0,0] ++ field body
  have len : (header schema b).length = 40 := by
    simp only [header,List.length_append,written]; decide
  have drop : (frame schema b).drop 40 = b :=
    len ▸ List.drop_left (l₁ := header schema b) (l₂ := b)
  change (splitField (((frame schema b).drop 40).drop 4)).1 = body
  rw [drop]
  change (splitField (field body)).1 = body
  rw [split_single]

def instruction (box : Bytes) : Bytes :=
  field (field "iroha.transfer".toUTF8.data.toList) ++ field (writeLE 8 box.length ++ box)

def readInstruction (raw : Bytes) : Bytes :=
  ((splitField (splitField raw).2).1).drop 8

theorem read_instruction (box : Bytes) : readInstruction (instruction box) = box := by
  simp only [readInstruction,instruction,split_append,split_single]
  exact written 8 box.length ▸ List.drop_left (l₁ := writeLE 8 box.length) (l₂ := box)

def executable (item : Bytes) : Bytes :=
  [0,0,0,0] ++ field ([1,0,0,0,0,0,0,0] ++ field item)

def readExecutable (raw : Bytes) := (splitField ((splitField (raw.drop 4)).1.drop 8)).1

theorem read_executable (item : Bytes) : readExecutable (executable item) = item := by
  change (splitField ((splitField (field ([1,0,0,0,0,0,0,0] ++ field item))).1.drop 8)).1 = item
  rw [split_single]
  change (splitField (field item)).1 = item
  rw [split_single]

def encode (x : Fields) := executable (instruction (boxed (transfer x)))

def extract (raw : Bytes) :=
  readTransfer (readBox (readInstruction (readExecutable raw)))

theorem extract_encode {x} (ok : Valid x) : extract (encode x) = x := by
  rw [extract,encode,read_executable,read_instruction,read_box,read_transfer ok]

def decode (raw : Bytes) : Option Transfer :=
  let x := extract raw
  if Valid x ∧ raw = encode x then some (project x) else none

theorem decode_iff {raw action} : decode raw = some action ↔
    ∃ x : Fields, Valid x ∧ raw = encode x ∧ project x = action := by
  constructor
  · unfold decode; dsimp only
    split
    · next ok => exact fun eq => ⟨_,ok.1,ok.2,Option.some.inj eq⟩
    · intro h; contradiction
  · rintro ⟨x,ok,rfl,rfl⟩
    simp only [decode,extract_encode ok,ok,true_and,↓reduceIte]

theorem encode_eq {x y} (hx : Valid x) (hy : Valid y) (same : encode x = encode y) :
    x = y := by
  rw [← extract_encode hx,same,extract_encode hy]

/-- A second representation at higher scale would have a trailing
decimal zero. Equal normalized quantities therefore have equal scales. -/
theorem scale_ge {x y : Decimal} (hx : x.Valid) (hy : y.Valid)
    (eq : x.units = y.units) : y.scale ≤ x.scale := by
  by_cases le : y.scale ≤ x.scale
  · exact le
  have y28 := hy.2.1
  have x28 := hx.2.1
  have nz : y.mantissa % 10 ≠ 0 := hy.2.2.1.resolve_left (by omega)
  let k := y.scale - x.scale - 1
  have diff : 28 - x.scale = (k+1) + (28 - y.scale) := by unfold k; omega
  unfold Decimal.units at eq
  rw [diff,Nat.pow_add,← Nat.mul_assoc] at eq
  have cancel := Nat.eq_of_mul_eq_mul_right (show 0 < 10^(28-y.scale) from Nat.pow_pos (by decide)) eq
  apply False.elim
  apply nz
  rw [← cancel,Nat.pow_succ,← Nat.mul_assoc,Nat.mul_mod_left]

theorem width_le {x y : Decimal} (hx : x.Valid) (hy : y.Valid)
    (eq : x.mantissa = y.mantissa) : x.width ≤ y.width := by
  by_cases le : x.width ≤ y.width
  · exact le
  have lb : 256^y.width ≤ 256^(x.width-1) :=
    Nat.pow_le_pow_right (by decide) (by omega)
  have pos : 0 < 256^y.width := Nat.pow_pos (by decide)
  rcases hx.2.2.2 with ⟨_,_⟩|⟨_,lo,_⟩ <;> rcases hy.2.2.2 with ⟨_,_⟩|⟨_,_,hi⟩ <;> omega

theorem decimal_eq {x y : Decimal} (hx : x.Valid) (hy : y.Valid)
    (eq : x.units = y.units) : x = y := by
  have scale := Nat.le_antisymm (scale_ge hy hx eq.symm) (scale_ge hx hy eq)
  unfold Decimal.units at eq
  rw [scale] at eq
  have same := Nat.eq_of_mul_eq_mul_right (show 0 < 10^(28-y.scale) from Nat.pow_pos (by decide)) eq
  have size := Nat.le_antisymm (width_le hx hy same) (width_le hy hx same.symm)
  cases x; cases y; simp_all only

theorem project_eq {x y} (hx : Valid x) (hy : Valid y) (eq : project x = project y) :
    x = y := by
  simp only [project,Transfer.mk.injEq,TransferPolicy.Asset.mk.injEq] at eq
  obtain ⟨⟨src,defn,sc⟩,dst,qty⟩ := eq
  have s := TransactionAuth.actor_eq src
  have d := TransactionAuth.actor_eq dst
  have a := Vector.toList_inj.mp (StatementBinding.name_eq defn)
  have q := decimal_eq hx.2.2.1 hy.2.2.1 qty
  cases x; cases y; simp_all only

/-- The transfer delivered to the handler fixes every byte of this
executable, including the payload length and its CRC64. -/
theorem unique {x y t} (left : decode x = some t) (right : decode y = some t) : x = y := by
  obtain ⟨a,ha,rfl,ea⟩ := decode_iff.mp left
  obtain ⟨b,hb,rfl,eb⟩ := decode_iff.mp right
  exact congrArg encode (project_eq ha hb (ea.trans eb.symm))

end Fastpq.Security.TransferWire
