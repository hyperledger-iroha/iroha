import Amx.RelayReservation

/-! The common proof step precedes publication. A cold predecessor search uses the
same step under the original lease, but only answers a scheduling question. It can
neither acknowledge a carrier nor persist a checkpoint.

Hashes and trust identities are atoms. The native verifier authenticates each next
block against the current prefix, starting at original genesis. Decoding, execution
proof verification, lease ownership and worker completion are explicit hypotheses.
The verifier retains its native constant-size decision window. Only the cursor is
modeled here. We do not prove cryptography, worker fairness or archive availability.
An optional recovery signer has a separate pending journal and admission budget.
The handoff order and authenticated source scan remain shared. Each historical
lookup uses its selected signer’s route and original lease. -/

-- Rust: crates/irohad/src/amx_relay/ledger.rs::fn decode_checked(
-- Rust: crates/irohad/src/amx_relay/ledger.rs::fn verify_step(
-- Rust: crates/irohad/src/amx_relay/ledger.rs::fn successful_handoff(
-- Rust: crates/irohad/src/amx_relay/ledger.rs::pub(super) fn handoff_effect(
-- Rust: crates/irohad/src/amx_relay/ledger.rs::async fn advance_native(
-- Rust: crates/irohad/src/amx_relay/ledger.rs::pub(super) async fn applied(
-- Rust: crates/irohad/src/amx_relay/ledger.rs::pub(super) fn handoff_applied(
-- Rust: crates/irohad/src/amx_relay/ledger.rs::pub(super) async fn recover_handoff(
-- Rust: crates/irohad/src/amx_relay/ledger.rs::enum HandoffVisit {
-- Rust: crates/irohad/src/amx_relay/ledger.rs::fn handoff_visit(
-- Rust: crates/irohad/src/amx_relay/ledger.rs::async fn extend_handoff(
-- Rust: crates/irohad/src/amx_relay/ledger.rs::pub(super) fn has_pending(
-- Rust: crates/irohad/src/amx_relay/pending_custody.rs::pub(super) fn contains(
-- Rust: crates/irohad/src/amx_relay/pending_custody.rs::pub(super) fn acquire_observation(
-- Rust: crates/irohad/src/amx_relay/pending_custody.rs::pub(super) fn native_custody(
-- Rust: crates/irohad/src/amx_relay/pending_custody.rs::pub(super) fn check_observation(
-- Rust: crates/irohad/src/amx_relay.rs::fn visit_intent(
-- Rust: crates/irohad/src/amx_relay.rs::fn permits(
-- Rust: crates/irohad/src/amx_relay.rs::fn observed(
-- Rust: crates/irohad/src/amx_relay.rs::fn restart_scan(
-- Rust: crates/iroha_data_model/src/sumeragi_finality.rs::pub fn retain_recent_decisions(
-- Rust: crates/iroha_data_model/src/sumeragi_finality.rs::pub fn into_genesis_verifier(

namespace Amx.RelayHistoricalHandoff

open RelayRestart (Owner Envelope)
open RelayDelivery (Plan Archive Identity Cursor extend)
open RelayHistory (Store handle)

/-- Original pending key and immutable verifier context of one destination route. -/
structure Key where
  plan : Nat
  instruction : Nat
  effect : Nat
  instanceId : Nat
  scope : Nat
  chain : Nat
  deriving DecidableEq

/-- External instruction lists only. Each effect binds the normalized handoff,
including direction and the certified header. Execution is verified for this
row's index on the ledger's network. -/
structure Row where
  effects : List Nat
  verified : Bool
  applied : Bool

/-- Errors reading or verifying a matching execution refuse the entire search.
A verified rejection can be followed by another row carrying the same effect. -/
def search (effect : Nat) : List Row → Option Bool
  | [] => some false
  | r :: rs =>
    if effect ∈ r.effects then
      if r.verified then
        if r.applied then some true else search effect rs
      else none
    else search effect rs

theorem search_sound (effect : Nat) (rows : List Row)
    (found : search effect rows = some true) :
    ∃ r ∈ rows, effect ∈ r.effects ∧ r.verified = true ∧ r.applied = true := by
  induction rows with
  | nil => simp [search] at found
  | cons r rs ih =>
    simp only [search] at found
    split at found
    · rename_i matchesEffect
      split at found
      · rename_i verified
        split at found
        · exact ⟨r, by simp, matchesEffect, verified, by assumption⟩
        · obtain ⟨x, hx, h⟩ := ih found
          exact ⟨x, by simp [hx], h⟩
      · contradiction
    · obtain ⟨x, hx, h⟩ := ih found
      exact ⟨x, by simp [hx], h⟩

structure Proof where
  decoded : Bool
  height : Nat
  nativeVerified : Bool
  rows : List Row

def verifyStep (requested : Nat) (effect : Option Nat) (p : Proof) : Option Bool :=
  if p.decoded ∧ p.height = requested ∧ p.nativeVerified then
    match effect with
    | none => some false
    | some e => search e p.rows
  else none

/-- The existing ordinary carrier projection of advance_native, conditioning on
successful worker entry, the imported cursor of the expected record, a target
distinct from that cursor's tip, and successful export. Admission to a CAS attempt
still permits stale refusal after inventory sync, as in RelayHistory.handle. -/
def publish (o : Owner) (p : Plan) (a : Archive) (s : Store Envelope)
    (expected : Envelope) (id : Identity) (cursor : Cursor) (target : Nat)
    (proof : Proof) (synced : Bool) : Store Envelope :=
  handle o p a s (if (verifyStep (extend cursor target).tip none proof).isSome
    then .attempt expected (.advance id target) synced else .observe)

theorem publication_gate (o : Owner) (p : Plan) (a : Archive) (s : Store Envelope)
    (expected : Envelope) (id : Identity) (cursor : Cursor) (target : Nat)
    (proof : Proof) (synced : Bool) :
    publish o p a s expected id cursor target proof synced =
      if proof.decoded ∧ proof.height = (extend cursor target).tip ∧ proof.nativeVerified then
        handle o p a s (.attempt expected (.advance id target) synced) else s := by
  unfold publish verifyStep
  split <;> rfl

theorem wrong_height_stutters (o : Owner) (p : Plan) (a : Archive) (s : Store Envelope)
    (expected : Envelope) (id : Identity) (cursor : Cursor) (target : Nat)
    (proof : Proof) (synced : Bool) (wrong : proof.height ≠ (extend cursor target).tip) :
    publish o p a s expected id cursor target proof synced = s := by
  simp [publication_gate, wrong]

/-- A cold restart has no saved cursor. Switching original or destination
discards the old prefix. The untrusted tip can only bound a future visit. -/
structure Saved where
  key : Key
  tip : Nat
  through : Nat

def resume (k : Key) (prev : Option Saved) (hint : Nat) : Saved :=
  let c := match prev with
    | some s => if s.key = k then s else ⟨k, 0, 0⟩
    | none => ⟨k, 0, 0⟩
  if c.through ≤ c.tip then { c with through := max c.tip hint } else c

theorem cold_start (k : Key) (hint : Nat) :
    resume k none hint = ⟨k, 0, hint⟩ := by simp [resume]

theorem changed_key (k : Key) (prev : Saved) (hint : Nat) (h : prev.key ≠ k) :
    resume k (some prev) hint = ⟨k, 0, hint⟩ := by simp [resume, h]

theorem hint_cannot_advance (k : Key) (prev : Saved) (hint : Nat) (h : prev.key = k) :
    (resume k (some prev) hint).tip = prev.tip := by simp [resume, h]; split <;> rfl

/-- A missing response includes pre/post worker lease failure or interruption.
Any error stops the visit. Only a successful miss authorizes caching a new tip. -/
abbrev Fetch := Nat → Option Proof

def check (k : Key) (fetch : Fetch) (h : Nat) : Option Bool :=
  (fetch h).bind (verifyStep h (if 2 ≤ h then some k.effect else none))

inductive Result where
  | held (tip : Nat)
  | confirmed (height : Nat)
  | refused
  deriving DecidableEq

def scan (k : Key) (fetch : Fetch) (through : Nat) : Nat → Nat → Result
  | 0, tip => .held tip
  | fuel + 1, tip =>
    if tip + 1 ≥ 2^64 then .refused
    else if tip + 1 > through then .held tip
    else match check k fetch (tip + 1) with
      | none => .refused
      | some true => .confirmed (tip + 1)
      | some false => scan k fetch through fuel (tip + 1)

theorem check_sound (k : Key) (fetch : Fetch) (h : Nat)
    (ok : check k fetch h = some true) :
    2 ≤ h ∧ ∃ p, fetch h = some p ∧ p.decoded = true ∧ p.height = h ∧
      p.nativeVerified = true ∧
      ∃ r ∈ p.rows, k.effect ∈ r.effects ∧ r.verified = true ∧ r.applied = true := by
  unfold check at ok
  cases resp : fetch h with
  | none => simp [resp] at ok
  | some p =>
    simp only [resp, Option.bind_some, verifyStep] at ok
    split at ok
    · rename_i valid
      by_cases eligible : 2 ≤ h
      · simp [eligible] at ok
        exact ⟨eligible, p, rfl, valid.1, valid.2.1, valid.2.2, search_sound _ _ ok⟩
      · simp [eligible] at ok
    · contradiction

/-- No skipped predecessor and no scan beyond either bound. -/
theorem scan_sound (k : Key) (fetch : Fetch) (through fuel tip h : Nat)
    (ok : scan k fetch through fuel tip = .confirmed h) :
    tip < h ∧ h ≤ through ∧ h ≤ tip + fuel ∧ h < 2^64 ∧
    (∀ j, tip < j → j < h → check k fetch j = some false) ∧
    check k fetch h = some true := by
  induction fuel generalizing tip with
  | zero => simp [scan] at ok
  | succ fuel ih =>
    rw [scan] at ok
    split at ok
    · contradiction
    split at ok
    · contradiction
    split at ok
    · contradiction
    · rename_i found
      cases ok
      exact ⟨by omega, by omega, by omega, by omega, by intros; omega, found⟩
    · rename_i missed
      obtain ⟨a, b, c, d, before, found⟩ := ih _ ok
      refine ⟨by omega, b, by omega, d, ?_, found⟩
      intro j lo hi
      by_cases first : j = tip + 1
      · exact first.symm ▸ missed
      · exact before j (by omega) hi

/-- A held cursor carries exactly a checked prefix of misses, including when
the claimed remote tip is behind the verified cursor. -/
theorem held_prefix (k : Key) (fetch : Fetch) (through fuel tip stop : Nat)
    (held : scan k fetch through fuel tip = .held stop) :
    tip ≤ stop ∧ stop ≤ tip + fuel ∧
    (∀ j, tip < j → j ≤ stop → check k fetch j = some false) := by
  induction fuel generalizing tip with
  | zero =>
    simp [scan] at held
    subst stop
    exact ⟨by omega, by omega, by intros; omega⟩
  | succ fuel ih =>
    rw [scan] at held
    split at held
    · contradiction
    split at held
    · cases held
      exact ⟨by omega, by omega, by intros; omega⟩
    split at held
    · contradiction
    · contradiction
    · rename_i missed
      obtain ⟨a, b, checked⟩ := ih _ held
      refine ⟨by omega, by omega, ?_⟩
      intro j lo hi
      by_cases first : j = tip + 1
      · exact first.symm ▸ missed
      · exact checked j (by omega) hi

/-- Conditional progress requires a stable original, an adequate bound and a
successful response at every requested successor. -/
theorem first_effect (k : Key) (fetch : Fetch) (through fuel tip h : Nat)
    (start : tip < h) (bound : h ≤ through) (fits : h < 2^64) (budget : h ≤ tip + fuel)
    (before : ∀ j, tip < j → j < h → check k fetch j = some false)
    (found : check k fetch h = some true) :
    scan k fetch through fuel tip = .confirmed h := by
  induction fuel generalizing tip with
  | zero => omega
  | succ fuel ih =>
    rw [scan, if_neg (by omega), if_neg (by omega)]
    by_cases first : tip + 1 = h
    · rw [first, found]
    · rw [before (tip + 1) (by omega) (by omega)]
      exact ih (tip + 1) (by omega) (by omega) (fun j lo => before j (by omega))

/-- Under the same source and bound, exhausting a visit's fuel and resuming
from its held cursor performs the same scan as one visit with both budgets. -/
theorem split_budget (k : Key) (fetch : Fetch) (through a b tip : Nat) :
    scan k fetch through (a + b) tip =
      match scan k fetch through a tip with
      | .held t => scan k fetch through b t
      | result => result := by
  induction a generalizing tip with
  | zero => simp [scan]
  | succ a ih =>
    rw [Nat.succ_add, scan, scan]
    split
    · rfl
    split
    · rename_i exhausted
      cases b with
      | zero => rfl
      | succ b => simp [scan, exhausted, show ¬tip + 1 ≥ 2^64 by omega]
    split
    · rfl
    · rfl
    · exact ih (tip+1)

open RelayReservation (Group stage)

def group (k : Key) : Group := ⟨⟨k.plan, k.instruction⟩, k.effect⟩

/-- The caller only enters this branch for a permitted boundary whose admission
failed with capacity. Both original slots must still be absent under the new
observation lease. A successful result only updates the volatile schedule.
Inventory is read-only, including the later group's exact carrier. -/
def absent (k : Key) (inv : List RelayReservation.Key) : Prop :=
  .carrier (group k) ∉ inv ∧ .handoff (group k) ∉ inv

instance (k : Key) (inv : List RelayReservation.Key) : Decidable (absent k inv) := by
  unfold absent
  infer_instance

def observe (k : Key) (before locked : List RelayReservation.Key)
    (shutdown : Bool) (outcome : Result) : Option Nat :=
  if absent k before ∧ absent k locked ∧ shutdown = false then
    match outcome with
    | .confirmed h => some h
    | _ => none
  else none

theorem observation_requires_effect (k : Key) (before locked : List RelayReservation.Key)
    (shutdown : Bool) (fetch : Fetch) (through fuel tip h : Nat)
    (observed : observe k before locked shutdown (scan k fetch through fuel tip) = some h) :
    absent k before ∧ absent k locked ∧ shutdown = false ∧
    tip < h ∧ h ≤ through ∧ h ≤ tip + fuel ∧ check k fetch h = some true := by
  unfold observe at observed
  split at observed
  · rename_i gates
    split at observed
    · rename_i found
      cases observed
      obtain ⟨a, b, c, _, _, ok⟩ := scan_sound _ _ _ _ _ _ found
      exact ⟨gates.1, gates.2.1, gates.2.2, a, b, c, ok⟩
    · contradiction
  · contradiction

/-- With a different reserved pair, quota refuses the original. A cold read
can still establish its first historical success without admitting a third slot. -/
theorem occupied_cold_recovery (k : Key) (later : Group) (different : group k ≠ later)
    (fetch : Fetch) (cap through fuel h : Nat)
    (start : 0 < h) (bound : h ≤ through) (fits : h < 2^64) (budget : h ≤ fuel)
    (before : ∀ j, 0 < j → j < h → check k fetch j = some false)
    (found : check k fetch h = some true) :
    let inv : List RelayReservation.Key := [.carrier later, .handoff later]
    stage cap inv (.pair (group k)) = none ∧
    observe k inv inv false (scan k fetch through fuel 0) = some h := by
  dsimp only
  constructor
  · simp [stage, RelayReservation.keys, RelayReservation.admit, RelayReservation.hands,
      RelayReservation.groupOf, different]
  · rw [first_effect k fetch through fuel 0 h start bound fits (by omega) before found]
    simp [observe, absent, different]

/-- Same context, unresolved boundary, no later completed height. Restarting
the scan clears the per-pass block only. Later refusals keep the earlier cursor. -/
def retry (pending incoming : Nat) : Nat :=
  if incoming ≤ pending then incoming else pending

def permittedBoundary (pending height : Nat) (blocked : Bool) : Bool :=
  !blocked && height == pending

theorem earliest_retry (pending incoming : Nat) (later : pending < incoming) :
    retry pending incoming = pending ∧
    permittedBoundary (retry pending incoming) pending true = false ∧
    permittedBoundary (retry pending incoming) pending false = true ∧
    permittedBoundary (retry pending incoming) incoming false = false := by
  simp [retry, permittedBoundary, Nat.not_le.mpr later, Nat.ne_of_gt later]

/-! Admitted boundaries have a durable pair of slots. The scheduler sees the
route result after the attempt. Independent evidence can come from rechecking
the saved proof or from advancing the same authenticated walk. -/

/-- The first projection advances the boundary. The second tracks unresolved
local custody. Exact success includes the route owner's durable completion. -/
def boundary (bound lease exactOk : Bool) (evidence : Result) (localId : Option Identity) :
    Bool × Option Identity :=
  if bound ∧ lease then
    if exactOk then (true, none)
    else match evidence with
      | .confirmed _ => (true, localId)
      | _ => (false, localId)
  else (false, localId)

theorem boundary_gate (bound lease exactOk : Bool) (evidence : Result)
    (localId : Option Identity) :
    (boundary bound lease exactOk evidence localId).1 = true ↔
      bound = true ∧ lease = true ∧ (exactOk = true ∨ ∃ h, evidence = .confirmed h) := by
  cases bound <;> cases lease <;> cases exactOk <;> cases evidence <;> simp [boundary]

/-- The verifier supplies the link from the observation flag to the original
effect. This covers both a saved success and the last step of scan_sound. -/
theorem independent_boundary (k : Key) (fetch : Fetch) (evidence : Result)
    (verified : ∀ h, evidence = .confirmed h → check k fetch h = some true)
    (id : Identity) (advanced : (boundary true true false evidence (some id)).1 = true) :
    (boundary true true false evidence (some id)).2 = some id ∧
    ∃ h, evidence = .confirmed h ∧ 2 ≤ h ∧
      ∃ p, fetch h = some p ∧ p.decoded = true ∧ p.height = h ∧ p.nativeVerified = true ∧
        ∃ r ∈ p.rows, k.effect ∈ r.effects ∧ r.verified = true ∧ r.applied = true := by
  obtain ⟨_, _, impossible | ⟨h, found⟩⟩ := (boundary_gate _ _ _ _ _).mp advanced
  · contradiction
  · exact ⟨by simp [boundary, found], h, found, check_sound k fetch h (verified h found)⟩

/-- A loaded negative handoff checkpoint under the original binding and lease.
The fetch map here describes certified history. Inspecting the saved proof
does not require another network read. The verifier is an opaque state atom. -/
structure Negative (fetch : Fetch) where
  key : Key
  tip : Nat
  verifier : Nat
  proof : Proof
  positive : 0 < tip
  saved : fetch tip = some proof
  missed : ∀ j, 0 < j → j ≤ tip → check key fetch j = some false

structure Window (fetch : Fetch) where
  inspected : Negative fetch
  through : Nat

/-- Only the carrier turn requires a successful compare-and-publish before
the next read. A walk without a carrier publishes progress at its next step. -/
inductive Turn (fetch : Fetch) where
  | workflow (unchanged : Window fetch)
  | walk (target : Window fetch)
  | readCarrier (id : Identity) (published : Window fetch)
  | refused

def visit {fetch : Fetch} (s : Window fetch) (hint : Option Nat)
    (signed : Option Identity) (cas : Bool) : Turn fetch :=
  if s.inspected.tip < s.through then
    if hint = some s.inspected.tip then .workflow s else .walk s
  else match hint with
    | none => .refused
    | some h =>
      if s.through < h then
        let next := { s with through := h }
        match signed with
        | none => .walk next
        | some id => if cas then .readCarrier id next else .refused
      else .workflow s

/-- A corrected height only reopens normal workflow checks. The durable
target, authority, inspected proof and contiguous negative prefix survive. -/
theorem corrected_hint {fetch : Fetch} (s after : Window fetch) (hint : Option Nat)
    (signed : Option Identity) (cas : Bool) (unfinished : s.inspected.tip < s.through) :
    (visit s hint signed cas = .workflow after ↔
      hint = some s.inspected.tip ∧ s = after) ∧
    check s.inspected.key fetch s.inspected.tip = some false := by
  refine ⟨?_, s.inspected.missed _ s.inspected.positive (Nat.le_refl _)⟩
  by_cases corrected : hint = some s.inspected.tip <;> simp [visit, unfinished, corrected]

/-- Both actions draw from one visit budget. A read-only carrier lookup can
consume zero or more reads, leaving only the unspent portion for the walk. -/
def effectWork {fetch : Fetch} (fuel spent : Nat) : Turn fetch → Option Result
  | .walk s => some (scan s.inspected.key fetch s.through fuel s.inspected.tip)
  | .readCarrier _ s =>
    some (scan s.inspected.key fetch s.through (fuel - spent) s.inspected.tip)
  | _ => none

/-- Publication freezes the finite target with exactly the old proof and
verifier. Losing the CAS refuses the lookup. Spending one read leaves none. -/
theorem signed_growth {fetch : Fetch} (s : Window fetch) (id : Identity) (h : Nat)
    (complete : s.inspected.tip = s.through) (growth : s.through < h) :
    visit s (some h) (some id) false = .refused ∧
    visit s (some h) (some id) true = .readCarrier id { s with through := h } ∧
    effectWork 1 1 (visit s (some h) (some id) true) = some (.held s.inspected.tip) := by
  simp [visit, complete, growth, effectWork, scan]

/-- Even after restart or carrier read failure, continued growth cannot take
another carrier turn before the next effect step. A successful proof read
either advances the prefix by one or finds the effect. -/
theorem next_effect_turn {fetch : Fetch} (s : Window fetch) (id : Identity)
    (h later : Nat) (cas : Bool) (complete : s.inspected.tip = s.through)
    (growth : s.through < h) (fits : h < 2^64) (continued : h ≤ later)
    (hit : Bool) (read : check s.inspected.key fetch (s.inspected.tip + 1) = some hit) :
    let frozen := { s with through := h }
    visit s (some h) (some id) true = .readCarrier id frozen ∧
    visit frozen (some later) (some id) cas = .walk frozen ∧
    effectWork 1 0 (visit frozen (some later) (some id) cas) =
      some (if hit then .confirmed (s.inspected.tip + 1) else .held (s.inspected.tip + 1)) := by
  dsimp only
  have unfinished : s.inspected.tip < h := by omega
  have different : later ≠ s.inspected.tip := by omega
  have walk : visit { s with through := h } (some later) (some id) cas =
      .walk { s with through := h } := by simp [visit, unfinished, different]
  refine ⟨(signed_growth s id h complete growth).2.1, walk, ?_⟩
  rw [walk, effectWork]
  dsimp only
  rw [scan, if_neg (by omega), if_neg (by omega), read]
  cases hit <;> rfl

end Amx.RelayHistoricalHandoff
