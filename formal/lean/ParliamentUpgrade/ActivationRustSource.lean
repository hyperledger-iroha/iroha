import ParliamentUpgrade.UpgradeHistory

/-! Generated from the production Rust items by `scripts/formal/parliament_activation_rust.py`.
The observation types give meanings to external World, encoding, crypto and native calls. -/
-- Rust: crates/iroha_data_model/src/runtime/lifecycle.rs::pub fn covers(
-- Rust: crates/iroha_data_model/src/runtime/lifecycle.rs::pub fn support_window_end(
-- Rust: crates/iroha_data_model/src/runtime/lifecycle.rs::pub fn in_support_window(
-- Rust: crates/iroha_data_model/src/runtime/lifecycle.rs::pub fn has_later_height(
-- Rust: crates/iroha_data_model/src/runtime/lifecycle.rs::pub fn counts_for(
-- Rust: crates/iroha_data_model/src/runtime/lifecycle.rs::pub fn notice_elapsed(
-- Rust: crates/iroha_data_model/src/runtime/lifecycle.rs::fn signing_payload(
-- Rust: crates/iroha_data_model/src/runtime/lifecycle.rs::impl SignedSupportAttestationV1
-- Rust: crates/iroha_data_model/src/runtime/lifecycle.rs::fn member_supports(
-- Rust: crates/iroha_data_model/src/runtime/lifecycle.rs::pub fn committee_supports(
-- Rust: crates/iroha_core/src/runtime/change_set.rs::pub fn ready(
-- Rust: crates/iroha_data_model/src/runtime/lifecycle.rs::pub fn apply(
-- Rust: crates/iroha_data_model/src/runtime/lifecycle.rs::fn apply_with_identities(
-- Rust: crates/iroha_core/src/runtime/change_set.rs::fn scheduled(
-- Rust: crates/iroha_core/src/runtime/change_set.rs::pub fn check_attestation(
-- Rust: crates/iroha_core/src/runtime/change_set.rs::pub fn record_attestation(
-- Rust: crates/iroha_data_model/src/sumeragi_finality/epoch_graph.rs::pub const fn height(
-- Rust: crates/iroha_data_model/src/sumeragi_finality/epoch_graph.rs::pub fn get(
-- Rust: crates/iroha_data_model/src/sumeragi_finality/epoch_graph.rs::pub fn ready(
-- Rust: crates/iroha_core/src/sumeragi/schedule.rs::pub fn scheduled_committee(
-- Rust: crates/iroha_core/src/runtime/attestation.rs::pub fn support_committee(
-- Rust: crates/iroha_core/src/runtime/attestation.rs::fn schedule_attempt_error(
-- Rust: crates/iroha_core/src/runtime/change_set.rs::pub fn attest(
-- Rust: crates/iroha_core/src/runtime/native_amx_capture.rs::fn protocol_failure(
-- Rust: crates/iroha_core/src/runtime/native_amx_capture.rs::pub(super) fn activation_lapse(
-- Rust: crates/iroha_core/src/runtime/obligations.rs::pub(super) fn for_activation(
-- Rust: crates/iroha_core/src/runtime/native_amx_capture.rs::pub(crate) fn check_transition(
-- Rust: crates/iroha_core/src/runtime/change_set.rs::pub fn activate_due(

namespace ParliamentUpgrade.ActivationRust
open Iroha.Isi.Runtime.ChangeSets
open Upgrade (Store Block Outcome Definitions Publications)

/-- Rust's unsigned saturating addition, in the natural-number representation of u64. -/
def u64SatAdd (x y : Nat) : Nat := if x + y > 2^64 - 1 then 2^64 - 1 else x + y

def countsFor (a : Attestation) (id height : Nat) : Bool :=
  (((a.changeSet == id) && (decide (a.validFrom ≤ height))) && (decide (height < a.validUntil)))

def covers (a : Attestation) (id start finish : Nat) : Bool :=
  ((((a.changeSet == id) && (decide (start < finish))) && (decide (a.validFrom ≤ start))) && (decide (finish ≤ a.validUntil)))

/-- The Rust Option is observed only by strict comparisons with natural heights.
An absent end admits no height, represented by an empty interval ending at zero. -/
def supportWindowEnd (r : Record) : Nat :=
  if validWindow r.changeSet.effective r.window then r.changeSet.effective + r.window else 0

def inWindow (r : Record) (height : Nat) : Bool :=
  decide (r.changeSet.effective ≤ height) && decide (height < supportWindowEnd r)

def hasLater (r : Record) (height : Nat) : Bool :=
  decide (u64SatAdd height 1 < supportWindowEnd r)

def noticeElapsed (r : Record) (nowMs : Nat) : Bool :=
  ((decide (nowMs ≥ (u64SatAdd r.proposedMs r.notice.ms))) && (decide (nowMs ≥ (u64SatAdd r.approvedMs r.notice.cushion))))

def committeeSupports (verify : Attestation → Bool) (committee : List Nat)
    (attestations : List Attestation) (id height : Nat) : Bool :=
  committee.all fun v => attestations.any fun a =>
    (((a.validator == v) && (countsFor a id height)) && (verify a))

def ready (verify : Attestation → Bool) (committee : List Nat)
    (id height nowMs : Nat) (r : Record) : Bool :=
  ((((r.status == Status.scheduled) && (inWindow r height)) && (noticeElapsed r nowMs)) && (committeeSupports verify committee r.attestations id height))

def due (r : Record) (height : Nat) : Bool :=
  ((r.status == Status.scheduled) && (decide (r.changeSet.effective ≤ height)))

inductive Support | refusal | missing | supported
  deriving DecidableEq

/-- Named observations at their exact call sites in the release-specific filter. The SoraFS
flag represents the pair of returned results matching `(Ok(false), Ok(true))`.
`vaultDepositQuery` observes successful transition validation for this catalog, scheduled
change set, predecessor and applied successor. An error there lapses the change. -/
inductive NativeCheck where
  | ballotCapacity
  | sccpAccounting
  | soracloud
  | vaultDepositQuery
  | scopeBefore
  | scopeAfter
  | keyed
  | revokeBefore
  | revokeAfter
  | scopeInventory
  | rowBefore
  | rowAfter
  | rowInventory
  | contentBefore
  | contentAfter
  | contentInventory
  | sorafsNewlyEnabled
  | sorafsInventory
  | redemptionTransition
  | spartanCutover
  | spartanTransition
  | parliament
  | consent
  | privateSponsorship
  | padding
  | replication
  | amx
  | game
  | retirement
  | escrow
  | policy
  | contentRetires
  | cleanup
  | ironwood
  deriving DecidableEq

def nativePass (n : NativeCheck → Bool) : Bool :=
  n .ballotCapacity &&
  n .sccpAccounting &&
  n .soracloud &&
  n .vaultDepositQuery &&
  (!n .scopeAfter || n .keyed) &&
  (!(n .scopeBefore != n .scopeAfter || (n .scopeBefore && n .scopeAfter && n .revokeBefore && !n .revokeAfter)) || n .scopeInventory) &&
  (n .rowBefore || !n .rowAfter || n .rowInventory) &&
  (n .contentBefore || !n .contentAfter || n .contentInventory) &&
  (!n .sorafsNewlyEnabled || n .sorafsInventory) &&
  n .redemptionTransition &&
  (n .spartanCutover && n .spartanTransition) &&
  n .parliament &&
  n .consent &&
  n .privateSponsorship &&
  n .padding &&
  n .replication &&
  n .amx &&
  n .game &&
  n .retirement &&
  n .escrow &&
  n .policy &&
  n .contentRetires &&
  n .cleanup &&
  n .ironwood

/-- The descriptors in publish order carry the exact outcomes of their Rust identity encoders.
Resolved includes the ordered transition computation, closure check and successor encoding. -/
structure Observations where
  predecessorEncodes : Bool
  descriptors : List (Option Nat × Nat)
  resolved : Option Nat
  capacity : Bool
  transitions : Bool
  migration : Bool
  sccpVerifiers : Bool
  /-- The first ordinary custody gap or conclusive selected AMX gap. -/
  stranded : Option Nat
  /-- With no conclusive gap, a local AMX refusal stops before release support.
  A refusal there or during installation_lapse also sets support_refusal.
  On a conclusive call, native .ballotCapacity
  is true for Ok(None) (including no installation) and false for Ok(Some(reason)). -/
  support : Support
  native : NativeCheck → Bool
  /-- The successor output check and all three fallible activated-branch World writes succeed. -/
  installs : Bool

/-- Check each encoded identity before inserting its descriptor in the fresh BTreeMap. -/
def collect (defs : Definitions) (previous : Option Nat) : List (Option Nat × Nat) → Option Publications
  | [] => some []
  | (encoded, descriptor) :: tail => do
    let id ← encoded
    if previous.any (fun prev => (decide (prev ≥ id))) || (defs id).isSome then none
    else return (id, descriptor) :: (← collect defs (some id) tail)

structure Candidate where
  selection : Nat
  published : Publications

def apply (s : Store) (r : Record) (x : Observations) : Option Candidate := do
  if !x.predecessorEncodes || s.selection != r.changeSet.predecessor then none
  else
    let added ← collect s.definitions none x.descriptors
    let resolved ← x.resolved
    if resolved != r.changeSet.successor then none else return ⟨resolved, added⟩

def common (x : Observations) : Bool :=
  x.capacity && x.transitions && x.migration && x.sccpVerifiers && x.stranded.isNone

/-- A missing definition or a local refusal stops this node before any row writes.
Only a supported selection reaches the native filter. -/
def filterRelease (x : Observations) (candidate : Option Candidate) : Option (Option Candidate) :=
  match candidate with
  | none => some none
  | some applied =>
    match x.support with
    | .refusal => none
    | .missing => none
    | .supported => some (if nativePass x.native then some applied else none)

/-- Pointwise view of inserting every published key/value into runtime_definitions. -/
def insertAll (defs : Definitions) : Publications → Definitions
  | [] => defs
  | (id, d) :: tail => insertAll (fun k => if k = id then some d else defs k) tail

/-- A skipped row emits no event. The loop writes the new row and event with this worklist
key and block height. The activated event also names the proposed successor. -/
structure RowResult where
  outcome : Outcome
  record : Record
  store : Store
  event : Option (Outcome × Nat × Nat × Option Nat)

def runDue (b : Block) (id : Nat) (r : Record) (s : Store) (x : Observations) : Option RowResult := do
  let canActivate := ready b.verify b.committee id b.height b.nowMs r
  if !canActivate && hasLater r b.height then
    if !x.predecessorEncodes then none
    else if s.selection == r.changeSet.predecessor then return ⟨.skipped, r, s, none⟩
    else return ⟨.lapsed, {r with status := .lapsed b.height}, s, some (.lapsed, id, b.height, none)⟩
  else
    let candidate := if canActivate then
      (apply s r x).filter (fun _ => common x) else none
    let accepted ← filterRelease x candidate
    match accepted with
    | none =>
      return ⟨.lapsed, {r with status := .lapsed b.height}, s,
        some (.lapsed, id, b.height, none)⟩
    | some applied =>
      if !x.installs then none else
        return ⟨.activated, {r with status := .activated b.height},
          ⟨applied.selection, insertAll s.definitions applied.published⟩,
          some (.activated, id, b.height, some r.changeSet.successor)⟩

def runRow (b : Block) (id : Nat) (r : Record) (s : Store) (x : Observations) : Option RowResult :=
  if !due r b.height then some ⟨.skipped, r, s, none⟩ else runDue b id r s x

/-- A retrieved row in the due worklist's lexicographic (effective height, change ID) order.
The callback result is relative to the store left by the previous row. -/
structure Work where
  id : Nat
  record : Record
  observations : Store → Observations

/-- Waiting is sticky for this pass, even if an intervening blocked row expires. -/
def blockedRow (b : Block) (id : Nat) (r : Record) (s : Store) : RowResult :=
  if hasLater r b.height then ⟨.skipped, r, s, none⟩
  else ⟨.lapsed, {r with status := .lapsed b.height}, s, some (.lapsed, id, b.height, none)⟩

def stepRow (b : Block) (waiting : Bool) (s : Store) (w : Work) : Option RowResult :=
  if waiting && due w.record b.height then some (blockedRow b w.id w.record s)
  else runRow b w.id w.record s (w.observations s)

def advance (b : Block) (waiting : Bool) (w : Work) (row : RowResult) : Bool :=
  waiting || (due w.record b.height && row.outcome == .skipped)

def runRowsFrom (b : Block) (waiting : Bool) (s : Store) : List Work → Option Store
  | [] => some s
  | w :: ws => do
    let row ← stepRow b waiting s w
    runRowsFrom b (advance b waiting w row) row.store ws

def runRows (b : Block) (s : Store) := runRowsFrom b false s

/-- Final release support is recomputed after all rows. Output and retirement are the
two remaining fallible operations on this staged World. -/
structure FinalChecks where
  support : Support
  output : Bool
  retirement : Bool

def canCommit (x : FinalChecks) : Bool :=
  x.support == .supported && x.output && x.retirement

def runBlock (catalogOk : Bool) (b : Block) (s : Store) (ws : List Work)
    (finish : Store → FinalChecks) : Option Store := do
  if !catalogOk then none else
    let t ← runRows b s ws
    if canCommit (finish t) then some t else none

/-- `check_attestation` under its production caller. The attestation names no committee. -/
def admits (verify : Attestation → Bool) (committee : List Nat)
    (r : Record) (id : Nat) (a : Attestation) : Bool :=
  r.status == .scheduled && !(((((a.changeSet != id) || (a.predecessor != r.changeSet.predecessor)) || (a.successor != r.changeSet.successor)) || (a.network != r.changeSet.network)) || (a.root != r.changeSet.root)) &&
    committee.contains a.validator && validWindow r.changeSet.effective r.window &&
    covers a id r.changeSet.effective (r.changeSet.effective + r.window) &&
    noRegression a r.attestations && verify a

/-- The result of slice::binary_search_by, with the production comparator on validator keys. -/
inductive Search | found (index : Nat) | vacant (index : Nat)

def recordAt (xs : List Attestation) (a : Attestation) : Search → List Attestation
  | .found i => xs.set i a
  | .vacant i => xs.insertIdx i a

structure Submission where
  records : Nat → Option Record
  event : Nat × Nat

/-- Submit against the exact signed ID, producing a row and event together. All failures
leave the transaction without a published attestation. -/
def submit (verify : Attestation → Bool) (s : State)
    (a : Attestation) (search : Search) : Option Submission := do
  let r ← s.records a.changeSet
  if r.status != .scheduled || !admits verify s.committee r a.changeSet a then none
  else return ⟨Iroha.Isi.Runtime.put s.records a.changeSet
    (some {r with attestations := recordAt r.attestations a search}), (a.changeSet, a.validator)⟩

/-- Only the outcome of submission is observable here. Rust looks up the scheduled
record before asking for the carrier's validated Ready slot. Either failure yields
no publication. The caller supplies the ordered keys from that slot on success. -/
def submitAt (verify : Attestation → Bool)
    (committeeAt : Nat → Option (List Nat)) (s : State) (a : Attestation)
    (search : Search) : Option Submission := do
  let members ← committeeAt s.height
  submit verify {s with committee := members} a search

end ParliamentUpgrade.ActivationRust
