import Sumeragi.CompiledRules

/-! # The cases of a compiled height entry, and the restored entry tied to its decoded record

`CompiledEnter.taken` is the compiled `take_restore` that `enter_height` runs after
`select_keys` (with `awaiting` already `false`). This module splits it into its cases and
gives each a `CompiledRules.Entry`.

## The cases (`Case`, `cases`)

* `fresh`: pruning leaves no record due at the entered height (`Entry.fresh`'s premise).
* `halts`: some due record fails `record_matches_tip`: `take_restore` returns `halted = true`
  and no record.
* `unclaimed`: records are due and all match the tip, but none is taken: there is no signing
  key (an observer), or the signing key's slot holds no record of this height (the due record
  belongs to another slot, for example a retired key). `take_restore` returns
  `(pruned, false, None)`.
* `restored`: the signing key's slot holds a record of this height and every due record
  matches: `take_restore` returns it.

**The two-way split `fresh ∨ restored` is false** for non-halting entries: `unclaimed` has
`noneDue` false, no halt and no restore (`EntryCasesWitness.unclaimed_example`). `Entry.fresh`
does not cover it. `entry_unrestored` does: whenever `take_restore` returns no record (the
`fresh`, `halts` and `unclaimed` cases), `enter_height`'s operations leave `freshSig` of
`select_keys`' record whatever the halt flag (`SigningTraceEntry.entered_fresh`), so
`Entry.general` applies with every premise derived (`Signer.Follows` of the idle stream,
`fresh_start`, `inv_fresh`, `evidenced_idle`).

## The restored record (`restored_recordIn`, `entry_cases`)

`take_restore` returns the record of a `LocalKey.restore` slot (`takeRestore_slots`). Two
premises name the Rust value behind `CompiledEnter`'s abstract record:

* `Slot denote r` **[P]**: the slot's record `r` names a `SafetyRecord` `denote r` that the
  compiled `SafetyRecord::decode` returned, of `r`'s height. The slot writers are the translator
  inventory `CompiledRecordCheckProgram.restoreWriters`; `Core::restore` writes only records
  `CompiledRecordCheck.restore_setRestore` shows decoded. Stated on `Probe.rawKeys`:
  `pruneProbe` changes no slot (`keys_restore`).
* `tipLink` **[obs]**: `CompiledEnter`'s leaf `record_matches_tip` on the returned record is the
  compiled `CompiledRestore.matchesTip` on the record it names. Stated for the one returned
  record, not for all records.

With them, the returned record is `RecordIn` (`restored_recordIn`). `entry_cases` is item 2 of
the brief as one theorem: every compiled entry is fresh with `Entry.fresh`'s premise, or takes
no record with a derived `Entry`, or restores a record that is `RecordIn`.

## `Entry.restored'`

`recOf x`: `restore_round`'s reading (`CompiledRestoreView.Rec`) of a decoded record, from the
generated `SafetyRecord` (`CompiledRecordCheckProgram`) and the generated `Rec` field list
(`CompiledRestoreViewProgram`). `entrySignals`: the `RestoreSignals` the compiled entry passes
to `restore_round` (`CompiledEnter.receiver_restored`). `Entry.restored'` is `Entry.restored`
with the record `recOf x` of a `RecordIn` record `x` and these signals; its `agree`, `signs` and
`entered` premises are derived from the compiled entry (`entrySignals_matches`,
`entrySignals_signer`, `entrySignals_oldView`). `Entry.restoredCompiled` derives the
`RecordIn` premise from `Slot` and `tipLink`. -/
namespace Sumeragi.EntryCases

open CompiledSigningProgram CompiledSigning CompiledSigningTraceProgram CompiledSigningTrace
open CompiledViewInvariant CompiledRestoreView
open CompiledRules
open CompiledEnter (Inputs Record Key Me taken selected steps dueRecords pruneKeys takeRestore readRestore
  handoffBase)
open CompiledRecordCheck (SafetyRecord toRestore)
open CompiledVerifier (toQC)
open CompiledJustify (Digests)

/-! ## 1. The cases of `take_restore` -/

