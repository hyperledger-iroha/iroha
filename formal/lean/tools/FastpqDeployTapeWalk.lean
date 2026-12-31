import FastpqDeployTapePrefix
import FastpqDeployArchiveRead

/-! Project the kth compact Quantity field of effect j directly from
a bare FastpqExecutionEffectsV1 payload. The selector reads counts,
lengths, the enum discriminant and field positions. It never constructs
an effect or quantity. It rejects truncation and trailing bytes in
each record that it splits. Full typed validation, decode limits and
source identity belong to the enclosing accepted tape read.
TODO: connect the field visits to the retained Norito cursor at runtime. -/

-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted.rs::impl DecodeField<1, Vec<FastpqExecutionEffectV1>> for PendingFastpqEffectsDecodeV1 {
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted.rs::impl DecodeField<3, FastpqExecutionEffectKindV1> for EffectFields<'_> {
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted.rs::fn tag(bytes: &[u8]) -> Result<u32, Error> {
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted.rs::fn decode_kind(
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted.rs::impl<const I: usize> DecodeField<I, Quantity> for KindFields<'_> {
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted.rs::impl QuantityDestination {
-- Rust: crates/norito/src/core.rs::pub fn inspect_seq_len_slice(bytes: &[u8]) -> Result<(usize, usize), Error> {
-- Rust: crates/norito/src/core.rs::pub fn read_len_from_slice_with_flags(
namespace Fastpq.Security.DeployTapeWalk
open NoritoProof (Bytes digits lengthReader length_roundtrip)
open DecoderRefinement (writeLE)
open StatementBinding (field)
open CompactFields (fixed)
open FundedTape (Tape Effect Op Values)
open DeployTapePrefix (base)
open DeployTapeEncode (quantity quantities)
set_option maxHeartbeats 520000
set_option maxRecDepth 8192

/-- Read only the compact length prefix. The selected slice and the
remaining input come from the original bytes. -/
def next (raw : Bytes) : Option (Bytes × Bytes) := do
  let (n,rest) ← lengthReader (raw.length+1) raw
  if n ≤ rest.length then
    if raw.take (raw.length-rest.length) = digits (n+1) n then
      some (rest.take n,rest.drop n)
    else none
  else none

def fields : Nat → Bytes → Option (List Bytes)
  | 0, raw => if raw.isEmpty then some [] else none
  | n+1, raw => do
    let (head,tail) ← next raw
    return head :: (← fields n tail)

/-- The context and sequence each have their own compact envelope.
The sequence begins with a fixed eight-byte little-endian count. -/
def rows (raw : Bytes) : Option (List Bytes) := do
  let [_,es] ← fields 2 raw | none
  let n ← fixed 8 (es.take 8)
  let rest := es.drop 8
  if n ≤ rest.length then fields n rest else none

def variant (raw : Bytes) : Option (Nat × Bytes) := do
  let [_,_,_,kind] ← fields 4 raw | none
  let tag ← fixed 4 (kind.take 4)
  let [arm] ← fields 1 (kind.drop 4) | none
  return (tag,arm)

/-- The wire discriminants differ from the native layout tags.
Transfer has two balances before the five quantities. Mint and burn
have one. Retirement has no quantity and other tags are invalid. -/
def offset : Nat → Option Nat
  | 0 => some 2
  | 1 | 2 => some 1
  | _ => none

def slot (raw : Bytes) (k : Fin 5) : Option Bytes := do
  let (tag,arm) ← variant raw
  let start ← offset tag
  let parts ← fields (start+5) arm
  parts[start+k.val]?

def select (raw : Bytes) (j : Nat) (k : Fin 5) : Option Bytes := do
  let members ← rows raw
  let item ← members[j]?
  slot item k

theorem nextField (x rest : Bytes) : next (field x ++ rest) = some (x,rest) := by
  let k := (field x ++ rest).length+1
  have enough : x.length+1 ≤ k := by simp [k,field];omega
  have read : lengthReader k (field x ++ rest) = some (x.length,x ++ rest) := by
    rw [field,List.append_assoc,TransferWire.extend (TransferWire.enough x.length)
      (by omega) enough]
    exact length_roundtrip _ _ (by omega)
      (Nat.lt_of_lt_of_le (TransferWire.enough _) (Nat.pow_le_pow_right (by decide) enough)) _
  unfold k at read
  have len : (field x ++ rest).length - (x ++ rest).length =
      (digits (x.length+1) x.length).length := by
    simp only [field,List.length_append]
    omega
  have head : (field x ++ rest).take ((field x ++ rest).length - (x ++ rest).length) =
      digits (x.length+1) x.length := by rw [len,field,List.append_assoc,List.take_left]
  have fit : x.length ≤ (x ++ rest).length := by simp
  rw [next,read]
  simp only [bind,Option.bind,fit,head,↓reduceIte,List.take_left,List.drop_left]

theorem many (xs : List Bytes) : fields xs.length (xs.flatMap field) = some xs := by
  induction xs with
  | nil => rfl
  | cons x xs ih =>
    rw [List.length_cons,List.flatMap_cons,fields,nextField]
    simp only [bind,Option.bind,ih,pure]

theorem one (x : Bytes) : fields 1 (field x) = some [x] := by
  simpa only [List.flatMap_cons,List.flatMap_nil,List.append_nil,List.length_cons,List.length_nil,Nat.reduceAdd] using many [x]

theorem flat (xs : Tape) :
    EffectTape.records xs = (xs.map EffectWire.body).flatMap field := by
  induction xs with
  | nil => rfl
  | cons e es ih => rw [EffectTape.records,List.map_cons,List.flatMap_cons,ih]

theorem members (d : EffectTape.Data) (small : d.effects.length < 2^32) :
    rows (EffectTape.body d) = some (d.effects.map EffectWire.body) := by
  have pair : fields 2 (EffectTape.body d) =
      some [EffectContext.body d.context,EffectTape.sequence d.effects] := by
    simpa only [EffectTape.body,List.flatMap_cons,List.flatMap_nil,List.append_nil,List.length_cons,List.length_nil,Nat.reduceAdd]
      using many [EffectContext.body d.context,EffectTape.sequence d.effects]
  let xs := d.effects
  have head : (EffectTape.sequence xs).take 8 = writeLE 8 xs.length :=
    TransferWire.written 8 xs.length ▸ List.take_left
      (l₁ := writeLE 8 xs.length) (l₂ := EffectTape.records xs)
  have tail : (EffectTape.sequence xs).drop 8 = EffectTape.records xs :=
    TransferWire.written 8 xs.length ▸ List.drop_left
      (l₁ := writeLE 8 xs.length) (l₂ := EffectTape.records xs)
  have n : fixed 8 (writeLE 8 xs.length) = some xs.length :=
    CompactFields.fixed_iff.mpr ⟨by unfold xs;omega,rfl⟩
  have items : fields xs.length (EffectTape.records xs) = some (xs.map EffectWire.body) := by
    simpa only [flat,List.length_map] using many (xs.map EffectWire.body)
  unfold xs at head tail n items
  simp only [rows,pair,bind,Option.bind,head,tail,n,EffectTape.available,↓reduceIte,items]

theorem arm (e : Effect) : variant (EffectWire.body e) =
    some (e.op.rank,EffectWire.payload e.op) := by
  have record : fields 4 (EffectWire.body e) = some [writeLE 4 e.ordinal.toNat,
      e.authority.toList,e.purpose.toList,EffectWire.kind e.op] := by
    simpa only [EffectWire.body,TransferWire.triple,List.flatMap_cons,List.flatMap_nil,
      List.append_nil,List.length_cons,List.length_nil,Nat.reduceAdd] using many [writeLE 4 e.ordinal.toNat,e.authority.toList,
        e.purpose.toList,EffectWire.kind e.op]
  have head : (EffectWire.kind e.op).take 4 = writeLE 4 e.op.rank :=
    TransferWire.written 4 e.op.rank ▸ List.take_left
      (l₁ := writeLE 4 e.op.rank) (l₂ := field (EffectWire.payload e.op))
  have tail : (EffectWire.kind e.op).drop 4 = field (EffectWire.payload e.op) :=
    TransferWire.written 4 e.op.rank ▸ List.drop_left
      (l₁ := writeLE 4 e.op.rank) (l₂ := field (EffectWire.payload e.op))
  have tag : fixed 4 (writeLE 4 e.op.rank) = some e.op.rank :=
    CompactFields.fixed_iff.mpr ⟨by cases e.op <;> simp [Op.rank],rfl⟩
  simp only [variant,record,bind,Option.bind,head,tag,tail,one,pure]

def five (v : Values) := [EffectQuantity.body v.amount,EffectQuantity.body v.before₀,
    EffectQuantity.body v.after₀,EffectQuantity.body v.before₁,EffectQuantity.body v.after₁]

theorem index (v : Values) (start : Nat) (k : Fin 5) :
    (five v)[k.val]? = some (EffectQuantity.body (quantities start v (start + 40*k.val))) := by
  rcases k with ⟨k,h⟩
  have cases5 : k = 0 ∨ k = 1 ∨ k = 2 ∨ k = 3 ∨ k = 4 := by omega
  rcases cases5 with rfl|rfl|rfl|rfl|rfl <;> simp [five,quantities]

theorem twoBalances (x y : Bytes) (v : Values) :
    fields 7 (field x ++ (field y ++ EffectWire.quantities v)) = some (x :: y :: five v) := by
  simpa only [five,EffectWire.quantities,TransferWire.triple,List.flatMap_cons,
    List.flatMap_nil,List.append_nil,List.length_cons,List.length_nil,Nat.reduceAdd] using many (x :: y :: five v)

theorem oneBalance (x : Bytes) (v : Values) :
    fields 6 (field x ++ EffectWire.quantities v) = some (x :: five v) := by
  simpa only [five,EffectWire.quantities,TransferWire.triple,List.flatMap_cons,
    List.flatMap_nil,List.append_nil,List.length_cons,List.length_nil,Nat.reduceAdd] using many (x :: five v)

/-- The five logical field indices select the same quantities that the
native reader addresses in steps of forty bytes. -/
theorem fieldAt (e : Effect) (k : Fin 5) :
    slot (EffectWire.body e) k =
      if base e.op < 440 then
        some (EffectQuantity.body (quantity e.op (base e.op + 40*k.val))) else none := by
  rw [slot,arm]
  cases tag : e.op with
  | transfer i l j r v =>
    simp only [Op.rank,EffectWire.payload,offset,bind,Option.bind,Nat.reduceAdd,twoBalances]
    rw [Nat.add_comm 2,List.getElem?_cons_succ,List.getElem?_cons_succ]
    exact index v 240 k
  | mint h key v | burn h key v =>
    simp only [Op.rank,EffectWire.payload,offset,bind,Option.bind,Nat.reduceAdd,oneBalance]
    rw [Nat.add_comm 1,List.getElem?_cons_succ]
    exact index v 128 k
  | retire => rfl

variable {raw : Bytes} {d : EffectTape.Data} {j : Nat} {item : Effect}

theorem canonical (data : EffectTape.Data) (small : data.effects.length < 2^32)
    (hit : data.effects[j]? = some item) (k : Fin 5) :
    select (EffectTape.body data) j k =
      if base item.op < 440 then
        some (EffectQuantity.body (quantity item.op (base item.op + 40*k.val))) else none := by
  rw [select,members data small]
  simp only [bind,Option.bind,List.getElem?_map,hit,Option.map_some,fieldAt]

theorem selected (read : EffectTape.read raw = some d) (hit : d.effects[j]? = some item)
    (k : Fin 5) :
    select raw j k =
      if base item.op < 440 then
        some (EffectQuantity.body (quantity item.op (base item.op + 40*k.val))) else none := by
  obtain ⟨valid,rfl⟩ := EffectTape.read_iff.mp read
  exact canonical d valid.1 hit k

theorem archive (t : DeployArchiveRead.Tape) (small : t.effects.length < 2^32)
    (hit : t.effects[j]? = some item) (k : Fin 5) :
    select (DeployArchiveRead.bytes t) j k =
      if base item.op < 440 then
        some (EffectQuantity.body (quantity item.op (base item.op + 40*k.val))) else none :=
  canonical (DeployArchiveRecord.data t) small hit k

theorem missing (read : EffectTape.read raw = some d) (out : d.effects.length ≤ j)
    (k : Fin 5) : select raw j k = none := by
  obtain ⟨valid,rfl⟩ := EffectTape.read_iff.mp read
  rw [select,members d valid.1]
  simp only [bind,Option.bind,List.getElem?_map,List.getElem?_eq_none out,Option.map_none]

theorem active (read : EffectTape.read raw = some d) (hit : d.effects[j]? = some item)
    (k : Fin 5) (on : base item.op < 440) :
    select raw j k =
      some (EffectQuantity.body (quantity item.op (base item.op + 40*k.val))) := by
  rw [selected read hit]
  simp only [on,↓reduceIte]

theorem inactive (read : EffectTape.read raw = some d) (hit : d.effects[j]? = some item)
    (k : Fin 5) (off : base item.op = 440) : select raw j k = none := by
  rw [selected read hit,off]
  rfl

#print axioms nextField
#print axioms many
#print axioms one
#print axioms flat
#print axioms members
#print axioms arm
#print axioms index
#print axioms twoBalances
#print axioms oneBalance
#print axioms fieldAt
#print axioms canonical
#print axioms selected
#print axioms archive
#print axioms missing
#print axioms active
#print axioms inactive
end Fastpq.Security.DeployTapeWalk
