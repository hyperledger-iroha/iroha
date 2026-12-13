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

/-- Support validity has an inclusive lower bound and an exclusive upper bound. -/
def countsFor (a : Attestation) (id height digest : Nat) : Bool :=
  a.changeSet == id && a.committee == digest && decide (a.validFrom ≤ height) &&
    decide (height < a.validUntil)

/-- A digest failure rejects support. `verify` is signature verification of the signed payload.
The root's authenticated committee is supplied by the caller. -/
def committeeSupports (verify : Attestation → Bool) (digest : Option Nat) (committee : List Nat)
    (attestations : List Attestation) (id height : Nat) : Bool :=
  match digest with
  | none => false
  | some d => committee.all fun v => attestations.any fun a =>
      a.validator == v && countsFor a id height d && verify a

/-- Both intervals use `u64::saturating_add` and the committed block time. -/
def noticeElapsed (r : Record) (nowMs : Nat) : Bool :=
  decide (satAdd r.proposedMs r.notice.ms ≤ nowMs) &&
    decide (satAdd r.approvedMs r.notice.cushion ≤ nowMs)

def ready (verify : Attestation → Bool) (digest : Option Nat) (committee : List Nat)
    (id height nowMs : Nat) (r : Record) : Bool :=
  r.status == .scheduled && r.changeSet.effective == height && noticeElapsed r nowMs &&
    committeeSupports verify digest committee r.attestations id height

/-- The actual signature, change identity, committee binding and interval of a counted vote. -/
structure Counted (verify : Attestation → Bool) (v id height digest : Nat) (a : Attestation) : Prop where
  signer : a.validator = v
  change : a.changeSet = id
  roster : a.committee = digest
  started : a.validFrom ≤ height
  unexpired : height < a.validUntil
  signature : verify a = true

