import Sumeragi.EntryCases
import Sumeragi.TmoEncoder
import Sumeragi.CompiledRulesRestoredWitness

/-! # Instances of the `TmoEncoder` and `EntryCases` constructions

* **`TB`**: the settings `CompiledRulesWitness.B` over `CompiledRulesWitness.H` (four
  validators, height 5), which use the compiled `tmo_preimage` (`Base` has no other encoder).
  Neither timeout origin premise is vacuous: the receiver reached a multi-aggregate verification
  over the compiled bytes of a timeout of view 0 carrying view 0 (`CompiledRulesWitness.treached`)
  and a single-signature verification over them (`vreachedT`), both accepted (`TB_exercised`).
  The premises hold because the compiled encoder is injective (`TmoEncoder.tmo_injective`): only
  those arguments have those bytes.
* **`entryRestoredCompiled`**: `EntryCases.Entry.restoredCompiled` applied to the restart of
  `CompiledRulesRestoredWitness` (key 0's slot holds `recordR`, the compiled `take_restore`
  returns it, it names `CompiledRulesRestartWitness.xR`): the record is `RecordIn` and the entry
  is `Entry.restored`, whose state is the witness's `start` (`entryRestored_state`).
* **`unclaimed_example`**: the gap in the two-way split. Key 9 is not a committee member and its
  slot holds a record of height 5 that matches the tip: a record is due, `take_restore` neither
  halts nor restores, and `EntryCases.entry_unrestored` (`Entry.fresh`) gives the entry
  (`entryUnclaimed`). -/
namespace Sumeragi.EntryCasesWitness

open CompiledSigningProgram CompiledSigning CompiledSigningTraceProgram CompiledSigningTrace
open CompiledViewInvariant CompiledRestoreView
open CompiledRules
open CompiledTcVerifierProgram (TmoArgs)
open VerifierContractsWitness (hash0 v0 multiSign multi)
open CompiledJustify.Example (C4)
open TmoEncoderProgram (tmoBytes)
open TmoEncoder (TmoBase tmo_injective)
open EntryCases

/-! ## 1. Settings with the compiled `tmo_preimage` -/

open CompiledRulesWitness (a0 groupsT verifyT vreachedT)

/-- **The settings with the compiled encoder**: `CompiledRulesWitness.B`. `Base` has no `tmo`
field, so the settings of the main instance already use the compiled `tmo_preimage`. -/
def TB : TmoBase C4 CompiledRulesWitness.H := CompiledRulesWitness.B

/-- `CompiledRules.Base` with the compiled `tmo_preimage`. -/
def BT : Base C4 CompiledRulesWitness.H := TB.toBase

theorem BT_tmo : BT.tmo = tmoBytes := rfl

/-- **Neither timeout premise is vacuous**: the receiver reached and accepted a multi-aggregate
and a single-signature verification over the compiled bytes. -/
theorem TB_exercised :
    TB.treached groupsT (multiSign groupsT) ∧ TB.multi groupsT (multiSign groupsT) = true ∧
      TB.vreached 0 (tmoBytes a0) 77 ∧ TB.verify 0 (tmoBytes a0) 77 = true :=
  ⟨⟨rfl, rfl⟩, by simp [TB, CompiledRulesWitness.B, multi], rfl,
    by simp [TB, CompiledRulesWitness.B, verifyT]⟩

/-- The two timeout premises read one log entry for these bytes. -/
theorem TB_agree : (a0.view.toNat, a0.hq.map UInt64.toNat) = ((0 : Nat), some (0 : Nat)) ∧
    ∀ b, BT.tmo b = BT.tmo a0 → b = a0 :=
  ⟨rfl, fun _ same => tmo_injective same⟩

/-! ## 2. The restored entry with `RecordIn` -/

open CompiledRulesRestoredWitness (recordR inputsR envR foundR slotsR signals_eq)

/-- `restore_round`'s reading of `xR` is the compiled projection. -/
theorem recOf_xR : EntryCases.recOf CompiledRulesRestartWitness.xR = CompiledRulesRestoredWitness.rR := rfl

