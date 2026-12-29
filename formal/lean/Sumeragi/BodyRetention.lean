import Sumeragi.AvailabilityBroadcast

/-!
# The lock-superseded release (§7.4 body durability)

This module models the lock branch of early release. When a
safety record of height `h` that carries the lock `L` is durable, the driver releases a stored
body `b` of height `h` if `b` is not `L`'s block, not the block of the record's TC high
PrepareQC, not a body the core still names or holds, and this node signed `b` (as proposer or
Prepare voter, with any of its keys) at no view `≥ L.view`. A body known to be unsigned can
be released even without a lock. `TimeoutExclusion.Record.canDrop` adds the
TC filter that `driver::custody::BodyLedger::durable` applies before `releasable`.

`Decision` describes one decision at an unapplied height. `LockChecked` requires a verified
durable PrepareQC. `Tracked` requires the signer's view bound for this block to cover its
commit-view Prepare reservation. The bound may conservatively include other reservations.
Across restart, surviving files are assigned an unknown maximal view unless
a sole authenticated safety record bounds all reservations at the same height. For a previously
deleted and reacquired file, applying the same result to its earlier signatures requires
the tracking hypothesis at the new decision.

When a key has a successor record, `FileRecordStore::load` checks the predecessor against
the receipt, syncs the write fence in the instance directory and checks again before returning
the successor. This decision still needs a verified lock and a bound covering the original
signatures. The theorem does not derive either hypothesis from the offline handover.

`committedHeldByQuorum` finds the commit-view Prepare quorum and proves its honest signers
ineligible for the lock-superseded release under those hypotheses. `liveCommittedHolder` joins this
decision with the availability model's historical durable write at one of those same honest signers
in any live quorum. Continued physical availability requires intact storage or, after apply, the
certified block store. Retrieval additionally requires service and delivery. -/

namespace Sumeragi.BodyRetention

open Sumeragi

/-- The driver's knowledge when the record carrying `lock` is durable, for one height. -/
structure Decision where
  /-- The durable record's lock: view and certified value. -/
  lock : Option (Nat × Value)
  /-- The durable record's TC high PrepareQC. -/
  tcHigh : Option (Nat × Value)
  /-- Bodies the core still names (certificates, pending apply, sync) or holds in memory. -/
  keep : Nat → Bool
  /-- An upper bound on this node's signed views for each block hash (`none`: known unsigned). -/
  signed : Nat → Option Nat

/-- Whether a certificate names the block hash `b`. -/
def names (qc : Option (Nat × Value)) (b : Nat) : Bool :=
  qc.any (fun pair => pair.2.blockHash == b)

/-- Whether the lock is above view `s`. -/
def lockAbove (lock : Option (Nat × Value)) (s : Nat) : Bool :=
  lock.any (fun pair => decide (s < pair.1))

/-- Whether the lock-superseded release (§7.4 body durability) may drop stored body `b` at `d`. -/
def releasable (d : Decision) (b : Nat) : Bool :=
  !names d.lock b && !names d.tcHigh b && !d.keep b &&
    match d.signed b with
    | none => true
    | some s => lockAbove d.lock s

variable {C : Committee} {H : History C} {v : Nat} {x : Value}

/-- The durable lock is a verified PrepareQC. -/
def LockChecked (H : History C) (d : Decision) : Prop :=
  ∀ l y, d.lock = some (l, y) → PrepareQC H l y

/-- This node's record of its Prepare signature on `x` at view `v`. -/
def Tracked (d : Decision) (v : Nat) (x : Value) : Prop :=
  ∃ s, d.signed x.blockHash = some s ∧ v ≤ s

/-- A key that signed the committed block's Prepare at the commit view never releases that
block: any lock above the commit view certifies it (`preparedAfterCommit`). -/
theorem committedRetained (rules : HonestRules H) (commit : CommitQC H v x) {d : Decision}
    (checked : LockChecked H d) (tracked : Tracked d v x) :
    releasable d x.blockHash = false := by
  obtain ⟨s, hs, above⟩ := tracked
  unfold releasable
  rw [hs]
  cases hl : d.lock with
  | none => simp [lockAbove]
  | some pair =>
    obtain ⟨l, y⟩ := pair
    by_cases lower : s < l
    · have same := preparedAfterCommit rules commit (by omega) (checked l y hl)
      subst same
      simp [names]
    · simp [lockAbove, lower]