/-- The four outcomes of the compiled `take_restore` at `enter_height`. -/
inductive Case (i : Inputs) (c : AppliedNotice.Config) (t : UInt64) : Prop where
  /-- No record is due: `Entry.fresh`'s premise. -/
  | fresh (noneDue : dueRecords (pruneKeys i.keys t) t = [])
  /-- A due record fails `record_matches_tip`: the node halts and restores nothing. -/
  | halts (r : Record) (due : r ∈ dueRecords (pruneKeys i.keys t) t) (rejected : i.matchesTip r = false)
      (found : taken i c t = (pruneKeys i.keys t, true, none))
  /-- Records are due and all match, but the signing key (if any) has none of this height. -/
  | unclaimed (r : Record) (due : r ∈ dueRecords (pruneKeys i.keys t) t)
      (accepted : ∀ x ∈ dueRecords (pruneKeys i.keys t) t, i.matchesTip x = true)
      (found : taken i c t = (pruneKeys i.keys t, false, none))
  /-- The signing key's slot holds a record of this height and every due record matches. -/
  | restored (m : Me) (k : Key) (r : Record) (sel : (selected i c t).1 = some m) (signs : m.signs = true)
      (atSlot : (pruneKeys i.keys t)[m.slot]? = some k) (held : k.restore = some r) (height : r.height = t)
      (accepted : ∀ x ∈ dueRecords (pruneKeys i.keys t) t, i.matchesTip x = true)
      (found : taken i c t = ((pruneKeys i.keys t).set m.slot {k with restore := none}, false, some r))

/-- **Every compiled `take_restore` is one of the four cases.** -/
theorem cases (i : Inputs) (c : AppliedNotice.Config) (t : UInt64) : Case i c t := by
  by_cases noneDue : dueRecords (pruneKeys i.keys t) t = []
  · exact .fresh noneDue
  by_cases good : ∀ x ∈ dueRecords (pruneKeys i.keys t) t, i.matchesTip x = true
  · have checked := List.all_eq_true.mpr good
    obtain ⟨r, due⟩ := List.exists_mem_of_ne_nil _ noneDue
    have unclaimed (found : taken i c t = (pruneKeys i.keys t, false, none)) : Case i c t :=
      .unclaimed r due good found
    cases sel : (selected i c t).1 with
    | none => exact unclaimed (by simp [taken, takeRestore, checked, sel])
    | some m =>
      cases signs : m.signs with
      | false => exact unclaimed (by simp [taken, takeRestore, checked, sel, signs, Option.filter_some])
      | true =>
        cases atSlot : (pruneKeys i.keys t)[m.slot]? with
        | none => exact unclaimed (by simp [taken, takeRestore, checked, sel, signs, atSlot, Option.filter_some])
        | some k =>
          cases atHeight : k.restore.filter (fun x => x.height == t) with
          | none => exact unclaimed (by simp [taken, takeRestore, checked, sel, signs, atSlot, atHeight, Option.filter_some])
          | some r' =>
            obtain ⟨held, eq⟩ : k.restore = some r' ∧ (r'.height == t) = true := by
              simpa [Option.filter_eq_some_iff] using atHeight
            refine .restored m k r' sel signs atSlot held (by simpa using eq) good ?_
            show takeRestore i.keys (selected i c t).1 false t i.matchesTip = _
            rw [sel]
            exact CompiledEnter.take_selected _ _ m k r' _ signs good atSlot atHeight
  · obtain ⟨r, due, bad⟩ : ∃ r ∈ dueRecords (pruneKeys i.keys t) t, i.matchesTip r = false :=
      Classical.byContradiction fun none => good fun x mem => by
        cases h : i.matchesTip x
        · exact absurd ⟨x, mem, h⟩ none
        · rfl
    exact .halts r due bad (CompiledEnter.take_refused _ _ _ _ r _ due bad)

