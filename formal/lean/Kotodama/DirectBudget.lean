import Kotodama.CallBudget
import Kotodama.Liveness

/-!
Conditional arithmetic projection of Core direct contract Network results.

The arithmetic mirrors executor.rs, executor_execution_fee.rs and
state/output_network.rs in iroha_core. Its inputs must come
from one authenticated signed direct call and immutable predecessor. Rates
are nonnegative integers at a common fixed scale with representable products.
There is no PipelineGas, exemption, private subsidy, penalty, callback work,
independent transfer leg or concurrent mutation. A direct call has zero
explicit native instructions. The work allowance is already reduced for
the first-use record. Counter additions fit u64. We assume the VM debit
projection, one correctly scoped transaction meter, trustworthy refusal
classification and exact output reservation / publication behavior. A
funded fee means that the payment and all admission and quota checks succeed.
Refusal is distinct from funding failure. An abandoned block has no row.

This does not prove execution of Rust or infer a journal, an authenticated
receipt, asset deltas, signature validity, custody, availability or finality.
-/
namespace Kotodama.DirectBudget

open Kotodama.NativeGas Kotodama.CallBudget

structure Tariff where
  base : Nat
  bytes : Nat
  byteRate : Nat
  gasRate : Nat

def amount (rate : Tariff) (gas : Nat) : Nat :=
  rate.base + rate.bytes * rate.byteRate + rate.gasRate * gas

structure Row where
  business : Bool
  blockIncrement : Nat
  receiptGas : Option Nat
  burn : Nat
  controllerKept : Bool
  deriving DecidableEq, Repr

/-- A positive receipt-backed charge. No fee-only fragment can commit before
the output row fits. A successful direct call may also have zero actual fee. -/
def applied (rate : Tariff) (gas : Nat) : Row :=
  ⟨true, gas, if amount rate gas = 0 then none else some gas, amount rate gas, true⟩

inductive Tail where
  | funded | uncharged | deferred
  deriving DecidableEq, Repr

/-- Ordinary deterministic failures only. Block-gas-limit rejections, internal
errors and failed penalties have different gates. With positive completed
work the block counter retains its distinct controller component even if
no fee fragment is retained. Zero completed work counts it only on funding. -/
def rejected (rate : Tariff) (work recordGas : Nat) (tail : Tail) : Option Row :=
  if tail = .deferred then none
  else
    let counted := if work = 0 then 0 else work + recordGas
    let basis := work + recordGas
    let price := amount rate basis
    if tail = .funded ∧ 0 < price then
      some ⟨false, if work = 0 then counted + recordGas else counted, some basis, price, true⟩
    else some ⟨false, counted, none, 0, false⟩

/-- Here `remaining` is after the complete root including any postlude.
On VM success this projection assumes the queued artifacts applied.
`fits` covers output publication after application. Use `Attempt.row` when
application can fail. The special .quoteExceeded is local.
`abandoned` includes all other VM, publication or fee-local deferrals. -/
def project (rate : Tariff) (effective recordGas : Nat) (vm : Result)
    (abandoned fits : Bool) (tail : Tail) : Option Row :=
  if abandoned then none else
  let work := effective - vm.balance
  match vm.outcome with
  | .quoteExceeded => none
  | .trap => rejected rate work recordGas tail
  | .success =>
      if fits then some (applied rate (work + recordGas))
      else some ⟨false, work + recordGas, none, 0, false⟩

theorem funded_rejection (rate : Tariff) (work recordGas : Nat)
    (positive : 0 < amount rate (work + recordGas)) :
    rejected rate work recordGas .funded =
      some ⟨false, work + recordGas, some (work + recordGas),
        amount rate (work + recordGas), true⟩ := by
  by_cases empty : work = 0 <;> simp [rejected, positive, empty] at * <;> omega

theorem work_without_charge (rate : Tariff) (work recordGas : Nat) (positive : 0 < work) :
    rejected rate work recordGas .uncharged =
      some ⟨false, work + recordGas, none, 0, false⟩ := by
  simp [rejected, Nat.ne_of_gt positive]

