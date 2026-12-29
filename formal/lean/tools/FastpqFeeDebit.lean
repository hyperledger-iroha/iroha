import FastpqCompoundDebit

/-! Compact authority-paid FeePaymentIntent on the 64-bit target.

Work inside the canonical branch recognized by FeeWire.decode. Project
ordinary synchronous decoding onto its success bit and cumulative counters.
The enclosing TransactionFields walk already debited the fee body's length.
The derived fields below borrow their bodies. Only the sequence planner,
its destination and each native mantissa make further debit requests.

The supplied grant is indexed by allocation size. Use runWith for distinct
answers at sites of equal size. TLS owners and traversal order are fixed
during a call. TODO: extend to malformed and sponsor bodies, diagnostic
allocation, interrupted walks, and the production allocator. -/
-- Rust: crates/iroha_data_model/src/transaction/signed.rs::pub enum FeePaymentIntent {
-- Rust: crates/iroha_data_model/src/transaction/signed.rs::pub struct AuthorityFeePayment {
-- Rust: crates/iroha_data_model/src/transaction/signed.rs::pub struct FeeChargeLimit {
-- Rust: crates/norito_derive/src/binary_decode.rs::fn decode_framed_field(
-- Rust: crates/norito/src/core.rs::fn decode_context_field_into(
-- Rust: crates/norito/src/core.rs::fn decode_sequence_values<
-- Rust: crates/norito/src/core.rs::fn plan(&self)
-- Rust: crates/norito/src/core/collection.rs::impl<T> DecodeCollection<T> for Vec<T>
-- Rust: crates/iroha_primitives/src/bigint.rs::pub(crate) fn from_payload(
-- Rust: crates/iroha_primitives/src/bigint.rs::fn materialize(self)
namespace Fastpq.Security.FeeDebit
open NoritoProof (Bytes)
open DecoderRefinement (writeLE little)
open FeeWire (Fees Charge)
open TransferWire (Decimal)
open FieldDebit (Tls)
open Fastpq.Security.Runtime (Store Address)
open PaymentScalars (Bases)
open CompoundDebit (Debit Cost total run)
set_option maxHeartbeats 1100000
set_option maxRecDepth 12288
set_option exponentiation.threshold 640

/-- CanonicalNativeDigits keeps the index after the last nonzero chunk.
For nonnegative quantities the high partial chunk is zero-extended. -/
def digits : Nat → Bytes → Nat
  | 0, _ => 0
  | n+1, bs =>
    let high := digits n (bs.drop 8)
    if high = 0 then (if little (bs.take 8) = 0 then 0 else 1)
    else high+1

private theorem drop_le (bs : Bytes) (k : Nat) :
    little (bs.drop k) = little bs / 256^k := by
  induction k generalizing bs with
  | zero => simp
  | succ k ih =>
    cases bs with
    | nil => simp [little]
    | cons x xs =>
      have bound := x.toNat_lt
      rw [List.drop_succ_cons,ih,little,Nat.pow_succ',← Nat.div_div_eq_div_mul,
        show (x.toNat + 256*little xs)/256 = little xs by omega]

private theorem zero_iff (bs : Bytes) (k : Nat) :
    little bs = 0 ↔ little (bs.take k) = 0 ∧ little (bs.drop k) = 0 := by
  induction k generalizing bs with
  | zero => simp [little]
  | succ k ih =>
    cases bs with
    | nil => simp [little]
    | cons x xs =>
      rw [List.take_succ_cons,List.drop_succ_cons,little,little]
      have := ih xs
      omega

theorem native_digits (fuel : Nat) (bs : Bytes) (k : Nat) (fits : bs.length ≤ 8*fuel) :
    digits fuel bs ≤ k ↔ little bs < 256^(8*k) := by
  induction fuel generalizing bs k with
  | zero =>
    have empty : bs = [] := List.eq_nil_of_length_eq_zero (by omega)
    simp [empty,digits,little,Nat.pow_pos]
  | succ fuel ih =>
    have rest : (bs.drop 8).length ≤ 8*fuel := by rw [List.length_drop]; omega
    cases k with
    | zero =>
      have low := ih _ 0 rest
      simp only [Nat.mul_zero,Nat.pow_zero,Nat.lt_one_iff,Nat.le_zero] at low ⊢
      rw [zero_iff bs 8,digits]
      split <;> first | (split <;> omega) | omega
    | succ k =>
      have step := ih _ k rest
      rw [drop_le,Nat.div_lt_iff_lt_mul (by decide : 0 < 256^8),
        ← Nat.pow_add,← Nat.mul_succ] at step
      rw [digits,← step]
      split <;> first | (split <;> omega) | omega

def magnitude (d : Decimal) :=
  8 * digits 8 (writeLE d.width d.mantissa)

theorem magnitude_iff {d : Decimal} (ok : d.Valid) (k : Nat) :
    magnitude d ≤ 8*k ↔ d.mantissa < 2^(64*k) := by
  have h := native_digits 8 (writeLE d.width d.mantissa) k
    (by rw [CompactFields.width]; exact ok.1)
  rw [CompactFields.little_write _ _ (TransferWire.decimal_bound ok).1,
    show (256:Nat) = 2^8 by decide,← Nat.pow_mul,← Nat.mul_assoc] at h
  unfold magnitude
  change _ ↔ d.mantissa < 2^(8*8*k)
  exact (Nat.mul_le_mul_left_iff (by decide : 0 < 8)).trans h

theorem magnitude_bound {d : Decimal} (ok : d.Valid) : magnitude d ≤ 64 := by
  apply (magnitude_iff ok 8).mpr
  have bound := (TransferWire.decimal_bound ok).1
  exact Nat.lt_of_lt_of_le bound (Nat.pow_le_pow_right (by decide : 0 < 256) ok.1)

/-- Site tags separate span and destination Vecs from each individual
multi-digit BigInt allocation. The amount is the physical request size. -/
inductive Site where
  | spans
  | limits
  | bigint (i : Nat)
  deriving DecidableEq, Repr

abbrev Grants := Site → Nat → Bool

inductive Event where
  | check (ok : Bool)
  | pay (item : Debit)

def debits : List Event → List Debit
  | [] => []
  | .check _::xs => debits xs
  | .pay item::xs => item :: debits xs

def guards : List Event → Bool
  | [] => true
  | .check ok::xs => ok && guards xs
  | .pay _::xs => guards xs

def walk (ids : List Address) : List Event → Store → Bool × Store
  | [], st => (true,st)
  | .check ok::xs, st => if ok then walk ids xs st else (false,st)
  | .pay d::xs, st =>
    let out := Runtime.reserve d.1 d.2 st ids
    if out.1 then walk ids xs out.2 else out

theorem completed {ids xs st t} :
    walk ids xs st = (true,t) ↔ run (debits xs) st ids = (true,t) ∧ guards xs = true := by
  induction xs generalizing st with
  | nil => simp [walk,run,debits,guards]
  | cons x xs ih =>
    cases x with
    | check ok => cases ok <;> simp [walk,guards,debits,ih]
    | pay d =>
      cases h : Runtime.reserve d.1 d.2 st ids with
      | mk ok u => cases ok <;> simp [walk,guards,debits,run,h,ih]

/-- A refusing check has no effect on the paid prefix. A refusing
counter walk retains all owner updates up to the first refusal. -/
theorem refused {ids xs st t} (bad : walk ids xs st = (false,t)) :
    ∃ pre x post u, xs = pre ++ x::post ∧ guards pre = true ∧
      run (debits pre) st ids = (true,u) ∧
      ((x = .check false ∧ t = u) ∨
       ∃ d, x = .pay d ∧ Runtime.reserve d.1 d.2 u ids = (false,t)) := by
  induction xs generalizing st with
  | nil => cases bad
  | cons x xs ih =>
    cases x with
    | check ok =>
      cases ok with
      | false =>
        simp [walk] at bad
        exact ⟨[],_,xs,st,rfl,rfl,rfl,Or.inl ⟨rfl,bad.symm⟩⟩
      | true =>
        obtain ⟨pre,y,post,u,rfl,accepted,paid,last⟩ := ih (st := st) bad
        exact ⟨.check true::pre,y,post,u,rfl,accepted,paid,last⟩
    | pay d =>
      cases e : Runtime.reserve d.1 d.2 st ids with
      | mk ok v =>
        cases ok with
        | false =>
          simp [walk,e] at bad
          exact ⟨[],_,xs,st,rfl,rfl,rfl,Or.inr ⟨d,rfl,by rw [e,bad]⟩⟩
        | true =>
          have tail : walk ids xs v = (false,t) := by simpa [walk,e] using bad
          obtain ⟨pre,y,post,u,rfl,accepted,paid,last⟩ := ih tail
          exact ⟨.pay d::pre,y,post,u,rfl,accepted,by simp [debits,run,e,paid],last⟩

/-- Actual 64-bit ABI strides are 16 for SequenceSpan (two usize
offsets), 64 for FeeChargeLimit. try_reserve may round capacity up.
The decoder charges the requested count before asking the allocator. -/
def vector (grant : Grants) (site : Site) (n stride : Nat) : List Event :=
  [.check (decide (n*stride < 2^64)),.pay (.bytes,n*stride),
   .check (Runtime.Vec.allocate (grant site) n stride)]

/-- The vector's span pass charges each complete limit before the
destination is allocated. Nested record fields use borrowed framing. -/
def span (limit : Nat) (c : Charge) : List Event :=
  [.check (decide (c.encode.length ≤ limit)),.pay (.bytes,c.encode.length)]

def amount (depth : Nat → Bool) (grant : Grants) (i : Nat) (c : Charge) : List Event :=
  let size := magnitude c.amount
  [.check (depth 4),.check (depth 5),.check (depth 6),.pay (.bytes,size),
    .check (decide (size ≤ 8) || grant (.bigint i) size)]

def visits (depth : Nat → Bool) (grant : Grants) : Nat → List Charge → List Event
  | _,[] => []
  | i,c::cs => amount depth grant i c ++ visits depth grant (i+1) cs

/-- The canonical fee envelope is the largest field, so its ceiling
covers every nested borrowing. The enum and authority payload occupy
depths one and two. Vec and Option are siblings at depth three. A
present gas limit enters depth four, without a cumulative debit. -/
def events (bases : Bases) (grant : Grants) (s : Tls) (x : Fees) : List Event :=
  let n := x.limits.length
  let depth := fun k => PaymentScalars.depth bases k s
  let limit := SignatureCharge.limit s
  [.check (s.effective == 2),.check (decide ((FeeWire.encode x).length ≤ limit)),
   .check (depth 1),.check (depth 2),.check (depth 3),
   .check (decide (n ≤ SignatureCharge.ceiling s.thread.store (Runtime.visible s.active.chain))),
   .pay (.elements,n),.pay (.bytes,n)] ++
  vector grant .spans n 16 ++ x.limits.flatMap (span limit) ++ vector grant .limits n 64 ++
  visits depth grant 0 x.limits ++ [.check (depth 3),.check (x.gas.isNone || depth 4)]

/-- The order comes from span planning before materialization, not an
interleaving of each charged frame and its nested mantissa. Keep zero
requests because the Rust counter checks the current limit even at zero. -/
def trace (x : Fees) : List Debit :=
  let n := x.limits.length
  [(.elements,n),(.bytes,n),(.bytes,n*16)] ++
  x.limits.map (fun c => (.bytes,c.encode.length)) ++ [(.bytes,n*64)] ++
  x.limits.map (fun c => (.bytes,magnitude c.amount))

private theorem append (xs ys : List Event) :
    debits (xs ++ ys) = debits xs ++ debits ys := by
  induction xs with
  | nil => rfl
  | cons x xs ih => cases x <;> simp only [List.cons_append,debits,ih]

private theorem widths (limit : Nat) (cs : List Charge) :
    debits (cs.flatMap (span limit)) = cs.map (fun c => (.bytes,c.encode.length)) := by
  induction cs with
  | nil => rfl
  | cons x xs ih => simp only [List.flatMap_cons,append,ih,List.map_cons]; rfl

private theorem backing (dep : Nat → Bool) (grant : Grants) (i : Nat) (cs : List Charge) :
    debits (visits dep grant i cs) = cs.map (fun c => (.bytes,magnitude c.amount)) := by
  induction cs generalizing i with
  | nil => rfl
  | cons x xs ih => simp only [visits,append,ih,List.map_cons]; rfl

theorem ordered (bases : Bases) (grant : Grants) (s : Tls) (x : Fees) :
    debits (events bases grant s x) = trace x := by
  simp only [events,append,widths,backing,trace]
  rw [show debits [.check (PaymentScalars.depth bases 3 s),
    .check (x.gas.isNone || PaymentScalars.depth bases 4 s)] = [] from rfl,List.append_nil]
  rfl

def runWith (bases : Bases) (grant : Grants) (s : Tls) (x : Fees) :=
  walk s.active.ids (events bases grant s x) s.thread.store

theorem typed {bases grant s x t} :
    runWith bases grant s x = (true,t) ↔
      run (trace x) s.thread.store s.active.ids = (true,t) ∧
      guards (events bases grant s x) = true := by
  rw [runWith,completed,ordered]

def attempts (bs : Bytes) : List Debit :=
  match FeeWire.decode bs with
  | some x => trace x
  | none => []

def valid (bases : Bases) (grant : Nat → Bool) (_ptr : Nat) (bs : Bytes) (s : Tls) :=
  (FeeWire.decode bs).any (fun x => guards (events bases (fun _ => grant) s x))

def effect (bases : Bases) (grant : Nat → Bool) (_ptr : Nat) (bs : Bytes) (s : Tls) :=
  match FeeWire.decode bs with
  | some x => runWith bases (fun _ => grant) s x
  | none => (false,s.thread.store)

/-- Use the flat plan for successful admission. On a guard refusal the
ordered effect stops at the guard, before any later counter requests. -/
theorem success {bases grant ptr bs s t} :
    effect bases grant ptr bs s = (true,t) ↔
      run (attempts bs) s.thread.store s.active.ids = (true,t) ∧
      valid bases grant ptr bs s = true := by
  cases h : FeeWire.decode bs with
  | none => simp [effect,attempts,valid,h]
  | some x =>
    simp only [effect,attempts,valid,h]
    exact typed

theorem accepted {bases grant ptr bs s} :
    (effect bases grant ptr bs s).1 = true ↔
      CompoundDebit.Fits (total (attempts bs)) s.thread.store s.active.ids ∧
      valid bases grant ptr bs s = true := by
  have uniq : s.active.ids.Nodup := Runtime.layers_nodup _ _
  rw [← CompoundDebit.run_iff uniq]
  constructor
  · intro h
    obtain ⟨r,g⟩ := success.mp (Prod.ext h rfl)
    exact ⟨congrArg Prod.fst r,g⟩
  · rintro ⟨r,g⟩
    exact congrArg Prod.fst (success.mpr ⟨Prod.ext r rfl,g⟩)

private theorem short {bs : Bytes} (small : bs.length < 128) :
    (CompactFields.wrap bs).length = 1+bs.length := by
  rw [CompactFields.wrap,List.length_append,NoritoProof.digits]
  simp [small]

private theorem shortField {bs : Bytes} (small : bs.length < 128) :
    (StatementBinding.field bs).length = 1+bs.length := by
  rw [StatementBinding.field,List.length_append,NoritoProof.digits]
  simp [small]

private theorem uuid_width (xs : Bytes) :
    (xs.flatMap (fun b => [1,b])).length = 2*xs.length := by
  induction xs with
  | nil => rfl
  | cons b xs ih =>
    simp only [List.flatMap_cons,List.length_append,List.length_cons,List.length_nil,ih]
    omega

/-- Kind, element-framed UUID, (u32 width + signed bytes, u32 scale)
and three one-byte prefixes. Each amount uses two further prefixes. -/
theorem charge_width {c : Charge} (ok : c.Valid) : c.encode.length = 49+c.amount.width := by
  have width := ok.2.1
  have asset : (TransferWire.definition c.asset).length = 32 := by
    rw [TransferWire.definition,uuid_width]
    simp
  have qty : (TransferWire.decimal c.amount).length = 10 + c.amount.width := by
    rw [TransferWire.decimal,List.length_append,shortField,shortField]
    all_goals simp only [List.length_append,CompactFields.width]; omega
  simp only [Charge.encode,CompactFields.pack,List.flatMap_cons,List.flatMap_nil,
    List.length_append,List.length_nil]
  rw [short,short,short]
  all_goals simp only [CompactFields.width,asset,qty]; omega

private theorem total_bytes (f : Charge → Nat) (cs : List Charge) (rest : List Debit) :
    total (cs.map (fun c => (.bytes,f c)) ++ rest) =
      ⟨(total rest).elements,(cs.map f).sum + (total rest).bytes⟩ := by
  induction cs with
  | nil =>
    simp only [List.map_nil,List.nil_append,List.sum_nil,Nat.zero_add]
  | cons c cs ih =>
    simp only [List.map_cons,List.cons_append,List.sum_cons,total,ih,
      CompoundDebit.add,CompoundDebit.cost,Nat.zero_add,Nat.add_assoc]

def perLimit (c : Charge) := 130 + c.amount.width + magnitude c.amount

private theorem summed (cs : List Charge) (ok : ∀ c ∈ cs, c.Valid) :
    (cs.map perLimit).sum = cs.length*81 + (cs.map Charge.encode |>.map List.length).sum +
      (cs.map (fun c => magnitude c.amount)).sum := by
  induction cs with
  | nil => rfl
  | cons c cs ih =>
    obtain ⟨head,tail⟩ := List.forall_mem_cons.mp ok
    simp only [List.map_cons,List.sum_cons,List.length_cons,charge_width head,ih tail]
    unfold perLimit
    omega

/-- The 81 extra bytes per element consist of one metadata byte,
a 16-byte span and one 64-byte destination slot. -/
theorem charge {bs x} (ok : FeeWire.decode bs = some x) :
    total (attempts bs) = ⟨x.limits.length,(x.limits.map perLimit).sum⟩ := by
  have good := (FeeWire.decode_iff.mp ok).2.1.1
  have sum := summed x.limits good
  rw [List.map_map] at sum
  simp only [Function.comp_def] at sum
  simp only [attempts,ok,trace]
  simp only [List.append_assoc,List.cons_append,List.nil_append,total,CompoundDebit.add,
    CompoundDebit.cost]
  rw [total_bytes,show x.limits.map (fun c => (NoritoScope.Order.Counter.bytes,magnitude c.amount)) =
    _ ++ [] from (List.append_nil _).symm]
  simp only [total,CompoundDebit.add,CompoundDebit.cost]
  rw [total_bytes]
  simp only [total,Cost.mk.injEq]
  omega

end Fastpq.Security.FeeDebit