/-- **What a returned record satisfies**: the selected key signs, the record is its slot's, of
this height, due, and it matches the tip. -/
theorem taken_some {i : Inputs} {c : AppliedNotice.Config} {t : UInt64} {r : Record}
    (found : (taken i c t).2.2 = some r) :
    ∃ m k, (selected i c t).1 = some m ∧ m.signs = true ∧ (pruneKeys i.keys t)[m.slot]? = some k ∧
      k.restore = some r ∧ r.height = t ∧ r ∈ dueRecords (pruneKeys i.keys t) t ∧ i.matchesTip r = true ∧
      (taken i c t).2.1 = false := by
  rcases cases i c t with noneDue | ⟨_, _, _, e⟩ | ⟨_, _, _, e⟩ | ⟨m, k, r', sel, signs, atSlot, held, height, accepted, e⟩
  · have e : taken i c t = (pruneKeys i.keys t, false, none) :=
      CompiledEnter.no_restore _ _ _ _ _ noneDue
    rw [e] at found
    cases found
  · rw [e] at found; cases found
  · rw [e] at found; cases found
  · rw [e] at found
    cases found
    have due : r ∈ dueRecords (pruneKeys i.keys t) t :=
      List.mem_filterMap.mpr ⟨k, List.mem_of_getElem? atSlot, by simp [held, height]⟩
    exact ⟨m, k, sel, signs, atSlot, held, height, due, accepted r due, by rw [e]⟩

/-! ## 2. The entry when no record is taken -/

/-- With no record taken, `enter_height`'s operations leave the fresh state of `select_keys`'
record, for every halt flag, parent and topology case and every prior state. -/
theorem unrestored_sig (i : Inputs) (c : AppliedNotice.Config) (t : UInt64) (other : Nat) (σ : Sig)
    (none : (taken i c t).2.2 = none) :
    (steps i c t).foldl (SigningTraceEntry.entryWrite (selected i c t).2.2 (selected i c t).2.1 other) σ =
      freshSig (CompiledViewInvariantProgram.selectedSafety (selected i c t).2.2 (selected i c t).2.1 other) := by
  simp only [CompiledEnter.steps, none, Option.isSome_none]
  exact SigningTraceEntry.entered_fresh _ _ _ _ _ _ σ

variable {C : Committee} {H : History C}

/-- **The compiled entry that takes no record** (`fresh`, `halts` or `unclaimed`) is an `Entry`,
through `Entry.general` with every premise derived. -/
theorem entry_unrestored (B : Base C H) (D : Digests H) (i : Inputs) (c : AppliedNotice.Config) (t : UInt64)
    (other : Nat) (σ : Sig) (none : (taken i c t).2.2 = none) :
    Entry B D (fun _ => .idle) 0
      ⟨(steps i c t).foldl (SigningTraceEntry.entryWrite (selected i c t).2.2 (selected i c t).2.1 other) σ, 0⟩ := by
  refine Entry.general _ 0 _ (fun _ => trivial) ?_ ?_ (evidenced_idle B D)
  · show Matches (fun _ => .idle) 0 ((steps i c t).foldl _ σ)
    rw [unrestored_sig i c t other σ none]
    exact fresh_start _ (SigningTraceEntry.selected_clean _ _ _)
  · show Inv ⟨_, 0⟩
    rw [unrestored_sig i c t other σ none]
    exact inv_fresh _

/-! ## 3. The restored record is `RecordIn` -/

/-- `pruneProbe`'s anchoring promotion changes `unanchored` and `abstain` only. -/
theorem checkAnchoring_restore (keys : List Key) (probe : List (Nat × UInt64)) (tip : UInt64)
    (next : Option AppliedNotice.Config) (pe : Option AppliedNotice.EpochId)
    (anchored : List Nat → (Nat → Bool) → List (Nat × UInt64) → UInt64 → Bool) :
    (CompiledEnter.checkAnchoring keys probe tip next pe anchored).1.map Key.restore = keys.map Key.restore := by
  unfold CompiledEnter.checkAnchoring
  dsimp only
  split
  · rfl
  · repeat' split
    all_goals first
      | rfl
      | (rw [List.map_map]
         exact List.map_congr_left fun k _ => by simp only [Function.comp_apply]; split <;> rfl)

/-- `pruneProbe` changes no `LocalKey.restore` slot. -/
theorem pruneProbe_restore (keys : List Key) (probe : List (Nat × UInt64)) (tip : UInt64)
    (next : Option AppliedNotice.Config) (pe : Option AppliedNotice.EpochId)
    (anchored : List Nat → (Nat → Bool) → List (Nat × UInt64) → UInt64 → Bool) :
    (CompiledEnter.pruneProbe keys probe tip next pe anchored).1.map Key.restore = keys.map Key.restore := by
  unfold CompiledEnter.pruneProbe
  split
  · split <;> rfl
  · repeat' split
    all_goals first | rfl | exact checkAnchoring_restore _ _ _ _ _ _