theorem no_charge_no_work (rate : Tariff) (recordGas : Nat) :
    rejected rate 0 recordGas .uncharged = some ⟨false, 0, none, 0, false⟩ := by
  simp [rejected]

theorem local_discard (rate : Tariff) (effective recordGas : Nat) (vm : Result)
    (fits : Bool) (tail : Tail) :
    project rate effective recordGas vm true fits tail = none ∧
    rejected rate (effective - vm.balance) recordGas .deferred = none := by
  simp [project, rejected]

theorem output_overflow (rate : Tariff) (effective recordGas remaining : Nat) :
    project rate effective recordGas ⟨remaining, .success⟩ false false .funded =
      some ⟨false, effective - remaining + recordGas, none, 0, false⟩ := by
  rfl

/-- The exact signed ceiling is priced with the controller separately.
An overprovisioned signed cap would have an additional residual term. -/
theorem ceiling_refund (rate : Tariff) {signed blockWork remaining : Nat}
    (recordGas : Nat) (fits : remaining ≤ min signed blockWork) :
    amount rate (min signed blockWork - remaining + recordGas) +
      rate.gasRate * (signed - min signed blockWork + remaining) =
    amount rate (signed + recordGas) := by
  unfold amount
  rw [Nat.add_assoc, ← Nat.mul_add]
  congr 2
  omega

/-- Root prefix includes prepared argument costs and every caller debit
before the chain. The suffix must be independently funded, with no hidden
peak. This theorem does not supply those costs or identify the call chain. -/
theorem paid_chain (rate : Tariff) (recordGas signed blockWork pre post last : Nat)
    (calls : List Call) (frames : List Frame)
    (within : min signed blockWork ≤ ceiling) (start : pre ≤ min signed blockWork)
    (runs : Executes calls frames (min signed blockWork - pre) last)
    (finish : post ≤ last)
    (positive : 0 < amount rate (pre + chainNet calls frames + post + recordGas)) :
    let basis := pre + chainNet calls frames + post + recordGas
    chainPeak calls frames ≤ min signed blockWork - pre ∧
    project rate (min signed blockWork) recordGas ⟨last - post, .success⟩ false true .funded =
      some ⟨true, basis, some basis, amount rate basis, true⟩ ∧
    amount rate basis + rate.gasRate * (signed - min signed blockWork + (last - post)) =
      amount rate (signed + recordGas) := by
  obtain ⟨peak, debit⟩ := necessary runs (by omega)
  have exactCost : min signed blockWork - (last - post) + recordGas =
      pre + chainNet calls frames + post + recordGas := by omega
  refine ⟨peak, ?_, ?_⟩
  · simp [project, applied, exactCost, Nat.ne_of_gt positive]
  · have refund := ceiling_refund (signed := signed) (blockWork := blockWork)
      (remaining := last - post) rate recordGas (by omega)
    rwa [exactCost] at refund

/-- Failed copying does not spend its unperformed transfer. The preceding
return quote and prefix are retained in the funded rejection. -/
theorem failed_copy_fee (rate : Tariff) {available boundary left quoted transfer : Nat}
    (recordGas pre : Nat) (range : pre + available ≤ ceiling) (funded : boundary ≤ available)
    (child : left ≤ available - boundary) (checked : quoted ≤ left)
    (short : left - quoted < transfer)
    (positive : 0 < amount rate (pre + available - (left - quoted) + recordGas)) :
    let basis := pre + available - (left - quoted) + recordGas
    project rate (pre + available) recordGas
      (invoke available boundary left (publication left quoted transfer true true false false))
      false true .funded =
        some ⟨false, basis, some basis, amount rate basis, true⟩ := by
  rw [failed_publication (by omega) funded child checked short]
  exact funded_rejection rate _ _ positive

