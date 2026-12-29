import Amx.RelayDelivery

/-! Reopening an existing ordinary carrier slot, including an interrupted replacement of its
named file. Each step holds the cooperative writer lock. A signature, native checkpoint
import and exact byte-digest comparison stand for successful checks using the original
key/trust and collision-resistant hashes. The cut model uses same-directory Unix rename.
It distinguishes a process exit from loss of unsynced directory metadata. Its persistence
assumption is atomic old-or-new replacement of an existing previously durable file,
and durability after successful file and directory sync. Media loss and hostile rollback
are outside those assumptions. The native step gates the attempt before inventory.
RelayHistoricalHandoff.publication_gate models this shared check.

An expiry read projects the locally signed deadline and the certified checkpoint's
height, block time and signature lookup. It carries no unverified locator. The link
to the original wire, uninterrupted prior walk and admission law are explicit
AuthenticatedExpiry hypotheses in the non-inclusion theorem. -/

-- Rust: crates/irohad/src/amx_relay/pending_custody.rs::pub(super) fn open(
-- Rust: crates/irohad/src/amx_relay/pending_custody.rs::fn read_body(
-- Rust: crates/irohad/src/amx_relay/pending_custody.rs::fn recorded(
-- Rust: crates/irohad/src/amx_relay/pending_custody.rs::fn import(
-- Rust: crates/irohad/src/amx_relay/pending_custody.rs::fn shape(
-- Rust: crates/irohad/src/amx_relay/pending_custody.rs::pub(super) fn load(
-- Rust: crates/irohad/src/amx_relay/pending_custody.rs::fn inventory(
-- Rust: crates/irohad/src/amx_relay/pending_custody.rs::pub(super) fn compare_and_publish(
-- Rust: crates/irohad/src/amx_relay/pending_custody.rs::pub(super) fn bind_signed_identity(
-- Rust: crates/irohad/src/amx_relay/pending_custody.rs::pub(super) fn rebind_after_durable_rejected_attempt(
-- Rust: crates/irohad/src/amx_relay/pending_custody.rs::pub(super) fn rebind_after_durable_expiry(
-- Rust: crates/irohad/src/amx_relay/pending_custody.rs::fn publish_body(
-- Rust: crates/irohad/src/amx_relay/ledger.rs::fn decode_checked(
-- Rust: crates/irohad/src/amx_relay/ledger.rs::fn verify_step(
-- Rust: crates/irohad/src/amx_relay/ledger.rs::async fn advance_native(
-- Rust: crates/irohad/src/amx_relay/ledger.rs::async fn carrier_block(
-- Rust: crates/irohad/src/amx_relay/ledger.rs::fn select_carrier_identity_native(
-- Rust: crates/irohad/src/amx_relay/ledger.rs::pub(super) fn verified_expiry(
-- Rust: crates/iroha_fs/src/unix.rs::pub(super) fn write_atomic_from_staging_observed(
-- Rust: crates/iroha_fs/src/unix.rs::pub(super) fn reconcile_atomic_staging(

namespace Amx.RelayRestart

open RelayDelivery (Identity Cursor Plan Archive ExpiryRead AuthenticatedExpiry evidence extend)

/-- The original route tuple, pending slot key and native verifier trust tuple are atoms.
The slot includes the original source plan and the instruction digest. -/
structure Owner where
  route : Nat
  slot : Nat
  trust : Nat
  deriving DecidableEq

inductive Tag where
  | reserved
  | signed (id : Identity)
  | carrier (id : Identity) (target : Nat)
  | expired (id : Identity) (read : ExpiryRead)
  deriving DecidableEq

structure Frame where
  trust : Nat
  height : Nat
  verified : Bool
  deriving DecidableEq

structure Envelope where
  route : Nat
  slot : Nat
  tag : Tag
  checkpoint : Option Frame
  signatureOK : Bool
  /-- Distinguishes exact stored encodings of identical authenticated contents. -/
  encoding : Nat
  deriving DecidableEq

inductive Saved where
  | reserved
  | signed (id : Identity)
  | carrier (id : Identity) (cursor : Cursor)
  | expired (id : Identity) (read : ExpiryRead)
  deriving DecidableEq

/-- Full reopening checks the locally signed route/slot, native import, original trust,
and the progress/checkpoint shape. Every input denotes an existing named file. -/
def load (o : Owner) (e : Envelope) : Option Saved := do
  guard (e.signatureOK && e.route == o.route && e.slot == o.slot)
  match e.tag, e.checkpoint with
  | .reserved, none => some .reserved
  | .signed id, none => some (.signed id)
  | .carrier id t, some f =>
    guard (f.verified && f.trust == o.trust && decide (1 ≤ f.height ∧ 2 ≤ t ∧ f.height ≤ t))
    return .carrier id ⟨t, f.height⟩
  | .expired id read, some f =>
    if f.verified && f.trust == o.trust && f.height == read.inspected &&
        read.permits id read.inspected then some (.expired id read) else none
  | _, _ => none

private def pack (o : Owner) (s : Saved) : Envelope :=
  match s with
  | .reserved => ⟨o.route, o.slot, .reserved, none, true, 0⟩
  | .signed id => ⟨o.route, o.slot, .signed id, none, true, 0⟩
  | .carrier id c =>
    ⟨o.route, o.slot, .carrier id c.target, some ⟨o.trust, c.tip, true⟩, true, 0⟩
  | .expired id read =>
    ⟨o.route, o.slot, .expired id read, some ⟨o.trust, read.inspected, true⟩, true, 0⟩

def Valid : Saved → Prop
  | .carrier _ c => 1 ≤ c.tip ∧ 2 ≤ c.target ∧ c.tip ≤ c.target
  | .expired id read => read.permits id read.inspected = true
  | _ => True

private theorem load_pack {o s} (ok : Valid s) : load o (pack o s) = some s := by
  cases s with
  | reserved => simp [load, pack, guard]
  | signed => simp [load, pack, guard]
  | carrier id c =>
    cases c
    unfold Valid at ok
    simp [load, pack, guard, ok]
  | expired id read =>
    unfold Valid at ok
    simp [load, pack, guard, ok]

theorem imported_frontier {o e id c} (ok : load o e = some (.carrier id c)) :
    e.signatureOK = true ∧ e.route = o.route ∧ e.slot = o.slot ∧
    e.tag = .carrier id c.target ∧ e.checkpoint = some ⟨o.trust, c.tip, true⟩ ∧
    Valid (.carrier id c) := by
  unfold load at ok
  by_cases bh : (e.signatureOK && e.route == o.route && e.slot == o.slot) = true
  · simp [bh, guard] at ok
    simp only [Bool.and_eq_true, beq_iff_eq] at bh
    cases ht : e.tag <;> cases hf : e.checkpoint <;> simp [ht, hf] at ok
    next old target frame =>
      by_cases fh : (frame.verified = true ∧ frame.trust = o.trust) ∧
          1 ≤ frame.height ∧ 2 ≤ target ∧ frame.height ≤ target
      · simp [fh] at ok
        cases frame
        cases c
        simp_all [Valid]
      · simp [fh] at ok
        contradiction
    all_goals split at ok <;> contradiction
  · simp [bh, guard] at ok
    contradiction

/-- The authenticated deadline is checked again at the imported checkpoint.
A valid route signature by itself cannot authorize a retry. -/
theorem imported_expiry {o e id read} (ok : load o e = some (.expired id read)) :
    read.permits id read.inspected = true := by
  unfold load at ok
  by_cases bh : (e.signatureOK && e.route == o.route && e.slot == o.slot) = true
  · simp [bh, guard] at ok
    cases ht : e.tag <;> cases hf : e.checkpoint <;> simp [ht, hf] at ok
    · split at ok <;> cases ok
    · obtain ⟨⟨_, permitted⟩, rfl, rfl⟩ := ok
      exact permitted
  · simp [bh, guard] at ok
    contradiction

/-- The temporary file can contain just the first write, the whole record, or a synced
whole record. Only the destination filename is passed to read_body/load. -/
inductive Temporary where
  | empty | headWritten | whole | synced
  deriving DecidableEq

structure Directory where
  named : Envelope
  temporary : Option (Temporary × Envelope)

inductive Cut where
  | beforeCreate | afterCreate | afterHead | afterTail | afterFileSync
  | afterRename | afterDirectorySync
  deriving DecidableEq

/-- A process exit preserves the rename. Following a system crash in the unsynced
rename window, the filesystem may expose either directory mapping. -/
inductive Restart where
  | process | system (renameSurvived : Bool)
  deriving DecidableEq

def published : Cut → Restart → Bool
  | .afterDirectorySync, _ | .afterRename, .process => true
  | .afterRename, .system survives => survives
  | _, _ => false

def atCut (old candidate : Envelope) (cut : Cut) (restart : Restart) : Directory :=
  let temp := match cut with
    | .afterCreate => some Temporary.empty
    | .afterHead => some .headWritten
    | .afterTail => some .whole
    | .afterFileSync => some .synced
    | .afterRename => if published cut restart then none else some .synced
    | _ => none
  ⟨if published cut restart then candidate else old, temp.map (·, candidate)⟩

/-- Successful bounded staging reconciliation removes the single validated private
temporary under the lock. An unsafe or unavailable inventory refuses the visit. -/
def reconcile (inventoryOK : Bool) (d : Directory) : Option Directory :=
  if inventoryOK then some {d with temporary := none} else none

def reopen (o : Owner) (d : Directory) : Option Saved := load o d.named

theorem restart_selects_named (o : Owner) (old candidate : Envelope) (cut : Cut) (r : Restart) :
    let d := atCut old candidate cut r
    (reconcile true d).map (reopen o) =
      some (if published cut r then load o candidate else load o old) ∧
    (reconcile true d).bind Directory.temporary = none := by
  cases kept : published cut r <;> simp [reconcile, reopen, atCut, kept]

/-- The caller supplies a journal-selected identity. Replacement admission additionally
requires the original workflow's signing and retry gates (RelayDelivery.mayReplace).
This is the native custody gate used when binding that durable journal selection. -/
inductive Action where
  | select (journalId : Identity)
  | advance (journalId : Identity) (effectiveHeight : Nat)
  | expire (read : ExpiryRead)
  deriving DecidableEq

def frontier : Saved → Option (Identity × Cursor)
  | .reserved => none
  | .signed id => some (id, ⟨0,0⟩)
  | .carrier id c => some (id,c)
  | .expired .. => none

private def select (p : Plan) (a : Archive) (id : Identity) : Saved → Option Saved
  | .reserved => some (.signed id)
  | .signed old => if old = id then some (.signed old) else none
  | .carrier old c =>
    if old = id then some (.carrier old c)
    else if c.tip = c.target ∧ evidence p a c.tip old = some false then some (.signed id)
    else none
  | .expired old read =>
    if old = id then some (.expired old read)
    else if id.signedHash = id.entryHash then some (.signed id) else none

def propose (p : Plan) (a : Archive) (old : Saved) : Action → Option Saved
  | .select id => select p a id old
  | .expire read =>
    match old with
    | .carrier original c =>
      if (read.inspected = c.tip ∨ read.inspected = c.tip + 1) ∧
          read.permits original read.inspected = true then some (.expired original read)
      else none
    | _ => none
  | .advance id h => do
    let (original, c) ← frontier old
    guard (id == original && decide (2 ≤ h ∧ h < 2^64))
    return .carrier original (extend c h)

/-- A verified step can discover the carrier before the locator's hint. The
checkpoint then names this exact height. In both cases its effective target
is an admissible advance of the original identity, including after a rewind. -/
theorem propose_checkpoint (p : Plan) (a : Archive) {old id c hint}
    (saved : frontier old = some (id, c)) (lo : 2 ≤ hint) (hi : hint < 2^64) :
    let next := RelayDelivery.checkpoint a id hint (extend c hint).tip
    2 ≤ next.target ∧ next.target ≤ hint ∧
      propose p a old (.advance id next.target) = some (.carrier id next) := by
  dsimp only
  unfold RelayDelivery.checkpoint
  split
  next hit =>
    have step : (extend c hint).tip = c.tip + 1 := by
      rcases Nat.lt_trichotomy c.tip hint with lt | eq | gt
      · simp [extend, lt, Nat.ne_of_lt lt]
      · simp [extend, eq] at hit
      · simp [extend, Nat.ne_of_gt gt, Nat.not_lt_of_ge (Nat.le_of_lt gt)] at hit
    have lower := hit.1
    have earlier := hit.2.1
    rw [step] at lower earlier ⊢
    have fits := Nat.lt_trans earlier hi
    exact ⟨lower, Nat.le_of_lt earlier, by simp [propose, saved, guard, lower, fits, extend]⟩
  next => exact ⟨lo, Nat.le_refl _, by simp [propose, saved, guard, lo, hi, extend]⟩

/-- The expected digest names the exact stored representation, including its storage
encoding. The read and final comparison here occur with an unchanged lock and quota.
Failure of a native proof read/export or signature is a refused attempt before writing. -/
def prepare (o : Owner) (p : Plan) (a : Archive) (expected named : Envelope)
    (act : Action) : Option Envelope := do
  guard (expected == named)
  let previous ← load o named
  let next ← propose p a previous act
  if previous = next then return named else return pack o next

theorem stale_comparison_refuses {expected named : Envelope} (stale : expected ≠ named)
    (o p a act) : prepare o p a expected named act = none := by simp [prepare, stale, guard]

theorem reopened_replacement_requires_rejection {o p a expected named old c id candidate}
    (oldFile : load o named = some (.carrier old c)) (distinct : old ≠ id)
    (ready : prepare o p a expected named (.select id) = some candidate) :
    expected = named ∧ c.tip = c.target ∧ evidence p a c.tip old = some false ∧
      load o candidate = some (.signed id) := by
  by_cases eq : expected = named
  · simp [prepare, eq, oldFile, propose, select, distinct, guard] at ready
    split at ready
    next gate =>
      simp at ready
      subst candidate
      exact ⟨eq, gate.1, gate.2, load_pack trivial⟩
    next => simp at ready
  · simp [prepare, eq, guard] at ready
    contradiction

/-- An expiry publication keeps the same identity at the current checkpoint or
its direct successor. No equality to the untrusted target is needed. -/
theorem expiry_publication {o p a named old c candidate} (proof : AuthenticatedExpiry a)
    (oldFile : load o named = some (.carrier old c))
    (ready : prepare o p a named named (.expire proof.read) = some candidate) :
    (proof.read.inspected = c.tip ∨ proof.read.inspected = c.tip + 1) ∧
      (∀ h, ¬ RelayDelivery.Occurs a old.signedHash h) ∧
      load o candidate = some (.expired old proof.read) := by
  simp [prepare, oldFile, propose, guard] at ready
  split at ready
  next gate =>
    simp at ready
    subst candidate
    exact ⟨gate.1, RelayDelivery.expiry_excludes_occurrence proof gate.2, load_pack gate.2⟩
  next => simp at ready

/-- Rebinding a durably expired checkpoint is a separate compare-and-publish.
This theorem assumes the signed local record originates in the authenticated walk. -/
theorem reopened_expiry_requires_absence {o p a expected named old id candidate}
    (proof : AuthenticatedExpiry a)
    (oldFile : load o named = some (.expired old proof.read)) (distinct : old ≠ id)
    (ready : prepare o p a expected named (.select id) = some candidate) :
    expected = named ∧ id.signedHash = id.entryHash ∧
      (∀ h, ¬ RelayDelivery.Occurs a old.signedHash h) ∧ load o candidate = some (.signed id) := by
  have absent := RelayDelivery.expiry_excludes_occurrence proof (imported_expiry oldFile)
  by_cases eq : expected = named
  · simp [prepare, eq, oldFile, propose, select, distinct, guard] at ready
    split at ready
    next gate =>
      simp at ready
      subst candidate
      exact ⟨eq, gate, absent, load_pack trivial⟩
    next => simp at ready
  · simp [prepare, eq, guard] at ready
    contradiction

/-- A valid partially authenticated prefix can move backwards only when its locator
changes. Advancing the same locator preserves the identity and the saved floor. -/
theorem stable_target_floor {p a id c next h} (valid : Valid (.carrier id c))
    (same : c.target = h)
    (ok : propose p a (.carrier id c) (.advance id h) = some next) :
    ∃ c', next = .carrier id c' ∧ c'.target = h ∧ c.tip ≤ c'.tip := by
  by_cases fits : 2 ≤ h ∧ h < 2^64
  · simp [propose, frontier, fits, guard] at ok
    refine ⟨_, ok.symm, rfl, ?_⟩
    have bound := valid.2.2
    simp only [extend]
    repeat' split
    all_goals omega
  · simp [propose, frontier, fits, guard] at ok
    contradiction

/-- A visit starts by reloading the current record. A successful native proof/export and
a valid staging inventory are the service assumptions. An interruption of the attempt
takes effect at the given cut; the following visit uses the reconciled named record. -/
def visit (o : Owner) (p : Plan) (a : Archive) (id : Identity) (h : Nat) (named : Envelope)
    (interruption : Cut × Restart) : Option Envelope := do
  let next ← prepare o p a named named (.advance id h)
  let recovered ← reconcile true (atCut named next interruption.1 interruption.2)
  return recovered.named

def visits (o : Owner) (p : Plan) (a : Archive) (id : Identity) (h : Nat) :
    Envelope → List (Cut × Restart) → Option Envelope
  | named, [] => some named
  | named, event :: tail => do
    let next ← visit o p a id h named event
    visits o p a id h next tail

def retained (events : List (Cut × Restart)) : Nat :=
  (events.filter fun e => published e.1 e.2).length

/-- A fresh signed identity has zero authenticated blocks. A recovered prefix for a
stable locator records exactly the number of original blocks already authenticated. -/
def atHeight (id : Identity) (h k : Nat) : Saved :=
  if k = 0 then .signed id else .carrier id ⟨h,k⟩

private theorem height_valid {id h k} (lo : 2 ≤ h) (le : k ≤ h) : Valid (atHeight id h k) := by
  unfold atHeight
  split
  · trivial
  · simp only [Valid]
    omega

private theorem advance_height {p a id h k} (lo : 2 ≤ h) (hi : h < 2^64) (le : k ≤ h) :
    propose p a (atHeight id h k) (.advance id h) = some (atHeight id h (min h (k+1))) := by
  have fits := And.intro lo hi
  have pos : min h (k+1) ≠ 0 := by omega
  by_cases zero : k = 0
  · subst k
    have one : min h 1 = 1 := by omega
    simp [atHeight, propose, frontier, extend, lo, hi, guard, one, Nat.ne_of_lt (by omega : 0 < h),
      (by omega : 0 < h)]
  · by_cases endOfWalk : k = h
    · subst k
      simp [atHeight, propose, frontier, extend, guard, zero, lo, hi]
    · have lt : k < h := by omega
      have next : min h (k+1) = k+1 := by omega
      simp [atHeight, propose, frontier, extend, guard, zero, lo, hi, endOfWalk, lt, next]

private theorem prepare_loaded {o p a act named prev next}
    (old : load o named = some prev) (advance : propose p a prev act = some next)
    (valid : Valid next) :
    ∃ candidate, prepare o p a named named act = some candidate ∧ load o candidate = some next := by
  by_cases same : prev = next
  · subst next
    exact ⟨named, by simp [prepare, guard, old, advance], old⟩
  · exact ⟨pack o next, by simp [prepare, guard, old, advance, same], load_pack valid⟩

private theorem visit_height {o p a id h k named} (lo : 2 ≤ h) (hi : h < 2^64) (le : k ≤ h)
    (loaded : load o named = some (atHeight id h k)) (event : Cut × Restart) :
    ∃ reopened, visit o p a id h named event = some reopened ∧ load o reopened =
      some (atHeight id h (if published event.1 event.2 then min h (k+1) else k)) := by
  obtain ⟨candidate, prep, imported⟩ := prepare_loaded loaded (advance_height (p := p) (a := a) lo hi le)
    (height_valid lo (Nat.min_le_left ..))
  cases outcome : published event.1 event.2
  · exact ⟨named, by simp [visit, prep, reconcile, atCut, outcome], loaded⟩
  · exact ⟨candidate, by simp [visit, prep, reconcile, atCut, outcome], imported⟩

/-- Exact progress across any finite sequence of crashes and restarts at a fixed locator.
A merely staged record contributes zero. A surviving publication contributes one until
the authenticated tip reaches the requested block. The original identity is preserved. -/
theorem restart_progress {o p a id h k named} (lo : 2 ≤ h) (hi : h < 2^64) (le : k ≤ h)
    (loaded : load o named = some (atHeight id h k)) (events : List (Cut × Restart)) :
    ∃ file, visits o p a id h named events = some file ∧
      load o file = some (atHeight id h (min h (k + retained events))) := by
  induction events generalizing k named with
  | nil =>
    exact ⟨named, rfl, by simpa [retained, Nat.min_eq_right le] using loaded⟩
  | cons event tail ih =>
    obtain ⟨next, changed, imported⟩ := visit_height (p := p) (a := a) lo hi le loaded event
    cases publishedCut : published event.1 event.2
    · simp [publishedCut] at imported
      obtain ⟨file, later, ok⟩ := ih le imported
      exact ⟨file, by simp [visits, changed, later], by simpa [retained, publishedCut] using ok⟩
    · simp [publishedCut] at imported
      obtain ⟨file, later, ok⟩ := ih (Nat.min_le_left ..) imported
      refine ⟨file, by simp [visits, changed, later], ?_⟩
      have len : retained (event :: tail) = retained tail + 1 := by simp [retained, publishedCut]
      rw [len]
      have arith : min h (k + (retained tail + 1)) = min h (min h (k+1) + retained tail) := by omega
      simpa only [arith] using ok

/-- After sufficiently many surviving services, reopening recovers the exact original
carrier and its complete tip. A certified applied result at that height then satisfies
RelayDelivery's completion guard, including for any later extension of the service log. -/
theorem restarted_carrier_ready {o p a id h k named} (lo : 2 ≤ h) (hi : h < 2^64) (le : k ≤ h)
    (loaded : load o named = some (atHeight id h k)) (events : List (Cut × Restart))
    (enough : h ≤ k + retained events) (applied : evidence p a h id = some true)
    (ordinal : Nat) :
    ∃ file c, visits o p a id h named events = some file ∧ load o file = some (.carrier id c) ∧
      RelayDelivery.AtReceipt p a { RelayDelivery.selected id ordinal with cursor := c } true := by
  obtain ⟨file,did,got⟩ := restart_progress (p := p) (a := a) lo hi le loaded events
  have nz : h ≠ 0 := by omega
  exact ⟨file, ⟨h,h⟩, did, by simpa [Nat.min_eq_left enough, atHeight, nz] using got, lo, rfl, applied⟩

/-- An interruption is recorded for every visit, including the one whose completed
directory sync survives a subsequent process or system restart. -/
def history (schedule : Nat → Cut × Restart) : Nat → List (Cut × Restart)
  | 0 => []
  | n+1 => history schedule n ++ [schedule n]

private theorem retained_succ (schedule : Nat → Cut × Restart) (n : Nat) :
    retained (history schedule (n+1)) = retained (history schedule n) +
      (if published (schedule n).1 (schedule n).2 then 1 else 0) := by
  cases yes : published (schedule n).1 (schedule n).2 <;> simp [retained, history, yes]

private theorem retained_mono (schedule : Nat → Cut × Restart) {n m : Nat} (le : n ≤ m) :
    retained (history schedule n) ≤ retained (history schedule m) := by
  induction le with
  | refl => exact Nat.le_refl _
  | step _ ih => rw [retained_succ]; omega

/-- With a stable true locator and recurrent surviving native publications, any number
of intervening process/system restarts is allowed. From some visit onward every reopened
history has reached the original applied carrier's authenticated completion guard. -/
theorem fair_restart_recovery {o p a id h k named} (lo : 2 ≤ h) (hi : h < 2^64) (le : k ≤ h)
    (loaded : load o named = some (atHeight id h k)) (schedule : Nat → Cut × Restart)
    (fair : ∀ t, ∃ u ≥ t, published (schedule u).1 (schedule u).2 = true)
    (applied : evidence p a h id = some true) (ordinal : Nat) :
    ∃ n, ∀ j ≥ n, ∃ file c, visits o p a id h named (history schedule j) = some file ∧
      load o file = some (.carrier id c) ∧
      RelayDelivery.AtReceipt p a { RelayDelivery.selected id ordinal with cursor := c } true := by
  have unbounded (needed : Nat) : ∃ n, needed ≤ retained (history schedule n) := by
    induction needed with
    | zero => exact ⟨0, Nat.zero_le _⟩
    | succ needed ih =>
      obtain ⟨n,hn⟩ := ih
      obtain ⟨u,hu,committed⟩ := fair n
      have later := retained_mono schedule hu
      exact ⟨u+1, by rw [retained_succ, if_pos committed]; omega⟩
  obtain ⟨n,enough⟩ := unbounded (h-k)
  refine ⟨n, fun j hj => restarted_carrier_ready lo hi le loaded _ ?_ applied ordinal⟩
  have later := retained_mono schedule hj
  omega

/-- Once a different journal identity has been published, an outstanding writer holding
the old file digest cannot advance or overwrite its replacement. At earlier crash cuts
the rejected old identity and its complete proof stay available for the same retry. -/
theorem interrupted_retry {o p a named old c id candidate} (cut : Cut) (r : Restart)
    (oldFile : load o named = some (.carrier old c)) (distinct : old ≠ id)
    (ready : prepare o p a named named (.select id) = some candidate) :
    let d := atCut named candidate cut r
    if published cut r then
      reopen o d = some (.signed id) ∧ ∀ act, prepare o p a named d.named act = none
    else
      reopen o d = some (.carrier old c) ∧ evidence p a c.tip old = some false := by
  obtain ⟨_, _, rejected, newFile⟩ := reopened_replacement_requires_rejection oldFile distinct ready
  have changed : named ≠ candidate := by
    intro eq
    subst candidate
    simp [oldFile] at newFile
  cases committed : published cut r
  · simp [reopen, atCut, committed, oldFile, rejected]
  · simpa [reopen, atCut, committed, newFile] using
      (fun act => stale_comparison_refuses changed o p a act)

private def owner : Owner := ⟨8,14,20⟩
private def route : Plan := ⟨3,7,5,false,11⟩
private def original : Identity := ⟨6,6⟩
private def retryId : Identity := ⟨9,9⟩
private def archive (applied : Bool) : Archive := fun height =>
  if height = 4 then [⟨true,original,some 3,7,some [5],true,true,true,applied⟩] else []

/-- Restart at a certified negative prefix before an inflated locator. A gap,
tie, signed occurrence, swapped identity or missing native checkpoint refuses. -/
theorem expiry_reopen_controls :
    let a : Archive := fun _ => []
    let before := pack owner (.carrier original ⟨9,3⟩)
    let read : ExpiryRead := ⟨6,4,11,10,false⟩
    let sealed := pack owner (.expired original read)
    prepare owner route a before before (.expire read) = some sealed ∧
    prepare owner route a before before (.expire {read with inspected := 6}) = none ∧
    prepare owner route a before before (.expire {read with signedHash := 7}) = none ∧
    load owner (pack owner (.expired original {read with certifiedTimeMs := 10})) = none ∧
    load owner (pack owner (.expired original {read with included := true})) = none ∧
    load owner {sealed with checkpoint := none} = none ∧
    load owner {sealed with checkpoint := some ⟨20,3,true⟩} = none ∧
    prepare owner route a sealed sealed (.advance original 9) = none ∧
    prepare owner route a before sealed (.select retryId) = none ∧
    prepare owner route a sealed sealed (.select original) = some sealed ∧
    prepare owner route a sealed sealed (.select retryId) = some (pack owner (.signed retryId)) :=
  by decide

/-- A hint at height seven cannot push the checkpoint past the carrier at four.
A stale compare-and-publish still fails even when the carrier was found. -/
theorem early_checkpoint_reopens :
    let before := pack owner (.carrier original ⟨7,3⟩)
    let next := RelayDelivery.checkpoint (archive true) original 7 (extend ⟨7,3⟩ 7).tip
    let advance := Action.advance original next.target
    next = ⟨4,4⟩ ∧
    (prepare owner route (archive true) before before advance).bind (load owner) =
      some (.carrier original next) ∧
    prepare owner route (archive true) {before with encoding := 1} before advance = none :=
  by decide

theorem reopen_refusals :
    let before := pack owner (.carrier original ⟨4,3⟩)
    let ready := pack owner (.carrier original ⟨4,4⟩)
    load owner {before with signatureOK := false} = none ∧
    load {owner with slot := 15} before = none ∧
    load {owner with trust := 21} before = none ∧
    load owner {before with checkpoint := some ⟨20,3,false⟩} = none ∧
    load owner {before with checkpoint := some ⟨20,5,true⟩} = none ∧
    prepare owner route (archive false) before before (.select retryId) = none ∧
    prepare owner route (archive true) ready ready (.select retryId) = none ∧
    prepare owner route (archive false) {ready with encoding := 1} ready (.select retryId) = none ∧
    prepare owner route (archive false) ready ready (.select retryId) = some (pack owner (.signed retryId)) :=
  by decide

/-- Two of the five attempted extensions survive. Neither a fully synced temporary nor
a rename lost before directory sync advances the recovered native verifier. -/
theorem interrupted_prefix_example :
    let start := pack owner (.carrier original ⟨4,1⟩)
    let events := [(Cut.afterHead, Restart.process), (.afterFileSync, .process),
                   (.afterRename, .system false), (.afterRename, .process), (.afterDirectorySync, .system false)]
    (visits owner route (archive true) original 4 start events).bind (load owner) =
      some (.carrier original ⟨4,3⟩) := by decide

end Amx.RelayRestart