/-- Every slot `enter_height` reads is a slot of the node's keys. -/
theorem keys_restore (i : Inputs) : ∀ k ∈ i.keys, ∃ k₀ ∈ i.probe.rawKeys, k₀.restore = k.restore := by
  intro k mk
  have e : i.keys.map Key.restore = i.probe.rawKeys.map Key.restore := pruneProbe_restore _ _ _ _ _ _
  have mem : k.restore ∈ i.keys.map Key.restore := List.mem_map_of_mem mk
  rw [e] at mem
  exact List.mem_map.mp mem

/-- **[P]** The abstract slot record `r` names the Rust `SafetyRecord` `denote r`: a value the
compiled `SafetyRecord::decode` returned, of `r`'s height. -/
structure Slot (denote : Record → SafetyRecord) (r : Record) : Prop where
  decoded : ∃ (chk : CompiledRecordCheck.Checks)
      (frame : Nat → Except CompiledRecordCheck.RecordError SafetyRecord)
      (prepareSigOk proposalSigOk : SafetyRecord → Bool) (bytes : Nat),
    CompiledRecordCheck.decode chk frame prepareSigOk proposalSigOk bytes = .ok (denote r)
  height : r.height = (denote r).height

/-- **The record a compiled entry restores is `RecordIn`.** -/
theorem restored_recordIn {B : Base C H} {core : CompiledRestore.CoreView SafetyRecord}
    {denote : Record → SafetyRecord} {i : Inputs} {c : AppliedNotice.Config} {t : UInt64} {r : Record}
    (slots : ∀ k ∈ i.probe.rawKeys, ∀ r, k.restore = some r → Slot denote r)
    (found : (taken i c t).2.2 = some r)
    (tipLink : i.matchesTip r = CompiledRestore.matchesTip core (toRestore (denote r)))
    (setting : core.height = B.height) :
    RecordIn B core (denote r) ∧ r.height = t ∧ (denote r).height = t := by
  have inv : ∀ k ∈ i.keys, ∀ r, k.restore = some r → Slot denote r := by
    intro k mk r' hr
    obtain ⟨k₀, m₀, e⟩ := keys_restore i k mk
    exact slots k₀ m₀ r' (e.trans hr)
  obtain ⟨slot, height⟩ := (CompiledRecordCheck.takeRestore_slots (Slot denote) (me := (selected i c t).1)
    (awaiting := false) (height := t) (matchesTip := i.matchesTip) inv).2 r found
  obtain ⟨_, _, _, _, _, _, _, _, accepted, _⟩ := taken_some found
  exact ⟨⟨slot.decoded, by rw [← tipLink]; exact accepted, setting⟩, height, slot.height.symm.trans height⟩

/-- **The cases of a compiled entry** (item 2), as one theorem. Every compiled `enter_height`
is fresh with `Entry.fresh`'s premise, or takes no record (`halts` or `unclaimed`: records are
due) and has a derived `Entry`, or is non-halting and restores a record of its height that the
compiled decode returned and the compiled `record_matches_tip` accepted (`RecordIn`), for a
signing key. -/
theorem entry_cases (B : Base C H) (D : Digests H) (core : CompiledRestore.CoreView SafetyRecord)
    (denote : Record → SafetyRecord) (i : Inputs) (c : AppliedNotice.Config) (t : UInt64) (other : Nat) (σ : Sig)
    (slots : ∀ k ∈ i.probe.rawKeys, ∀ r, k.restore = some r → Slot denote r)
    (tipLink : ∀ r, (taken i c t).2.2 = some r →
      i.matchesTip r = CompiledRestore.matchesTip core (toRestore (denote r)))
    (setting : core.height = B.height) :
    dueRecords (pruneKeys i.keys t) t = [] ∨
    ((taken i c t).2.2 = none ∧ dueRecords (pruneKeys i.keys t) t ≠ [] ∧
      Entry B D (fun _ => .idle) 0
        ⟨(steps i c t).foldl (SigningTraceEntry.entryWrite (selected i c t).2.2 (selected i c t).2.1 other) σ, 0⟩) ∨
    ∃ r, (taken i c t).2.2 = some r ∧ (taken i c t).2.1 = false ∧ RecordIn B core (denote r) ∧
      r.height = t ∧ (denote r).height = t ∧ (selected i c t).1.any Me.signs = true := by
  by_cases noneDue : dueRecords (pruneKeys i.keys t) t = []
  · exact .inl noneDue
  cases got : (taken i c t).2.2 with
  | none => exact .inr (.inl ⟨rfl, noneDue, entry_unrestored B D i c t other σ got⟩)
  | some r =>
    obtain ⟨m, _, sel, signs, _, _, _, _, _, live⟩ := taken_some got
    obtain ⟨rin, height, xheight⟩ := restored_recordIn slots got (tipLink r got) setting
    exact .inr (.inr ⟨r, rfl, live, rin, height, xheight, by simp [sel, signs]⟩)

