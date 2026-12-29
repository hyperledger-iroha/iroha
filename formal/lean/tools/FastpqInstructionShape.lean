import FastpqCompoundDebit

/-! Geometry of a single compact asset transfer. Read charged widths from
the child slices, then prove their values for all accepted TransferWire
encodings. Native magnitude storage uses the last nonzero limb, which
can differ from the signed byte width. -/
-- Rust: crates/iroha_data_model/src/transaction/executable.rs::impl<'a> norito::core::DecodeFromSlice<'a> for Executable {
-- Rust: crates/iroha_data_model/src/isi/mod.rs::fn decode_instruction_pair_fields_from_slice(
-- Rust: crates/iroha_data_model/src/isi/transfer.rs::impl<'a, S, O, D> norito::core::DecodeFromSlice<'a> for Transfer<S, O, D>
-- Rust: crates/iroha_primitives/src/bigint.rs::pub(crate) fn from_payload(payload: &[u8]) -> Self {
-- Rust: crates/iroha_primitives/src/bigint.rs::pub(crate) fn allocation_layout(&self) -> Layout {
namespace Fastpq.Security.InstructionShape
open NoritoProof (Bytes digits)
open StatementBinding (field frame header)
open DecoderRefinement (little writeLE)
open TransferWire
set_option maxHeartbeats 900000
set_option maxRecDepth 8192

/-- The supported quantity is nonnegative. Chunks therefore extend with
zero. On each nonzero digit CanonicalNativeDigits records index + 1. -/
def update (bs : Bytes) (used i : Nat) :=
  if little ((bs.drop (8*i)).take 8) = 0 then used else i+1

def limbs (bs : Bytes) (n : Nat) := (List.range n).foldl (update bs) 0

def backing (bs : Bytes) := 8 * limbs bs ((bs.length + 7) / 8)

theorem last_digit (bs : Bytes) (n : Nat) :
    limbs bs n ≤ n ∧
    (∀ i, limbs bs n ≤ i → i < n → little ((bs.drop (8*i)).take 8) = 0) ∧
    (∀ i, limbs bs n = i+1 → little ((bs.drop (8*i)).take 8) ≠ 0) := by
  induction n with
  | zero => simp [limbs]
  | succ n ih =>
    have recurrence : limbs bs (n+1) = update bs (limbs bs n) n := by
      simp [limbs,List.range_succ]
    rw [recurrence,update]
    split
    · rename_i zero
      refine ⟨by omega,?_,ih.2.2⟩
      intro i ge lt
      by_cases eq : i = n
      · exact eq.symm ▸ zero
      · exact ih.2.1 i ge (by omega)
    · rename_i nz
      refine ⟨Nat.le_refl _,fun _ _ _ => by omega,?_⟩
      intro i eq
      cases Nat.succ.inj eq
      exact nz

theorem backing_bound {bs : Bytes} (h : bs.length ≤ 64) : backing bs ≤ 64 := by
  have bound := (last_digit bs ((bs.length + 7) / 8)).1
  unfold backing
  omega

structure Widths where
  vector : Nat
  item : Nat
  nameField : Nat
  name : Nat
  payload : Nat
  archive : Nat
  transfer : Nat
  asset : Nat
  sourceCount : Nat
  regional : Bool
  quantity : Nat
  native : Nat
  destination : Nat
  destinationCount : Nat
  deriving DecidableEq, Repr

def read (bs : Bytes) : Widths :=
  let vector := (splitField (bs.drop 4)).1
  let item := readExecutable bs
  let pair := splitField item
  let name := (splitField pair.1).1
  let payload := (splitField pair.2).1
  let archive := readInstruction item
  let body := readBox archive
  let asset := (untriple body).1
  let quantity := (untriple body).2.1
  let destination := (untriple body).2.2
  let source := (untriple asset).1
  let part := (untriple asset).2.2
  let magnitude := (splitField quantity).1.drop 4
  ⟨vector.length,item.length,pair.1.length,name.length,payload.length,archive.length,
    body.length,asset.length,(source.drop 8).length,(readScope part).isSome,
    quantity.length,backing magnitude,destination.length,(destination.drop 8).length⟩

/-- Evaluated widths after resolving the compact prefixes. A data space
adds ten bytes to the scope. The quantity adds exactly its signed width. -/
def sizes (width : Nat) (regional : Bool) (native : Nat) : Widths :=
  let scopeExtra := if regional then 10 else 0
  let extra := width + scopeExtra
  ⟨250+extra,240+extra,15,14,222+extra,214+extra,168+extra,97+scopeExtra,
    50,regional,10+width,native,58,50⟩

def cost (x : Fields) :=
  backing (writeLE x.amount.width x.amount.mantissa)

theorem cost_bound {x : Fields} (h : Valid x) : cost x ≤ 64 := by
  apply backing_bound
  rw [written]
  exact h.2.2.1.1

private theorem width_small (bs : Bytes) (h : bs.length < 128) :
    (field bs).length = 1 + bs.length := by
  rw [field,List.length_append,digits]
  simp only [h,↓reduceIte]
  rfl

private theorem width_large (bs : Bytes) (lo : 128 ≤ bs.length) (hi : bs.length < 16384) :
    (field bs).length = 2 + bs.length := by
  have eq := extend (n := bs.length) (k := 2) (j := bs.length+1) (by omega) (by omega) (by omega)
  rw [field,List.length_append,← eq,digits]
  have big : ¬ bs.length < 128 := by omega
  have small : bs.length / 128 < 128 := by omega
  simp only [digits,big,small,↓reduceIte]
  rfl

private theorem account_width (a : TransactionAuth.Account) : (account a).length = 58 := by
  simp [account,written]

private theorem pair_size (bs : Bytes) :
    (bs.flatMap fun b => [1,b]).length = 2 * bs.length := by
  induction bs with
  | nil => rfl
  | cons a as ih => simp [ih]; omega

private theorem definition_width (x : Fields) :
    (definition x.definition).length = 32 := by
  rw [definition,pair_size]
  simp

private theorem scope_width (o : Option UInt64) :
    (scope o).length = 4 + (if o.isSome then 10 else 0) := by
  cases o with
  | none => rfl
  | some n => simp [scope,written]

def asset (x : Fields) :=
  triple (account x.source) (definition x.definition) (scope x.scope)

private theorem asset_width (x : Fields) :
    (asset x).length = 97 + (if x.scope.isSome then 10 else 0) := by
  have a := account_width x.source
  have d := definition_width x
  have s := scope_width x.scope
  simp only [asset,triple,List.length_append,width_small _ (by omega : (account x.source).length < 128),
    width_small _ (by omega : (definition x.definition).length < 128),
    width_small _ (by split at s <;> omega : (scope x.scope).length < 128)]
  omega

private theorem decimal_width {x : Fields} (ok : Valid x) :
    (decimal x.amount).length = 10 + x.amount.width := by
  have h := ok.2.2.1.1
  rw [decimal,List.length_append,width_small _ (by simp only [List.length_append,written]; omega),
    width_small _ (by rw [written]; decide),List.length_append,written,written,written]
  omega

private theorem transfer_width {x : Fields} (ok : Valid x) :
    (transfer x).length = 168 + (x.amount.width + (if x.scope.isSome then 10 else 0)) := by
  have a := asset_width x
  have d := decimal_width ok
  have w := ok.2.2.1.1
  have t := account_width x.destination
  change (triple (asset x) (decimal x.amount) (account x.destination)).length = _
  rw [triple,List.length_append,List.length_append,width_small _ (by split at a <;> omega),
    width_small _ (by omega),width_small _ (by omega)]
  omega

private theorem box_width {x : Fields} (ok : Valid x) :
    (boxed (transfer x)).length =
      214 + (x.amount.width + (if x.scope.isSome then 10 else 0)) := by
  have h := transfer_width ok
  have w := ok.2.2.1.1
  have head (body : Bytes) : (header schema body).length = 40 := by
    simp only [header,List.length_append,written]; decide
  rw [boxed,frame,List.length_append,head,List.length_append,
    width_large _ (by omega) (by split at h <;> omega)]
  simp only [List.length_cons,List.length_nil]
  omega

private theorem item_width {x : Fields} (ok : Valid x) :
    (instruction (boxed (transfer x))).length =
      240 + (x.amount.width + (if x.scope.isSome then 10 else 0)) := by
  have h := box_width ok
  have w := ok.2.2.1.1
  have name : (field (field "iroha.transfer".toUTF8.data.toList)).length = 16 := by decide
  rw [instruction,List.length_append,name,width_large _ (by rw [List.length_append,written]; omega)
    (by rw [List.length_append,written]; split at h <;> omega),List.length_append,written]
  omega

private theorem account_count (a : TransactionAuth.Account) :
    ((account a).drop 8).length = 50 := by
  rw [List.length_drop,account_width]

private theorem magnitude (d : Decimal) :
    ((splitField (decimal d)).1.drop 4) = writeLE d.width d.mantissa := by
  rw [decimal,split_append]
  exact written 4 d.width ▸ List.drop_left (l₁ := writeLE 4 d.width)
    (l₂ := writeLE d.width d.mantissa)

private theorem vector_get (item : Bytes) :
    (splitField ((executable item).drop 4)).1 =
      [1,0,0,0,0,0,0,0] ++ field item := by
  change (splitField (field ([1,0,0,0,0,0,0,0] ++ field item))).1 = _
  rw [split_single]

theorem encoded {x : Fields} (ok : Valid x) :
    read (encode x) = sizes x.amount.width x.scope.isSome (cost x) := by
  have box := box_width ok
  have item := item_width ok
  have w := ok.2.2.1.1
  have wide := width_large (instruction (boxed (transfer x))) (by omega)
    (by split at item <;> omega)
  have body : untriple (transfer x) = (asset x,decimal x.amount,account x.destination) :=
    untriple_eq _ _ _
  have key : untriple (asset x) = (account x.source, definition x.definition,scope x.scope) :=
    untriple_eq _ _ _
  have one (b : Bytes) : (splitField (instruction b)).1 =
      field "iroha.transfer".toUTF8.data.toList := by rw [instruction,split_append]
  have two (b : Bytes) : (splitField (splitField (instruction b)).2).1 =
      writeLE 8 b.length ++ b := by rw [instruction,split_append,split_single]
  have name : (field "iroha.transfer".toUTF8.data.toList).length = 15 := by decide
  have size : "iroha.transfer".toUTF8.data.toList.length = 14 := by decide
  simp only [read,encode,vector_get,read_executable,one,two,split_single,read_instruction,
    read_box,body,key,magnitude,read_scope,account_count,account_width,asset_width,
    decimal_width ok,transfer_width ok,List.length_append,written,wide,item,box,name,size,
    List.length_cons,List.length_nil,sizes,cost]
  rw [Widths.mk.injEq]
  repeat' first | constructor | omega

end Fastpq.Security.InstructionShape
