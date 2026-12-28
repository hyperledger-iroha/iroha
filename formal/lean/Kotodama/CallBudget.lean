import Kotodama.NativeGas

/-!
# Reserved CALL_CONTRACT gas and journal projection

The accounting starts **after** the SCALL instruction debit and fixed descriptor
checks. It covers VM dispatch, not direct host calls with zero reserve. See
`iroha_core/src/smartcontracts/ivm/host/contract_calls.rs`, `ivm/src/ivm.rs`
and `ivm/src/value_record/{capture,materialize}.rs`.

Inputs are actual public byte counts, schema visits and measured child gas.
The model assumes correct authentication, deterministic dispatch, u64 budgets,
no separate parent debit during escrow, faithful trap classification and a
working snapshot/restore mechanism. The child may include other calls. A
returned result is provisional even when its bytes reached caller memory.
Local deferrals discard the attempt. No gas here denotes a ledger fee.
-/

namespace Kotodama.CallBudget

open Kotodama.NativeGas

/-- Once fixed descriptors pass, installed Core requires a nonempty budget.
The Oracle candidate requires the entire early refusal price. -/
def prepare (oracle : Bool) (available : Nat) : Option Nat :=
  if available < (if oracle then 16 else 1) then none else some available

/-- Depth, context and authorization can fail before the byte preflight. -/
def earlyFailure (oracle : Bool) (available : Nat) : Result :=
  match prepare oracle available with
  | none => prepareError available none
  | some gas => settle available available gas 16 false

theorem oracle_early (available : Nat) (valid : available ≤ ceiling) :
    earlyFailure true available =
      ⟨if available < 16 then available else available - 16, .trap⟩ := by
  by_cases short : available < 16
  · simp [earlyFailure, prepare, short, prepareError]
  · have exactCost := refund (Nat.le_refl available) valid (Nat.le_refl available)
      (Nat.le_of_not_lt short) false
    simp [earlyFailure, prepare, short, exactCost]

/-- Installed profiles have an actual counterexample to an unconditional
no-overrun claim. A quote overrun is a local refusal, not a deterministic trap. -/
theorem installed_shortfall (available : Nat) (nonzero : 1 ≤ available)
    (short : available < 16) :
    earlyFailure false available = ⟨0, .quoteExceeded⟩ := by
  simp [earlyFailure, prepare, settle, Nat.not_lt.mpr nonzero, short]

/-- Request bytes are the address and binding payloads. The authenticated
artifact is charged on every call, irrespective of cache warmth. -/
def preparation (request artifact : Nat) : Nat :=
  min ceiling (min ceiling (16 + request) + min ceiling (64 * artifact))

/-- A failed exact preflight uses the whole reserve. A funded earlier refusal
charges the completed boundary work only. -/
def refused (available cost : Nat) : Result :=
  settle available available available (min available cost) false

theorem refusal_charge (available cost : Nat) (valid : available ≤ ceiling) :
    refused available cost = ⟨available - cost, .trap⟩ := by
  unfold refused
  rw [refund (Nat.le_refl available) valid (Nat.le_refl available) (Nat.min_le_left _ _)]
  simp only [Bool.false_eq_true, if_false]
  congr 1
  omega

/-- Successful value-record quote. Visits include each examined aggregate,
and pointer bytes count complete TLV envelopes. Successful checked additions
are modeled in Nat, with u64 bounds obtained from the available budget. -/
structure Value where
  schemaBytes : Nat
  visits : Nat
  pointerBytes : Nat
  deriving Repr

def capture (value : Value) : Nat :=
  32 + value.schemaBytes + 32 * value.visits + value.pointerBytes

def arguments (schemaBytes : Nat) (fields : List Value) : Nat :=
  32 + (fields.map capture).sum + schemaBytes

def completed (words : Nat) (value : Value) : Nat := 32 + 8 * words + capture value

/-- For input installation heap bytes include argument and result tables.
For return transfer the caller already owns its result slots. A zero-input
installation has no nodes or pointers and heap size 8 times result words. -/
def materialize (nodes heapBytes pointerBytes : Nat) : Nat :=
  32 * nodes + 32 + heapBytes + pointerBytes

/-- `meter_quote_error` caps prior and nested work to the supplied allowance.
VMError::metered adds this cost to the previously funded outer boundary. -/
def failedQuote (allowance visited nested : Nat) : Nat :=
  min (min ceiling (visited + nested)) allowance

