import FastpqSignatureCharge
import Fastpq.Security.TransferWire

/-! AccountId uses the borrowed slice reader. The count is charged before
the range check. Parsing the returned slice examines the header before
the length and the clear curve byte. Only the header and curve matter for
wire admission. Authentication compares the entire commitment later. -/
-- Rust: crates/iroha_data_model/src/account.rs::impl<'a> norito::core::DecodeFromSlice<'a> for AccountId {
-- Rust: crates/iroha_data_model/src/account/commitment.rs::fn header_class(
-- Rust: crates/iroha_data_model/src/account/commitment.rs::pub fn parse(bytes:
-- Rust: crates/norito/src/core.rs::impl<'a> DecodeFromSlice<'a> for &'a [u8] {
namespace Fastpq.Security.AccountSlice
open NoritoProof (Bytes)
open TransactionAuth (Account)
open TransferWire (account accountOK)
open FieldDebit (Tls mark)
open SignatureCharge (charge counted)
open DecoderRefinement (writeLE)
set_option maxHeartbeats 900000
set_option maxRecDepth 8192

/-- Bit 0 is the extension bit, bits 4–3 select the class, bits 7–5
encode version zero and bits 2–1 encode normalization version two. -/
def header (b : UInt8) : Option Nat :=
  let h := b.toNat
  if h%2 ≠ 0 then none
  else if h/8%4 = 3 then none
  else if h/32 ≠ 0 then none
  else if h/2%4 ≠ 2 then none
  else some (h/8%4)

theorem class_iff {b k} : header b = some k ↔
    (b = 4 ∧ k = 0) ∨ (b = 12 ∧ k = 1) ∨ (b = 20 ∧ k = 2) := by
  unfold header
  dsimp only
  simp only [← UInt8.toNat_inj,show (4:UInt8).toNat = 4 from rfl,
    show (12:UInt8).toNat = 12 from rfl,show (20:UInt8).toNat = 20 from rfl]
  repeat' split
  all_goals simp only [Option.some.injEq,reduceCtorEq,false_iff] <;> omega

def parse (bs : Bytes) : Option Account := do
  let h::_ := bs | none
  let k ← header h
  if bs.length = 50 then
    let a := TransferWire.fixed 50 bs
    if (k = 0 ↔ a[1] = 0) then none else some a
  else none

private theorem first (a : Account) : a.toList = a[0]::a.toList.drop 1 := by
  have hit : a.toList[0]? = some a[0] := by simp
  cases eq : a.toList with
  | nil => simp [eq] at hit
  | cons b rest =>
    simp [eq] at hit
    rw [hit];rfl

theorem parse_iff {bs a} : parse bs = some a ↔ accountOK a ∧ bs = a.toList := by
  by_cases len : bs.length = 50
  · let v : Account := TransferWire.fixed 50 bs
    have repr : bs = v.toList := by simp [v,TransferWire.fixed,len]
    rw [repr]
    have unfoldOne : parse v.toList =
        (header v[0]).bind (fun k => if (k = 0 ↔ v[1] = 0) then none else some v) := by
      have xs := first v
      generalize eq : v.toList = ys at xs ⊢
      have eqv : TransferWire.fixed 50 ys = v := by rw [← eq,TransferWire.fixed_eq]
      have size : ys.length = 50 := by rw [← eq];simp
      cases ys with
      | nil => contradiction
      | cons b tail =>
        have key := (List.cons.inj xs).1
        rw [key] at eqv size ⊢
        simp only [parse,size,↓reduceIte,eqv,bind]
    rw [unfoldOne,Option.bind_eq_some_iff,Vector.toList_inj]
    constructor
    · rintro ⟨k,h,ok⟩
      split at ok
      · contradiction
      · rename_i curve
        have eq := Option.some.inj ok
        rw [← eq]
        refine ⟨?_,rfl⟩
        rcases class_iff.mp h with ⟨val,rfl⟩|⟨val,rfl⟩|⟨val,rfl⟩ <;>
          simp at curve
        · exact Or.inl ⟨val,curve⟩
        · exact Or.inr ⟨Or.inl val,curve⟩
        · exact Or.inr ⟨Or.inr val,curve⟩
    · rintro ⟨good,rfl⟩
      rcases good with ⟨h,c⟩|⟨h|h,c⟩
      · exact ⟨0,class_iff.mpr (.inl ⟨h,rfl⟩),by simp [c]⟩
      · exact ⟨1,class_iff.mpr (.inr (.inl ⟨h,rfl⟩)),by simp [c]⟩
      · exact ⟨2,class_iff.mpr (.inr (.inr ⟨h,rfl⟩)),by simp [c]⟩
  · have no : bs ≠ a.toList := fun e => len (by rw [e];simp)
    cases bs with
    | nil => simp [parse,no]
    | cons b bs =>
      simp only [parse,len,↓reduceIte,no]
      simp

/-- The child may consume a prefix. The enclosing record requires
exact consumption and supplies a representable borrowed slice. -/
def readAt (ptr : Nat) (s : Tls) (raw : Bytes) : Option (Account × Nat) × Tls :=
  match CompactFields.fixed 8 (raw.take 8) with
  | none => (none,s)
  | some n =>
    let t := counted ptr s n
    if (charge s n).1 = true ∧ 8+n < 2^64 ∧ 8+n ≤ raw.length then
      let bs := (raw.drop 8).take n
      ((parse bs).map (fun a => (a,8+n)),{ t with payload := mark (ptr+8) n t.payload })
    else (none,t)

theorem refused_count {ptr s raw n} (head : CompactFields.fixed 8 (raw.take 8) = some n)
    (bad : (charge s n).1 = false ∨ 2^64 ≤ 8+n ∨ raw.length < 8+n) :
    readAt ptr s raw = (none,counted ptr s n) := by
  rw [readAt,head]
  dsimp only
  split
  · rcases bad with h|h|h
    · simp_all
    · omega
    · omega
  · rfl

theorem exact {ptr s raw a} :
    (readAt ptr s raw).1 = some (a,raw.length) ↔
      accountOK a ∧ raw = account a ∧ (charge s 50).1 = true := by
  constructor
  · intro ok
    unfold readAt at ok
    split at ok
    · contradiction
    · rename_i n head
      dsimp only at ok
      split at ok
      · rename_i allowed
        obtain ⟨x,got,rfl,size⟩ := (show ∃ x, parse ((raw.drop 8).take n) = some x ∧
            x = a ∧ 8+n = raw.length by simpa only [Option.map_eq_some_iff,Prod.mk.injEq] using ok)
        obtain ⟨good,same⟩ := parse_iff.mp got
        rw [List.take_of_length_le (by simp;omega)] at same
        have eq := congrArg List.length same
        simp only [List.length_drop,Vector.length_toList] at eq
        have hn : n = 50 := by omega
        subst n
        refine ⟨good,?_,allowed.1⟩
        rw [account,← (CompactFields.fixed_iff.mp head).2,← same,List.take_append_drop]
      · contradiction
  · rintro ⟨good,rfl,paid⟩
    have count : CompactFields.fixed 8 ((account a).take 8) = some 50 :=
      CompactFields.fixed_iff.mpr ⟨by decide,rfl⟩
    have size : (account a).length = 8+50 := by
      rw [account,List.length_append,CompactFields.width,Vector.length_toList]
    have tail : ((account a).drop 8).take 50 = a.toList := by
      change a.toList.take 50 = _
      exact List.take_of_length_le (by simp)
    rw [readAt,count]
    simp [paid,size,tail,parse_iff.mpr ⟨good,rfl⟩]

open Fastpq.Security.Runtime NoritoScope

theorem admitted {ptr s raw a} :
    (readAt ptr s raw).1 = some (a,raw.length) ↔
    accountOK a ∧ raw = account a ∧ ∀ i ∈ visible s.active.chain,
      50 ≤ (s.thread.store i).sequence ∧ 50 ≤ (s.thread.store i).elements.free ∧
      50 ≤ (s.thread.store i).bytes.free := by
  rw [AccountSlice.exact,SignatureCharge.success s 50 (by decide)]

theorem paid {ptr s raw a} (ok : (readAt ptr s raw).1 = some (a,raw.length)) :
    snapshot (readAt ptr s raw).2.thread.store s.active.ids =
      (SignatureCharge.balances s).map (fun b => remaining b (SignatureCharge.usage 50)) := by
  obtain ⟨_,rfl,paid⟩ := AccountSlice.exact.mp ok
  have take : CompactFields.fixed 8 ((account a).take 8) = some 50 :=
    CompactFields.fixed_iff.mpr ⟨by decide,rfl⟩
  rw [readAt,take]
  dsimp only
  split <;> exact SignatureCharge.paid s 50 (by decide) paid

end Fastpq.Security.AccountSlice
