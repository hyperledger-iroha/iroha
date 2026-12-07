import Sumeragi.CompiledRules

/-! # The cases of a compiled height entry, and the restored entry tied to its decoded record

`CompiledEnter.taken` is the compiled `take_restore` that `enter_height` runs after
`select_keys` (with `awaiting` already `false`). `EntryCasesCore` (below `CompiledRules`) splits
it into its cases (`Case`, `cases`) and reads the record it returns (`recOf`, `entrySignals`);
this module gives each case its `CompiledRules.Entry`.

## The cases (`EntryCasesCore`: `Case`, `cases`)

* `fresh`: pruning leaves no record due at the entered height.
* `halts`: some due record fails `record_matches_tip`: `take_restore` returns `halted = true`
  and no record.
* `unclaimed`: records are due and all match the tip, but none is taken: there is no signing
  key (an observer), or the signing key's slot holds no record of this height (the due record
  belongs to another slot, for example a retired key). `take_restore` returns
  `(pruned, false, None)`.
* `restored`: the signing key's slot holds a record of this height and every due record
  matches: `take_restore` returns it.

**The two-way split `fresh ∨ restored` is false** for non-halting entries: `unclaimed` has
records due, no halt and no restore (`EntryCasesWitness.unclaimed_example`). `Entry.fresh`
therefore takes `(taken i c t).2.2 = none`, which covers `fresh`, `halts` and `unclaimed`:
whenever `take_restore` returns no record, `enter_height`'s operations leave `freshSig` of
`select_keys`' record whatever the halt flag (`EntryCases.unrestored_sig`), so the entry
follows with every premise derived (`entry_unrestored` is `Entry.fresh`).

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

With them, the returned record is `RecordIn` (`restored_recordIn`). `entry_cases`: every
compiled entry has no record due, or takes no record with a derived `Entry`, or restores a
record that is `RecordIn`.

## The restored entry

`CompiledRules.Entry.restored` takes the record `take_restore` returned (`found`), `Slot`,
`tipLink` and `setting`, and enters `restore_round` on `recOf (denote record)` with the signals
`entrySignals` the compiled entry passes; `agree`, `signs` and `entered` are derived inside
`Entry.sound` (`entrySignals_matches`, `entrySignals_signer`, `entrySignals_oldView`).
`Entry.restoredCompiled` adds the record's `RecordIn`. -/
namespace Sumeragi.EntryCases

open CompiledSigningProgram CompiledSigning CompiledSigningTraceProgram CompiledSigningTrace
open CompiledViewInvariant CompiledRestoreView
open CompiledRules
open CompiledEnter (Inputs Record Key Me taken selected steps dueRecords pruneKeys takeRestore readRestore
  handoffBase)
open CompiledRecordCheck (SafetyRecord toRestore)
open CompiledVerifier (toQC)
open CompiledJustify (Digests)

variable {C : Committee} {H : History C}

/-! ## 1. The entry when no record is taken -/

/-- **The compiled entry that takes no record** (`fresh`, `halts` or `unclaimed`) is an `Entry`:
`Entry.fresh`, whose only premise is that no record is taken. -/
theorem entry_unrestored (B : Base C H) (D : Digests H) (i : Inputs) (c : AppliedNotice.Config) (t : UInt64)
    (other : Nat) (σ : Sig) (none : (taken i c t).2.2 = none) :
    Entry B D (fun _ => .idle) 0
      ⟨(steps i c t).foldl (SigningTraceEntry.entryWrite (selected i c t).2.2 (selected i c t).2.1 other) σ, 0⟩ :=
  Entry.fresh i c t other σ none

/-! ## 2. The restored record is `RecordIn` -/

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

/-- **The cases of a compiled entry**, as one theorem. Every compiled `enter_height`
has no record due, or takes no record (`halts` or `unclaimed`: records are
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

/-! ## 3. The restored entry -/

/-- **`Entry.restored` with `RecordIn`**: the record the compiled entry restores is a decoded,
tip-checked record (`restored_recordIn`), and the entry is `Entry.restored` on it. -/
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
  ⟨(restored_recordIn slots found tipLink setting).1, Entry.restored pre raw preRun d R i c t env record found core
    denote slots tipLink setting same topo conflict key other σ₀ call before after slot member sign sum reads images⟩

end Sumeragi.EntryCases
