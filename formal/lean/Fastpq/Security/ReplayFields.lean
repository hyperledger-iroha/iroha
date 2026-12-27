import Fastpq.Security.CompactFields

/-! Replay numbers and the metadata entry sequence. The projection keeps the
exact UTF-8 spelling of every value. The remaining text policy (the Unicode
name profile and general JSON validation and depth) belongs to admission. -/

-- Rust: crates/norito/src/json/number.rs::pub(super) fn unsigned(
-- Rust: crates/iroha_data_model/src/transaction/signed.rs::pub fn expires_at_height(
-- Rust: crates/iroha_data_model/src/transaction/signed.rs::pub fn tx_sequence(
-- Rust: crates/iroha_model_base/src/name.rs::fn validate_str(
-- Rust: crates/iroha_model_base/src/name.rs::pub fn validate_canonical(
-- Rust: crates/iroha_model_base/src/name.rs::pub(crate) fn is_bidi_control(
-- Rust: crates/iroha_model_base/src/name.rs::impl norito::core::SerializePayload for Name {
-- Rust: crates/iroha_model_base/src/metadata.rs::impl ncore::SerializePayload for Metadata {
-- Rust: crates/iroha_model_base/src/metadata.rs::impl ncore::SerializePayload for MetadataEntryRef<'_> {
-- Rust: crates/iroha_primitives/src/json.rs::fn decode_wire_text(

namespace Fastpq.Security.ReplayFields
open NoritoProof (Bytes)
open CompactFields
set_option maxHeartbeats 800000

def space (b : UInt8) := b == 32 || b == 9 || b == 10 || b == 13
def digit (b : UInt8) := 48 ≤ b && b ≤ 57
def next (a : Nat) (b : UInt8) := 10*a + (b.toNat-48)

def accumulate : Nat → Bytes → Option Nat
  | a, [] => some a
  | a, b::bs =>
    if 10*a < 2^64 ∧ next a b < 2^64 then accumulate (next a b) bs else none

theorem lower (a : Nat) (bs : Bytes) : a ≤ bs.foldl next a := by
  induction bs generalizing a with
  | nil => exact Nat.le_refl _
  | cons b bs ih =>
    exact Nat.le_trans (show a ≤ next a b by unfold next; omega) (ih _)

theorem accumulate_iff {a value : Nat} {bs : Bytes} (fit : a < 2^64) :
    accumulate a bs = some value ↔ bs.foldl next a = value ∧ value < 2^64 := by
  induction bs generalizing a with
  | nil => simp [accumulate]; exact fun eq => eq ▸ fit
  | cons b bs ih =>
    rw [accumulate,List.foldl_cons]
    split
    · next h => exact ih h.2
    · next h =>
        have ge := lower (next a b) bs
        have : 10*a ≤ next a b := Nat.le_add_right _ _
        simp only [reduceCtorEq, false_iff]
        omega

def token (bs : Bytes) : Option Bytes :=
  let start := bs.dropWhile space
  let ds := start.takeWhile digit
  if ds ≠ [] ∧ (ds.head? ≠ some 48 ∨ ds.length = 1) ∧
     (start.dropWhile digit).all space = true then some ds else none

def unsigned (bs : Bytes) : Option UInt64 := do
  let ds ← token bs
  return UInt64.ofNat (← accumulate 0 ds)

theorem unsigned_iff {bs n} : unsigned bs = some n ↔
    ∃ ds, token bs = some ds ∧ ds.foldl next 0 = n.toNat := by
  constructor
  · intro h
    obtain ⟨ds,t,r⟩ := Option.bind_eq_some_iff.mp h
    obtain ⟨v,hv,last⟩ := Option.bind_eq_some_iff.mp r
    obtain rfl := Option.some.inj last
    obtain ⟨eq,fit⟩ := (accumulate_iff (by decide : 0 < 2^64)).mp hv
    exact ⟨ds,t,by rw [eq,UInt64.toNat_ofNat',Nat.mod_eq_of_lt fit]⟩
  · rintro ⟨ds,t,eq⟩
    have h : accumulate 0 ds = some n.toNat :=
      (accumulate_iff (by decide)).mpr ⟨eq,n.toNat_lt⟩
    simp [unsigned,t,h]

abbrev Entry := String × Bytes

def entry (v : Entry) := pack [wrap v.1.toUTF8.data.toList,wrap (wrap v.2)]

/-- Control characters, reserved separators, bidirectional controls and
the Unicode White_Space property. NFC is checked separately. -/
def forbidden (c : Char) : Bool :=
  let n := c.toNat
  n ≤ 32 || (127 ≤ n && n ≤ 160) ||
    [35,36,64,0x061c,0x1680,0x200e,0x200f,0x205f,0x3000].contains n ||
    (0x2000 ≤ n && n ≤ 0x200a) || (0x2028 ≤ n && n ≤ 0x202f) ||
    (0x2066 ≤ n && n ≤ 0x2069)

def replayKey (k : String) := k == "expires_at_height" || k == "tx_sequence"

def number (b : Bytes) : Bool :=
  (unsigned b).any fun n => b == (toString n).toUTF8.data.toList

theorem number_iff {bs} : number bs = true ↔
    ∃ n, unsigned bs = some n ∧ bs = (toString n).toUTF8.data.toList := by
  simp [number,Option.any_eq_true]

/-- The transfer reader includes the two numeric replay checks from
admission. Other JSON types and non-ASCII NFC use separate services. -/
def project (raw : Bytes) : Option Entry := do
  let [k,v] ← read 2 raw | none
  let key ← one k
  let text ← String.fromUTF8? ⟨key.toArray⟩
  let json ← one (← one v)
  if 0 < key.length ∧ key.length ≤ 255 ∧ text.toList.any forbidden = false ∧
      0 < json.length ∧ json.length ≤ 1048576 ∧ (String.fromUTF8? ⟨json.toArray⟩).isSome ∧
      (replayKey text = true → number json = true) then
    some (text,json)
  else none

def encode (vs : List Entry) := sequence (vs.map entry)

def parse (raw : Bytes) : Option (List Entry) := do
  let xs ← elements raw
  let vs ← xs.mapM project
  if (vs.map Prod.fst).Pairwise (· < ·) ∧ raw = encode vs then some vs else none

theorem parse_iff {raw vs} : parse raw = some vs ↔
    (∃ xs, xs.length < 2^64 ∧ Sized xs ∧ raw = sequence xs ∧ xs.mapM project = some vs) ∧
    (vs.map Prod.fst).Pairwise (· < ·) ∧ raw = encode vs := by
  constructor
  · intro h
    obtain ⟨xs,hx,r⟩ := Option.bind_eq_some_iff.mp h
    obtain ⟨ws,hw,last⟩ := Option.bind_eq_some_iff.mp r
    obtain ⟨small,ok,eq⟩ := elements_iff.mp hx
    split at last
    · next good =>
        obtain rfl := Option.some.inj last
        exact ⟨⟨xs,small,ok,eq,hw⟩,good⟩
    · contradiction
  · rintro ⟨⟨xs,small,ok,eq,hw⟩,ord,enc⟩
    have hx : elements raw = some xs := elements_iff.mpr ⟨small,ok,eq⟩
    exact Option.bind_eq_some_iff.mpr ⟨xs,hx,Option.bind_eq_some_iff.mpr ⟨vs,hw, if_pos ⟨ord,enc⟩⟩⟩

theorem unique {a b vs} (ha : parse a = some vs) (hb : parse b = some vs) :
    a = b := (parse_iff.mp ha).2.2.trans (parse_iff.mp hb).2.2.symm

end Fastpq.Security.ReplayFields
