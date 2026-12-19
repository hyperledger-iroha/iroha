import Sumeragi.AvailabilityBroadcast

/-!
# The lock-superseded release (§7.4 body durability)

The node driver keeps every stored body of an unapplied height, with one exception. When a
safety record of height `h` that carries the lock `L` is durable, the driver releases a stored
body `b` of height `h` if `b` is not `L`'s block, not the block of the record's TC high
PrepareQC, not a body the core still names or holds, and this node signed `b` (as proposer or
Prepare voter, with any of its keys) at no view `≥ L.view`. A body known to be unsigned can
be released even without a lock. The Rust predicate is `driver::custody::releasable`.

`Decision` describes one decision at an unapplied height. `LockChecked` requires a verified
durable PrepareQC. `Tracked` requires the signer's view bound for this block to cover its
commit-view Prepare reservation. The bound may conservatively include other reservations.
Across restart, surviving files are assigned an unknown maximal view. For a previously
deleted and reacquired file, applying the same result to its earlier signatures requires
the tracking hypothesis at the new decision.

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

end Sumeragi.BodyRetention