/-- `Entry.restoredCompiled`: `RecordIn` derived from the slot and the tip link, and the entry of
`CompiledRulesRestoredWitness.entryR`. -/
theorem entryRestoredCompiled :
    RecordIn CompiledRulesWitness.B CompiledRulesRestartWitness.coreR CompiledRulesRestartWitness.xR ∧
      Entry CompiledRulesWitness.B CompiledRulesWitness.D (RestartSigning.lost CompiledRulesRestoredWitness.raw 5) 5
        (RestoredViewInvariant.restoredEntry true true false (some 0) 0 CompiledRulesWitness.σpre uncheckedCommit
          CompiledRulesRestoredWitness.ctx CompiledRulesRestoredWitness.ctx 0 0 CompiledRulesRestoredWitness.sign
          CompiledRulesRestoredWitness.R (EntryCases.recOf CompiledRulesRestartWitness.xR)
          (entrySignals inputsR CompiledRulesWitness.cfg 5 envR recordR)) :=
  Entry.restoredCompiled CompiledRulesWitness.entry CompiledRulesRestoredWitness.raw
    CompiledRulesRestoredWitness.preRun 5 CompiledRulesRestoredWitness.R inputsR CompiledRulesWitness.cfg 5 envR
    recordR foundR CompiledRulesRestartWitness.coreR (fun _ => CompiledRulesRestartWitness.xR) slotsR
    CompiledRulesRestartWitness.tipR.symm CompiledRulesRestartWitness.rinR.setting
    true true false (some 0) 0 CompiledRulesWitness.σpre uncheckedCommit
    CompiledRulesRestoredWitness.ctx CompiledRulesRestoredWitness.ctx 0 0 CompiledRulesRestoredWitness.sign
    CompiledRulesRestoredWitness.summary (by rw [signals_eq]; exact reads_signalsOf _ _) (images_imageOf _ _ _)

/-- Its entry state is the witness's restored entry state. -/
theorem entryRestored_state :
    RestoredViewInvariant.restoredEntry true true false (some 0) 0 CompiledRulesWitness.σpre uncheckedCommit
        CompiledRulesRestoredWitness.ctx CompiledRulesRestoredWitness.ctx 0 0 CompiledRulesRestoredWitness.sign
        CompiledRulesRestoredWitness.R (EntryCases.recOf CompiledRulesRestartWitness.xR)
        (entrySignals inputsR CompiledRulesWitness.cfg 5 envR recordR) =
      CompiledRulesRestoredWitness.start := by
  rw [signals_eq]
  rfl

/-! ## 3. The unclaimed case -/

/-- Key 9 is not a member of the committee `[0, 1, 2, 3]`; its slot holds a record of height 5. -/
def keyU : CompiledEnter.Key := ⟨9, true, 0, false, some recordR⟩

def inputsU : CompiledEnter.Inputs :=
  {inputsR with probe := ⟨[keyU], [], fun _ => none, none, fun _ _ _ _ => false⟩}

/-- **Neither fresh nor restored nor halting**: a record is due, it matches the tip, no key
signs, and `take_restore` returns `(pruned, false, None)`. -/
theorem unclaimed_example :
    CompiledEnter.dueRecords (CompiledEnter.pruneKeys inputsU.keys 5) 5 ≠ [] ∧
      CompiledEnter.taken inputsU CompiledRulesWitness.cfg 5 =
        (CompiledEnter.pruneKeys inputsU.keys 5, false, none) ∧
      (CompiledEnter.selected inputsU CompiledRulesWitness.cfg 5).1 = none := by
  decide

/-- `EntryCases.cases` classifies it as `unclaimed`. -/
theorem unclaimed_case : ∃ r, r ∈ CompiledEnter.dueRecords (CompiledEnter.pruneKeys inputsU.keys 5) 5 ∧
    inputsU.matchesTip r = true ∧ (CompiledEnter.taken inputsU CompiledRulesWitness.cfg 5).2.1 = false ∧
    (CompiledEnter.taken inputsU CompiledRulesWitness.cfg 5).2.2 = none :=
  ⟨recordR, by decide, rfl, by rw [unclaimed_example.2.1], by rw [unclaimed_example.2.1]⟩

/-- **Its entry**, from `entry_unrestored`: `Entry.fresh` covers it (no record is taken although
one is due). -/
theorem entryUnclaimed :
    Entry CompiledRulesWitness.B CompiledRulesWitness.D (fun _ => .idle) 0
      ⟨(CompiledEnter.steps inputsU CompiledRulesWitness.cfg 5).foldl
        (SigningTraceEntry.entryWrite (CompiledEnter.selected inputsU CompiledRulesWitness.cfg 5).2.2
          (CompiledEnter.selected inputsU CompiledRulesWitness.cfg 5).2.1 0) CompiledRulesWitness.σpre, 0⟩ :=
  entry_unrestored _ _ inputsU CompiledRulesWitness.cfg 5 0 CompiledRulesWitness.σpre
    (by rw [unclaimed_example.2.1])

end Sumeragi.EntryCasesWitness