/-- On the installed profiles 1..15 may produce a quote overrun and abandon
the attempt. Under the proposed floor this becomes a deterministic refusal
after the prefix only, given successful descriptor validation. -/
theorem early_difference (rate : Tariff) (recordGas pre available : Nat)
    (range : pre + available ≤ ceiling) (nonempty : 1 ≤ available) (low : available < 16)
    (positive : 0 < amount rate (pre + recordGas)) :
    project rate (pre + available) recordGas (earlyFailure false available) false true .funded =
      none ∧
    project rate (pre + available) recordGas (earlyFailure true available) false true .funded =
      some ⟨false, pre + recordGas, some (pre + recordGas), amount rate (pre + recordGas), true⟩ := by
  rw [installed_shortfall available nonempty low, oracle_early available (by omega), if_pos low]
  exact ⟨rfl, by simpa [project] using funded_rejection rate pre recordGas positive⟩

/-- No opcode started. The charged one-unit fixture has one unit unused
under its exact cap, even when the first-use gas exceeds the VM limit. -/
theorem one_unit (recordGas : Nat) :
    let rate : Tariff := ⟨1, 0, 0, 1⟩
    project rate 1 recordGas ⟨1, .trap⟩ false true .funded =
        some ⟨false, recordGas, some recordGas, 1 + recordGas, true⟩ ∧
    amount rate (1 + recordGas) = (1 + recordGas) + 1 := by
  simp [project, rejected, amount]
  omega

/-- In a global instruction-only schedule the zero explicit instructions of
a direct call make the true fee zero. This statement is about arithmetic
only, independent of the earlier auditor's receipt predicate. -/
theorem instruction_only (bytes used recordGas : Nat) :
    applied ⟨0, bytes, 0, 0⟩ (used + recordGas) =
      ⟨true, used + recordGas, none, 0, true⟩ := by
  simp [applied, amount]


/-- With positive signed length and completed work, absence of a successful
direct receipt is equivalent to all *applicable* rates vanishing. -/
theorem missing_direct_receipt (rate : Tariff) (gas : Nat)
    (signedInput : 0 < rate.bytes) (work : 0 < gas) :
    (applied rate gas).receiptGas = none ↔
      rate.base = 0 ∧ rate.byteRate = 0 ∧ rate.gasRate = 0 := by
  simp [applied, amount, Nat.mul_eq_zero,
    Nat.ne_of_gt signedInput, Nat.ne_of_gt work, and_assoc]

/-- The verdict after a successful VM return. Core retains the VM debit
before validating and applying queued artifacts. A deterministic failure
here discards business effects and enters the rejection fee path. -/
inductive Application where
  | skipped | accepted | rejected
  deriving DecidableEq, Repr

/-- One observation for the fixed payment. Keep the actual VM result
separate from application of its artifacts. A local refusal or idle step
has no published row. The rejection tail also applies after a successful
VM return followed by a deterministic application error. -/
structure Attempt where
  tariff : Tariff
  effective : Nat
  recordGas : Nat
  vm : Result
  application : Application
  abandoned : Bool
  fits : Bool
  tail : Tail

/-- A successful VM return must have an application verdict unless the
attempt was abandoned. A VM trap never enters artifact application. -/
def Attempt.aligned (a : Attempt) : Prop :=
  match a.application with
  | .skipped => a.vm.outcome ≠ .success ∨ a.abandoned = true
  | .accepted | .rejected => a.vm.outcome = .success

/-- An application rejection uses the completed VM work unchanged.
`fits` governs publication of successful business output only. Rejection
publication instead depends on the tail. Abandonment discards both. -/
def Attempt.row (a : Attempt) : Option Row :=
  match a.vm.outcome, a.application with
  | .success, .rejected =>
      if a.abandoned then none
      else rejected a.tariff (a.effective - a.vm.balance) a.recordGas a.tail
  | .success, .accepted | .trap, .skipped =>
      project a.tariff a.effective a.recordGas a.vm a.abandoned a.fits a.tail
  | _, _ => none

def Attempt.committed (a : Attempt) : Bool := a.row.any (·.business)

def Attempt.fee (a : Attempt) : Int := (a.row.map (·.burn) |>.getD 0 : Nat)

namespace Application