/-! ## 4. `Entry.restored'` -/

/-- **`restore_round`'s reading of a decoded record** (`CompiledRestoreView.Rec`): the fields of
the generated `Rec` (`CompiledRestoreViewProgram`) read from the generated `SafetyRecord`
(`CompiledRecordCheckProgram`): the proposal's view, the Prepare reservation's view with its
`block_hash` and `result` as the `CompiledRecordCheck.hashNat` identities, the Prepare
signature, the recorded timeout's view with its carried QC, the lock, and the high TC's view.
QCs are read as `CompiledRules.candOf ∘ CompiledVerifier.toQC`. -/
def recOf (x : SafetyRecord) : Rec where
  proposal := x.proposal.map (·.view)
  prepare := x.prepare.map fun v =>
    ⟨v.view, ⟨CompiledRecordCheck.hashNat v.blockHash, CompiledRecordCheck.hashNat v.result⟩⟩
  signature := x.prepareSignature
  timeout := x.timeout.map fun t => (t.view.toFin, t.highPqc.map fun q => candOf (toQC q))
  lock := x.lock.map fun q => candOf (toQC q)
  highTc := x.highTc.map (·.view)

theorem recOf_proposal (x : SafetyRecord) : (recOf x).proposal = (toRestore x).proposal.map (·.view) := by
  cases h : x.proposal <;> simp [recOf, toRestore, h]

theorem recOf_highTc (x : SafetyRecord) : (recOf x).highTc = (toRestore x).highTc.map (·.view) := by
  cases h : x.highTc <;> simp [recOf, toRestore, CompiledRecordCheck.projTc, h]

/-- The `RestoreSignals` the compiled entry passes to `restore_round`
(`CompiledEnter.receiver_restored`): `readRestore` on the post-entry receiver. -/
def entrySignals (i : Inputs) (c : AppliedNotice.Config) (t : UInt64) {α : Type} (env : CompiledEnter.Recovery α)
    (record : Record) : CompiledEnter.RestoreSignals :=
  readRestore i c t env record (CommitteeHandoff.receiver (handoffBase i c t) i.prior.tip t 0 c i.context)

theorem entrySignals_matches {i : Inputs} {c : AppliedNotice.Config} {t : UInt64} {α : Type}
    (env : CompiledEnter.Recovery α) {record : Record} (found : (taken i c t).2.2 = some record) :
    (entrySignals i c t env record).«matches» = true := by
  obtain ⟨_, _, _, _, _, _, _, _, accepted, _⟩ := taken_some found
  exact accepted

theorem entrySignals_signer {i : Inputs} {c : AppliedNotice.Config} {t : UInt64} {α : Type}
    (env : CompiledEnter.Recovery α) {record : Record} (found : (taken i c t).2.2 = some record) :
    (entrySignals i c t env record).signer = true := by
  obtain ⟨m, _, sel, signs, _⟩ := taken_some found
  simp [entrySignals, readRestore, CommitteeHandoff.receiver, sel, signs]

theorem entrySignals_oldView (i : Inputs) (c : AppliedNotice.Config) (t : UInt64) {α : Type}
    (env : CompiledEnter.Recovery α) (record : Record) : (entrySignals i c t env record).oldView = 0 :=
  CompiledRestoreView.entered_oldView i c t env record

