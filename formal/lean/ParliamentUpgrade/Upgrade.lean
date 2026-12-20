import Iroha.Isi.Runtime.ChangeSets

/-! The change-set activation boundary of a committed block. The input record is the same
one used by the validator-attestation model. `Checks` exposes the parts of candidate execution
which this projection delegates to the transition engine, obligation census and native handlers.
An unsuccessful local computation does not produce a ledger outcome. -/

-- Rust: crates/iroha_data_model/src/runtime/lifecycle.rs::pub fn counts_for(
-- Rust: crates/iroha_data_model/src/runtime/lifecycle.rs::pub fn committee_supports(
-- Rust: crates/iroha_data_model/src/runtime/lifecycle.rs::pub fn notice_elapsed(
-- Rust: crates/iroha_data_model/src/runtime/lifecycle.rs::fn apply_with_identities(
-- Rust: crates/iroha_core/src/runtime/change_set.rs::pub fn ready(
-- Rust: crates/iroha_core/src/runtime/change_set.rs::pub fn activate_due(
-- Rust: crates/iroha_core/src/runtime/obligations.rs::pub fn stranded(

namespace ParliamentUpgrade.Upgrade
open Iroha.Isi.Runtime Iroha.Isi.Runtime.ChangeSets

/-- Support validity has an inclusive lower bound and an exclusive upper bound. An attestation
names its validator, not a committee. -/
def countsFor (a : Attestation) (id height : Nat) : Bool :=
  a.changeSet == id && decide (a.validFrom ≤ height) && decide (height < a.validUntil)

/-- `verify` is signature verification of the signed payload. The root's authenticated committee
of the activating block is supplied by the caller; every member must have a counted vote. -/
def committeeSupports (verify : Attestation → Bool) (committee : List Nat)
    (attestations : List Attestation) (id height : Nat) : Bool :=
  committee.all fun v => attestations.any fun a =>
    a.validator == v && countsFor a id height && verify a

/-- Both intervals use `u64::saturating_add` and the committed block time. -/
def noticeElapsed (r : Record) (nowMs : Nat) : Bool :=
  decide (satAdd r.proposedMs r.notice.ms ≤ nowMs) &&
    decide (satAdd r.approvedMs r.notice.cushion ≤ nowMs)

/-- The exclusive end of the support window, `ChangeSetRecordV1::support_window_end`. -/
def windowEnd (r : Record) : Nat :=
  if validWindow r.changeSet.effective r.window then r.changeSet.effective + r.window else 0

def ready (verify : Attestation → Bool) (committee : List Nat)
    (id height nowMs : Nat) (r : Record) : Bool :=
  r.status == .scheduled && decide (r.changeSet.effective ≤ height) && decide (height < windowEnd r) &&
    noticeElapsed r nowMs && committeeSupports verify committee r.attestations id height

/-- A waiting decision requires a possible later height in the checked window. -/
def hasLater (r : Record) (height : Nat) : Bool :=
  decide (satAdd height 1 < windowEnd r)

/-- The actual signature, change identity and interval of a counted vote. -/
structure Counted (verify : Attestation → Bool) (v id height : Nat) (a : Attestation) : Prop where
  signer : a.validator = v
  change : a.changeSet = id
  started : a.validFrom ≤ height
  unexpired : height < a.validUntil
  signature : verify a = true

theorem support_iff {verify committee attestations id height} :
    committeeSupports verify committee attestations id height = true ↔
    ∀ v ∈ committee, ∃ a ∈ attestations, Counted verify v id height a := by
  simp only [committeeSupports, List.all_eq_true, List.any_eq_true, Bool.and_eq_true,
    countsFor, beq_iff_eq, decide_eq_true_eq]
  constructor
  · intro h v hv
    obtain ⟨a, ha, ⟨hs, ⟨⟨hi, hl⟩, hu⟩⟩, hsig⟩ := h v hv
    exact ⟨a, ha, hs, hi, hl, hu, hsig⟩
  · intro h v hv
    obtain ⟨a, ha, k⟩ := h v hv
    exact ⟨a, ha, ⟨k.signer, ⟨⟨k.change, k.started⟩, k.unexpired⟩⟩, k.signature⟩

/-- Support is retained across committee changes: a vote counted for one activation committee
counts for every other committee that contains its validator, at the same height. -/
theorem counted_any_committee {verify v id height a} (k : Counted verify v id height a) :
    countsFor a id height = true ∧ verify a = true := by
  simp [countsFor, k.change, k.started, k.unexpired, k.signature]

structure Block where
  height : Nat
  nowMs : Nat
  committee : List Nat
  verify : Attestation → Bool

structure Authorization (b : Block) (id : Nat) (r : Record) : Prop where
  scheduled : r.status = .scheduled
  started : r.changeSet.effective ≤ b.height
  inWindow : b.height < windowEnd r
  proposalNotice : satAdd r.proposedMs r.notice.ms ≤ b.nowMs
  approvalNotice : satAdd r.approvedMs r.notice.cushion ≤ b.nowMs
  allValidators : ∀ v ∈ b.committee, ∃ a ∈ r.attestations, Counted b.verify v id b.height a

theorem ready_iff {b id r} : ready b.verify b.committee id b.height b.nowMs r = true ↔
    Authorization b id r := by
  simp only [ready, Bool.and_eq_true, beq_iff_eq, noticeElapsed, decide_eq_true_eq, support_iff]
  constructor
  · rintro ⟨⟨⟨⟨hs, he⟩, hw⟩, hp, ha⟩, hv⟩; exact ⟨hs, he, hw, hp, ha, hv⟩
  · intro k
    exact ⟨⟨⟨⟨k.scheduled, k.started⟩, k.inWindow⟩, k.proposalNotice, k.approvalNotice⟩, k.allValidators⟩

/-- Immutable descriptor identities and contents are represented by naturals. The caller computes
identities from canonical bytes. -/
abbrev Definitions := Nat → Option Nat

structure Store where
  selection : Nat
  definitions : Definitions

/-- `ChangeSetV1::publish` as ordered `(definition_id(descriptor), descriptor)` pairs. -/
abbrev Publications := List (Nat × Nat)

/-- Check strict ID order and reject every ID already in committed definitions, including an
attempt to republish an identical descriptor. -/
def checkPublications (defs : Definitions) (previous : Option Nat) : Publications → Bool
  | [] => true
  | (id, _) :: tail => previous.all (fun prev => decide (prev < id)) && (defs id).isNone &&
      checkPublications defs (some id) tail

/-- Overlay applied only after all activation gates succeed. -/
def publish (defs : Definitions) (xs : Publications) (id : Nat) : Option Nat :=
  ((xs.find? (fun p => p.1 == id)).map Prod.snd).orElse (fun _ => defs id)

theorem checked_fresh {defs prev xs} (hc : checkPublications defs prev xs = true)
    {k d} (member : (k, d) ∈ xs) : defs k = none := by
  induction xs generalizing prev with
  | nil => cases member
  | cons x xs ih =>
    rcases x with ⟨i, v⟩
    simp only [checkPublications, Bool.and_eq_true, Option.isNone_iff_eq_none] at hc
    rcases List.mem_cons.1 member with eq | h
    · cases eq; exact hc.1.2
    · exact ih hc.2 h

private theorem checked_increasing {defs previous xs} (hc : checkPublications defs (some previous) xs = true)
    {k d} (member : (k, d) ∈ xs) : previous < k := by
  induction xs generalizing previous with
  | nil => cases member
  | cons x xs ih =>
    rcases x with ⟨id, val⟩
    simp only [checkPublications, Bool.and_eq_true, Option.all_some, decide_eq_true_eq] at hc
    rcases List.mem_cons.1 member with eq | m
    · cases eq; exact hc.1.1
    · exact Nat.lt_trans hc.1.1 (ih hc.2 m)

/-- Every declared new descriptor is installed with exactly its proposed content. -/
theorem published_new {defs prev xs} (hc : checkPublications defs prev xs = true)
    {k d} (member : (k, d) ∈ xs) : publish defs xs k = some d := by
  induction xs generalizing prev with
  | nil => cases member
  | cons x xs ih =>
    rcases x with ⟨id, val⟩
    have tail := (Bool.and_eq_true_iff.mp hc).2
    rcases List.mem_cons.1 member with eq | m
    · cases eq; simp [publish]
    · have ne := Nat.ne_of_lt (checked_increasing tail m)
      simpa [publish, List.find?_cons, ne] using ih tail m

theorem published_immutable {defs prev xs} (hc : checkPublications defs prev xs = true)
    {k d} (old : defs k = some d) : publish defs xs k = some d := by
  have missing : xs.find? (fun p => p.1 == k) = none := by
    apply List.find?_eq_none.mpr
    rintro ⟨i, v⟩ h same
    have eq : i = k := by simpa using same
    subst i
    rw [checked_fresh hc h] at old
    cases old
  simp [publish, missing, old]

/-- Results supplied for this change applied to this exact store. `resolved` is the identity of
the successor after ordered transitions and closure checking. `otherChecks` includes capacity,
transition support, migration readiness and preservation of SCCP verifier profiles.
`releaseChecks` models the release-specific filters, including SCCP accounting.
`none` is an incomplete check or a locally missing definition. Both stop this node before
the row writes. `some false` is a completed native rejection. -/
structure Checks where
  /-- The identity of the current selection could be computed. -/
  predecessorKnown : Bool
  publications : Publications
  resolved : Option Nat
  otherChecks : Bool
  stranded : Bool
  releaseChecks : Option Bool

def applicable (s : Store) (r : Record) (c : Checks) : Bool :=
  c.predecessorKnown && s.selection == r.changeSet.predecessor &&
    checkPublications s.definitions none c.publications &&
    c.resolved == some r.changeSet.successor && c.otherChecks && !c.stranded

inductive Outcome | skipped | lapsed | activated deriving DecidableEq, Repr

/-- A single iteration on the scheduled table. `skipped` includes future and terminal records
and records that wait inside their support window. The returned store is staged in the caller's
block transaction. -/
def settleOne (b : Block) (id : Nat) (r : Record) (s : Store) (c : Checks) : Option (Outcome × Store) :=
  if r.status != .scheduled || decide (b.height < r.changeSet.effective) then some (.skipped, s)
  else if !ready b.verify b.committee id b.height b.nowMs r && hasLater r b.height then
    if !c.predecessorKnown then none
    else if s.selection == r.changeSet.predecessor then some (.skipped, s)
    else some (.lapsed, s)
  else if ready b.verify b.committee id b.height b.nowMs r && applicable s r c then
    c.releaseChecks.map fun ok =>
      if ok then (.activated, ⟨r.changeSet.successor, publish s.definitions c.publications⟩)
      else (.lapsed, s)
  else some (.lapsed, s)

structure Activation (b : Block) (id : Nat) (r : Record) (s : Store) (c : Checks) : Prop where
  authority : Authorization b id r
  known : c.predecessorKnown = true
  predecessor : s.selection = r.changeSet.predecessor
  fresh : checkPublications s.definitions none c.publications = true
  successor : c.resolved = some r.changeSet.successor
  supported : c.otherChecks = true
  obligations : c.stranded = false
  checked : c.releaseChecks = some true

private theorem applicable_iff {s r c} : applicable s r c = true ↔
    c.predecessorKnown = true ∧ s.selection = r.changeSet.predecessor ∧
    checkPublications s.definitions none c.publications = true ∧
    c.resolved = some r.changeSet.successor ∧ c.otherChecks = true ∧ c.stranded = false := by
  simp [applicable, and_assoc]

/-- Exact block-start activation rule, including the state that will be offered for publication. -/
theorem activated_iff {b id r s c t} : settleOne b id r s c = some (.activated, t) ↔
    Activation b id r s c ∧ t = ⟨r.changeSet.successor, publish s.definitions c.publications⟩ := by
  constructor
  · intro h
    unfold settleOne at h
    split at h
    · cases h
    · split at h
      · split at h <;> first | cases h | (split at h <;> cases h)
      · split at h
        · rename_i ok
          obtain ⟨auth, known, pred, fresh, succ, supported, obligations⟩ :=
            (and_congr ready_iff applicable_iff).mp (Bool.and_eq_true_iff.mp ok)
          cases chk : c.releaseChecks with
          | none => simp [chk] at h
          | some flag =>
            cases flag <;> simp [chk] at h
            exact ⟨⟨auth, known, pred, fresh, succ, supported, obligations, chk⟩, h.symm⟩
        · cases h
  · rintro ⟨ok, rfl⟩
    have ha := ready_iff.mpr ok.authority
    have hc := applicable_iff.mpr
      ⟨ok.known, ok.predecessor, ok.fresh, ok.successor, ok.supported, ok.obligations⟩
    have early : ¬ b.height < r.changeSet.effective := Nat.not_lt_of_ge ok.authority.started
    simp [settleOne, ok.authority.scheduled, early, ha, hc, ok.checked]

theorem activated_authority {b id r s c t} (h : settleOne b id r s c = some (.activated, t)) :
    Authorization b id r := (activated_iff.mp h).1.authority

/-- One missing current validator suffices to prevent a new activation, regardless of the number
of other signatures (including duplicate and former-member signatures). -/
theorem missing_validator_blocks {b id r s c v} (member : v ∈ b.committee)
    (missing : ∀ a ∈ r.attestations, ¬ Counted b.verify v id b.height a)
    (t : Store) : settleOne b id r s c ≠ some (.activated, t) := by
  intro h
  obtain ⟨a, ha, counted⟩ := (activated_authority h).allValidators v member
  exact missing a ha counted

/-- Changes past their support window lapse even if today's native checks or signature
verifier would refuse. -/
theorem overdue_lapses {b id r s c} (hs : r.status = .scheduled) (started : r.changeSet.effective ≤ b.height)
    (late : windowEnd r ≤ b.height) : settleOne b id r s c = some (.lapsed, s) := by
  have noWait : ¬ satAdd b.height 1 < windowEnd r := by
    have bounded : windowEnd r ≤ u64Max := by
      unfold windowEnd
      split
      · rename_i valid; simp only [validWindow, decide_eq_true_eq] at valid; exact valid.2
      · exact Nat.zero_le _
    unfold satAdd; omega
  have closed : ¬ b.height < windowEnd r := Nat.not_lt_of_ge late
  simp [settleOne, hasLater, ready, hs, Nat.not_lt_of_ge started, noWait, closed]

/-- At the last height of its window, a due change set without unanimous support lapses. -/
theorem last_height_lapses_without_support {b id r s c v} (hs : r.status = .scheduled)
    (started : r.changeSet.effective ≤ b.height) (last : windowEnd r ≤ satAdd b.height 1)
    (member : v ∈ b.committee) (missing : ∀ a ∈ r.attestations, ¬ Counted b.verify v id b.height a) :
    settleOne b id r s c = some (.lapsed, s) := by
  have noWait : ¬ satAdd b.height 1 < windowEnd r := Nat.not_lt_of_ge last
  have unsupported : committeeSupports b.verify b.committee r.attestations id b.height = false := by
    cases h : committeeSupports b.verify b.committee r.attestations id b.height
    · rfl
    · obtain ⟨a, ha, k⟩ := support_iff.mp h v member; exact (missing a ha k).elim
  simp [settleOne, hasLater, ready, hs, Nat.not_lt_of_ge started, noWait, unsupported]

/-- Before the last height of its window, a due change set without unanimous support waits:
no write, no event, and the store is unchanged. -/
theorem early_height_waits_without_support {b id r s c v} (hs : r.status = .scheduled)
    (started : r.changeSet.effective ≤ b.height) (early : satAdd b.height 1 < windowEnd r)
    (known : c.predecessorKnown = true) (matchesPredecessor : s.selection = r.changeSet.predecessor)
    (member : v ∈ b.committee) (missing : ∀ a ∈ r.attestations, ¬ Counted b.verify v id b.height a) :
    settleOne b id r s c = some (.skipped, s) := by
  have unsupported : committeeSupports b.verify b.committee r.attestations id b.height = false := by
    cases h : committeeSupports b.verify b.committee r.attestations id b.height
    · rfl
    · obtain ⟨a, ha, k⟩ := support_iff.mp h v member; exact (missing a ha k).elim
  simp [settleOne, hasLater, ready, hs, Nat.not_lt_of_ge started, early, unsupported, known, matchesPredecessor]

/-- A window of one block reproduces the exact-height rule: a due change set never waits, and
it is inside its window exactly at its effective height (otherwise it lapses as overdue). -/
theorem window_of_one {b : Block} {r : Record}
    (one : r.window = 1) (bounded : r.changeSet.effective < u64Max)
    (started : r.changeSet.effective ≤ b.height) :
    hasLater r b.height = false ∧
      (decide (b.height < windowEnd r) = decide (b.height = r.changeSet.effective)) := by
  have valid : validWindow r.changeSet.effective r.window = true := by
    simp [validWindow, one]; omega
  have endAt : windowEnd r = r.changeSet.effective + 1 := by unfold windowEnd; rw [if_pos valid, one]
  simp only [hasLater, endAt, satAdd, decide_eq_false_iff_not]
  constructor
  · omega
  · by_cases h : b.height = r.changeSet.effective <;> simp [h] <;> omega

/-- Cancelled, lapsed and activated rows cannot activate on replay. -/
theorem terminal_skipped {b id r s c} (h : r.status ≠ .scheduled) :
    settleOne b id r s c = some (.skipped, s) := by simp [settleOne, h]

/-- A non-activating iteration leaves the selection and all definitions unchanged. -/
theorem unactivated_frame {b id r s c result t} (h : settleOne b id r s c = some (result, t))
    (no : result ≠ .activated) : t = s := by
  unfold settleOne at h
  split at h
  · cases h; rfl
  · split at h
    · split at h
      · cases h
      · split at h <;> cases h <;> rfl
    · split at h
      · cases chk : c.releaseChecks with
        | none => simp [chk] at h
        | some ok => cases ok <;> simp [chk] at h <;> obtain ⟨rfl, rfl⟩ := h
                     · rfl
                     · contradiction
      · cases h; rfl

/-- Every iteration preserves every previously published descriptor byte identity. -/
theorem preserves_definitions {b id r s c result t} (h : settleOne b id r s c = some (result, t))
    {k d} (old : s.definitions k = some d) : t.definitions k = some d := by
  by_cases e : result = .activated
  · subst e; obtain ⟨ok, rfl⟩ := activated_iff.mp h; exact published_immutable ok.fresh old
  · rwa [unactivated_frame h e]

/-- Two competing changes, both from the original selection, cannot both activate in one fold
when the first really changes it. The ordered loop reads the preceding iteration's new selection. -/
theorem competing_predecessors {b first second r q s t firstChecks secondChecks}
    (firstApplied : settleOne b first r s firstChecks = some (.activated, t))
    (competes : q.changeSet.predecessor = r.changeSet.predecessor)
    (changes : r.changeSet.successor ≠ r.changeSet.predecessor) (u : Store) :
    settleOne b second q t secondChecks ≠ some (.activated, u) := by
  intro h
  obtain ⟨_, rfl⟩ := activated_iff.mp firstApplied
  exact changes ((activated_iff.mp h).1.predecessor.trans competes)

/-- Finite records in the order selected by `activate_due` (effective height, identity). `checks`
is relative to the store left by earlier iterations. Committed rows in one block's worklist are
unique; the immutability proof even allows repeated input. -/
structure Work where
  id : Nat
  record : Record
  checks : Store → Checks

def due (r : Record) (height : Nat) : Bool :=
  r.status == .scheduled && decide (r.changeSet.effective ≤ height)

/-- Once a predecessor waits, no later row can activate during this pass. -/
def settleStep (b : Block) (waiting : Bool) (s : Store) (w : Work) : Option (Outcome × Store) :=
  if waiting && due w.record b.height then
    some (if hasLater w.record b.height then .skipped else .lapsed, s)
  else settleOne b w.id w.record s (w.checks s)

def advance (b : Block) (waiting : Bool) (w : Work) (outcome : Outcome) : Bool :=
  waiting || (due w.record b.height && decide (outcome = .skipped))

def settleAllFrom (b : Block) (waiting : Bool) (s : Store) : List Work → Option Store
  | [] => some s
  | w :: rest => do
    let (outcome, t) ← settleStep b waiting s w
    settleAllFrom b (advance b waiting w outcome) t rest

def settleAll (b : Block) (s : Store) := settleAllFrom b false s

private theorem preserves_from {b waiting s work t} (ok : settleAllFrom b waiting s work = some t)
    {k d} (old : s.definitions k = some d) : t.definitions k = some d := by
  induction work generalizing waiting s with
  | nil => cases ok; exact old
  | cons w ws ih =>
    cases h : settleStep b waiting s w with
    | none => simp [settleAllFrom, h] at ok
    | some result =>
      rcases result with ⟨o, next⟩
      apply ih (s := next) (waiting := advance b waiting w o)
      · simpa [settleAllFrom, h] using ok
      unfold settleStep at h
      split at h
      · cases h; exact old
      · exact preserves_definitions h old

/-- A block's complete ordered run preserves all published contents across competing changes. -/
theorem fold_preserves_definitions {b s work t} (ok : settleAll b s work = some t)
    {k d} (old : s.definitions k = some d) : t.definitions k = some d :=
  preserves_from ok old

/-- Final installation and support checks can prevent the local node from completing block start.
The model returns a store only after the caller supplies a successful final check. -/
def finishBlock (b : Block) (s : Store) (work : List Work) (canFinish : Store → Bool) : Option Store := do
  let t ← settleAll b s work
  if canFinish t then some t else none

theorem committed_iff {b s work canFinish t} : finishBlock b s work canFinish = some t ↔
    settleAll b s work = some t ∧ canFinish t = true := by
  cases run : settleAll b s work with
  | none => simp [finishBlock, run]
  | some next => cases h : canFinish next <;> simp [finishBlock, run, h] <;> rintro rfl <;> simp [h]

end ParliamentUpgrade.Upgrade