/-- The same VM success can have distinct outcomes after the VM. Compare a
charged rollback, its unfunded and local variants, and output overflow. -/
theorem checked :
    let a : Attempt := ⟨⟨1, 0, 0, 1⟩, 20, 4, ⟨3, .success⟩, .rejected, false, true, .funded⟩
    a.vm.outcome = .success ∧ a.committed = false ∧ a.fee = 22 ∧
    a.row = some ⟨false, 21, some 21, 22, true⟩ ∧
    ({ a with tail := .uncharged } : Attempt).row = some ⟨false, 21, none, 0, false⟩ ∧
    ({ a with tail := .deferred } : Attempt).row = none ∧
    ({ a with abandoned := true } : Attempt).row = none ∧
    ({ a with application := .accepted } : Attempt).committed = true ∧
    ({ a with application := .accepted, fits := false } : Attempt).row =
      some ⟨false, 21, none, 0, false⟩ := by decide +kernel

end Application

inductive Payer where
  | source | destination | separate
  deriving DecidableEq

/-- Same asset for payment and burn. Source and destination are distinct
physical balances. A separate payer may be a sponsor. Its vault and budget
counters require independent verification. Values use a common scale. -/
structure History where
  attempt : Nat → Attempt
  source : Nat → Int
  destination : Nat → Int
  supply : Nat → Int

def burns (h : History) : Nat → Int
  | 0 => 0
  | t+1 => burns h t + (h.attempt t).fee

/-- Independent source and ledger correspondence for one payment.
Only the verified driver may discharge the pending unit. Its committed
return must actually pay the specified principal. In particular, a
returned application error must not be treated as a payment. The equations
require authenticated, ordered ledger views with unrelated changes excluded.
The hypotheses are not inferred from VM success, receipts or source alone. -/
structure Linked (r : Liveness.Trace) (h : History) (payer : Payer) (q : Int) : Prop where
  positive : 0 < q
  pending : r.rank 0 = 1
  driver : ∀ t, (h.attempt t).committed = true ↔ r.outcome t = .driverCommit
  guard : ∀ t, r.outcome t = .driverCommit → 0 < r.rank t
  other : ∀ t, r.outcome t = .otherCommit → r.rank (t+1) = r.rank t
  debit : ∀ t, h.source (t+1) = h.source t - (if (h.attempt t).committed then q else 0)
    - (if payer = .source then (h.attempt t).fee else 0)
  credit : ∀ t, h.destination (t+1) = h.destination t + (if (h.attempt t).committed then q else 0)
    - (if payer = .destination then (h.attempt t).fee else 0)
  supply : ∀ t, h.supply (t+1) = h.supply t - (h.attempt t).fee

def Settled (h : History) (payer : Payer) (principal : Int) (t : Nat) : Prop :=
  h.source t = h.source 0 - principal - (if payer = .source then burns h t else 0) ∧
  h.destination t = h.destination 0 + principal - (if payer = .destination then burns h t else 0) ∧
  h.supply t = h.supply 0 - burns h t

variable {r : Liveness.Trace} {h : History} {payer : Payer} {q : Int}
  {book : List (Obligation × Certificate)}

/-- The source checks give nonnegativity and strict decrease. Other
commits preserve this payment claim. Refusals require atomic rollback. -/
theorem pending_or_paid (checked : Liveness.Checked book)
    (refines : Liveness.Refinement book r) (link : Linked r h payer q) (t : Nat) :
    r.rank t + (Liveness.spent r t : Int) = 1 := by
  induction t with
  | zero => simp [Liveness.spent, link.pending]
  | succ t ih =>
    rw [Liveness.spent]
    by_cases done : r.outcome t = .driverCommit
    · have active := link.guard t done
      have step := Liveness.verified checked (refines.commit t (.inl done))
      rw [Liveness.Step, done] at step
      have drop := step.2 active
      have lower := Liveness.verified checked (refines.bound (t+1))
      rw [if_pos ⟨done, active⟩]
      omega
    · have same : r.rank (t+1) = r.rank t := by
        by_cases other : r.outcome t = .otherCommit
        · exact link.other t other
        · exact refines.rollback t done other
      simp [done, same, ih]

