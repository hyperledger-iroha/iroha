import Fastpq.Security.SignedWire
import FastpqTransactionSpans

/-! The individually framed byte sequence in a compact TransactionSignature.
The sequence reader and allocation must first succeed. This projection
computes the visitor's returned bytes and acceptance for any admitted
count. The slice has a representable length and the field limit remains
constant through the copy, as in the Rust visitors. Dense mode uses raw
bytes and has a different layout. -/
-- Rust: crates/iroha_crypto/src/signature/mod.rs::fn visit_signature_payload_elements(
-- Rust: crates/iroha_crypto/src/signature/mod.rs::fn validate_signature_payload_observation(
-- Rust: crates/norito/src/core/byte_sequence.rs::pub fn inspect_framed_byte_elements(
namespace Fastpq.Security.SignatureCursor
open NoritoProof (Bytes digits)
open DecoderRefinement (writeLE)
set_option maxHeartbeats 800000
set_option maxRecDepth 8192

def next (limit : Nat) (bs : Bytes) : Option (UInt8 × Bytes) := do
  let (n,used) ← FieldDebit.groups 10 false bs
  if n = 1 ∧ n ≤ limit then
    let b::tail := bs.drop used | none
    some (b,tail)
  else none

theorem next_iff {limit bs b tail} : next limit bs = some (b,tail) ↔
    0 < limit ∧ bs = 1::b::tail := by
  constructor
  · intro ok
    obtain ⟨⟨n,used⟩,read,rest⟩ := Option.bind_eq_some_iff.mp ok
    dsimp only at rest
    split at rest
    · rename_i good
      obtain ⟨rfl,le⟩ := good
      obtain ⟨_,width,same⟩ := TransactionSpans.minimal 10 false bs 1 used read
      cases got : bs.drop used with
      | nil => rw [got] at rest; contradiction
      | cons a as =>
        rw [got] at rest same
        cases rest
        exact ⟨le,same⟩
    · contradiction
  · rintro ⟨pos,rfl⟩
    have first : FieldDebit.groups 10 false (1::b::tail) = some (1,1) := rfl
    simp [next,first,show 1 ≤ limit from pos]

def ordered (limit : Nat) : Nat → Bytes → Option Bytes
  | 0, bs => if bs = [] then some [] else none
  | n+1, bs => do
    let (b,tail) ← next limit bs
    let rest ← ordered limit n tail
    return b::rest

def canonical : Bytes → Bool
  | [] => true
  | [_] => false
  | a::_::bs => a == 1 && canonical bs

def values : Bytes → Bytes
  | _::b::bs => b::values bs
  | _ => []

def inspect (limit n : Nat) (bs : Bytes) :=
  if n*2 < 2^64 ∧ n*2 = bs.length ∧ 1 ≤ limit ∧ canonical bs = true then
    some (values bs)
  else none

def visit (limit n : Nat) (bs : Bytes) :=
  match inspect limit n bs with
  | some xs => some xs
  | none => ordered limit n bs

theorem pairs_length (xs : Bytes) : (SignedWire.pairs xs).length = xs.length*2 := by
  induction xs with
  | nil => rfl
  | cons a xs ih =>
    change (1::a::SignedWire.pairs xs).length = (xs.length+1)*2
    simp only [List.length_cons,ih];omega

theorem inspect_pairs (xs : Bytes) : canonical (SignedWire.pairs xs) = true ∧ values (SignedWire.pairs xs) = xs := by
  induction xs with
  | nil => exact ⟨rfl,rfl⟩
  | cons a xs ih =>
    change canonical (1::a::SignedWire.pairs xs) = true ∧ values (1::a::SignedWire.pairs xs) = a::xs
    simp [canonical,values,ih.1,ih.2]

theorem unpair (bs : Bytes) (ok : canonical bs = true) : bs = SignedWire.pairs (values bs) := by
  induction bs using canonical.induct with
  | case1 => rfl
  | case2 => contradiction
  | case3 a x bs ih =>
    simp only [canonical,Bool.and_eq_true,beq_iff_eq] at ok
    change a::x::bs = 1::x::SignedWire.pairs (values bs)
    rw [ok.1]
    exact congrArg (fun t => 1::x::t) (ih ok.2)

theorem ordered_iff {limit n bs xs} : ordered limit n bs = some xs ↔
    xs.length = n ∧ bs = SignedWire.pairs xs ∧ (n ≠ 0 → 0 < limit) := by
  induction n generalizing bs xs with
  | zero =>
    cases bs <;> cases xs <;> simp [ordered,SignedWire.pairs]
  | succ n ih =>
    constructor
    · intro ok
      obtain ⟨⟨b,tail⟩,read,rest⟩ := Option.bind_eq_some_iff.mp ok
      obtain ⟨ys,go,result⟩ := Option.bind_eq_some_iff.mp rest
      obtain ⟨pos,rfl⟩ := next_iff.mp read
      obtain ⟨len,rfl,_⟩ := ih.mp go
      cases result
      exact ⟨congrArg Nat.succ len,rfl,fun _ => pos⟩
    · rintro ⟨len,rfl,high⟩
      have pos := high (Nat.succ_ne_zero _)
      cases xs with
      | nil => contradiction
      | cons x xs =>
        exact Option.bind_eq_some_iff.mpr ⟨(x,SignedWire.pairs xs),next_iff.mpr ⟨pos,rfl⟩,
          Option.bind_eq_some_iff.mpr ⟨xs,ih.mpr ⟨Nat.succ.inj len,rfl,fun _ => pos⟩,rfl⟩⟩

theorem agree (limit n : Nat) (bs : Bytes) : visit limit n bs = ordered limit n bs := by
  unfold visit inspect
  by_cases good : n*2 < 2^64 ∧ n*2 = bs.length ∧ 1 ≤ limit ∧ canonical bs = true
  · obtain ⟨fits,size,pos,ok⟩ := good
    have bounded : bs.length < 2^64 := by omega
    simp only [size,bounded,pos,ok,and_self,↓reduceIte]
    have same := unpair bs ok
    have len := pairs_length (values bs)
    rw [← same] at len
    exact ((ordered_iff (limit := limit) (n := n) (bs := bs) (xs := values bs)).mpr ⟨by omega,same,fun _ => pos⟩).symm
  · simp only [good,↓reduceIte]

def present (sig : Bytes) := !sig.isEmpty && sig.any (· != 0)

def sequence (sig : Bytes) := writeLE 8 sig.length ++ SignedWire.pairs sig

/-- Geometry check, exact initialized destination, ordered or coalesced copy,
then the nonempty and nonzero check. The grant only covers the output. -/
def unpack (limit : Nat) (grant : Nat → Bool) (raw : Bytes) : Option Bytes := do
  let count ← CompactFields.fixed 8 (raw.take 8)
  let body := raw.drop 8
  if count ≤ body.length ∧ (count = 0 ∨ (count < 2^63 ∧ grant count = true)) then
    let sig ← visit limit count body
    if present sig then some sig else none
  else none

theorem nonempty {sig : Bytes} (ok : present sig = true) : sig.length ≠ 0 := by
  cases sig with
  | nil => contradiction
  | cons => exact Nat.succ_ne_zero _

theorem unpack_iff {limit grant raw sig} :
    unpack limit grant raw = some sig ↔
    present sig = true ∧ sig.length < 2^63 ∧ grant sig.length = true ∧
      0 < limit ∧ raw = sequence sig := by
  constructor
  · intro ok
    obtain ⟨n,head,rest⟩ := Option.bind_eq_some_iff.mp ok
    simp only [agree] at rest
    split at rest
    · rename_i allowed
      obtain ⟨xs,copied,last⟩ := Option.bind_eq_some_iff.mp rest
      split at last
      · rename_i valid
        cases last
        obtain ⟨rfl,tail,positive⟩ := ordered_iff.mp copied
        have nz := nonempty valid
        obtain ⟨small,yes⟩ := allowed.2.resolve_left nz
        refine ⟨valid,small,yes,positive nz,?_⟩
        rw [sequence,← (CompactFields.fixed_iff.mp head).2,← tail,List.take_append_drop]
      · contradiction
    · contradiction
  · rintro ⟨ok,small,yes,pos,rfl⟩
    have cut := CompactFields.width 8 sig.length
    have front : (sequence sig).take 8 = writeLE 8 sig.length := by
      unfold sequence
      conv => lhs; arg 1; rw [← cut]
      exact List.take_left
    have tail : (sequence sig).drop 8 = SignedWire.pairs sig := by
      unfold sequence
      conv => lhs; arg 1; rw [← cut]
      exact List.drop_left
    have size : sig.length ≤ (SignedWire.pairs sig).length := by rw [pairs_length];omega
    have walked := (ordered_iff (limit := limit) (n := sig.length) (bs := SignedWire.pairs sig) (xs := sig)).mpr
      ⟨rfl,rfl,fun _ => pos⟩
    simp only [unpack,front,CompactFields.fixed_iff.mpr ⟨show sig.length < 256^8 by omega,rfl⟩,
      bind,Option.bind_some,tail,size,small,yes,agree,walked,ok,↓reduceIte,
      and_self,or_true]

end Fastpq.Security.SignatureCursor
