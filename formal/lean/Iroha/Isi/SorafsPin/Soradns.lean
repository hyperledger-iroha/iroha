import Iroha.Isi.SorafsPin.Common

/-!
# SoraDNS resolver directory

Directory drafts, publication, resolver revocation, release signers and the rotation policy. Builder
signatures (`verify_builder_signature`, including its canonical JSON payload) are one opaque
predicate on the record; every pointer, time, policy and membership rule is concrete. No handler
checks the submitting account: the Initial executor admits these instructions at genesis only and
never admits `SubmitDirectoryDraft`.
-/

namespace Iroha.Isi.SorafsPin.Soradns

structure Record where
  version : Nat
  createdAt : Nat
  radCount : Nat
  rootHash : Nat
  jsonSha : Nat
  previousRoot : Option Nat
  builderKey : Nat
  builderSig : Nat
  /-- Proof manifest CID and published block/time fields. -/
  rest : Nat
  deriving DecidableEq

structure Draft where
  record : Record
  carCid : Nat
  jsonSha : Nat
  builderKey : Nat
  builderSig : Nat
  submittedAt : Nat

structure Policy where
  minInterval : Nat
  maxSkew : Nat
  requireChange : Bool
  councilThreshold : Nat
  deriving DecidableEq

structure State where
  /-- Block creation time in milliseconds. -/
  nowMs : Nat
  verifies : Record → Bool
  signers : Nat → Bool
  pending : Nat → Option Draft
  records : Nat → Option Record
  history : Nat → Option Nat
  historyLen : Nat
  prevOf : Nat → Option Nat
  latest : Option Nat
  lastPublish : Option Nat
  policy : Policy
  /-- Reason and time of each current revocation. -/
  revocations : Nat → Option (Nat × Nat)

def upd {κ α : Type} [DecidableEq κ] (f : κ → α) (k : κ) (v : α) : κ → α :=
  fun k' => if k' = k then v else f k'

@[simp] theorem upd_apply {κ α : Type} [DecidableEq κ] (f : κ → α) (k j : κ) (v : α) :
    upd f k v j = if j = k then v else f j := rfl

/-- `ensure_directory_record_supported`. -/
def Record.supported (r : Record) : Bool := r.version == 1 && decide (r.radCount ≠ 0)

/-- `ensure_previous_pointer_matches`. -/
def pointerOk (latest prev : Option Nat) : Bool :=
  match latest, prev with
  | some l, some p => l == p
  | none, some _ => false
  | _, none => true

def Policy.valid (p : Policy) : Bool :=
  decide (p.minInterval ≠ 0) && decide (p.maxSkew ≠ 0) && decide (p.councilThreshold ≠ 0)

def absDiff (a b : Nat) : Nat := if a ≤ b then b - a else a - b

/-- `enforce_rotation_policy`. -/
def rotationOk (s : State) (r : Record) (id : Nat) : Bool :=
  s.policy.valid &&
  (match s.lastPublish with
    | some last => decide (s.policy.minInterval ≤ s.nowMs - last)
    | none => true) &&
  decide (absDiff r.createdAt s.nowMs ≤ s.policy.maxSkew) &&
  !(s.policy.requireChange && s.latest == some id)

structure Submission where
  record : Record
  carCid : Nat
  jsonSha : Nat
  key : Nat
  sig : Nat

def submitted (s : State) (x : Submission) : State :=
  let d : Draft := ⟨x.record, x.carCid, x.jsonSha, x.key, x.sig, s.nowMs⟩
  { s with pending := upd s.pending x.record.rootHash (some d) }

/-- `SubmitDirectoryDraft`. -/
def Submit.exec (_a : AccountId) (x : Submission) : Prog State Unit := do
  let w ← view
  require (decide (w.fam.nowMs ≤ u64Max)) .arithmetic
  require (w.fam.signers x.key) .unauthorized
  require x.record.supported .malformed
  require (x.record.jsonSha == x.jsonSha) .malformed
  require (x.record.builderKey == x.key) .malformed
  require (x.record.builderSig == x.sig) .malformed
  expectNone (w.fam.records x.record.rootHash) .alreadyExists
  expectNone (w.fam.pending x.record.rootHash) .alreadyExists
  require (pointerOk w.fam.latest x.record.previousRoot) .policy
  require (w.fam.verifies x.record) .verification
  setFam (submitted w.fam x)

