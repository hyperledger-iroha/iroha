import Std

/-!
ML-DSA-65 certificate verification after committee and quorum selection.

A slot pairs the committee rank of a distinct authenticated public key with the
identity of the complete statement. QC statements are the same for all selected
keys. TC statements retain each key's high-PrepareQC view when sorted back into
committee order. The key-specific verifier is a parameter. No unforgeability
claim is made here. The theorem starts with the selected slots. It assumes
the caller has preserved key and statement identities during sorting. The
Rust source review pins those callers and the backend entry points. Checking
that review does not reconstruct the reducer's separate MIR proofs.

The byte walk below models the native exact-length gate and checked fixed-size
chunks. It excludes omitted slots, unchecked suffixes, and repeated key ranks.
-/
namespace Sumeragi.DetachedSignatures

abbrev Bytes := List UInt8

structure Slot where
  rank : Nat
  statement : Nat

abbrev Verify := Slot → Bytes → Bool

def width : Nat := 3309

def walk (verify : Verify) : List Slot → Bytes → Bool
  | [], bytes => bytes.isEmpty
  | slot :: rest, bytes =>
    decide (width ≤ bytes.length) && verify slot (bytes.take width) &&
      walk verify rest (bytes.drop width)

def Accepted (verify : Verify) (slots : List Slot) (bytes : Bytes) : Prop :=
  0 < slots.length ∧ slots.length ≤ 31 ∧ (slots.map Slot.rank).Pairwise (· < ·) ∧
  walk verify slots bytes = true

theorem exactLength {verify slots bytes} (ok : walk verify slots bytes = true) :
    bytes.length = slots.length * width := by
  induction slots generalizing bytes with
  | nil => cases bytes <;> simp_all [walk]
  | cons slot rest ih =>
    simp only [walk, Bool.and_eq_true, decide_eq_true_eq] at ok
    have tail := ih ok.2
    simp only [List.length_drop] at tail
    have enough := ok.1.1
    rw [List.length_cons, Nat.add_mul, Nat.one_mul]
    omega

/-- At each index the verifier authenticated the exact slice belonging to
that key and statement. -/
theorem eachSlot {verify slots bytes} (ok : walk verify slots bytes = true)
    {i : Nat} {slot : Slot} (atSlot : slots[i]? = some slot) :
    verify slot ((bytes.drop (i * width)).take width) = true := by
  induction slots generalizing bytes i with
  | nil => simp at atSlot
  | cons first rest ih =>
    simp only [walk, Bool.and_eq_true] at ok
    cases i with
    | zero =>
      simp only [List.getElem?_cons_zero, Option.some.injEq] at atSlot
      subst first
      simpa using ok.1.2
    | succ i =>
      simp only [List.getElem?_cons_succ] at atSlot
      simpa [List.drop_drop, Nat.succ_mul, Nat.add_comm] using ih ok.2 atSlot

theorem noRepeatedRanks {verify slots bytes} (ok : Accepted verify slots bytes) :
    (slots.map Slot.rank).Nodup :=
  ok.2.2.1.imp fun {_ _} less => Nat.ne_of_lt less

theorem bounded {verify slots bytes} (ok : Accepted verify slots bytes) :
    width ≤ bytes.length ∧ bytes.length ≤ 102579 := by
  rw [exactLength ok.2.2.2]
  have positive := ok.1
  have bounded := ok.2.1
  unfold width
  omega

end Sumeragi.DetachedSignatures
