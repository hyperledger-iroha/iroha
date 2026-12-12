import ParliamentUpgrade.UpgradeHistory

/-! Generated from the production Rust items by `scripts/formal/parliament_activation_rust.py`.
The observation types give meanings to external World, encoding, crypto and native calls. -/
-- Rust: crates/iroha_data_model/src/runtime/lifecycle.rs::pub fn counts_for(
-- Rust: crates/iroha_data_model/src/runtime/lifecycle.rs::pub fn notice_elapsed(
-- Rust: crates/iroha_data_model/src/runtime/lifecycle.rs::pub fn committee_digest(
-- Rust: crates/iroha_data_model/src/runtime/lifecycle.rs::fn signing_payload(
-- Rust: crates/iroha_data_model/src/runtime/lifecycle.rs::impl SignedSupportAttestationV1
-- Rust: crates/iroha_data_model/src/runtime/lifecycle.rs::pub fn committee_supports(
-- Rust: crates/iroha_core/src/runtime/change_set.rs::pub fn ready(
-- Rust: crates/iroha_data_model/src/runtime/lifecycle.rs::pub fn apply(
-- Rust: crates/iroha_data_model/src/runtime/lifecycle.rs::fn apply_with_identities(
-- Rust: crates/iroha_core/src/runtime/change_set.rs::fn scheduled(
-- Rust: crates/iroha_core/src/runtime/change_set.rs::pub fn check_attestation(
-- Rust: crates/iroha_core/src/runtime/change_set.rs::pub fn record_attestation(
-- Rust: crates/iroha_core/src/runtime/change_set.rs::pub fn attest(
-- Rust: crates/iroha_core/src/runtime/change_set.rs::pub fn activate_due(

namespace ParliamentUpgrade.ActivationRust
open Iroha.Isi.Runtime.ChangeSets
open Upgrade (Store Block Outcome Definitions Publications)

/-- Rust's unsigned saturating addition, in the natural-number representation of u64. -/
def u64SatAdd (x y : Nat) : Nat := if x + y > 2^64 - 1 then 2^64 - 1 else x + y

def countsFor (a : Attestation) (id height committee : Nat) : Bool :=
  ((((a.changeSet == id) && (a.committee == committee)) && (decide (a.validFrom ≤ height))) && (decide (height < a.validUntil)))

def noticeElapsed (r : Record) (nowMs : Nat) : Bool :=
  ((decide (nowMs ≥ (u64SatAdd r.proposedMs r.notice.ms))) && (decide (nowMs ≥ (u64SatAdd r.approvedMs r.notice.cushion))))

def committeeSupports (verify : Attestation → Bool) (digest : Option Nat) (committee : List Nat)
    (attestations : List Attestation) (id height : Nat) : Bool :=
  match digest with
  | none => false
  | some d => committee.all fun v => attestations.any fun a =>
      (((a.validator == v) && (countsFor a id height d)) && (verify a))

def ready (verify : Attestation → Bool) (digest : Option Nat) (committee : List Nat)
    (id height nowMs : Nat) (r : Record) : Bool :=
  ((((r.status == Status.scheduled) && (r.changeSet.effective == height)) && (noticeElapsed r nowMs)) && (committeeSupports verify digest committee r.attestations id height))

def due (r : Record) (height : Nat) : Bool :=
  ((r.status == Status.scheduled) && (decide (r.changeSet.effective ≤ height)))

inductive Support | refusal | missing | supported
  deriving DecidableEq

/-- Named observations at their exact call sites in the release-specific filter. The SoraFS
flag represents the pair of returned results matching `(Ok(false), Ok(true))`. -/
inductive NativeCheck where
  | soracloud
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
  | spartanCutover
  | spartanTransition
  | parliament
  | consent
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
  n .soracloud &&
  (!n .scopeAfter || n .keyed) &&
  (!(n .scopeBefore != n .scopeAfter || (n .scopeBefore && n .scopeAfter && n .revokeBefore && !n .revokeAfter)) || n .scopeInventory) &&
  (n .rowBefore || !n .rowAfter || n .rowInventory) &&
  (n .contentBefore || !n .contentAfter || n .contentInventory) &&
  (!n .sorafsNewlyEnabled || n .sorafsInventory) &&
  (n .spartanCutover && n .spartanTransition) &&
  n .parliament &&
  n .consent &&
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
  sccpAccounting : Bool
  stranded : Option Nat
  support : Support
  native : NativeCheck → Bool
  /-- All three fallible activated-branch World writes return successfully. -/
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
  x.capacity && x.transitions && x.migration && x.sccpVerifiers && x.sccpAccounting &&
  x.stranded.isNone

/-- The callback returns true immediately for a missing definition. An encoding refusal
escapes the row before any of its writes. The supported case runs the native filter. -/
def filterRelease (x : Observations) (candidate : Option Candidate) : Option (Option Candidate) :=
  match candidate with
  | none => some none
  | some applied =>
    match x.support with
    | .refusal => none
    | .missing => some (if true then some applied else none)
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

def runRow (b : Block) (id : Nat) (r : Record) (s : Store) (x : Observations) : Option RowResult := do
  if !due r b.height then return ⟨.skipped, r, s, none⟩
  let candidate := if ready b.verify b.digest b.committee id b.height b.nowMs r then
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

/-- A retrieved row in the due worklist's lexicographic (effective height, change ID) order.
The callback result is relative to the store left by the previous row. -/
structure Work where
  id : Nat
  record : Record
  observations : Store → Observations

def runRows (b : Block) (s : Store) : List Work → Option Store
  | [] => some s
  | w :: ws => do
    let row ← runRow b w.id w.record s (w.observations s)
    runRows b row.store ws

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

/-- `check_attestation` under its production caller. Digest failure fails admission. -/
def admits (verify : Attestation → Bool) (digest : Option Nat) (committee : List Nat)
    (r : Record) (id : Nat) (a : Attestation) : Bool :=
  r.status == .scheduled && !(((((a.changeSet != id) || (a.predecessor != r.changeSet.predecessor)) || (a.successor != r.changeSet.successor)) || (a.network != r.changeSet.network)) || (a.root != r.changeSet.root)) &&
    committee.contains a.validator && digest.any (fun d =>
      a.committee == d && countsFor a id r.changeSet.effective d && verify a)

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
def submit (verify : Attestation → Bool) (digest : Option Nat) (s : State)
    (a : Attestation) (search : Search) : Option Submission := do
  let r ← s.records a.changeSet
  if r.status != .scheduled || !admits verify digest s.committee r a.changeSet a then none
  else return ⟨Iroha.Isi.Runtime.put s.records a.changeSet
    (some {r with attestations := recordAt r.attestations a search}), (a.changeSet, a.validator)⟩

end ParliamentUpgrade.ActivationRust