theorem support_iff {verify digest committee attestations id height} :
    committeeSupports verify digest committee attestations id height = true ↔
    ∃ d, digest = some d ∧ ∀ v ∈ committee, ∃ a ∈ attestations, Counted verify v id height d a := by
  cases digest with
  | none => simp [committeeSupports]
  | some d =>
    simp only [committeeSupports, List.all_eq_true, List.any_eq_true, Bool.and_eq_true,
      countsFor, beq_iff_eq, decide_eq_true_eq, Option.some.injEq, exists_eq_left']
    constructor
    · intro h v hv
      obtain ⟨a, ha, ⟨hs, ⟨⟨⟨hi, hd⟩, hl⟩, hu⟩⟩, hsig⟩ := h v hv
      exact ⟨a, ha, hs, hi, hd, hl, hu, hsig⟩
    · intro h v hv
      obtain ⟨a, ha, k⟩ := h v hv
      exact ⟨a, ha, ⟨k.signer, ⟨⟨⟨k.change, k.roster⟩, k.started⟩, k.unexpired⟩⟩, k.signature⟩

structure Block where
  height : Nat
  nowMs : Nat
  committee : List Nat
  /-- `committee_digest` of the supplied committee; `none` represents an encoding failure. -/
  digest : Option Nat
  verify : Attestation → Bool

structure Authorization (b : Block) (id : Nat) (r : Record) : Prop where
  scheduled : r.status = .scheduled
  effective : r.changeSet.effective = b.height
  proposalNotice : satAdd r.proposedMs r.notice.ms ≤ b.nowMs
  approvalNotice : satAdd r.approvedMs r.notice.cushion ≤ b.nowMs
  allValidators : ∃ d, b.digest = some d ∧
    ∀ v ∈ b.committee, ∃ a ∈ r.attestations, Counted b.verify v id b.height d a

theorem ready_iff {b id r} : ready b.verify b.digest b.committee id b.height b.nowMs r = true ↔
    Authorization b id r := by
  simp only [ready, Bool.and_eq_true, beq_iff_eq, noticeElapsed, decide_eq_true_eq, support_iff]
  constructor
  · rintro ⟨⟨⟨hs, he⟩, hp, ha⟩, hv⟩; exact ⟨hs, he, hp, ha, hv⟩
  · intro k; exact ⟨⟨⟨k.scheduled, k.effective⟩, k.proposalNotice, k.approvalNotice⟩, k.allValidators⟩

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
`none` is local support computation refusal, `some false` a completed native rejection. A release
missing a definition passes this filter and can halt at the final block check. -/
structure Checks where
  publications : Publications
  resolved : Option Nat
  otherChecks : Bool
  stranded : Bool
  releaseChecks : Option Bool

def applicable (s : Store) (r : Record) (c : Checks) : Bool :=
  s.selection == r.changeSet.predecessor && checkPublications s.definitions none c.publications &&
    c.resolved == some r.changeSet.successor && c.otherChecks && !c.stranded

inductive Outcome | skipped | lapsed | activated deriving DecidableEq, Repr

/-- A single iteration on the scheduled table. `skipped` includes future and terminal records.
The returned store is staged in the caller's block transaction. -/
def settleOne (b : Block) (id : Nat) (r : Record) (s : Store) (c : Checks) : Option (Outcome × Store) :=
  if r.status != .scheduled || decide (b.height < r.changeSet.effective) then some (.skipped, s)
  else if ready b.verify b.digest b.committee id b.height b.nowMs r && applicable s r c then
    c.releaseChecks.map fun ok =>
      if ok then (.activated, ⟨r.changeSet.successor, publish s.definitions c.publications⟩)
      else (.lapsed, s)
  else some (.lapsed, s)

structure Activation (b : Block) (id : Nat) (r : Record) (s : Store) (c : Checks) : Prop where
  authority : Authorization b id r
  predecessor : s.selection = r.changeSet.predecessor
  fresh : checkPublications s.definitions none c.publications = true
  successor : c.resolved = some r.changeSet.successor
  supported : c.otherChecks = true
  obligations : c.stranded = false
  checked : c.releaseChecks = some true

private theorem applicable_iff {s r c} : applicable s r c = true ↔
    s.selection = r.changeSet.predecessor ∧ checkPublications s.definitions none c.publications = true ∧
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
      · rename_i ok
        obtain ⟨auth, pred, fresh, succ, supported, obligations⟩ :=
          (and_congr ready_iff applicable_iff).mp (Bool.and_eq_true_iff.mp ok)
        cases chk : c.releaseChecks with
        | none => simp [chk] at h
        | some flag => cases flag <;> simp [chk] at h; exact ⟨⟨auth, pred, fresh, succ, supported, obligations, chk⟩, h.symm⟩
      · cases h
  · rintro ⟨ok, rfl⟩
    have ha := ready_iff.mpr ok.authority
    have hc := applicable_iff.mpr ⟨ok.predecessor, ok.fresh, ok.successor, ok.supported, ok.obligations⟩
    simp [settleOne, ok.authority.scheduled, ok.authority.effective, ha, hc, ok.checked]

theorem activated_authority {b id r s c t} (h : settleOne b id r s c = some (.activated, t)) :
    Authorization b id r := (activated_iff.mp h).1.authority

/-- One missing current validator suffices to prevent a new activation, regardless of the number
of other signatures (including duplicate and former-member signatures). -/
theorem missing_validator_blocks {b id r s c v} (member : v ∈ b.committee)
    (missing : ∀ d, b.digest = some d → ∀ a ∈ r.attestations, ¬ Counted b.verify v id b.height d a)
    (t : Store) : settleOne b id r s c ≠ some (.activated, t) := by
  intro h
  obtain ⟨d, hd, voters⟩ := (activated_authority h).allValidators
  obtain ⟨a, ha, counted⟩ := voters v member
  exact missing d hd a ha counted

/-- Overdue changes lapse even if today's native checks or signature verifier would refuse. -/
theorem overdue_lapses {b id r s c} (hs : r.status = .scheduled) (late : r.changeSet.effective < b.height) :
    settleOne b id r s c = some (.lapsed, s) := by
  simp [settleOne, ready, hs, Nat.not_lt_of_ge (Nat.le_of_lt late), Nat.ne_of_lt late]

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

def settleAll (b : Block) (s : Store) : List Work → Option Store
  | [] => some s
  | w :: rest => do
    let (_, t) ← settleOne b w.id w.record s (w.checks s)
    settleAll b t rest

/-- A block's complete ordered run preserves all published contents across competing changes. -/
theorem fold_preserves_definitions {b s work t} (ok : settleAll b s work = some t)
    {k d} (old : s.definitions k = some d) : t.definitions k = some d := by
  induction work generalizing s with
  | nil => cases ok; exact old
  | cons w ws ih =>
    cases h : settleOne b w.id w.record s (w.checks s) with
    | none => simp [settleAll, h] at ok
    | some result =>
      rcases result with ⟨o, next⟩
      exact ih (by simpa [settleAll, h] using ok) (preserves_definitions h old)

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
