import FastpqInstructionShape

/-! Charged path of an ordinary registered, single TransferBox::Asset in
the compact layout on the 64-bit target. The wire relation is TransferWire.
The order below is for canonical bodies. It models synchronous returns,
the standard archive ceiling, and fallible grants by nominal request size.
The active counters belong to the enclosing reader. The local archive
owner installed at the transfer frame is checked separately. -/
-- Rust: crates/iroha_data_model/src/transaction/executable.rs::impl<'a> norito::core::DecodeFromSlice<'a> for Executable {
-- Rust: crates/iroha_primitives/src/const_vec.rs::impl<'a, T> ncore::DecodeFromSlice<'a> for ConstVec<T>
-- Rust: crates/norito/src/core.rs::fn read_sequence_source(
-- Rust: crates/norito/src/core.rs::fn decode_sequence_values<T>(
-- Rust: crates/norito/src/core.rs::fn plan(&self) -> Result<SequencePlan, Error> {
-- Rust: crates/norito/src/core.rs::fn visit_sequence_plan<T>(
-- Rust: crates/norito/src/core/collection.rs::impl<T> DecodeCollection<T> for Vec<T> {
-- Rust: crates/iroha_data_model/src/isi/mod.rs::fn decode_instruction_pair_fields_from_slice(
-- Rust: crates/iroha_data_model/src/isi/mod.rs::pub fn decode_instruction_envelope(
-- Rust: crates/iroha_data_model/src/isi/mod.rs::fn decode_instruction_payload_from_slice<T>(
-- Rust: crates/iroha_data_model/src/isi/mod.rs::macro_rules! impl_box_decode_from_slice {
-- Rust: crates/iroha_data_model/src/isi/transfer.rs::impl<'a, S, O, D> norito::core::DecodeFromSlice<'a> for Transfer<S, O, D>
-- Rust: crates/iroha_data_model/src/account.rs::impl<'de> norito::DeserializePayload<'de> for AccountId {
-- Rust: crates/norito/src/core/byte_sequence.rs::pub(super) fn decode_raw_byte_sequence(bytes: &[u8])
-- Rust: crates/iroha_primitives/src/bigint.rs::fn materialize(self) -> Result<BigInt, ncore::Error> {
-- Rust: crates/norito/src/core.rs::fn enforce_decode_sequence_length(
-- Rust: crates/norito/src/core.rs::fn read_charged_field_len(&self, bytes: &[u8], flags: u8)
-- Rust: crates/norito/src/lib.rs::pub const fn canonical_decode_limits(payload_len: usize)
namespace Fastpq.Security.InstructionDebit
open InstructionShape (Widths sizes)
open PaymentScalars (Bases)
open NoritoProof (Bytes)
open FieldDebit (Tls)
open Fastpq.Security.Runtime (Address Store)
open CompoundDebit (Debit Cost)
set_option maxHeartbeats 900000
set_option maxRecDepth 12288

inductive Gate where
  | field (n : Nat)
  | sequence (n : Nat)
  | depth (n : Nat)
  | allocation (n : Nat)
  | archive (n : Nat)

abbrev Op := Sum Gate Debit

def field (n : Nat) : List Op := [.inl (.field n),.inr (.bytes,n)]

def sequence (n : Nat) : List Op :=
  [.inl (.sequence n),.inr (.elements,n),.inr (.bytes,n)]

def vector (n : Nat) : List Op :=
  [.inr (.bytes,n),.inl (.allocation n)]

/-- Unlike the borrowed account in the transaction header, both of these
canonical children read an owned Vec of bytes after paying for its count. -/
def owned (n : Nat) : List Op := sequence n ++ vector n

/-- The positive BigInt decoder reserves the native magnitude even when
its sole digit fits inline. Only a larger magnitude asks the allocator. -/
def magnitude (n : Nat) : List Op :=
  [.inr (.bytes,n)] ++ (if 8 < n then [.inl (.allocation n)] else [])

/-- Canonical fields inside the asset and quantity are borrowed with
a ceiling and depth check. The enclosing Transfer tuple reads its three
members with charged lengths. -/
def inside (q : Widths) : List Op :=
  field q.transfer ++ field q.asset ++
  [.inl (.field q.asset),.inl (.depth 2),.inl (.field (8+q.sourceCount)),
    .inl (.field (8+q.sourceCount)),.inl (.depth 3)] ++
  owned q.sourceCount ++
  [.inl (.field 32),.inl (.field 32),.inl (.depth 3),.inl (.field 1),
    .inl (.field (if q.regional then 14 else 4)),
    .inl (.field (if q.regional then 14 else 4)),.inl (.depth 3)] ++
  (if q.regional then [.inl (.field 9),.inl (.depth 4),.inl (.field 8),.inl (.field 8),.inl (.depth 5)] else []) ++
  field q.quantity ++
  [.inl (.field q.quantity),.inl (.depth 2),.inl (.field (q.quantity-6)),
    .inl (.field (q.quantity-6)),.inl (.depth 3)] ++
  magnitude q.native ++ [.inl (.field 4),.inl (.field 4),.inl (.depth 3)] ++
  field q.destination ++ [.inl (.field q.destination),.inl (.depth 2)] ++ owned q.destinationCount

/-- A SequenceSpan stores two usize offsets. InstructionBox is a boxed
trait object with data and vtable addresses. Both plans have count one.
The frame is borrowed after its sequence-count charge. -/
def program (q : Widths) : List Op :=
  field q.vector ++ sequence 1 ++ vector (2*8) ++ field q.item ++ vector (2*8) ++
  [.inl (.field q.item),.inl (.depth 1)] ++ field q.nameField ++ field q.name ++ field q.payload ++
  sequence q.archive ++ [.inl (.archive (q.archive-40))] ++ inside q

def policy (bases : Bases) (grant : Nat → Bool) (s : Tls) : Gate → Bool
  | .field n => decide (n ≤ SignatureCharge.limit s)
  | .sequence n =>
    decide (n ≤ SignatureCharge.ceiling s.thread.store (Runtime.visible s.active.chain))
  | .depth n => PaymentScalars.depth bases n s
  | .allocation n => grant n
  | .archive n => decide (n ≤ 64*1024*1024)

def debits : List Op → List Debit
  | [] => []
  | .inl _::ops => debits ops
  | .inr d::ops => d::debits ops

def checks (p : Gate → Bool) : List Op → Bool
  | [] => true
  | .inl g::ops => p g && checks p ops
  | .inr _::ops => checks p ops

/-- Test the policy at the point of each operation. In particular a
failed reservation leaves the preceding counters paid, and a denied
grant leaves its own successful byte debit in place. -/
def walk (p : Gate → Bool) (ids : List Address) : List Op → Store → Bool × Store
  | [],st => (true,st)
  | .inl g::ops,st => if p g then walk p ids ops st else (false,st)
  | .inr d::ops,st =>
    let next := Runtime.reserve d.1 d.2 st ids
    if next.1 then walk p ids ops next.2 else next

theorem walk_iff {p : Gate → Bool} {ids : List Address} {ops : List Op} {st t : Store} :
    walk p ids ops st = (true,t) ↔
    CompoundDebit.run (debits ops) st ids = (true,t) ∧ checks p ops = true := by
  induction ops generalizing st with
  | nil => simp [walk,CompoundDebit.run,debits,checks]
  | cons op ops ih =>
    cases op with
    | inl g => cases h : p g <;> simp [walk,debits,checks,h,ih]
    | inr d =>
      rw [walk,debits,CompoundDebit.run,checks]
      cases r : Runtime.reserve d.1 d.2 st ids with
      | mk ok after => cases ok <;> simp [ih]

def attempts (bs : Bytes) := debits (program (InstructionShape.read bs))

def valid (bases : Bases) (grant : Nat → Bool) (_ptr : Nat) (bs : Bytes) (s : Tls) :=
  checks (policy bases grant s) (program (InstructionShape.read bs))

def effect (bases : Bases) (grant : Nat → Bool) (_ptr : Nat) (bs : Bytes) (s : Tls) :=
  walk (policy bases grant s) s.active.ids (program (InstructionShape.read bs)) s.thread.store

theorem success {bases grant ptr bs s t} :
    effect bases grant ptr bs s = (true,t) ↔
    CompoundDebit.run (attempts bs) s.thread.store s.active.ids = (true,t) ∧
      valid bases grant ptr bs s = true := walk_iff

theorem inside_order (q : Widths) : debits (inside q) =
    [(.bytes,q.transfer),(.bytes,q.asset),
      (.elements,q.sourceCount),(.bytes,q.sourceCount),(.bytes,q.sourceCount),
      (.bytes,q.quantity),(.bytes,q.native),(.bytes,q.destination),
      (.elements,q.destinationCount),(.bytes,q.destinationCount),(.bytes,q.destinationCount)] := by
  cases r : q.regional <;> by_cases g : 8 < q.native <;>
    simp [inside,field,owned,sequence,vector,magnitude,debits,r,g]

theorem order (q : Widths) : debits (program q) =
    [(.bytes,q.vector),(.elements,1),(.bytes,1),(.bytes,16),(.bytes,q.item),(.bytes,16),
      (.bytes,q.nameField),(.bytes,q.name),(.bytes,q.payload),
      (.elements,q.archive),(.bytes,q.archive)] ++ debits (inside q) := by
  rfl

def extra (width : Nat) (regional : Bool) :=
  width + if regional then 10 else 0

def price (width : Nat) (regional : Bool) (native : Nat) : Cost :=
  let e := extra width regional
  ⟨315+e,1521+6*e+native⟩

theorem inside_total (w : Nat) (r : Bool) (n : Nat) :
    CompoundDebit.total (debits (inside (sizes w r n))) =
      ⟨100,533+2*extra w r+n⟩ := by
  rw [inside_order]
  simp only [sizes,CompoundDebit.total,CompoundDebit.cost,CompoundDebit.add,extra,
    CompoundDebit.Cost.mk.injEq]
  exact ⟨trivial,by omega⟩

theorem program_total (w : Nat) (r : Bool) (n : Nat) :
    CompoundDebit.total (debits (program (sizes w r n))) = price w r n := by
  rw [order,inside_order]
  simp only [sizes,CompoundDebit.total,CompoundDebit.cost,CompoundDebit.add,price,extra,
    List.cons_append,List.nil_append,CompoundDebit.Cost.mk.injEq]
  omega

theorem charges {x : TransferWire.Fields} (ok : TransferWire.Valid x) :
    CompoundDebit.total (attempts (TransferWire.encode x)) =
      price x.amount.width x.scope.isSome (InstructionShape.cost x) := by
  rw [attempts,InstructionShape.encoded ok,program_total]

theorem decoded {bs action} (accepted : TransferWire.decode bs = some action) :
    ∃ x : TransferWire.Fields, TransferWire.Valid x ∧ bs = TransferWire.encode x ∧
      TransferWire.project x = action ∧ CompoundDebit.total (attempts bs) =
        price x.amount.width x.scope.isSome (InstructionShape.cost x) := by
  obtain ⟨x,h,rfl,eq⟩ := TransferWire.decode_iff.mp accepted
  exact ⟨x,h,rfl,eq,charges h⟩

/-- The fresh owner installed by ArchiveView starts one level below the
outer reader. Its field and sequence ceilings, depth and both cumulative
meters suffice for every suffix of a successful canonical transfer. -/
def localPolicy (u : NoritoScope.Usage) : Gate → Bool
  | .field n => decide (n ≤ u.field)
  | .sequence n => decide (n ≤ u.sequence)
  | .depth n => decide (n-1 ≤ u.depth)
  | .allocation _ | .archive _ => true

def covers (q : Widths) : Prop :=
  let u := NoritoScope.defaults 64 (q.archive-40)
  let c := CompoundDebit.total (debits (inside q))
  checks (localPolicy u) (inside q) = true ∧
    c.elements ≤ u.elements ∧ c.bytes ≤ u.bytes

private theorem covers_sizes {w n : Nat} (r : Bool) (hw : w ≤ 64) (hn : n ≤ 64) :
    covers (sizes w r n) := by
  have small : (sizes w r n).archive - 40 ≤ 500084 := by
    simp only [sizes]
    split <;> omega
  unfold covers
  rw [NoritoScope.defaults_exact (by decide) small,inside_total]
  cases r <;> by_cases many : 8 < n <;>
    simp [inside,field,owned,sequence,vector,magnitude,sizes,many,extra,
      checks,localPolicy] <;> omega

theorem archive {x : TransferWire.Fields} (ok : TransferWire.Valid x) :
    covers (InstructionShape.read (TransferWire.encode x)) := by
  rw [InstructionShape.encoded ok]
  exact covers_sizes _ ok.2.2.1.1 (InstructionShape.cost_bound ok)

end Fastpq.Security.InstructionDebit
