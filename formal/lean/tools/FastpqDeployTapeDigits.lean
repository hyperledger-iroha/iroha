import FastpqEffectQuantity

/-! The 64-bit prepared Quantity path at e3ab3bf1dc1a. Start with a
canonical, nonnegative mantissa and its scale. The scratch array has 64
bytes, including any signed high zero. Only the significant magnitude
bytes determine the allocation. The read side observes ordered native
digits, without assigning offsets to the num-bigint or Numeric fields.

TODO: derive the digit and scale observations from the linked reader and
the lifetime of the retained allocation. -/

-- Rust: crates/iroha_primitives/src/numeric.rs::type NativeBigDigit = u64;
-- Rust: crates/iroha_primitives/src/numeric/prepared_quantity.rs::impl<E> DecodeField<0, BigInt> for NumericPlanFields<'_, E> {
-- Rust: crates/iroha_primitives/src/numeric/prepared_quantity.rs::fn finish(self) -> Result<QuantityDecodePlan, Error> {
-- Rust: crates/iroha_primitives/src/numeric/prepared_quantity.rs::pub fn decode_payload(&mut self, bytes: &[u8]) -> Result<(), QuantityDestinationError> {
-- Rust: crates/iroha_primitives/src/numeric/prepared_quantity.rs::fn bind_complete(digits: ChargedBuffer<NativeBigDigit>, scale: u32) -> ChargedQuantity {
-- Rust: crates/iroha_primitives/src/bigint.rs::pub(crate) fn from_prepared_quantity_digits(digits: Vec<NativeBigDigit>) -> Self {
-- Rust: crates/iroha_primitives/src/bigint.rs::fn signed_twos_byte_len(inner: &InnerBigInt) -> usize {
-- Rust: crates/iroha_primitives/src/bigint.rs::impl SerializePayload for BigInt {
-- Rust: crates/iroha_primitives/src/numeric.rs::impl SerializePayload for Quantity {
namespace Fastpq.Security.DeployTapeDigits
open FundedTape (Quantity)
open NoritoProof (Bytes)
open DecoderRefinement (little writeLE)
open TransferWire (written load)
open EffectQuantity (Valid decimal body)
set_option maxHeartbeats 850000
set_option maxRecDepth 8192
set_option exponentiation.threshold 640

/-- One past the last nonzero byte, or zero when the search fails. -/
def used : Bytes → Nat
  | [] => 0
  | b :: bs => if used bs = 0 ∧ b.toNat = 0 then 0 else used bs + 1

theorem used_le (bs : Bytes) : used bs ≤ bs.length := by
  induction bs with
  | nil => exact Nat.le_refl _
  | cons b bs ih => rw [used,List.length_cons]; split <;> omega

theorem used_zero (bs : Bytes) : used bs = 0 ↔ little bs = 0 := by
  induction bs with
  | nil => exact Iff.rfl
  | cons b bs ih =>
    rw [used,little]
    split <;> omega

theorem used_drop (bs : Bytes) (n : Nat) : used (bs.drop n) = used bs - n := by
  induction n generalizing bs with
  | zero => simp
  | succ n ih =>
    cases bs with
    | nil => simp [used]
    | cons b bs =>
      rw [List.drop_succ_cons,ih,used]
      split <;> omega

theorem bound (bs : Bytes) : little bs < 256^bs.length := by
  induction bs with
  | nil => decide
  | cons b bs ih =>
    have h : b.toNat < 256 := b.toNat_lt
    rw [List.length_cons,Nat.pow_succ,little]
    omega

theorem cut (bs : Bytes) (n : Nat) :
    little bs = little (bs.take n) + 256^n * little (bs.drop n) := by
  induction n generalizing bs with
  | zero => simp [little]
  | succ n ih =>
    cases bs with
    | nil => simp [little]
    | cons b bs =>
      rw [List.take_succ_cons,List.drop_succ_cons,little,little,Nat.pow_succ',
        Nat.mul_assoc,Nat.add_assoc,← Nat.left_distrib,← ih]

def digits : Nat → Bytes → List UInt64
  | 0, _ => []
  | n+1, bs => (little (bs.take 8)).toUInt64 :: digits n (bs.drop 8)

def magnitude : List UInt64 → Nat
  | [] => 0
  | d :: ds => d.toNat + 18446744073709551616 * magnitude ds

theorem limb (bs : Bytes) : (little (bs.take 8)).toUInt64.toNat = little (bs.take 8) := by
  have lim : little (bs.take 8) < 2^64 := by
    apply Nat.lt_of_lt_of_le (bound _)
    change 256^(bs.take 8).length ≤ 256^8
    exact Nat.pow_le_pow_right (by decide) (by rw [List.length_take]; omega)
  rw [Nat.toUInt64,UInt64.toNat_ofNat',Nat.mod_eq_of_lt lim]

theorem loaded (bs : Bytes) (n : Nat) (count : n = (used bs + 7) / 8) :
    (digits n bs).length = n ∧ magnitude (digits n bs) = little bs ∧
      (digits n bs).getLast? ≠ some 0 := by
  induction n generalizing bs with
  | zero =>
    have z := (used_zero bs).mp (by omega)
    simp [digits,magnitude,z]
  | succ n ih =>
    obtain ⟨len,eq,top⟩ := ih (bs.drop 8) (by rw [used_drop]; omega)
    have value : magnitude (digits (n+1) bs) = little bs := by
      rw [digits,magnitude,limb,eq]
      exact (cut bs 8).symm
    refine ⟨by rw [digits,List.length_cons,len],value,?_⟩
    rw [digits] at value ⊢
    cases rest : digits n (bs.drop 8) with
    | nil =>
      rw [rest,magnitude,magnitude,Nat.mul_zero,Nat.add_zero] at value
      intro bad
      have z : (little (bs.take 8)).toUInt64 = 0 := Option.some.inj bad
      rw [z] at value
      have := (used_zero bs).mpr value.symm
      omega
    | cons d ds =>
      rw [rest] at top
      exact top

def prepare (bs : Bytes) := digits ((used bs + 7)/8) bs

/-- The sign extension byte, when present, is part of the payload.
The remaining scratch bytes are initialized to zero. -/
def scratch (q : Quantity) : Bytes :=
  let bs := writeLE (decimal q).width q.magnitude
  bs ++ List.replicate (64-bs.length) 0

def pack (q : Quantity) : List UInt64 := prepare (scratch q)

theorem zeroTail (n : Nat) : little (List.replicate n 0) = 0 := by
  induction n with
  | zero => rfl
  | succ n ih => simp [List.replicate_succ,little,ih]

theorem copied {q : Quantity} (ok : Valid q) :
    (scratch q).length = 64 ∧ little (scratch q) = q.magnitude := by
  have h := (EffectQuantity.valid ok).1
  constructor
  · simp only [scratch,List.length_append,List.length_replicate,written]
    omega
  · let bs := writeLE (decimal q).width q.magnitude
    let rest : Bytes := List.replicate (64-bs.length) 0
    change little (bs ++ rest) = _
    rw [cut (bs ++ rest) bs.length,List.take_left,List.drop_left,zeroTail,
      Nat.mul_zero,Nat.add_zero]
    exact load _ _ (TransferWire.decimal_bound (EffectQuantity.valid ok)).1

theorem packed {q : Quantity} (ok : Valid q) :
    (pack q).length = (used (scratch q)+7)/8 ∧
    (pack q).length ≤ 8 ∧ magnitude (pack q) = q.magnitude ∧
    (pack q).getLast? ≠ some 0 := by
  obtain ⟨size,eq⟩ := copied ok
  have lim := used_le (scratch q)
  obtain ⟨len,value,top⟩ := loaded (scratch q) _ rfl
  exact ⟨len,by unfold pack prepare; omega,value.trans eq,top⟩

/-- Nonnegative branch of signed_twos_byte_len. -/
def signedWidth (x : Nat) := if x = 0 then 0 else (x.log2 + 1 + 1 + 7) / 8

theorem width {q : Quantity} (ok : Valid q) : signedWidth q.magnitude = (decimal q).width := by
  obtain ⟨_,_,_,zero|⟨pos,lo,hi⟩⟩ := EffectQuantity.valid ok
  · unfold signedWidth
    change q.magnitude = 0 ∧ _ at zero
    rw [zero.1,zero.2]
    rfl
  · change 256^((decimal q).width-1) ≤ 2*q.magnitude at lo
    change 2*q.magnitude < 256^(decimal q).width at hi
    have nz : 2*q.magnitude ≠ 0 := Nat.ne_of_gt (Nat.lt_of_lt_of_le (by
      exact Nat.pow_pos (by decide)) lo)
    have nz' : q.magnitude ≠ 0 := by omega
    have dbl : (2*q.magnitude).log2 = q.magnitude.log2 + 1 := by
      have low : q.magnitude.log2 + 1 ≤ (2*q.magnitude).log2 := by
        rw [Nat.le_log2 nz,Nat.pow_succ']
        exact Nat.mul_le_mul_left _ (Nat.log2_self_le nz')
      have high : (2*q.magnitude).log2 < q.magnitude.log2 + 1 + 1 := by
        rw [Nat.log2_lt nz,Nat.pow_succ']
        exact Nat.mul_lt_mul_of_pos_left Nat.lt_log2_self (by decide)
      omega
    rw [show (256:Nat) = 2^8 by decide,← Nat.pow_mul,← Nat.le_log2 nz,dbl] at lo
    rw [show (256:Nat) = 2^8 by decide,← Nat.pow_mul,← Nat.log2_lt nz,dbl] at hi
    unfold signedWidth
    split <;> omega

theorem append (x y : Bytes) : little (x ++ y) = little x + 256^x.length * little y := by
  rw [cut (x ++ y) x.length,List.take_left,List.drop_left]

theorem restore (bs : Bytes) : writeLE bs.length (little bs) = bs := by
  induction bs with
  | nil => rfl
  | cons b bs ih =>
    have h : b.toNat < 256 := b.toNat_lt
    rw [List.length_cons,little,writeLE,show (b.toNat + 256*little bs)/256 = little bs by omega,ih]
    congr 1
    apply UInt8.toNat_inj.mp
    rw [Nat.toUInt8,UInt8.toNat_ofNat']
    omega

theorem take (x n k : Nat) (le : k ≤ n) :
    (writeLE n x).take k = writeLE k x := by
  induction k generalizing n x with
  | zero => simp [writeLE]
  | succ k ih =>
    cases n with
    | zero => omega
    | succ n => rw [writeLE,writeLE,List.take_succ_cons,ih _ _ (by omega)]

/-- Full list of u64::to_le_bytes outputs in iterator order. -/
def bytes (ds : List UInt64) := ds.flatMap fun d => writeLE 8 d.toNat

theorem assembled (ds : List UInt64) :
    (bytes ds).length = 8*ds.length ∧ little (bytes ds) = magnitude ds := by
  induction ds with
  | nil => exact ⟨rfl,rfl⟩
  | cons d ds ih =>
    change (writeLE 8 d.toNat ++ bytes ds).length = _ ∧
      little (writeLE 8 d.toNat ++ bytes ds) = _
    rw [List.length_append,append,written,ih.1,ih.2,load _ _ d.toNat_lt,magnitude,List.length_cons]
    exact ⟨by omega,rfl⟩

/-- Each step copies min(8, remaining) bytes. A final sign byte beyond
the last whole digit comes from the zero-initialized array. -/
def copy : List UInt64 → Nat → Bytes
  | [], n => List.replicate n 0
  | d :: ds, n => (writeLE 8 d.toNat).take n ++ copy ds (n-8)

theorem prefixCopy (ds : List UInt64) (n : Nat) :
    copy ds n = (bytes ds ++ List.replicate n 0).take n := by
  induction ds generalizing n with
  | nil => simp [copy,bytes]
  | cons d ds ih =>
    change copy (d :: ds) n = ((writeLE 8 d.toNat ++ bytes ds) ++ _).take n
    rw [copy,ih,List.append_assoc]
    simp only [List.take_append,written,List.take_replicate]
    rw [Nat.min_eq_left (show n - 8 - (bytes ds).length ≤ n-8 by omega),
      Nat.min_eq_left (show n - 8 - (bytes ds).length ≤ n by omega)]

theorem emitted (ds : List UInt64) (n : Nat) :
    copy ds n = writeLE n (magnitude ds) := by
  have h := restore (bytes ds ++ List.replicate n 0)
  rw [append,zeroTail,Nat.mul_zero,Nat.add_zero,(assembled ds).2] at h
  rw [prefixCopy,← h,take _ _ _ (by rw [List.length_append,List.length_replicate]; omega)]

/-- Compact fields with a fixed four-byte BigInt length inside the
first field. -/
def wire (ds : List UInt64) (scale : UInt32) : Bytes :=
  let len := signedWidth (magnitude ds)
  StatementBinding.field (writeLE 4 len ++ copy ds len) ++
    StatementBinding.field (writeLE 4 scale.toNat)

def read (ds : List UInt64) (scale : UInt32) : Option Quantity :=
  if ok : scale.toNat < 29 then some ⟨magnitude ds,⟨scale.toNat,ok⟩⟩ else none

theorem readWire {q : Quantity} {ds : List UInt64} {s : UInt32} (ok : Valid q)
    (value : magnitude ds = q.magnitude) (scale : s.toNat = q.scale.val) :
    read ds s = some q ∧ wire ds s = body q := by
  have small : s.toNat < 29 := by rw [scale]; exact q.scale.isLt
  constructor
  · simp only [read,small,↓reduceDIte,value]
    exact congrArg (fun t => some (Quantity.mk q.magnitude t)) (Fin.ext scale)
  · simp only [wire,emitted,value,scale,width ok]
    rfl

theorem roundtrip {q : Quantity} (ok : Valid q) :
    read (pack q) q.scale.val.toUInt32 = some q ∧
    wire (pack q) q.scale.val.toUInt32 = body q := by
  apply readWire ok (packed ok).2.2.1
  have h := q.scale.isLt
  rw [Nat.toUInt32,UInt32.toNat_ofNat',Nat.mod_eq_of_lt (by omega)]

/-- The checked subtraction len - 8*index in the u64 copy loop always
has a positive result. This also bounds the checked multiplication. -/
theorem available {q : Quantity} (ok : Valid q) {i : Nat} (lt : i < (pack q).length) :
    8*i < signedWidth q.magnitude ∧ signedWidth q.magnitude ≤ 64 := by
  let bs := writeLE (decimal q).width q.magnitude
  have pad : used (scratch q) ≤ bs.length := by
    have h := used_drop (scratch q) bs.length
    change used ((bs ++ List.replicate (64-bs.length) 0).drop bs.length) = _ at h
    rw [List.drop_left,(used_zero _).mpr (zeroTail _)] at h
    omega
  rw [(packed ok).1] at lt
  rw [width ok]
  rw [show bs.length = (decimal q).width from written ..] at pad
  exact ⟨by omega,(EffectQuantity.valid ok).1⟩

/-- The signed high byte, if emitted, is nonnegative even when it is
the extra zero beyond the final full limb. -/
theorem sign {q : Quantity} (ok : Valid q) {b : UInt8}
    (last : (copy (pack q) (signedWidth q.magnitude)).getLast? = some b) :
    b.toNat < 128 := by
  rw [emitted,(packed ok).2.2.1,width ok] at last
  obtain ⟨bs,eq⟩ := List.getLast?_eq_some_iff.mp last
  have len := congrArg List.length eq
  rw [written,List.length_append,List.length_singleton] at len
  have value := congrArg little eq
  rw [load (decimal q).width q.magnitude (TransferWire.decimal_bound (EffectQuantity.valid ok)).1,append,
    little,little,Nat.mul_zero,Nat.add_zero] at value
  have hi : 2*q.magnitude < 256^(decimal q).width := by
    rcases (EffectQuantity.valid ok).2.2.2 with ⟨_,zero⟩ | ⟨_,_,high⟩
    · omega
    · exact high
  rw [len,Nat.pow_succ,value] at hi
  by_cases bad : b.toNat < 128
  · exact bad
  have := Nat.mul_le_mul_left (256^bs.length) (show 128 ≤ b.toNat by omega)
  omega

/-- Bit width is u64::BITS minus the leading zero count on a nonzero
word. This is the compact one-word encoder's arithmetic. -/
def wordWidth (d : UInt64) :=
  if d.toNat = 0 then 0 else 1 + (d.toNat.log2+1)/8

theorem wordBound (d : UInt64) :
    wordWidth d = signedWidth d.toNat ∧ wordWidth d ≤ 9 := by
  unfold wordWidth signedWidth
  by_cases z : d.toNat = 0
  · simp [z]
  · have h : d.toNat.log2 < 64 := (Nat.log2_lt z).mpr d.toNat_lt
    split <;> omega

theorem compactField (bs : Bytes) (short : bs.length < 128) :
    StatementBinding.field bs = bs.length.toUInt8 :: bs := by
  rw [StatementBinding.field,NoritoProof.digits]
  simp only [short,↓reduceIte,List.cons_append,List.nil_append]

/-- In the one-word branch the buffer contains eight little-endian
word bytes and a possible ninth zero before the scale overwrites its tail. -/
def compact (d : UInt64) (s : UInt32) : Bytes :=
  let n := wordWidth d
  let payload := ((writeLE 8 d.toNat) ++ [0]).take n
  ((4+n).toUInt8 :: (writeLE 4 n ++ payload)) ++ (4 :: writeLE 4 s.toNat)

theorem fast (d : UInt64) (s : UInt32) : compact d s = wire [d] s := by
  obtain ⟨eq,small⟩ := wordBound d
  have a : (writeLE 8 d.toNat ++ [0]).length = 9 := by simp [written]
  have b : little (writeLE 8 d.toNat ++ [0]) = d.toNat := by
    rw [append,load _ _ d.toNat_lt,little,little]
    simp
  have h := restore (writeLE 8 d.toNat ++ [0])
  rw [a,b] at h
  have size : (writeLE 4 (wordWidth d) ++ writeLE (wordWidth d) d.toNat).length =
      4 + wordWidth d := by simp [written]
  simp only [wire,magnitude,Nat.mul_zero,Nat.add_zero,← eq,emitted,compact,← h,
    take _ _ _ small]
  rw [compactField _ (by rw [size];omega),compactField _ (by rw [written];decide),size,written]
  rfl

theorem fastBody {q : Quantity} (ok : Valid q) {d : UInt64} (fit : q.magnitude = d.toNat) :
    compact d q.scale.val.toUInt32 = body q := by
  rw [fast]
  have h := q.scale.isLt
  exact (readWire (ds := [d]) (s := q.scale.val.toUInt32) ok
    (by simp [magnitude,fit]) (by
      rw [Nat.toUInt32,UInt32.toNat_ofNat',Nat.mod_eq_of_lt (by omega)])).2

#print axioms loaded
#print axioms packed
#print axioms width
#print axioms emitted
#print axioms readWire
#print axioms roundtrip
#print axioms available
#print axioms sign
#print axioms fast
#print axioms fastBody
end Fastpq.Security.DeployTapeDigits
