import FastpqAccountSlice
import Fastpq.Security.PayloadWire

/-! Minor-zero compact scalar children of the non-genesis transfer.
The result is observed after the enclosing record requires complete
consumption. Borrowed inner framing checks the ceiling without charging
the child length a second time. Failure diagnostics are not observed. -/
-- Rust: crates/norito/src/core.rs::pub(crate) fn checked_decode_depth(
-- Rust: crates/norito/src/core.rs::fn inspect_field_len(
-- Rust: crates/norito/src/core/prepared_option.rs::pub(super) fn option_payload_prefix(
-- Rust: crates/norito/src/core.rs::fn decode_option<T>(
-- Rust: crates/iroha_crypto/src/hash.rs::fn decode_archived(
-- Rust: crates/iroha_data_model/src/transaction/signed.rs::pub enum TransactionDomain {
namespace Fastpq.Security.PaymentScalars
open NoritoProof (Bytes digits)
open SourceAdmission (Hash)
open FieldDebit (Tls)
open DecoderRefinement (writeLE)
open CompactFields (wrap)
set_option maxHeartbeats 900000
set_option maxRecDepth 8192

/-- Depth is relative to the base at the first installation of each
live counter owner. Saturating addition bounds the cached ceiling. -/
abbrev Bases := Runtime.Address → Nat

def ceiling (base : Bases) (st : Runtime.Store) : List Runtime.Address → Nat
  | [] => 2^64-1
  | i::xs => min (base i + (st i).depth) (ceiling base st xs)

theorem ceiling_iff (base : Bases) (st : Runtime.Store) (xs : List Runtime.Address) (n : Nat) :
    n ≤ ceiling base st xs ↔
    n < 2^64 ∧ ∀ i ∈ xs, n - base i ≤ (st i).depth := by
  induction xs with
  | nil => simp [ceiling]; omega
  | cons x xs ih =>
    simp only [ceiling,Nat.le_min,ih,List.forall_mem_cons]
    exact ⟨fun ⟨h,l,r⟩ => ⟨l,by omega,r⟩,fun ⟨l,h,r⟩ => ⟨by omega,l,r⟩⟩

def depth (base : Bases) (n : Nat) (s : Tls) : Bool :=
  decide (s.thread.scope.depth+n ≤ ceiling base s.thread.store (Runtime.visible s.active.chain))

theorem depth_iff {base n s} : depth base n s = true ↔
    s.thread.scope.depth+n < 2^64 ∧ ∀ i ∈ s.active.chain.flatten,
      s.thread.scope.depth+n - base i ≤ (s.thread.store i).depth := by
  simp only [depth,decide_eq_true_eq,ceiling_iff,Runtime.visible_mem]

/-- For a complete field the suffix after the canonical prefix must
have exactly the declared width. This includes the field ceiling. -/
def borrow (limit : Nat) (raw : Bytes) : Option Bytes := do
  let (n,used) ← FieldDebit.groups 10 false raw
  if n ≤ limit ∧ (raw.drop used).length = n then some (raw.drop used) else none

theorem borrow_iff {limit raw bs} : borrow limit raw = some bs ↔
    CompactFields.one raw = some bs ∧ bs.length ≤ limit := by
  rw [CompactFields.one_iff]
  constructor
  · intro ok
    obtain ⟨⟨n,used⟩,read,rest⟩ := Option.bind_eq_some_iff.mp ok
    dsimp only at rest
    split at rest
    · rename_i good
      cases rest
      have small := FieldDebit.width 2 raw n used read
      rw [wrap,good.2]
      exact ⟨⟨small,(TransactionSpans.minimal 10 false raw n used read).2.2⟩,good.1⟩
    · contradiction
  · rintro ⟨⟨small,rfl⟩,fits⟩
    have read : FieldDebit.groups 10 false (wrap bs) =
        some (bs.length,(digits 10 bs.length).length) :=
      FieldDebit.roundtrip 2 bs.length bs small
    refine Option.bind_eq_some_iff.mpr ⟨_,read,?_⟩
    simp [wrap,fits]

def optional (limit : Nat) (enter : Bool) (width : Nat) : Bytes → Option (Option Nat)
  | [0] => some none
  | 1::rest => do
    let xs ← borrow limit rest
    if enter then
      let n ← CompactFields.fixed width xs
      if n = 0 then none else some (some n)
    else none
  | _ => none

theorem absent (limit enter width raw) :
    optional limit enter width raw = some none ↔ raw = [0] := by
  unfold optional
  split
  · simp
  · simp [Option.bind_eq_some_iff]
  · simp_all

theorem present {limit enter width raw n} :
    optional limit enter width raw = some (some n) ↔
      CompactFields.optional width raw = some (some n) ∧ width ≤ limit ∧ enter = true := by
  unfold optional CompactFields.optional
  split
  · simp
  · rename_i bs
    by_cases granted : enter = true
    · simp only [granted,bind,↓reduceIte,CompactFields.positive,Option.bind_eq_some_iff,
        Option.map_eq_some_iff,Option.some.injEq,borrow_iff]
      constructor
      · rintro ⟨xs,⟨read,room⟩,y,got,fin⟩
        have size : xs.length = width := by
          rw [(CompactFields.fixed_iff.mp got).2,CompactFields.width]
        split at fin
        · contradiction
        · rename_i pos
          cases fin
          exact ⟨⟨n,⟨xs,read,n,got,by simp [pos]⟩,rfl⟩,size ▸ room,trivial⟩
      · rintro ⟨⟨y,⟨xs,read,z,got,fin⟩,rfl⟩,room,_⟩
        have size : xs.length = width := by
          rw [(CompactFields.fixed_iff.mp got).2,CompactFields.width]
        split at fin
        · contradiction
        · rename_i pos
          cases fin
          exact ⟨xs,⟨read,by rw [size];exact room⟩,y,got,by simp [pos]⟩
    · simp [granted]
  · simp_all

def network (limit : Nat) (enter : Bool) (raw : Bytes) : Option Hash := do
  let tag ← CompactFields.fixed 4 (raw.take 4)
  if tag = 0 then
    let bs ← borrow limit (raw.drop 4)
    if enter ∧ bs.length = 32 then
      let h := TransferWire.fixed 32 bs
      if h[31].toNat%2 = 1 then some h else none
    else none
  else none

theorem network_iff {limit enter raw h} :
    network limit enter raw = some h ↔
    raw = [0,0,0,0,32] ++ h.toList ∧ h[31].toNat%2 = 1 ∧ 32 ≤ limit ∧ enter = true := by
  constructor
  · intro ok
    obtain ⟨tag,read,more⟩ := Option.bind_eq_some_iff.mp ok
    split at more
    · rename_i eq
      subst tag
      obtain ⟨xs,field,tail⟩ := Option.bind_eq_some_iff.mp more
      split at tail
      · rename_i cond
        dsimp only at tail
        split at tail
        · rename_i marker
          cases tail
          obtain ⟨one,le⟩ := borrow_iff.mp field
          refine ⟨?_,marker,cond.2 ▸ le,cond.1⟩
          have repr : (TransferWire.fixed 32 xs).toList = xs := by
            simp [TransferWire.fixed,cond.2]
          rw [repr]
          have bytes := List.take_append_drop 4 raw
          rw [(CompactFields.fixed_iff.mp read).2,(CompactFields.one_iff.mp one).2,wrap,cond.2] at bytes
          exact bytes.symm
        · contradiction
      · contradiction
    · contradiction
  · rintro ⟨rfl,marker,le,rfl⟩
    have one : borrow limit (32::h.toList) = some h.toList := by
      apply borrow_iff.mpr
      rw [CompactFields.one_iff,wrap,Vector.length_toList]
      exact ⟨⟨by decide,rfl⟩,le⟩
    unfold network
    refine Option.bind_eq_some_iff.mpr ⟨0,by rfl,?_⟩
    simp only [↓reduceIte]
    refine Option.bind_eq_some_iff.mpr ⟨_,one,?_⟩
    simp [TransferWire.fixed_eq,marker]

end Fastpq.Security.PaymentScalars