/-- Includes every burn, even for a rejected attempt that did not pay
principal. The equations describe gross principal plus the exact net burn. -/
theorem balances (link : Linked r h payer q) (t : Nat) :
    Settled h payer ((Liveness.spent r t : Int) * q) t := by
  induction t with
  | zero => simp [Settled, Liveness.spent, burns]
  | succ t ih =>
    have debit := link.debit t
    have credit := link.credit t
    have supply := link.supply t
    have transfer : (Liveness.spent r (t+1) : Int) * q =
        (Liveness.spent r t : Int) * q + (if (h.attempt t).committed then q else 0) := by
      by_cases done : r.outcome t = .driverCommit
      · simp [Liveness.spent, done, link.guard t done, (link.driver t).mpr done, Int.add_mul]
      · simp [Liveness.spent, link.driver t, done]
    rw [transfer]
    cases payer <;> simp [Settled, burns] at ih debit credit ⊢ <;> omega

/-- Fair service and checked progress discharge one payment permanently.
Failed attempts may still burn fees. No bound on retries or time follows. -/
theorem checked_payment (checked : Liveness.Checked book)
    (refines : Liveness.Refinement book r) (link : Linked r h payer q)
    (fair : Liveness.Fair r) :
    ∃ n, ∀ t ≥ n, r.rank t = 0 ∧ Liveness.spent r t = 1 ∧ Settled h payer q t ∧
      h.destination 0 < h.destination t + (if payer = .destination then burns h t else 0) := by
  obtain ⟨n, _, done⟩ := Liveness.checked_completion checked refines fair
  refine ⟨n, ?_⟩
  intro t later
  have zero := done t later
  have one : Liveness.spent r t = 1 := by
    have := pending_or_paid checked refines link t
    omega
  have ledger : Settled h payer q t := by simpa [one] using balances link t
  have credit := ledger.2.1
  have positive := link.positive
  exact ⟨zero, one, ledger, by omega⟩

-- A rejected direct attempt can burn the retained controller charge even
-- before an opcode begins. Neither overflow nor local refusal pays principal.
example :
    let rate : Tariff := ⟨1, 0, 0, 1⟩
    let trap : Attempt := ⟨rate, 1, 7, ⟨1, .trap⟩, .skipped, false, true, .funded⟩
    let overflow : Attempt := ⟨rate, 50, 7, ⟨20, .success⟩, .accepted, false, false, .funded⟩
    let refused := { trap with tail := .deferred }
    trap.committed = false ∧ trap.fee = 8 ∧ overflow.committed = false ∧
    overflow.fee = 0 ∧ refused.row = none := by decide

-- A receiver can receive positive principal while its net balance falls.
example :
    let rate : Tariff := ⟨1, 0, 0, 1⟩
    let retry : Attempt := ⟨rate, 20, 0, ⟨18, .trap⟩, .skipped, false, true, .funded⟩
    let paid : Attempt := ⟨rate, 20, 0, ⟨16, .success⟩, .accepted, false, true, .funded⟩
    let h : History := ⟨fun t => if t = 0 then retry else paid,
      fun t => if t < 2 then 10 else 7, fun t => if t = 0 then 10 else if t = 1 then 7 else 5,
      fun t => if t = 0 then 20 else if t = 1 then 17 else 12⟩
    burns h 2 = 8 ∧ Settled h .destination 3 2 ∧ ¬Settled h .source 3 2 := by
  unfold Settled
  decide

namespace Arguments

/- The direct Core path validates a canonical record and schema before VM
checkout. The quote is an affordability check only. The prepared VM prepays
the exact plan once and separately debits the result table. The accepted
schema supplies the words and upper bounds on pointer count and aggregate
storage. No claim here establishes decoding, allocation or source validity. -/

structure Shape where
  record : Nat
  schema : Nat
  words : Nat
  pointers : Nat
  aggregates : Nat

def Valid (s : Shape) : Prop :=
  s.record ≤ 1048576 ∧ s.schema ≤ 65536 ∧ s.words ≤ 8192 ∧
  s.pointers ≤ 1048576 / 39 ∧ s.aggregates ≤ 1048576

def cap (n : Nat) := min ceiling n

/-- Checked addition before rounding up to the eight-byte boundary. -/
def align (n : Nat) := if n + 7 ≤ ceiling then ((n + 7) / 8) * 8 else ceiling

