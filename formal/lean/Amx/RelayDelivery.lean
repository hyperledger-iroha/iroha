import Std

/-! Ordinary funded AMX delivery for one authenticated original plan and one destination.
The trace begins when the first signed identity is selected for dispatch or inspection.
A transition projects a successful durable operation. Signing, source/debit authorization,
journal storage and native compare-and-publish must succeed for a replacement. Refusal,
ambiguous transport and restarts that recover the same durable state may stutter. An
independently observed handoff effect or business expiry decision has a different
completion rule. Expiring a carrier authorizes neither settlement nor completion.
Validated backpressure preserves the selected identity. A signed attempt with
zero admissions can take the same expiry step without a dispatch. Dispatch
accounting and classification of HTTP replies are below this projection. The extra lookup of a reopened ambiguous Settle uses the
same search and prefix steps. An identical send does not change the identity
ordinal, and the extra lookup cannot take the replacement step.

Before each send, including retransmission, dispatch checks that the journal
sequence has room for five writes covering intent, response or interruption,
a possible pipeline observation, one concurrent cancellation and finality.
A native payment needs a sixth slot for its receipt. Each successful commit,
including cancellation, advances the sequence by one and preserves room for
the remaining recovery writes in the proposed state. The arithmetic below
assumes the Rust projection of those obligations. Storage, compare-and-swap
and later retries may still fail. A refused write preserves the last durable
state and cannot count as successful persistence for fair delivery.

For a private destination the original plan fixes one of two distinct accounts.
Prepare uses the primary account. Settle and Global handoff use the dedicated
recovery account. The durable binding precedes scanning. Isolation protects
recovery from depletion by Prepare, but sufficient recovery funds and a valid
destination fee authorization remain hypotheses.

The archive is the immutable authenticated destination history. A row models the checked
transaction preimage and its execution proof. For sealed inputs the signed hash denotes
the inner transaction, even when the outer entry hash differs. `prior` is proof history of selected
identities. The workflow journal may consume additional ordinals before selection. -/