/-- A signed body is released only under a durable lock on another block above every view at
which this node signed it. -/
theorem releaseNeedsHigherLock {d : Decision} {b s : Nat} (released : releasable d b = true)
    (signedAt : d.signed b = some s) :
    ∃ l y, d.lock = some (l, y) ∧ s < l ∧ y.blockHash ≠ b := by
  unfold releasable at released
  rw [signedAt] at released
  simp only [Bool.and_eq_true, Bool.not_eq_true'] at released
  obtain ⟨⟨⟨notLock, _⟩, _⟩, above⟩ := released
  cases hl : d.lock with
  | none => simp [lockAbove, hl] at above
  | some pair =>
    obtain ⟨l, y⟩ := pair
    simp [lockAbove, hl] at above
    simp [names, hl] at notLock
    exact ⟨l, y, rfl, above, notLock⟩

/-- A released body is never the lock's, the TC high PrepareQC's or one the core keeps. -/
theorem releaseSparesKeepSet {d : Decision} {b : Nat} (released : releasable d b = true) :
    names d.lock b = false ∧ names d.tcHigh b = false ∧ d.keep b = false := by
  unfold releasable at released
  simp only [Bool.and_eq_true, Bool.not_eq_true'] at released
  exact ⟨released.1.1.1, released.1.1.2, released.1.2⟩

/-- The Prepare quorum behind a CommitQC contains only commit-view Prepare signers. Every honest
member with a checked lock and tracked vote is ineligible for the lock-superseded release. -/
theorem committedHeldByQuorum (rules : HonestRules H) (commit : CommitQC H v x)
    (decision : Nat → Decision) (checked : ∀ p, C.Honest p → LockChecked H (decision p))
    (tracks : ∀ p, C.Honest p → ∀ t, H.events p t = .prepare v x → Tracked (decision p) v x) :
    ∃ Q : Quorum C, (∀ p ∈ Q, ∃ t, H.events p t = .prepare v x) ∧
      ∀ p ∈ Q, C.Honest p → releasable (decision p) x.blockHash = false := by
  obtain ⟨Q, signed⟩ := commit.honestPrepare rules
  refine ⟨Q, signed, fun p member honest => ?_⟩
  obtain ⟨t, ht⟩ := signed p member
  exact committedRetained rules commit (checked p honest) (tracks p honest t ht)

open Availability.Broadcast in
/-- Some honest member of any live quorum stored the committed block by the exposure of its Prepare
signature, and the lock-superseded release cannot drop that block at its supplied decision. -/
theorem liveCommittedHolder (rules : HonestRules H) (commit : CommitQC H v x)
    {log : Persistence} (gate : PrepareGate H log) (live : Quorum C)
    (decision : Nat → Decision) (checked : ∀ p, C.Honest p → LockChecked H (decision p))
    (tracks : ∀ p, C.Honest p → ∀ t, H.events p t = .prepare v x → Tracked (decision p) v x) :
    ∃ p, p ∈ live ∧ C.Honest p ∧ HadCustody log p x.blockHash ∧
      releasable (decision p) x.blockHash = false := by
  obtain ⟨Q, signed, retained⟩ := committedHeldByQuorum rules commit decision checked tracks
  obtain ⟨p, signer, member, honest⟩ := Q.honestIntersection live
  obtain ⟨t, vote⟩ := signed p signer
  obtain ⟨i, body, prior⟩ := gate.storeBeforeRecord honest vote
  exact ⟨p, member, honest, ⟨t, i, body, Nat.le_trans prior (gate.releaseAfterRecord honest vote)⟩,
    retained p signer honest⟩

/-- §15 Q2. A timeout certificate excludes every commit *at or below* its
view except the exact value (including result) of its checked high PrepareQC,
and that commit must be at or below that PrepareQC. No claim about delayed
PrepareQCs, future re-proposals, or their availability follows. -/
theorem priorCommitRequiresSameHigh (rules : HonestRules H) {e : Nat}
    (tc : TimeoutCert H e) (commit : CommitQC H v x) (prior : v ≤ e) :
    ∃ u, tc.high = some (u, x) ∧ v ≤ u ∧ u ≤ e := by
  obtain ⟨u, y, high, lower, upper, qc⟩ := tc.seesCommit rules commit prior
  have same := preparedAfterCommit rules commit lower qc
  exact ⟨u, same.symm ▸ high, lower, upper⟩

/-- In particular a verified empty-high TC excludes all prior CommitQCs,
independently of the order in which the certificates were received. -/
theorem emptyHighExcludesPriorCommit (rules : HonestRules H) {e : Nat}
    (tc : TimeoutCert H e) (empty : tc.high = none) (prior : v ≤ e) :
    ¬ CommitQC H v x := by
  intro commit
  obtain ⟨u, high, _, _⟩ := priorCommitRequiresSameHigh rules tc commit prior
  rw [empty] at high
  contradiction

/-- A successful fresh admission leaves the entire entry reserve available
before the next admission, even for tiny records. This complements the byte
check and makes no assumption about the views of restored files. -/
theorem freshAdmissionLeavesSlots {held capacity reserve : Nat}
    (admitted : held < capacity - reserve) :
    held + 1 + reserve ≤ capacity := by
  omega

/-- §7.4 Keys. The log here is the projection of valid installation entries
for one instance under the store lock. Natural numbers denote distinct keys.
The seen set starts with every explicitly supplied key, including retirees.
Each new key causes a real record read, even if its record is absent. -/
def omittedKeys (seen : List Nat) : List Nat → List Nat
  | [] => []
  | k :: rest =>
    if k ∈ seen then omittedKeys seen rest
    else k :: omittedKeys (k :: seen) rest

/-- Exactly one additional record slot per omitted distinct key, independent
of duplicate installations and of records for other instances. -/
theorem omittedKeysExact (seen log : List Nat) :
    (omittedKeys seen log).Nodup ∧
    ∀ k, k ∈ omittedKeys seen log ↔ k ∉ seen ∧ k ∈ log := by
  induction log generalizing seen with
  | nil => simp [omittedKeys]
  | cons x xs ih =>
    rw [omittedKeys]
    split
    · obtain ⟨unique, mem⟩ := ih seen
      exact ⟨unique, fun k => by rw [mem, List.mem_cons]; grind⟩
    · obtain ⟨unique, mem⟩ := ih (x :: seen)
      constructor
      · exact List.nodup_cons.mpr ⟨by simp [mem], unique⟩
      · intro k
        simp only [List.mem_cons, mem]
        grind

/-- The flag is true for a retired key. A failed read stops installation
before this inventory can enter Core. -/
def installedKeys (configured : List (Nat × Bool)) (log : List Nat) :=
  configured ++ (omittedKeys (configured.map Prod.fst) log).map (fun k => (k, true))

/-- Discovery cannot change the actors eligible for signing. -/
theorem installedSignersUnchanged (configured : List (Nat × Bool)) (log : List Nat) :
    (installedKeys configured log).filter (fun entry => !entry.2) =
      configured.filter (fun entry => !entry.2) := by
  simp [installedKeys, List.filter_map]

/-- A distinct same-instance installation rules out the driver's single-key
ceiling even if the historical file has been lost. -/
theorem omittedKeyDisablesCeiling {active historical : Nat} {log : List Nat}
    (logged : historical ∈ log) (different : historical ≠ active) :
    1 < (installedKeys [(active, false)] log).length := by
  have present := ((omittedKeysExact [active] log).2 historical).mpr
    ⟨by simpa using different, logged⟩
  have positive := List.length_pos_of_mem present
  simp [installedKeys]
  omega

/-- With only one signing key and intact monotone reservation history,
the last proposal and Prepare views bound every earlier reservation, even
when startup later routes a higher reservation before inventory attachment.
A failed attempt still belongs to its kind's history. -/
theorem restoredCeilingTracks {proposal prepare routed : Nat} {d : Decision}
    (covered : v ≤ proposal ∨ v ≤ prepare)
    (stored : d.signed x.blockHash = some (max routed (max proposal prepare))) :
    Tracked d v x := by
  exact ⟨_, stored, by omega⟩

/-- In particular a committed body remains ineligible for release after
a sole-key restart when the latest Prepare reservation covers that vote.
The later lock still has to pass full certificate verification. -/
theorem restoredCommitRetained (rules : HonestRules H) (commit : CommitQC H v x)
    {d : Decision} (checked : LockChecked H d) {proposal prepare routed : Nat}
    (covered : v ≤ prepare)
    (stored : d.signed x.blockHash = some (max routed (max proposal prepare))) :
    releasable d x.blockHash = false :=
  committedRetained rules commit checked (restoredCeilingTracks (.inr covered) stored)

open Availability.Broadcast in
/-- F40. Replay recovers an existing exact quorum of original signed
messages in one authenticated context. Any same-view PrepareQC agrees,
including one nested in a later timeout. Until a higher lock exists the
original honest signer in a live quorum cannot release the prepared body
at any decision with a tracked reservation. -/
theorem replayPrepareHolder (rules : HonestRules H) {log : Persistence}
    (gate : PrepareGate H log) (pool live : Quorum C)
    (original : ∀ p ∈ pool, ∃ t, H.events p t = .prepare v x)
    (decision : Nat → Decision)
    (tracks : ∀ p ∈ pool, C.Honest p → Tracked (decision p) v x)
    (noHigher : ∀ p ∈ pool, C.Honest p → ∀ u y,
      (decision p).lock = some (u, y) → u ≤ v) :
    PrepareQC H v x ∧ (∀ y, PrepareQC H v y → x = y) ∧
      ∃ p, p ∈ live ∧ C.Honest p ∧ HadCustody log p x.blockHash ∧
        releasable (decision p) x.blockHash = false := by
  have qc : PrepareQC H v x := ⟨pool, original⟩
  obtain ⟨p, hp, hl, honest⟩ := pool.honestIntersection live
  obtain ⟨t, vote⟩ := original p hp
  obtain ⟨i, body, prior⟩ := gate.storeBeforeRecord honest vote
  refine ⟨qc, fun _ other => prepareAgreement rules qc other, p, hl, honest,
    ⟨t, i, body, Nat.le_trans prior (gate.releaseAfterRecord honest vote)⟩, ?_⟩
  obtain ⟨s, signed, bound⟩ := tracks p hp honest
  cases h : releasable (decision p) x.blockHash with
  | false => rfl
  | true =>
    obtain ⟨u, y, lock, higher, _⟩ := releaseNeedsHigherLock h signed
    have := noHigher p hp honest u y lock
    omega

/-- Explicit finite cells, independent of the number of failed views:
six live pools, at most two exact replay quorums and one dispatched write.
The driver cell is separate from the Core footprint. The second view can be
absent, in particular for a committee with no fault allowance. -/
theorem replaySlotsBound {f n pooled replay dispatched : Nat}
    (size : n = 3 * f + 1) (legal : f ≤ 10)
    (live : pooled ≤ 6 * n) (frozen : replay ≤ 2 * (n - f)) (writing : dispatched ≤ 1) :
    pooled + replay ≤ 8 * n ∧ replay + dispatched ≤ 43 ∧
      pooled + replay + dispatched ≤ 229 := by
  omega

/-- Exact last Prepare bytes in the active R4 file. The context identifies
one instance, epoch, height, signer key and seat. -/
structure StoredPrepare where
  context : Nat
  view : Nat
  value : Value
  signature : List Nat

/-- A confirmed directory entry, an unchanged authenticated tip, and the
active unlocked R4 context are independent prerequisites. Signature and
inventory checks remain explicit inputs. Old RAM never supplies a candidate. -/
structure Recovery where
  synced : Bool
  activeR4 : Bool
  noLock : Bool
  context : Nat
  record : Option StoredPrepare
  verified : StoredPrepare → Bool
  held : Nat → Bool

def recovered (r : Recovery) : Option StoredPrepare :=
  r.record.filter fun a =>
    r.synced && r.activeR4 && r.noLock && r.context == a.context &&
    r.verified a && r.held a.value.blockHash

/-- No later watermark, absent file or replacement, unsigned reservation,
unverified signature or stale RAM vote can supply the recovered value. -/
theorem recoveredExact {r : Recovery} {a : StoredPrepare} (restored : recovered r = some a) :
    r.record = some a ∧ r.synced ∧ r.activeR4 ∧ r.noLock ∧ r.context = a.context ∧
      r.verified a ∧ r.held a.value.blockHash := by
  unfold recovered at restored
  cases h : r.record <;> simp [h, Option.filter] at restored
  grind

/-- Restoring a common quorum of authenticated, previously signed votes
preserves same-view uniqueness. The history premise is signature provenance
for the exact file and actor, never an inference from a timeout or a watermark. -/
theorem recoveredAgreement (rules : HonestRules H) (pool : Quorum C)
    (r : Nat → Recovery) (a : Nat → StoredPrepare)
    (found : ∀ p ∈ pool, recovered (r p) = some (a p))
    (same : ∀ p ∈ pool, (a p).view = v ∧ (a p).value = x)
    (origin : ∀ p ∈ pool, (r p).record = some (a p) → (r p).synced →
      (r p).activeR4 → (r p).context = (a p).context → (r p).verified (a p) →
      ∃ t, H.events p t = .prepare (a p).view (a p).value) :
    PrepareQC H v x ∧ (∀ y, PrepareQC H v y → x = y) ∧
      ∀ p ∈ pool, (r p).held x.blockHash := by
  have qc : PrepareQC H v x := by
    refine ⟨pool, ?_⟩
    intro p hp
    obtain ⟨file, synced, active, _, context, verified, _⟩ := recoveredExact (found p hp)
    obtain ⟨t, signed⟩ := origin p hp file synced active context verified
    rw [(same p hp).1, (same p hp).2] at signed
    exact ⟨t, signed⟩
  refine ⟨qc, fun _ other => prepareAgreement rules qc other, ?_⟩
  intro p hp
  obtain ⟨_, _, _, _, _, _, held⟩ := recoveredExact (found p hp)
  rwa [(same p hp).2] at held

end Sumeragi.BodyRetention