theorem quote_error (available paid visited nested : Nat)
    (funded : paid ≤ available) (valid : available ≤ ceiling) :
    min ceiling (paid + failedQuote (available - paid) visited nested) =
      min available (paid + visited + nested) := by
  unfold failedQuote
  omega

/-- Logical host action after the child. A returned Result error is a successful
VM call with a read-preserving rollback. A local deferral is not a trap. -/
inductive Action where
  | commit | reads | rollback | defer
  deriving DecidableEq, Repr

def returned : Action → Bool
  | .commit | .reads => true
  | .rollback | .defer => false

structure Bill where
  extra : Nat
  action : Action
  deriving DecidableEq, Repr

/-- The successful quote has already been charged when publication fails.
An unaffordable transfer itself is rejected before its charge is added.
A custody error after copying a return keeps both charges. -/
def publication (left quoted transfer : Nat)
    (canCopy custodyOK view returnedError : Bool) : Bill :=
  if left < quoted then ⟨left, .rollback⟩
  else if left - quoted < transfer ∨ canCopy = false then ⟨quoted, .rollback⟩
  else ⟨quoted + transfer, if !custodyOK then .rollback
    else if view || returnedError then .reads else .commit⟩

theorem publication_bound (left quoted transfer : Nat)
    (canCopy custodyOK view returnedError : Bool) :
    (publication left quoted transfer canCopy custodyOK view returnedError).extra ≤ left := by
  unfold publication
  split
  · exact Nat.le_refl _
  · split
    · simp only; omega
    · simp only; omega

theorem publish_iff (left quoted transfer : Nat)
    (canCopy custodyOK view returnedError : Bool) :
    returned (publication left quoted transfer canCopy custodyOK view returnedError).action = true ↔
      quoted + transfer ≤ left ∧ canCopy = true ∧ custodyOK = true := by
  unfold publication
  split
  · have out : ¬ quoted + transfer ≤ left := by omega
    simp [returned, out]
  · split
    · rename_i failure
      rcases failure with short | denied
      · have out : ¬ quoted + transfer ≤ left := by omega
        simp [returned, out]
      · simp [returned, denied]
    · rename_i success
      have paid : quoted + transfer ≤ left := by omega
      have copying : canCopy = true := by cases canCopy <;> simp_all
      cases custodyOK
      · simp [returned]
      · cases view || returnedError <;> simp [paid, copying, returned]

/-- The child has received exactly `available - boundary`. Its bill includes
installation, all executed instructions and completed nested calls. -/
def billed (available boundary left : Nat) (post : Bill) : Nat :=
  if post.action = .defer then available
  else min ceiling (boundary + post.extra + (available - boundary - left))

/-- `settle` is the VM reserve/refund projection. Its outcome records success
or failure only. Retain `post.action` to distinguish a deferral from a trap. -/
def invoke (available boundary left : Nat) (post : Bill) : Result :=
  settle available available available (billed available boundary left post)
    (returned post.action)

theorem exact_debit {available boundary left : Nat} {post : Bill}
    (valid : available ≤ ceiling) (funded : boundary ≤ available)
    (child : left ≤ available - boundary) (fits : post.extra ≤ left)
    (deterministic : post.action ≠ .defer) :
    billed available boundary left post = available - (left - post.extra) ∧
    invoke available boundary left post =
      ⟨left - post.extra, if returned post.action then .success else .trap⟩ := by
  have charge : billed available boundary left post = available - (left - post.extra) := by
    simp only [billed, if_neg deterministic]
    omega
  refine ⟨charge, ?_⟩
  unfold invoke
  rw [refund (Nat.le_refl available) valid (Nat.le_refl available) (by omega)]
  congr 1
  omega

theorem failed_publication {available boundary left quoted transfer : Nat}
    (valid : available ≤ ceiling) (funded : boundary ≤ available)
    (child : left ≤ available - boundary) (checked : quoted ≤ left)
    (short : left - quoted < transfer) :
    invoke available boundary left (publication left quoted transfer true true false false) =
      ⟨left - quoted, .trap⟩ := by
  have proof := exact_debit (post := ⟨quoted, .rollback⟩) valid funded child checked (by simp)
  simpa [publication, Nat.not_lt.mpr checked, short, returned] using proof.2