-- Rust: crates/irohad/src/amx_relay/ledger.rs::fn check_signed(
-- Rust: crates/iroha_payment/src/client/workflow_ledger.rs::fn verified_account_transaction(
-- Rust: crates/iroha_payment/src/client/workflow_ledger.rs::fn verify_authorization(
-- Rust: crates/iroha_payment/src/client/workflow_ledger.rs::fn try_dispatch_identity(
-- Rust: crates/iroha_payment/src/workflow/contract.rs::pub const TRANSACTION_TRANSITIONS_V1:
-- Rust: crates/iroha_payment/src/workflow/contract.rs::pub const fn holds(self, facts: TransactionGuardFactsV1)
-- Rust: crates/iroha_payment/src/workflow/journal.rs::pub fn apply_transaction(
-- Rust: crates/iroha_core/src/tx.rs::fn validate_entrypoint_with_signature_check(
-- Rust: crates/irohad/src/amx_relay.rs::const MAX_CARRIER_IDENTITIES:
-- Rust: crates/irohad/src/amx_relay.rs::fn validate_route_set(
-- Rust: crates/irohad/src/amx_relay.rs::fn recovery_instruction(
-- Rust: crates/iroha_config/src/parameters/actual/amx_relay.rs::pub fn validate_fee_authorization(
-- Rust: crates/iroha_config/src/parameters/actual/amx_relay.rs::pub fn validate_recovery_isolation(
-- Rust: crates/irohad/src/amx_relay/funding.rs::pub(super) fn check_private_policy(
-- Rust: crates/irohad/src/amx_relay/funding.rs::pub(super) fn bind_accounts(
-- Rust: crates/irohad/src/amx_relay.rs::fn build_transaction<'a>(
-- Rust: crates/irohad/src/amx_relay.rs::async fn deliver(
-- Rust: crates/irohad/src/amx_relay.rs::fn uncertain_settlement(
-- Rust: crates/irohad/src/amx_relay.rs::async fn run_delivery(
-- Rust: crates/irohad/src/amx_relay/ledger.rs::pub(super) fn new(
-- Rust: crates/irohad/src/amx_relay/ledger.rs::fn select_carrier_identity_native(
-- Rust: crates/irohad/src/amx_relay/ledger.rs::fn authorize_new_identity_native(
-- Rust: crates/irohad/src/amx_relay/ledger.rs::async fn advance_native(
-- Rust: crates/irohad/src/amx_relay/ledger.rs::async fn carrier_block(
-- Rust: crates/irohad/src/amx_relay/ledger.rs::fn carrier_index(
-- Rust: crates/irohad/src/amx_relay/ledger.rs::fn carrier_evidence(
-- Rust: crates/irohad/src/amx_relay/ledger.rs::fn certified_expiry(
-- Rust: crates/irohad/src/amx_relay/ledger.rs::fn verified_expiry(
-- Rust: crates/irohad/src/amx_relay/ledger.rs::fn identify(
-- Rust: crates/irohad/src/amx_relay/ledger.rs::fn certified_undispatched_expiry<'a>(
-- Rust: crates/irohad/src/amx_relay/ledger.rs::fn deadline(
-- Rust: crates/iroha_core/src/block.rs::fn validate_static_state_dependent<'policy, 'block>(
-- Rust: crates/iroha_core/src/block.rs::fn validate_static_with_snapshot<
-- Rust: crates/iroha_core/src/tx.rs::fn pre_signature_checks_with_len<'c>(
-- Rust: crates/irohad/src/amx_relay/ledger.rs::fn verified_outcome(
-- Rust: crates/irohad/src/amx_relay/ledger.rs::async fn outcome(
-- Rust: crates/irohad/src/amx_relay/ledger.rs::fn check_payload(
-- Rust: crates/irohad/src/amx_relay/ledger.rs::fn check_authorized_payload(
-- Rust: crates/irohad/src/amx_relay/ledger.rs::async fn authorize_debit(
-- Rust: crates/irohad/src/amx_relay/ledger.rs::fn sign<'a>(
-- Rust: crates/irohad/src/amx_relay/ledger.rs::fn dispatch<'a>(
-- Rust: crates/irohad/src/amx_relay/ledger.rs::fn prepare_dispatch<'a>(
-- Rust: crates/irohad/src/amx_relay/ledger.rs::fn conservative_dispatch(
-- Rust: crates/irohad/src/amx_relay/pending_custody.rs::fn rebind_after_durable_rejected_attempt(
-- Rust: crates/irohad/src/amx_relay/pending_custody.rs::fn rebind_after_durable_expiry(
-- Rust: crates/irohad/src/amx_relay/pending_custody.rs::fn remember_lifetime(
-- Rust: crates/irohad/src/amx_relay/pending_custody.rs::fn carrier_deadline(
-- Rust: crates/irohad/src/amx_relay/pending_custody.rs::fn publish_body(
-- Rust: crates/iroha_payment/src/workflow/journal.rs::impl TransactionOperationV1 {
-- Rust: crates/iroha_payment/src/workflow/engine.rs::fn recovery_writes(
-- Rust: crates/iroha_payment/src/workflow/engine.rs::fn next_sequence(
-- Rust: crates/iroha_payment/src/workflow/engine.rs::fn commit(
-- Rust: crates/iroha_payment/src/workflow/engine.rs::fn cancel_stored(
-- Rust: crates/iroha_payment/src/workflow/engine.rs::async fn advance_transaction(
-- Rust: crates/iroha_payment/src/workflow/engine.rs::async fn dispatch_persisted(
-- Rust: crates/iroha_data_model/src/sumeragi_finality.rs::pub fn into_genesis_verifier(
-- Rust: crates/iroha_data_model/src/sumeragi_finality.rs::pub fn authenticated_height(
-- Rust: crates/iroha_data_model/src/sumeragi_finality/preparation.rs::pub(super) fn selection_for(

namespace Amx.RelayDelivery

/-- Both checked additions in the journal guard must fit in a u64. -/
def nextSequence (current writes : Nat) : Option Nat :=
  if current + 1 < 2^64 ∧ current + writes < 2^64 then some (current + 1) else none

theorem commit_preserves_recovery (current owed next : Nat) :
    nextSequence current (1 + owed) = some next ↔
      next = current + 1 ∧ next + owed < 2^64 := by
  unfold nextSequence
  split <;> simp <;> omega

theorem dispatch_room (current : Nat) (payment : Bool) :
    (nextSequence current (5 + payment.toNat)).isSome = true ↔
      current + 5 + payment.toNat < 2^64 := by
  unfold nextSequence
  split <;> simp <;> omega

example : nextSequence (2^64 - 6) 5 = some (2^64 - 5) := by decide
example : nextSequence (2^64 - 6) 6 = none := by decide

structure Identity where
  signedHash : Nat
  entryHash : Nat
  deriving DecidableEq, Repr

structure Plan where
  network : Nat
  authority : Nat
  instruction : Nat
  prepare : Bool
  originalPlan : Nat
  deriving DecidableEq

structure Row where
  external : Bool
  id : Identity
  network : Option Nat
  authority : Nat
  instructions : Option (List Nat)
  plainMetadata : Bool
  noAttachments : Bool
  executionVerified : Bool
  applied : Bool
  deriving DecidableEq

abbrev Archive := Nat → List Row

/-- The guard consumes the native block timestamp, never the local clock or a locator.
Equality remains admissible for a transaction with this signed deadline. -/
def certifiedExpiry (inspected certifiedTimeMs expiresAtMs : Nat) (included : Bool) : Bool :=
  decide (2 ≤ inspected ∧ included = false ∧ expiresAtMs < certifiedTimeMs)

/-- Expiry requires absence of the signature even under a different entrypoint.
An unreadable execution result or a different entry hash cannot establish absence. -/
def Occurs (a : Archive) (signedHash height : Nat) : Prop :=
  ∃ row ∈ a height, row.id.signedHash = signedHash

structure ExpiryRead where
  signedHash : Nat
  inspected : Nat
  certifiedTimeMs : Nat
  expiresAtMs : Nat
  included : Bool
  deriving DecidableEq, Repr

def ExpiryRead.permits (x : ExpiryRead) (id : Identity) (tip : Nat) : Bool :=
  x.signedHash == id.signedHash && id.signedHash == id.entryHash && x.inspected == tip &&
    certifiedExpiry x.inspected x.certifiedTimeMs x.expiresAtMs x.included

/-- Native refinement assumptions. The original checked signed bytes fix the deadline.
The authenticated, uninterrupted walk covers all inputs through the imported tip.
The same history extends under monotone certified block time, with TTL enforced at
the block's time for every inclusion of this exact signed transaction. -/
structure AuthenticatedExpiry (a : Archive) where
  read : ExpiryRead
  blockTime : Nat → Nat
  signedDeadline : Nat → Option Nat
  pin : signedDeadline read.signedHash = some read.expiresAtMs
  nativeTime : blockTime read.inspected = read.certifiedTimeMs
  scanned : ∀ h, h ≤ read.inspected → Occurs a read.signedHash h → read.included = true
  monotone : ∀ h k, 2 ≤ h → h ≤ k → blockTime h ≤ blockTime k
  admission : ∀ h deadline, signedDeadline read.signedHash = some deadline →
    Occurs a read.signedHash h → blockTime h ≤ deadline

/-- Every prefix occurrence contradicts the scan. Any later one would require
admission after the signed deadline. An outstanding higher locator is immaterial. -/
theorem expiry_excludes_occurrence {a} (proof : AuthenticatedExpiry a) {id tip}
    (ok : proof.read.permits id tip = true) : ∀ h, ¬ Occurs a id.signedHash h := by
  simp only [ExpiryRead.permits, certifiedExpiry, Bool.and_eq_true, beq_iff_eq,
    decide_eq_true_eq] at ok
  rcases ok with ⟨⟨⟨same, _⟩, _⟩, lo, clear, expired⟩
  intro h found
  rw [← same] at found
  by_cases old : h ≤ proof.read.inspected
  · have marked := proof.scanned h old found
    rw [clear] at marked
    contradiction
  · have order := proof.monotone _ h lo (by omega)
    have bound := proof.admission h _ proof.pin found
    rw [proof.nativeTime] at order
    omega

/-- The destination height supplies a verified block. Both identity hashes select an
external input, then route, original instruction and execution evidence must agree.
Fees are checked before signing and dispatch, outside this historical lookup. -/
def evidence (p : Plan) (a : Archive) (h : Nat) (id : Identity) : Option Bool := do
  let r ← (a h).find? fun r => r.external && r.id == id
  if r.network == some p.network && r.authority == p.authority &&
      r.instructions == some [p.instruction] && r.plainMetadata && r.noAttachments &&
      r.executionVerified then some r.applied else none

theorem evidence_origin {p a h id applied} (ok : evidence p a h id = some applied) :
    ∃ r ∈ a h, r.external = true ∧ r.id = id ∧ r.network = some p.network ∧
      r.authority = p.authority ∧ r.instructions = some [p.instruction] ∧
      r.plainMetadata = true ∧ r.noAttachments = true ∧ r.executionVerified = true ∧
      r.applied = applied := by
  unfold evidence at ok
  cases he : (a h).find? (fun r => r.external && r.id == id) with
  | none => simp [he] at ok
  | some r =>
    simp only [he, Option.bind_eq_bind, Option.bind_some] at ok
    split at ok
    next hg =>
      have matched := List.find?_some he
      simp only [Bool.and_eq_true, beq_iff_eq] at matched hg
      exact ⟨r, List.mem_of_find?_eq_some he, by grind⟩
    next => contradiction

structure Cursor where
  target : Nat
  tip : Nat
  deriving DecidableEq, Repr

/-- The local checkpoint is inspected first. The status index and the applied tip
are independent observations. Neither certifies a transaction outcome. -/
inductive Locator where
  | located (height : Nat)
  | absent
  | unavailable
  deriving DecidableEq, Repr

inductive Search where
  | walk (height : Nat) (retryOnMiss : Bool)
  | identicalRetry
  | wait
  deriving DecidableEq, Repr

def search (c : Cursor) (locator : Locator) (applied : Option Nat) : Search :=
  let resume := if c.tip < c.target then Search.walk c.target false else .wait
  let discover := if c.tip < c.target then resume else
    match applied with
    | some h => if c.tip < h ∧ 2 ≤ h then Search.walk h false else .wait
    | none => .wait
  match locator with
  | .located h => if c.tip < h ∧ 2 ≤ h then .walk h false else discover
  | .absent => match applied with
    | some h => if c.tip < h ∧ 2 ≤ h then .walk h true else .identicalRetry
    | none => resume
  | .unavailable => discover

/-- Every new read advances the same identity. A missing status cannot spend a
retry before the uninspected suffix has been checked, even on the last read. -/
theorem search_advances {c locator applied h retry}
    (walk : search c locator applied = .walk h retry) :
    c.tip < h ∧ (retry = true → locator = .absent ∧ applied = some h ∧ 2 ≤ h) := by
  cases locator <;> cases applied <;> simp only [search] at walk <;> grind

theorem pruned_locator_requires_walk {c : Cursor} {h : Nat} (live : c.tip < h) (nonGenesis : 2 ≤ h) :
    search c .absent (some h) = .walk h true := by
  simp [search, live, nonGenesis]

/-- A failed or nonfinal lookup cannot strand the carrier after a completed walk.
Discovery through the independent tip gives no permission to retransmit. -/
theorem unavailable_locator_discovers_tip {c : Cursor} {h : Nat} (done : c.target ≤ c.tip)
    (live : c.tip < h) (nonGenesis : 2 ≤ h) :
    search c .unavailable (some h) = .walk h false := by
  simp [search, Nat.not_lt.mpr done, live, nonGenesis]

/-- The general service model also allows a new walk from genesis for a lower hint.
The ordinary carrier search above only uses the strictly advancing branch. -/
def extend (c : Cursor) (h : Nat) : Cursor :=
  ⟨h, if c.tip = h then h else if c.tip < h then c.tip+1 else 1⟩

/-- Local proof progress. The trust atom includes the selected genesis, chain, root,
committee and instance. Decisions project to their heights, newest first. An older
frozen election can supply selection evidence but cannot extend the query window. -/
structure Verifier where
  trust : Nat
  decisions : List Nat
  priorSelection : Option Nat
  deriving DecidableEq

def Verifier.tip (v : Verifier) : Nat := v.decisions.head?.getD 0

/-- Existence of the decision immediately before the preparing epoch. -/
def Verifier.hasSelection (v : Verifier) : Nat → Bool
  | 0 => false
  | h+1 => v.decisions.contains h || v.priorSelection == some h

/-- `RelayLedger::new` keeps this verifier for a fresh walk under the original trust. -/
def Verifier.intoGenesis (v : Verifier) : Verifier :=
  {v with decisions := [], priorSelection := none}

/-- `carrier_block` reuses an exact tip and extends a lower prefix. A higher saved
prefix requires a fresh proof walk from the independently selected genesis. -/
def resumeVerifier (original saved : Verifier) (h : Nat) : Verifier :=
  if h < saved.tip then original.intoGenesis else saved

/-- The cursor records a successful service, including authentication of the first
decision after a restart. An exact tip needs only a change of target. -/
theorem extend_matches_verifier (original saved : Verifier) (target h : Nat) :
    let v := resumeVerifier original saved h
    extend ⟨target, saved.tip⟩ h = ⟨h, if saved.tip = h then h else v.tip + 1⟩ := by
  rcases Nat.lt_trichotomy saved.tip h with lt | eq | gt
  · simp [extend, resumeVerifier, lt, Nat.not_lt_of_ge (Nat.le_of_lt lt), Nat.ne_of_lt lt]
  · simp [extend, eq]
  · have first : original.intoGenesis.tip = 0 := rfl
    simp [extend, resumeVerifier, gt, Nat.not_lt_of_ge (Nat.le_of_lt gt), Nat.ne_of_gt gt, first]

theorem rewind_clears_election {original saved : Verifier} {h : Nat}
    (bound : original.trust = saved.trust) (lower : h < saved.tip) :
    let v := resumeVerifier original saved h
    v.trust = saved.trust ∧ v.tip = 0 ∧ ∀ first, v.hasSelection first = false := by
  simp only [resumeVerifier, if_pos lower]
  refine ⟨bound, rfl, ?_⟩
  intro first
  cases first <;> simp [Verifier.hasSelection, Verifier.intoGenesis]

structure State where
  prior : List Identity
  id : Identity
  ordinal : Nat
  cursor : Cursor
  delivered : Bool
  deriving DecidableEq, Repr

def selected (id : Identity) (n : Nat) (prior : List Identity := []) : State :=
  ⟨prior, id, n, ⟨0, 0⟩, false⟩

def AtReceipt (p : Plan) (a : Archive) (s : State) (result : Bool) : Prop :=
  2 ≤ s.cursor.target ∧ s.cursor.tip = s.cursor.target ∧
    evidence p a s.cursor.target s.id = some result

/-- The workflow may be interrupted after the final checkpoint is published.
Reopen that checkpoint under the original genesis and check the selected carrier
before consulting a locator or dispatching. A wrong target with no such input can
be corrected. A matching input without valid execution evidence fails closed. -/
inductive Recovery where
  | consult
  | refuse
  | terminal (applied : Bool)
  deriving DecidableEq, Repr

/-- A nested signature is a hit for the walk, but cannot prove external execution. -/
def signedInput (id : Identity) (r : Row) : Bool :=
  r.id.signedHash == id.signedHash && r.id.signedHash == id.entryHash

/-- Execution recovery alone. On a miss the expiry check precedes any new search. -/
def recover (p : Plan) (a : Archive) (s : State) : Recovery :=
  if s.id.signedHash ≠ s.id.entryHash then .refuse
  else if 2 ≤ s.cursor.target ∧ s.cursor.tip = s.cursor.target then
    match evidence p a s.cursor.target s.id with
    | some result => .terminal result
    | none =>
      if (a s.cursor.target).any (signedInput s.id) then .refuse else .consult
  else .consult

/-- A complete receipt determines the outcome even when status has disappeared.
Both V1 identity words must agree. Partial progress grants no terminal outcome. -/
theorem recover_terminal_iff {p a s result} :
    recover p a s = .terminal result ↔
      s.id.signedHash = s.id.entryHash ∧ AtReceipt p a s result := by
  unfold recover AtReceipt
  split
  · simp_all
  · split
    · cases he : evidence p a s.cursor.target s.id with
      | some value => simp_all
      | none => simp_all; split <;> simp
    · simp_all

/-- Publication for one authenticated step of the carrier walk. Stop at the
first matching signed input even if the untrusted locator points higher. -/
def checkpoint (a : Archive) (id : Identity) (hint height : Nat) : Cursor :=
  if 2 ≤ height ∧ height < hint ∧ (a height).any (signedInput id)
  then ⟨height, height⟩ else ⟨hint, height⟩

theorem earlier_execution_survives {p a} {s : State} {hint height result}
    (same : s.id.signedHash = s.id.entryHash) (lo : 2 ≤ height) (early : height < hint)
    (execution : evidence p a height s.id = some result) :
    recover p a {s with cursor := checkpoint a s.id hint height} = .terminal result := by
  obtain ⟨r,mem,_,eq,_⟩ := evidence_origin execution
  have hit : (a height).any (signedInput s.id) = true :=
    List.any_eq_true.mpr ⟨r,mem,by simp [signedInput,eq,same]⟩
  rw [recover_terminal_iff]
  simp [AtReceipt,checkpoint,lo,early,hit,same,execution]

/-- These two numbers stand for the complete independently selected debit approval
and relay identity. The height is the authenticated destination cut, taken from
the verified block rather than the server's height hint. -/
structure ApprovalAt where
  approval : Nat
  relay : Nat
  height : Nat
  deriving DecidableEq, Repr

/-- Inputs to the fresh-source driver, current payload binding and debit check.
A present approval proof denotes a successful proof check against the verified block.
All digests and typed identities are represented as atoms. -/
structure FreshSource where
  requestedPlan : Nat
  instructionAvailable : Bool
  reservationPresent : Bool
  network : Option Nat
  payer : Nat
  instructions : Option (List Nat)
  plainMetadata : Bool
  noAttachments : Bool
  routeFee : Nat
  payloadFee : Nat
  selectedApproval : Option Nat
  receipt : Option ApprovalAt
  verifiedHeight : Nat
  deriving Repr

def debitOK (p : Plan) (f : FreshSource) : Bool :=
  !p.prepare || match f.selectedApproval, f.receipt with
    | some approval, some r =>
      r.approval == approval && r.relay == p.authority && r.height == f.verifiedHeight
    | _, _ => false

def freshPayload (p : Plan) (f : FreshSource) : Bool :=
  p.originalPlan == f.requestedPlan && f.instructionAvailable && f.reservationPresent &&
    f.network == some p.network && f.payer == p.authority && f.instructions == some [p.instruction] &&
    f.plainMetadata && f.noAttachments && f.routeFee == f.payloadFee && debitOK p f

/-- The old carrier has a certified negative execution or a certified absence
through expiry. The latter is independent of any remaining locator target. -/
def Retired (p : Plan) (a : Archive) (s : State) : Prop :=
  AtReceipt p a s false ∨
    ∃ proof : AuthenticatedExpiry a, proof.read.permits s.id s.cursor.tip = true

def RuledOut (p : Plan) (a : Archive) (id : Identity) : Prop :=
  (∃ h, evidence p a h id = some false) ∨ ∀ h, ¬ Occurs a id.signedHash h

theorem Retired.ruledOut {p a s} (retired : Retired p a s) : RuledOut p a s.id := by
  rcases retired with receipt | ⟨proof, ok⟩
  · exact .inl ⟨_, receipt.2.2⟩
  · exact .inr (expiry_excludes_occurrence proof ok)

/-- Eligibility of a new signature when an older selected identity occupies the slot.
An idle reservation is handled by the first signing branch and is outside this gate. -/
def mayReplace (p : Plan) (a : Archive) (s : State) (n : Nat) (f : FreshSource)
    (expiry : Option (AuthenticatedExpiry a)) : Bool :=
  freshPayload p f && decide (0 < n ∧ n ≤ 3) &&
    match expiry with
    | none => decide (2 ≤ s.cursor.target) && s.cursor.tip == s.cursor.target &&
        evidence p a s.cursor.target s.id == some false
    | some proof => proof.read.permits s.id s.cursor.tip

private theorem replacement_guards {p a s n f expiry}
    (yes : mayReplace p a s n f expiry = true) :
    freshPayload p f = true ∧ n ≤ 3 ∧ Retired p a s := by
  cases expiry with
  | none =>
    simp only [mayReplace, Bool.and_eq_true, decide_eq_true_eq, beq_iff_eq] at yes
    exact ⟨yes.1.1, yes.1.2.2, .inl ⟨yes.2.1.1, yes.2.1.2, yes.2.2⟩⟩
  | some proof =>
    simp only [mayReplace, Bool.and_eq_true, decide_eq_true_eq] at yes
    exact ⟨yes.1.1, yes.1.2.2, .inr ⟨proof, yes.2⟩⟩

/-- The ordinal and unique signed hash come from the authentic workflow journal.
Only a complete native rejection or certified expiry permits changing this identity.
Each step presupposes the original lease and successful atomic persistence as applicable. -/
inductive Step (p : Plan) (a : Archive) : State → State → Prop where
  | wait (s) : Step p a s s
  | prefixRead {s h} (live : s.delivered = false) (located : 2 ≤ h) (fits : h < 2^64) :
      Step p a s {s with cursor := extend s.cursor h}
  | replace {s id n expiry} (live : s.delivered = false) (source : FreshSource)
      (authorized : mayReplace p a s n source expiry = true) (ordinal : s.ordinal < n)
      (fresh : id.signedHash ∉ (s.id :: s.prior).map Identity.signedHash) :
      Step p a s (selected id n (s.id :: s.prior))
  | finish {s} (live : s.delivered = false) (receipt : AtReceipt p a s true) :
      Step p a s {s with delivered := true}

/-- A handoff with a pending transaction has one more read-only observation
when the first read leaves time in the visit. This projects the final decision
after any prefix reads, with the original lease and budget still held. A failed
read, missing journal entry or unfinished attempt supplies no completed identity.
Successful persistence and fresh native execution evidence remain prerequisites. -/
def acknowledgePending (p : Plan) (a : Archive) (s : State) (elapsed cadence : Nat)
    (completed : Option Identity) : State :=
  if elapsed < cadence ∧ completed = some s.id ∧ 2 ≤ s.cursor.target ∧
      s.cursor.tip = s.cursor.target ∧ evidence p a s.cursor.target s.id = some true then
    { s with delivered := true }
  else s

/-- An extra observation cannot select a replacement, even on rejection or expiry. -/
theorem pending_observation_step (p : Plan) (a : Archive) (s : State)
    (elapsed cadence : Nat) (completed : Option Identity) (live : s.delivered = false) :
    Step p a s (acknowledgePending p a s elapsed cadence completed) ∧
    (acknowledgePending p a s elapsed cadence completed).id = s.id ∧
    (acknowledgePending p a s elapsed cadence completed).ordinal = s.ordinal := by
  unfold acknowledgePending
  split
  next ok => exact ⟨.finish live ok.2.2, rfl, rfl⟩
  next => exact ⟨.wait s, rfl, rfl⟩

/-- A matching completed journal is insufficient without authenticated execution. -/
theorem pending_ack_iff (p : Plan) (a : Archive) (s : State)
    (elapsed cadence : Nat) (completed : Option Identity) (live : s.delivered = false) :
    (acknowledgePending p a s elapsed cadence completed).delivered = true ↔
      elapsed < cadence ∧ completed = some s.id ∧ AtReceipt p a s true := by
  unfold acknowledgePending AtReceipt
  split
  next ok => exact ⟨fun _ => ok, fun _ => rfl⟩
  next bad => simp [bad, live]

inductive Reach (p : Plan) (a : Archive) (s : State) : State → Prop where
  | refl : Reach p a s s
  | step {u v} : Reach p a s u → Step p a u v → Reach p a s v

structure Invariant (p : Plan) (a : Archive) (s : State) : Prop where
  hashes : ((s.id :: s.prior).map Identity.signedHash).Nodup
  count : s.prior.length + 1 ≤ s.ordinal
  cap : s.ordinal ≤ 3
  ruledOut : ∀ i ∈ s.prior, RuledOut p a i
  closed : s.delivered = true → AtReceipt p a s true

private theorem preserve {p a s t} (inv : Invariant p a s) (step : Step p a s t) :
    Invariant p a t := by
  cases step with
  | wait => exact inv
  | prefixRead live _ _ =>
    exact ⟨inv.hashes, inv.count, inv.cap, inv.ruledOut, by simp [live]⟩
  | replace live source authorized ordinal fresh =>
    obtain ⟨_, room, old⟩ := replacement_guards authorized
    refine ⟨List.nodup_cons.mpr ⟨fresh, inv.hashes⟩, ?_, room, ?_, by simp [selected]⟩
    · simp only [selected, List.length_cons]
      have := inv.count
      omega
    · intro i mem
      rcases List.mem_cons.mp mem with rfl | older
      · exact old.ruledOut
      · exact inv.ruledOut _ older
  | finish _ receipt => exact ⟨inv.hashes, inv.count, inv.cap, inv.ruledOut, fun _ => receipt⟩

/-- For every trace prefix (including competing locators), each superseded identity
has a certified rejection or cannot occur. No more than three selected hashes can accumulate
and ordinary completion always names the currently selected applied execution. -/
theorem custody_invariant {p a id n s} (pos : 1 ≤ n) (room : n ≤ 3)
    (run : Reach p a (selected id n) s) : Invariant p a s := by
  induction run with
  | refl => exact ⟨by simp [selected], pos, room, by simp [selected], by simp [selected]⟩
  | step _ st ih => exact preserve ih st

/-- Ledger finality/replay consistency for an external identity in this history. -/
def ConsistentResults (p : Plan) (a : Archive) : Prop :=
  ∀ h k i, evidence p a h i = some false → evidence p a k i ≠ some true

theorem ruled_out_never_applies {p a id h} (blocked : RuledOut p a id)
    (consistent : ConsistentResults p a) : evidence p a h id ≠ some true := by
  rcases blocked with ⟨height, rejected⟩ | absent
  · exact consistent height h id rejected
  · intro applied
    obtain ⟨row, mem, _, same, _⟩ := evidence_origin applied
    exact absent h ⟨row, mem, by rw [same]⟩

/-- Across an entire retained sequence of funded replacements at most one selected
identity can have applied, even if network hints or journal labels report differently. -/
theorem unique_application {p a s i j h k} (inv : Invariant p a s) (consistent : ConsistentResults p a)
    (mi : i ∈ s.id :: s.prior) (mj : j ∈ s.id :: s.prior)
    (ai : evidence p a h i = some true) (aj : evidence p a k j = some true) : i = j := by
  have current {v t} (member : v ∈ s.id :: s.prior) (applied : evidence p a t v = some true) : v = s.id := by
    rcases List.mem_cons.mp member with head | tail
    · exact head
    · exact False.elim (ruled_out_never_applies (inv.ruledOut _ tail) consistent applied)
  exact (current mi ai).trans (current mj aj).symm

/-- One serviced operation with a stable, correct locator: publish the next authenticated
prefix, retag a saved exact tip, or freshly authenticate execution and retire the slot. -/
def service (p : Plan) (a : Archive) (h : Nat) (s : State) : State :=
  if s.delivered then s
  else if s.cursor = ⟨h,h⟩ then
    if evidence p a h s.id = some true then {s with delivered := true} else s
  else {s with cursor := extend s.cursor h}

private theorem service_step {p a s h} (lo : 2 ≤ h) (hi : h < 2^64) :
    Step p a s (service p a h s) := by
  unfold service
  split
  · exact .wait _
  · rename_i live
    have live' : s.delivered = false := by simpa using live
    split
    next eq =>
      split
      next ok => exact .finish live' ⟨by simpa [eq] using lo, by simp [eq], by simpa [eq] using ok⟩
      next => exact .wait _
    next => exact .prefixRead live' lo hi

def run (p : Plan) (a : Archive) (h : Nat) (served : Nat → Bool) (start : State) : Nat → State
  | 0 => start
  | k+1 => if served k then service p a h (run p a h served start k) else run p a h served start k

theorem service_reachable (p : Plan) (a : Archive) {h : Nat} (lo : 2 ≤ h) (hi : h < 2^64)
    (served : Nat → Bool) (start : State) (k : Nat) : Reach p a start (run p a h served start k) := by
  induction k with
  | zero => exact .refl
  | succ k ih =>
    rw [run]
    split
    · exact .step ih (service_step lo hi)
    · exact ih

/-- Remaining successful operations include the final authenticated route completion.
A correction behind the old prefix starts at height one on its first serviced read. -/
def remaining (h : Nat) (s : State) : Nat :=
  if s.delivered then 0 else if s.cursor = ⟨h,h⟩ then 1 else
    if s.cursor.tip < h then h - s.cursor.tip + 1 else if s.cursor.tip = h then 2 else h+1

private theorem service_rank {p a h s} (lo : 2 ≤ h) (ok : evidence p a h s.id = some true) :
    remaining h (service p a h s) = remaining h s - 1 := by
  unfold service
  split
  next done => simp [remaining, done]
  next live =>
    have live' : s.delivered = false := by simpa using live
    split
    next ready => simp [remaining, ready, live']
    next unready =>
      simp only [remaining, live', Bool.false_eq_true, ↓reduceIte, unready, extend, Cursor.mk.injEq,
        true_and]
      split <;> rename_i hh
      · simp [hh]
      · split <;> rename_i hh'
        · repeat' split
          all_goals omega
        · repeat' split
          all_goals omega

private theorem service_id (p : Plan) (a : Archive) (h : Nat) (s : State) :
    (service p a h s).id = s.id := by
  unfold service
  split <;> first | rfl | split <;> first | rfl | split <;> rfl

private theorem run_id (p : Plan) (a : Archive) (h : Nat) (served : Nat → Bool) (s : State) (k : Nat) :
    (run p a h served s k).id = s.id := by
  induction k with
  | zero => rfl
  | succ k ih => rw [run]; split <;> simp [service_id, ih]

def count (served : Nat → Bool) : Nat → Nat
  | 0 => 0
  | k+1 => count served k + if served k then 1 else 0

theorem remaining_after {p a h s} (lo : 2 ≤ h) (ok : evidence p a h s.id = some true)
    (served : Nat → Bool) (k : Nat) :
    remaining h (run p a h served s k) = remaining h s - count served k := by
  induction k with
  | zero => rfl
  | succ k ih =>
    rw [run, count]
    split
    next yes =>
      rw [service_rank lo (by rw [run_id]; exact ok), ih]
      omega
    next no => rw [ih, Nat.add_zero]

private theorem count_later (served : Nat → Bool) {i j : Nat} (le : i ≤ j) :
    count served i ≤ count served j := by
  induction le with
  | refl => exact Nat.le_refl _
  | step _ ih => rw [count]; omega

private theorem count_unbounded (served : Nat → Bool) (fair : ∀ t, ∃ u ≥ t, served u = true)
    (n : Nat) : ∃ k, n ≤ count served k := by
  induction n with
  | zero => exact ⟨0, Nat.zero_le _⟩
  | succ n ih =>
    obtain ⟨k, hk⟩ := ih
    obtain ⟨u, hu, yes⟩ := fair k
    have more := count_later served hu
    exact ⟨u+1, by rw [count, if_pos yes]; omega⟩

private theorem rank_zero {h s} : remaining h s = 0 ↔ s.delivered = true := by
  cases hd : s.delivered <;> simp only [remaining, hd, Bool.false_eq_true, ↓reduceIte]
  by_cases ready : s.cursor = ⟨h,h⟩ <;>
    by_cases below : s.cursor.tip < h <;> by_cases atTip : s.cursor.tip = h <;>
    simp [ready, below, atTip]

/-- Once a locator stabilizes on a certified applied input, recurring original proof
and persistence service suffices for eventual permanent delivery, including when the
saved prefix initially points above the correct height. No wall-clock bound is needed. -/
theorem fair_delivery {p a h s} (lo : 2 ≤ h) (fits : h < 2^64)
    (applied : evidence p a h s.id = some true) (served : Nat → Bool)
    (fair : ∀ t, ∃ u ≥ t, served u = true) :
    ∃ k, ∀ j ≥ k, Reach p a s (run p a h served s j) ∧
      (run p a h served s j).delivered = true := by
  obtain ⟨k, enough⟩ := count_unbounded served fair (remaining h s)
  refine ⟨k, fun j hj => ⟨service_reachable _ _ lo fits served s j, (rank_zero (h := h)).mp ?_⟩⟩
  rw [remaining_after lo applied]
  exact Nat.sub_eq_zero_of_le (Nat.le_trans enough (count_later served hj))

private theorem Reach.trans {p a s t u} (st : Reach p a s t) (tu : Reach p a t u) :
    Reach p a s u := by
  induction tu with
  | refl => exact st
  | step _ step ih => exact .step ih step

/-- A rejected or expired fee carrier cannot be replaced for Prepare without the current
fee intent, original payload and approval at the verified height. The approval and
its relay must both match the independently selected debit. -/
theorem prepare_requires_consent {p a s n f expiry} (yes : mayReplace p a s n f expiry = true)
    (prepare : p.prepare = true) :
    f.routeFee = f.payloadFee ∧ f.network = some p.network ∧ f.payer = p.authority ∧
    f.instructions = some [p.instruction] ∧ p.originalPlan = f.requestedPlan ∧
    ∃ approval, f.selectedApproval = some approval ∧
      f.receipt = some ⟨approval, p.authority, f.verifiedHeight⟩ := by
  have admitted := (replacement_guards yes).1
  simp only [freshPayload, Bool.and_eq_true, beq_iff_eq] at admitted
  have debit := admitted.2
  simp only [debitOK, prepare, Bool.not_true, Bool.false_or] at debit
  cases ha : f.selectedApproval <;> cases hr : f.receipt <;> simp_all [Bool.and_eq_true]
  next approval receipt =>
    have req := debit
    cases receipt
    simp_all

/-- Whenever a live transition changes identity, an authorized signing observation,
a higher journal ordinal and an exact certified rejection or expiry witness the change. -/
theorem replacement_origin {p a s t} (transition : Step p a s t) (changed : t.id ≠ s.id) :
    ∃ f expiry, mayReplace p a s t.ordinal f expiry = true ∧ s.ordinal < t.ordinal ∧
      Retired p a s ∧ t.prior = s.id :: s.prior := by
  cases transition with
  | replace _ f auth later _ => exact ⟨f, _, auth, later, (replacement_guards auth).2.2, rfl⟩
  | _ => exact False.elim (changed rfl)

/-- Given successful original reauthorization, signing, and durable selection of a fresh
ordinal, an executed replacement can settle the relay despite any finite read refusals.
The resulting history retains the certified retirement of the carrier it replaced. -/
theorem fair_funded_replacement {p a s id n h expiry} (live : s.delivered = false)
    (source : FreshSource) (reauthenticated : mayReplace p a s n source expiry = true) (ordinal : s.ordinal < n)
    (fresh : id.signedHash ∉ (s.id :: s.prior).map Identity.signedHash)
    (lo : 2 ≤ h) (fits : h < 2^64) (applied : evidence p a h id = some true)
    (served : Nat → Bool) (fair : ∀ t, ∃ u ≥ t, served u = true) :
    let next := selected id n (s.id :: s.prior)
    ∃ k, ∀ j ≥ k, let t := run p a h served next j
      Reach p a s t ∧ t.delivered = true ∧ t.id = id ∧ Retired p a s := by
  intro next
  have old := (replacement_guards reauthenticated).2.2
  have opened : Reach p a s next := .step .refl (.replace live source reauthenticated ordinal fresh)
  obtain ⟨k, done⟩ := fair_delivery (s := next) lo fits applied served fair
  exact ⟨k, fun j hj => ⟨opened.trans (done j hj).1, (done j hj).2, run_id _ _ _ _ _ _, old⟩⟩

/-- A rejection or expiry at the final ordinal cannot be turned into a delivery by any
further sequence of native reads, compare-and-publish operations, or retries. -/
theorem exhausted_stays_unpaid {p a s t} (inv : Invariant p a s)
    (cap : s.ordinal = 3) (blocked : RuledOut p a s.id)
    (consistent : ConsistentResults p a) (later : Reach p a s t) : t.delivered = false := by
  have kept : t.id = s.id ∧ t.ordinal = 3 ∧ Invariant p a t := by
    induction later with
    | refl => exact ⟨rfl, cap, inv⟩
    | step _ step ih =>
      have nextInv := preserve ih.2.2 step
      cases step with
      | replace _ _ authorized ordinal _ =>
        have room := (replacement_guards authorized).2.1
        have oldOrd := ih.2.1
        omega
      | _ => exact ⟨ih.1, ih.2.1, nextInv⟩
  cases yes : t.delivered with
  | false => rfl
  | true =>
    have proof := (kept.2.2.closed yes).2.2
    rw [kept.1] at proof
    exact False.elim (ruled_out_never_applies blocked consistent proof)

private def route : Plan := ⟨7, 4, 30, true, 80⟩
private def firstId : Identity := ⟨1,1⟩
private def nextId : Identity := ⟨2,2⟩
private def carrier (id : Identity) (ok : Bool) : Row :=
  ⟨true, id, some 7, 4, some [30], true, true, true, ok⟩
private def blocks : Archive := fun h =>
  if h = 3 then [carrier firstId false] else if h = 5 then [carrier nextId true] else []

theorem recovery_controls :
    let s := { selected nextId 2 [firstId] with cursor := ⟨5,5⟩ }
    recover route blocks s = .terminal true ∧
    recover route blocks { selected firstId 1 with cursor := ⟨3,3⟩ } = .terminal false ∧
    recover route blocks { s with cursor := ⟨5,4⟩ } = .consult ∧
    recover route blocks { s with cursor := ⟨3,3⟩ } = .consult ∧
    recover route blocks { s with id := ⟨1,2⟩ } = .refuse ∧
    recover {route with instruction := 31} blocks s = .refuse := by decide

theorem interrupted_search_controls :
    search ⟨11,4⟩ .absent (some 5) = .walk 5 true ∧
    search ⟨5,4⟩ .unavailable none = .walk 5 false ∧
    search ⟨5,4⟩ (.located 3) (some 7) = .walk 5 false ∧
    search ⟨11,5⟩ .absent (some 5) = .identicalRetry ∧
    search ⟨5,5⟩ .unavailable none = .wait ∧
    search ⟨5,5⟩ (.located 5) (some 6) = .walk 6 false ∧
    search ⟨0,0⟩ .unavailable (some 2) = .walk 2 false := by decide

/-- Mutating either identity word, the authenticated source payload or its execution
evidence cannot authorize a replacement or delivery. -/
theorem evidence_substitution_refused :
    evidence route blocks 3 firstId = some false ∧
    evidence route blocks 3 ⟨1,2⟩ = none ∧ evidence route blocks 3 ⟨2,1⟩ = none ∧
    evidence {route with instruction := 31} blocks 5 nextId = none ∧
    evidence route (fun _ => [{carrier nextId true with executionVerified := false}]) 5 nextId = none :=
  by decide

private def funded : FreshSource :=
  ⟨80,true,true,some 7,4,some [30],true,true,9,9,some 13,some ⟨13,4,8⟩,8⟩

/-- Reauthorization is scoped to this original plan and this authenticated cut.
A new fee intent, stale approval, incomplete old prefix, substituted instruction or
exhausted ordinal all refuse the proposed replacement. -/
theorem funded_retry_guards :
    let s := { selected firstId 1 with cursor := ⟨3,3⟩ }
    mayReplace route blocks s 2 funded none = true ∧
    mayReplace route blocks s 2 {funded with routeFee := 10} none = false ∧
    mayReplace route blocks s 2 {funded with verifiedHeight := 9} none = false ∧
    mayReplace route blocks s 2 {funded with instructions := some [30,30]} none = false ∧
    mayReplace route blocks {s with cursor := ⟨3,2⟩} 2 funded none = false ∧
    mayReplace route blocks s 4 funded none = false := by decide

private def emptyHistory : Archive := fun _ => []

private def expired : AuthenticatedExpiry emptyHistory where
  read := ⟨1,4,4,3,false⟩
  blockTime := fun h => h
  signedDeadline := fun _ => some 3
  pin := rfl
  nativeTime := rfl
  scanned := by simp [Occurs, emptyHistory]
  monotone := by intro _ _ _ le; exact le
  admission := by simp [Occurs, emptyHistory]

/-- A higher hint does not postpone a verified expiry. Neither the missing signature
alone nor expiry with an unauthorized fee, stale approval or fourth ordinal suffices. -/
theorem expiry_retry_guards :
    let s := { selected firstId 1 with cursor := ⟨9,4⟩ }
    mayReplace route emptyHistory s 2 funded (some expired) = true ∧
    mayReplace route emptyHistory s 2 funded none = false ∧
    mayReplace route emptyHistory {s with cursor := ⟨9,3⟩} 2 funded (some expired) = false ∧
    mayReplace route emptyHistory {s with id := nextId} 2 funded (some expired) = false ∧
    mayReplace route emptyHistory s 2 {funded with payloadFee := 10} (some expired) = false ∧
    mayReplace route emptyHistory s 2 {funded with verifiedHeight := 9} (some expired) = false ∧
    mayReplace route emptyHistory s 4 funded (some expired) = false ∧
    certifiedExpiry 1 4 3 false = false ∧ certifiedExpiry 2 4 3 true = false ∧
    certifiedExpiry 2 3 3 false = false ∧ certifiedExpiry 2 2 3 false = false := by decide

theorem sealed_alias_blocks_expiry :
    let sealed := { carrier ⟨1,42⟩ true with external := false }
    let history : Archive := fun _ => [sealed]
    Occurs history firstId.signedHash 4 ∧ checkpoint history firstId 9 4 = ⟨4,4⟩ ∧
      recover route history {selected firstId 1 with cursor := ⟨4,4⟩} = .refuse := by
  exact ⟨⟨_, List.mem_cons_self, rfl⟩, by decide⟩

/-- A corrected locator restarts a high saved prefix from genesis. A subsequent missed
service leaves that published height intact before the contiguous walk and fresh receipt. -/
theorem corrected_locator_recovers :
    let s := { selected nextId 2 [firstId] with cursor := ⟨11,7⟩ }
    let served := fun t => decide (t ≠ 1)
    (run route blocks 5 served s 1).cursor = ⟨5,1⟩ ∧
    (run route blocks 5 served s 2).cursor = ⟨5,1⟩ ∧
    (run route blocks 5 served s 6).delivered = false ∧
    (run route blocks 5 served s 7).delivered = true := by decide

/-- Both retained windows have moved beyond the election at height four. A fresh
walk must reauthenticate that election even when the original verifier retained it. -/
theorem prior_selection_restart :
    let original : Verifier := ⟨7, [9,8,7], some 4⟩
    let saved : Verifier := ⟨7, [7,6,5], some 4⟩
    original.hasSelection 5 = true ∧ saved.hasSelection 5 = true ∧
    resumeVerifier original saved 8 = saved ∧
    (resumeVerifier original saved 5).hasSelection 5 = false ∧
    (resumeVerifier original saved 5).hasSelection 8 = false ∧
    recover route blocks {selected nextId 2 [firstId] with cursor := extend ⟨11, saved.tip⟩ 5} = .consult := by
  decide

end Amx.RelayDelivery
