import Sumeragi.CompiledRestoreView
import Sumeragi.CompiledRecordCheck
import Sumeragi.SigningTraceEntry
import Sumeragi.CompiledViewInvariantProgram
import Sumeragi.CompiledVerifier
import Sumeragi.CompiledTimeoutLink

/-! # The cases of a compiled height entry: the part below `CompiledRules`

`CompiledEnter.taken` is the compiled `take_restore` that `enter_height` runs after
`select_keys` (with `awaiting` already `false`). This module holds the parts of `EntryCases`
that do not mention `CompiledRules`, so that `CompiledRules.Entry` can state its fresh and
restored constructors over them; `EntryCases` (above `CompiledRules`) gives each case its
`CompiledRules.Entry`.

* `Case`, `cases`: the four outcomes of `take_restore` (`fresh`: no record due; `halts`;
  `unclaimed`; `restored`). `taken_some`: what a returned record satisfies.
* `unrestored_sig`: with no record taken, `enter_height`'s operations leave `freshSig` of
  `select_keys`' record whatever the halt flag (`SigningTraceEntry.entered_fresh`).
  `CompiledRules.Entry.fresh` takes exactly `(taken i c t).2.2 = none`.
* `Slot` **[P]**, `keys_restore`: the slot records and the Rust values behind them.
* `recOf`: `restore_round`'s reading (`CompiledRestoreView.Rec`) of a decoded record, from the
  generated `SafetyRecord` (`CompiledRecordCheckProgram`) and the generated `Rec` field list
  (`CompiledRestoreViewProgram`). `entrySignals`: the `RestoreSignals` the compiled entry passes
  to `restore_round` (`CompiledEnter.receiver_restored`), with `entrySignals_matches`,
  `entrySignals_signer` and `entrySignals_oldView`. `CompiledRules.Entry.restored` takes the
  record `recOf (denote record)` of the record `take_restore` returned and these signals. -/
namespace Sumeragi.EntryCases

open CompiledSigningProgram CompiledSigning CompiledSigningTraceProgram CompiledSigningTrace
open CompiledRestoreView
open CompiledEnter (Inputs Record Key Me taken selected steps dueRecords pruneKeys takeRestore readRestore
  handoffBase)
open CompiledRecordCheck (SafetyRecord toRestore)
open CompiledVerifier (toQC)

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

/-! ## 2. No record taken -/

/-- With no record taken, `enter_height`'s operations leave the fresh state of `select_keys`'
record, for every halt flag, parent and topology case and every prior state. -/
theorem unrestored_sig (i : Inputs) (c : AppliedNotice.Config) (t : UInt64) (other : Nat) (σ : Sig)
    (none : (taken i c t).2.2 = none) :
    (steps i c t).foldl (SigningTraceEntry.entryWrite (selected i c t).2.2 (selected i c t).2.1 other) σ =
      freshSig (CompiledViewInvariantProgram.selectedSafety (selected i c t).2.2 (selected i c t).2.1 other) := by
  simp only [CompiledEnter.steps, none, Option.isSome_none]
  exact SigningTraceEntry.entered_fresh _ _ _ _ _ _ σ

/-! ## 3. The slot records -/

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

/-! ## 4. The record `restore_round` reads -/

/-- **`restore_round`'s reading of a decoded record** (`CompiledRestoreView.Rec`): the fields of
the generated `Rec` (`CompiledRestoreViewProgram`) read from the generated `SafetyRecord`
(`CompiledRecordCheckProgram`): the proposal's view, the Prepare reservation's view with its
`block_hash` and `result` as the `CompiledRecordCheck.hashNat` identities, the Prepare
signature, the recorded timeout's view with its carried QC and its load, the lock, and the high
TC's view.
QCs are read as `CompiledTimeoutLink.lockCand` (`CompiledRules.candOf ∘ CompiledVerifier.toQC`,
definitionally), so the timeout is `x.timeout.map CompiledTimeoutLink.reservationOf`. -/
def recOf (x : SafetyRecord) : Rec where
  proposal := x.proposal.map (·.view)
  prepare := x.prepare.map fun v =>
    ⟨v.view, ⟨CompiledRecordCheck.hashNat v.blockHash, CompiledRecordCheck.hashNat v.result⟩⟩
  signature := x.prepareSignature
  timeout := x.timeout.map fun t => (t.view.toFin, t.highPqc.map CompiledTimeoutLink.lockCand)
  timeoutLoad := (x.timeout.map (·.load)).getD []
  lock := x.lock.map CompiledTimeoutLink.lockCand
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

end Sumeragi.EntryCases