theorem local_refusal (available boundary left : Nat) (valid : available ≤ ceiling) :
    (invoke available boundary left ⟨0, .defer⟩).balance = 0 := by
  have full := unmetered_trap (Nat.le_refl available) valid (Nat.le_refl available)
  simp [invoke, billed, returned, full]

/-- A trap during installation or child execution is charged only for
completed boundary work and actual child debits. -/
theorem child_trap {available boundary left : Nat}
    (valid : available ≤ ceiling) (funded : boundary ≤ available)
    (child : left ≤ available - boundary) :
    invoke available boundary left ⟨0, .rollback⟩ = ⟨left, .trap⟩ := by
  exact (exact_debit (post := ⟨0, .rollback⟩) valid funded child (Nat.zero_le _) (by simp)).2

theorem return_quote_failure {available boundary left : Nat} (visited nested : Nat)
    (valid : available ≤ ceiling) (funded : boundary ≤ available)
    (child : left ≤ available - boundary) :
    invoke available boundary left ⟨failedQuote left visited nested, .rollback⟩ =
      ⟨left - (visited + nested), .trap⟩ := by
  have proof := exact_debit (post := ⟨failedQuote left visited nested, .rollback⟩)
    valid funded child (Nat.min_le_right _ _) (by simp)
  rw [proof.2]
  simp only [returned, Bool.false_eq_true, if_false, failedQuote]
  congr 1
  omega

/-- A projection of the journal onto ordered queued instructions, durable
writes and new read keys. The input lists contain only entries added by this
child, including descendants, with read keys already deduplicated. -/
structure Journal where
  queue : List Nat
  writes : List Nat
  reads : List Nat
  deriving DecidableEq, Repr

def merge (prior delta : Journal) : Journal :=
  ⟨prior.queue ++ delta.queue, prior.writes ++ delta.writes, prior.reads ++ delta.reads⟩

def finish (prior delta : Journal) (action : Action) : Journal :=
  let attempted := merge prior delta
  if action = .commit then attempted else
    ⟨attempted.queue.take prior.queue.length, attempted.writes.take prior.writes.length,
      if action = .reads then attempted.reads else attempted.reads.take prior.reads.length⟩

theorem rollback_effects (prior delta : Journal) (action : Action)
    (rollback : action ≠ .commit) :
    finish prior delta action =
      { prior with reads := if action = .reads then prior.reads ++ delta.reads else prior.reads } := by
  simp [finish, merge, rollback]

theorem view_or_error (prior delta : Journal) {left quoted transfer : Nat}
    (paid : quoted + transfer ≤ left) {view error : Bool}
    (discard : view || error) :
    let post := publication left quoted transfer true true view error
    post.extra = quoted + transfer ∧
    finish prior delta post.action = { prior with reads := prior.reads ++ delta.reads } := by
  have short : ¬left < quoted := by omega
  have copy : ¬left - quoted < transfer := by omega
  simp [publication, short, copy, discard, rollback_effects]

theorem outer_rollback (prior delta descendant : Journal) (child : Action) :
    finish prior (finish delta descendant child) .rollback = prior := by
  simp [rollback_effects]

/-- A fixed, successful call chain. The measured prefix includes installation
and any child SCALL instruction cost before its nested body. The suffix includes
remaining child instructions. Both must be exact additive debits without any
unmodeled intermediate peak. The return quote and transfer are separate. -/
structure Frame where
  request : Nat
  artifact : Nat
  argumentQuote : Nat
  installation : Nat
  childPrefix : Nat
  childSuffix : Nat
  returnQuote : Nat
  transfer : Nat

def enter (frame : Frame) : Nat :=
  preparation frame.request frame.artifact + frame.argumentQuote +
    frame.installation + frame.childPrefix

def leave (frame : Frame) : Nat :=
  frame.childSuffix + frame.returnQuote + frame.transfer

theorem funded_entry (frame : Frame) : 16 ≤ enter frame := by
  simp only [enter, preparation, ceiling]
  omega