structure Submit.Guards (s : State) (x : Submission) : Prop where
  time : s.nowMs ≤ u64Max
  signer : s.signers x.key = true
  supported : x.record.supported = true
  sha : x.record.jsonSha = x.jsonSha
  key : x.record.builderKey = x.key
  sig : x.record.builderSig = x.sig
  unpublished : s.records x.record.rootHash = none
  notPending : s.pending x.record.rootHash = none
  pointer : pointerOk s.latest x.record.previousRoot = true
  verified : s.verifies x.record = true

theorem Submit.exec_ok_iff (a : AccountId) (x : Submission) (w w' : World State) :
    (Submit.exec a x).run w = .ok ((), w') ↔
      Submit.Guards w.fam x ∧ w' = { w with fam := submitted w.fam x } := by
  isi_ok [Submit.exec]
  constructor
  · rintro ⟨h1, h2, h3, h4, h5, h6, h7, h8, h9, h10, h⟩
    exact ⟨⟨h1, h2, h3, h4, h5, h6, h7, h8, h9, h10⟩, h⟩
  · rintro ⟨⟨h1, h2, h3, h4, h5, h6, h7, h8, h9, h10⟩, h⟩
    exact ⟨h1, h2, h3, h4, h5, h6, h7, h8, h9, h10, h⟩

theorem Submit.exec_within (a : AccountId) (x : Submission) :
    (Submit.exec a x).Within Effects.tables := by
  unfold Submit.exec; effects

/-- A draft is signed by a key that is a release signer when it is submitted. -/
theorem Submit.authority (a : AccountId) (x : Submission) (w w' : World State)
    (h : (Submit.exec a x).run w = .ok ((), w')) :
    w.fam.signers x.record.builderKey = true ∧ w.fam.verifies x.record = true := by
  obtain ⟨g, _⟩ := (Submit.exec_ok_iff ..).1 h
  exact ⟨g.key ▸ g.signer, g.verified⟩

theorem Submit.no_replay (a b : AccountId) (x : Submission) (w w' : World State)
    (h : (Submit.exec a x).run w = .ok ((), w')) :
    ¬ ∃ v, (Submit.exec b x).run w' = .ok ((), v) := by
  obtain ⟨_, rfl⟩ := (Submit.exec_ok_iff ..).1 h
  rintro ⟨v, hv⟩
  obtain ⟨g, _⟩ := (Submit.exec_ok_iff ..).1 hv
  have := g.notPending
  simp [submitted] at this

def published (s : State) (id : Nat) (d : Draft) : State :=
  { s with
    pending := upd s.pending id none
    history := upd s.history s.historyLen (some id)
    historyLen := satAdd u64Max s.historyLen 1
    prevOf := match s.latest with | some p => upd s.prevOf id (some p) | none => s.prevOf
    records := upd s.records id (some d.record)
    latest := some id
    lastPublish := some s.nowMs }

/-- `PublishDirectory`. The pending entry is removed before the checks; an error drops the removal
with the rest of the overlay. -/
def Publish.exec (_a : AccountId) (id : Nat) (expectedPrev : Option Nat) : Prog State Unit := do
  let w ← view
  require (decide (w.fam.nowMs ≤ u64Max)) .arithmetic
  let d ← expect (w.fam.pending id) .notFound
  modifyFam (fun s => { s with pending := upd s.pending id none })
  require d.record.supported .malformed
  require (pointerOk w.fam.latest d.record.previousRoot) .policy
  require (expectedPrev.isNone || w.fam.latest == expectedPrev) .policy
  require (w.fam.verifies d.record) .verification
  require (rotationOk w.fam d.record id) .policy
  require (!(d.record.previousRoot.isNone && w.fam.latest.isSome)) .policy
  setFam (published w.fam id d)

structure Publish.Guards (s : State) (id : Nat) (expectedPrev : Option Nat) (d : Draft) :
    Prop where
  time : s.nowMs ≤ u64Max
  pending : s.pending id = some d
  supported : d.record.supported = true
  pointer : pointerOk s.latest d.record.previousRoot = true
  expected : expectedPrev = none ∨ s.latest = expectedPrev
  verified : s.verifies d.record = true
  rotation : rotationOk s d.record id = true
  linked : d.record.previousRoot = none → s.latest = none

theorem Publish.exec_ok_iff (a : AccountId) (id : Nat) (e : Option Nat) (w w' : World State) :
    (Publish.exec a id e).run w = .ok ((), w') ↔
      ∃ d, Publish.Guards w.fam id e d ∧ w' = { w with fam := published w.fam id d } := by
  isi_ok [Publish.exec]
  have hl : ∀ d : Draft, (d.record.previousRoot.isNone && w.fam.latest.isSome) = false ↔
      (d.record.previousRoot = none → w.fam.latest = none) := by
    intro d
    cases d.record.previousRoot <;> cases w.fam.latest <;> simp
  constructor
  · rintro ⟨h1, d, h2, h3, h4, h5, h6, h7, h8, h⟩
    exact ⟨d, ⟨h1, h2, h3, h4, by simpa using h5, h6, h7, (hl d).1 h8⟩, h⟩
  · rintro ⟨d, ⟨h1, h2, h3, h4, h5, h6, h7, h8⟩, h⟩
    exact ⟨h1, d, h2, h3, h4, by simpa using h5, h6, h7, (hl d).2 h8, h⟩

theorem Publish.exec_within (a : AccountId) (id : Nat) (e : Option Nat) :
    (Publish.exec a id e).Within Effects.tables := by
  unfold Publish.exec; effects

/-- A pending identity is published at most once. -/
theorem Publish.no_replay (a b : AccountId) (id : Nat) (e e' : Option Nat) (w w' : World State)
    (h : (Publish.exec a id e).run w = .ok ((), w')) :
    ¬ ∃ v, (Publish.exec b id e').run w' = .ok ((), v) := by
  obtain ⟨d, _, rfl⟩ := (Publish.exec_ok_iff ..).1 h
  rintro ⟨v, hv⟩
  obtain ⟨_, g, _⟩ := (Publish.exec_ok_iff ..).1 hv
  have := g.pending
  simp [published] at this

/-- The published record extends exactly the latest directory. -/
theorem Publish.linear (a : AccountId) (id : Nat) (e : Option Nat) (w w' : World State)
    (h : (Publish.exec a id e).run w = .ok ((), w')) :
    ∃ d, w.fam.pending id = some d ∧ d.record.previousRoot = w.fam.latest ∧
      w'.fam.latest = some id ∧ w'.fam.records id = some d.record := by
  obtain ⟨d, g, rfl⟩ := (Publish.exec_ok_iff ..).1 h
  refine ⟨d, g.pending, ?_, rfl, by simp [published]⟩
  have hp := g.pointer
  have hl := g.linked
  revert hp hl
  cases d.record.previousRoot <;> cases w.fam.latest <;> simp [pointerOk]
  intro he; exact he.symm

/-- Publications are separated by at least the (nonzero) minimum interval. -/
theorem Publish.rotation (a : AccountId) (id : Nat) (e : Option Nat) (w w' : World State)
    (h : (Publish.exec a id e).run w = .ok ((), w')) :
    w'.fam.lastPublish = some w.fam.nowMs ∧ w.fam.policy.minInterval ≠ 0 ∧
    ∀ last, w.fam.lastPublish = some last →
      last < w.fam.nowMs ∧ w.fam.policy.minInterval ≤ w.fam.nowMs - last := by
  obtain ⟨d, g, rfl⟩ := (Publish.exec_ok_iff ..).1 h
  have hr := g.rotation
  simp only [rotationOk, Policy.valid, Bool.and_eq_true, decide_eq_true_eq] at hr
  refine ⟨rfl, hr.1.1.1.1.1, fun last hlast => ?_⟩
  have h2 := hr.1.1.2
  simp only [hlast, decide_eq_true_eq] at h2
  have := hr.1.1.1.1.1
  omega

end Iroha.Isi.SorafsPin.Soradns