/-- **`Entry.restored'`**: the compiled restored entry for the record `recOf x` of a record `x`
that `restore_round` received (`RecordIn`), with the signals the compiled `enter_height` passes
for the record its `take_restore` returned. `agree`, `signs` and `entered` of `Entry.restored`
are derived. -/
theorem Entry.restored' {B : Base C H} {D : Digests H} {base₀ : Nat → Event} {cut₀ : Nat} {s₀₀ : VState}
    (pre : Entry B D base₀ cut₀ s₀₀) (raw : Nat → Event) (preRun : Traced B D base₀ cut₀ s₀₀ raw)
    (d : Nat) (R : RecordImage) (i : Inputs) (c : AppliedNotice.Config) (t : UInt64) {α : Type}
    (env : CompiledEnter.Recovery α) (record : Record) (found : (taken i c t).2.2 = some record)
    (core : CompiledRestore.CoreView SafetyRecord) (x : SafetyRecord) (rin : RecordIn B core x)
    (same topo conflict : Bool) (key : Option Nat) (other : Nat) (σ₀ : Sig) (call : RecordInput)
    (before after : TimeoutBuildContext) (slot : Nat) (member : UInt32) (sign : TimeoutSignerArgs → Option Nat)
    (sum : RestartSigning.Summarises raw d R (timeoutViewAfter (recOf x)))
    (reads : Reads (recOf x) (entrySignals i c t env record)) (images : Images R (recOf x)) :
    Entry B D (RestartSigning.lost raw d) d
      (RestoredViewInvariant.restoredEntry same topo conflict key other σ₀ call before after slot member sign R
        (recOf x) (entrySignals i c t env record)) :=
  (fun (_ : RecordIn B core x) => Entry.restored pre raw preRun d R (recOf x) _ same topo conflict key other σ₀
    call before after slot member sign sum reads images (entrySignals_matches env found)
    (entrySignals_signer env found) (entrySignals_oldView i c t env record)) rin

/-- `Entry.restored'` with `RecordIn` derived from `Slot` and the tip link: the record the
compiled entry restores is a decoded, tip-checked record, and the entry is a compiled entry. -/
theorem Entry.restoredCompiled {B : Base C H} {D : Digests H} {base₀ : Nat → Event} {cut₀ : Nat} {s₀₀ : VState}
    (pre : Entry B D base₀ cut₀ s₀₀) (raw : Nat → Event) (preRun : Traced B D base₀ cut₀ s₀₀ raw)
    (d : Nat) (R : RecordImage) (i : Inputs) (c : AppliedNotice.Config) (t : UInt64) {α : Type}
    (env : CompiledEnter.Recovery α) (record : Record) (found : (taken i c t).2.2 = some record)
    (core : CompiledRestore.CoreView SafetyRecord) (denote : Record → SafetyRecord)
    (slots : ∀ k ∈ i.probe.rawKeys, ∀ r, k.restore = some r → Slot denote r)
    (tipLink : i.matchesTip record = CompiledRestore.matchesTip core (toRestore (denote record)))
    (setting : core.height = B.height)
    (same topo conflict : Bool) (key : Option Nat) (other : Nat) (σ₀ : Sig) (call : RecordInput)
    (before after : TimeoutBuildContext) (slot : Nat) (member : UInt32) (sign : TimeoutSignerArgs → Option Nat)
    (sum : RestartSigning.Summarises raw d R (timeoutViewAfter (recOf (denote record))))
    (reads : Reads (recOf (denote record)) (entrySignals i c t env record))
    (images : Images R (recOf (denote record))) :
    RecordIn B core (denote record) ∧
      Entry B D (RestartSigning.lost raw d) d
        (RestoredViewInvariant.restoredEntry same topo conflict key other σ₀ call before after slot member sign R
          (recOf (denote record)) (entrySignals i c t env record)) :=
  have rin := (restored_recordIn slots found tipLink setting).1
  ⟨rin, Entry.restored' pre raw preRun d R i c t env record found core _ rin same topo conflict key other σ₀
    call before after slot member sign sum reads images⟩

end Sumeragi.EntryCases