/-- The arithmetic transition used in a nested trace agrees with actual
full-budget reservation, billed child spend and return publication. -/
theorem frame_receipt (frame : Frame) {start childLeft : Nat}
    (valid : start ≤ ceiling) (paid : enter frame ≤ start)
    (child : childLeft ≤ start - enter frame) (funded : leave frame ≤ childLeft) :
    let left := childLeft - frame.childSuffix
    let post := publication left frame.returnQuote frame.transfer true true false false
    prepare true start = some start ∧
    invoke start (preparation frame.request frame.artifact + frame.argumentQuote) left post =
      ⟨childLeft - leave frame, .success⟩ := by
  have early := funded_entry frame
  simp only [enter, leave] at paid child funded early
  have checked : ¬ childLeft - frame.childSuffix < frame.returnQuote := by omega
  have copied : ¬ childLeft - frame.childSuffix - frame.returnQuote < frame.transfer := by omega
  have floor : ¬start < 16 := by omega
  simp only [prepare, if_true, if_neg floor, true_and, publication, if_neg checked, copied,
    Bool.true_eq_false, or_self, if_false, Bool.not_true, Bool.false_eq_true, Bool.false_or]
  rw [(exact_debit (post := ⟨frame.returnQuote + frame.transfer, .commit⟩)
    valid (by omega) (by omega) (by dsimp; omega) (by simp)).2]
  simp only [returned, if_true, leave]
  congr 1
  omega

/-- A nested successful trace funds entry work, the child and then the postlude.
At the leaf every native SCALL is individually reserved and refunded. -/
inductive Executes (native : List Call) : List Frame → Nat → Nat → Prop where
  | leaf {start last} (runs : Returns start native start last) : Executes native [] start last
  | call {frame rest start childLeft}
      (paid : enter frame ≤ start)
      (child : Executes native rest (start - enter frame) childLeft)
      (funded : leave frame ≤ childLeft) :
      Executes native (frame :: rest) start (childLeft - leave frame)

/-- A child's peak can be higher than its net charge plus the whole postlude. -/
def chainNet (native : List Call) : List Frame → Nat
  | [] => net native
  | f :: fs => enter f + chainNet native fs + leave f

def chainPeak (native : List Call) : List Frame → Nat
  | [] => peak native
  | f :: fs => enter f + max (chainPeak native fs) (chainNet native fs + leave f)

theorem sufficient (native : List Call) (frames : List Frame) (start : Nat)
    (valid : start ≤ ceiling) (funded : chainPeak native frames ≤ start) :
    Executes native frames start (start - chainNet native frames) := by
  induction frames generalizing start with
  | nil => exact .leaf (trace_exact native valid (Nat.le_refl start) funded).2
  | cons f fs ih =>
    simp only [chainPeak] at funded
    have paid : enter f ≤ start := by omega
    have child := ih (start - enter f) (by omega) (by omega)
    have finish : leave f ≤ start - enter f - chainNet native fs := by omega
    rw [chainNet, ← Nat.sub_sub, ← Nat.sub_sub]
    exact .call paid child finish

theorem necessary {native : List Call} {frames : List Frame} {start last : Nat}
    (runs : Executes native frames start last) (valid : start ≤ ceiling) :
    chainPeak native frames ≤ start ∧ last + chainNet native frames = start := by
  induction runs with
  | leaf runs => exact peak_necessary runs valid (Nat.le_refl _)
  | call paid _ funded ih =>
    have child := ih (by omega)
    simp only [chainPeak, chainNet]
    omega

/- Concrete arithmetic checks. The same call can afford its child and quote
but fail to copy a return, or copy the return and roll back due to custody. -/
example : earlyFailure false 15 = ⟨0, .quoteExceeded⟩ ∧
    earlyFailure true 15 = ⟨15, .trap⟩ ∧ earlyFailure true 16 = ⟨0, .trap⟩ := by decide
example : preparation 104 20 = 1400 ∧ preparation 104 ceiling = ceiling := by decide
example : arguments 10 [⟨6, 1, 0⟩] = 112 ∧ completed 1 ⟨6, 1, 0⟩ = 110 ∧
    materialize 1 8 39 = 111 ∧ materialize 0 8 0 = 40 := by decide
example : publication 173 110 64 true true false false = ⟨110, .rollback⟩ ∧
    publication 174 110 64 true false false false = ⟨174, .rollback⟩ ∧
    publication 174 110 64 true true false true = ⟨174, .reads⟩ ∧
    publication 174 110 64 true true false false = ⟨174, .commit⟩ := by decide
example : failedQuote 22 10 20 = 22 ∧ failedQuote 64 10 20 = 30 := by decide

end Kotodama.CallBudget