/-- Saturation of nonnegative byte counts commutes with further additions. -/
theorem cap_add (a b : Nat) : cap (cap a + b) = cap (a+b) ∧
    cap (a + cap b) = cap (a+b) := by
  unfold cap
  omega

theorem saturated_fold (sizes : List Nat) (start : Nat) :
    sizes.foldl (fun a b => cap (a + b)) (cap start) = cap (start + sizes.sum) := by
  induction sizes generalizing start with
  | nil => simp
  | cons a bs ih =>
    rw [List.foldl_cons, (cap_add start a).1, ih, List.sum_cons, Nat.add_assoc]

theorem aligned_words {words : Nat} (valid : words ≤ 8192) :
    align (8 * words) = 8 * words := by
  unfold align ceiling
  split <;> omega

/-- Each complete TLV occupies at least 39 bytes before alignment. The
record length bounds their total. The extra padding is at most seven per
pointer, including when two values have equal contents. -/
theorem copy_bounds (sizes : List Nat) (well : ∀ b ∈ sizes, 39 ≤ b) :
    39 * sizes.length ≤ sizes.sum ∧
    (sizes.map align).sum ≤ sizes.sum + 7 * sizes.length := by
  induction sizes with
  | nil => simp
  | cons b bs ih =>
    have first := well b (by simp)
    have rest := ih (fun x member => well x (by simp [member]))
    have padding : align b ≤ b + 7 := by unfold align; split <;> omega
    simp only [List.length_cons, List.map_cons, List.sum_cons]
    omega

/-- Normal form of the saturating one-unit-per-byte quote. The aggregate
term is capped at the entire V1 heap before adding the aligned table. -/
def charge (s : Shape) (copies raw : Nat) : Nat :=
  cap (32 + (s.record + s.schema + (copies + align (8 * s.words) + min 1048576 raw)))

theorem saturated_charge (s : Shape) (copies raw : Nat) :
    cap (32 + cap (cap (s.record + s.schema) +
      cap (cap (cap copies + align (8 * s.words)) + min 1048576 (cap raw)))) =
    charge s copies raw := by
  have heap : min 1048576 (cap raw) = min 1048576 raw := by unfold cap ceiling; omega
  unfold charge
  rw [heap, (cap_add copies _).1, (cap_add _ _).1, (cap_add _ _).1,
    (cap_add (s.record + s.schema) _).2, (cap_add 32 _).2]

def quote (s : Shape) : Nat :=
  charge s (s.record + 7 * min s.pointers (s.record / 39)) s.aggregates

def rawQuote (record schema : Nat) : Nat :=
  quote ⟨record, schema, 8192, ceiling, 1048576⟩

/-- `embedded` and `represented` relate the schema to the actual record.
Rust additionally rejects a decoded plan more expensive than its quote. -/
theorem plan_fits (s : Shape) (sizes : List Nat) (raw : Nat)
    (well : ∀ b ∈ sizes, 39 ≤ b) (embedded : sizes.sum ≤ s.record)
    (represented : sizes.length ≤ s.pointers) (fits : min 1048576 raw ≤ s.aggregates) :
    charge s (sizes.map align).sum raw ≤ quote s := by
  have bounds := copy_bounds sizes well
  unfold quote charge cap
  omega

/-- The raw quote uses all heap bytes and the largest table. It bounds
every accepted shaped quote. It does not require all
dimensions to be simultaneously materializable. -/
theorem maximum (s : Shape) (ok : Valid s) :
    quote s ≤ rawQuote s.record s.schema ∧ rawQuote s.record s.schema ≤ 3465034 := by
  obtain ⟨r, b, w, p, h⟩ := ok
  unfold rawQuote quote charge cap
  simp only [aligned_words w, aligned_words (words := 8192) (by decide)]
  unfold ceiling
  omega

theorem quote_exact (s : Shape) (ok : Valid s) :
    let padding := 7 * min s.pointers (s.record / 39)
    cap padding = padding ∧
    quote s = 32 + 2 * s.record + s.schema + padding + 8 * s.words + s.aggregates := by
  obtain ⟨r, b, w, p, h⟩ := ok
  unfold quote charge cap
  rw [aligned_words w]
  unfold ceiling
  omega

example : rawQuote 1048576 65536 = 3465034 := by decide

/-- Model a parameterized direct root with an authenticated, preflighted
plan. `chargeBefore` includes its single exact debit, eight bytes per valid
result word, and any further root prefix work. Both prefix and suffix have
no other peaks. All other gas peaks belong in the nested trace. -/
def chargeBefore (actual resultWords pre : Nat) : Nat := actual + 8 * resultWords + pre

def Runs (s : Shape) (before after : Nat) (calls : List Call) (frames : List Frame)
    (budget remaining : Nat) : Prop :=
  quote s ≤ budget ∧ before ≤ budget ∧ ∃ left,
    Executes calls frames (budget - before) left ∧ after ≤ left ∧ remaining = left - after

/-- Even when the successful net cost fits, the preparation check or a
nested reservation can require more. On success neither adds a second
charge. The unused amount remains spendable. -/
theorem prepared_iff (s : Shape) (before after : Nat)
    (calls : List Call) (frames : List Frame) (budget remaining : Nat)
    (range : budget ≤ ceiling) :
    Runs s before after calls frames budget remaining ↔
      max (quote s) (before + max (chainPeak calls frames) (chainNet calls frames + after))
        ≤ budget ∧ remaining + (before + chainNet calls frames + after) = budget := by
  constructor
  · rintro ⟨check, paid, left, execution, done, rfl⟩
    have := necessary execution (by omega)
    omega
  · rintro ⟨peak, debit⟩
    exact ⟨by omega, by omega, _, sufficient calls frames (budget - before)
        (by omega) (by omega), by omega, by omega⟩

/-- Unused signed capacity includes any reduction to fit the block plus
the actual refund. A schema quote never enters the receipt a second time. -/
theorem prepared_amount (s : Shape) (before after : Nat)
    (calls : List Call) (frames : List Frame) (rate : Tariff)
    {signed blockWork recordGas remaining : Nat}
    (range : min signed blockWork ≤ ceiling)
    (runs : Runs s before after calls frames (min signed blockWork) remaining) :
    amount rate (before + chainNet calls frames + after + recordGas) +
      rate.gasRate * (signed - min signed blockWork + remaining) =
      amount rate (signed + recordGas) := by
  have debit := ((prepared_iff _ _ _ _ _ _ _ range).mp runs).2
  have refund := ceiling_refund (signed := signed) (blockWork := blockWork)
    (remaining := remaining) rate recordGas (by omega)
  rw [show min signed blockWork - remaining = before + chainNet calls frames + after
    by omega] at refund
  exact refund

theorem sufficient_for_record (s : Shape) (ok : Valid s)
    {actual resultWords pre post budget : Nat} (validated : actual ≤ quote s)
    (results : 1 ≤ resultWords ∧ resultWords ≤ 8192)
    (calls : List Call) (frames : List Frame) (range : budget ≤ ceiling)
    (funded : 3465034 + 65536 + pre +
      max (chainPeak calls frames) (chainNet calls frames + post) ≤ budget) :
    let before := chargeBefore actual resultWords pre
    Runs s before post calls frames budget (budget - (before + chainNet calls frames + post)) := by
  have := maximum s ok
  dsimp only [chargeBefore]
  rw [prepared_iff _ _ _ _ _ _ _ range]
  omega

-- Arithmetic control. The quote checks affordability before decoding,
-- while the plan and result table debit only 208 units in this example.
example :
    let s : Shape := ⟨100, 20, 1, 1, 128⟩
    let before := chargeBefore (charge s 40 0) 1 0
    quote s = 395 ∧ before = 208 ∧
      ¬Runs s before 0 [] [] 394 186 ∧ Runs s before 0 [] [] 395 187 := by
  dsimp only
  rw [prepared_iff _ _ _ _ _ _ _ (by decide), prepared_iff _ _ _ _ _ _ _ (by decide)]
  decide

end Arguments

end Kotodama.DirectBudget
