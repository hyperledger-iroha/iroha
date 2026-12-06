import Sumeragi.EntryCases
import Sumeragi.TmoEncoder
import Sumeragi.CompiledRulesRestoredWitness

/-! # Instances of the `TmoEncoder` and `EntryCases` constructions

* **`TB`**: a `TmoEncoder.TmoBase` over `CompiledRulesWitness.H` (four validators, height 5),
  whose settings `TB.toBase` use the compiled `tmo_preimage`. Neither timeout origin premise is
  vacuous: the receiver reached a multi-aggregate verification over the compiled bytes of a
  timeout of view 0 carrying view 0 (`treachedT`) and a single-signature verification over them
  (`vreachedT`), both accepted (`TB_exercised`). The premises hold because the compiled encoder is
  injective (`TmoEncoder.tmo_injective`): only those arguments have those bytes.
* **`entryRestored`**: `EntryCases.Entry.restored'` applied once, extending
  `CompiledRulesRestoredWitness`: key 0's slot holds the record `recordR`, the compiled
  `take_restore` returns it (`foundR`), the record is `CompiledRulesRestartWitness.xR` with its
  `RecordIn` (`rinR`), and `EntryCases.recOf xR` is the witness's `rR` (`recOf_witness`). The
  signals the compiled entry passes are the witness's `s` (`signals_eq`), so the entry state is
  the witness's `start` (`entryRestored_state`). `entryRestoredCompiled` derives `RecordIn` from
  `Slot` and the tip link instead.
* **`unclaimed_example`**: the gap in the two-way split. Key 9 is not a committee member and its
  slot holds a record of height 5 that matches the tip: a record is due (`Entry.fresh`'s
  premise fails), `take_restore` neither halts nor restores, and `EntryCases.entry_unrestored`
  gives the entry (`entryUnclaimed`). -/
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

/-- The timeout of the history: instance and context `hash0`, epoch 0, height 5, view 0,
carrying view 0. -/
def a0 : TmoArgs := ⟨hash0, 0, hash0, 5, 0, some 0⟩

/-- The group keys 0, 1, 2 signed the compiled bytes of `a0`. -/
def groupsT : List (List Nat × List UInt8) := [([0, 1, 2], tmoBytes a0)]

/-- The multi-aggregate verification the receiver ran. -/
def treachedT : List (List Nat × List UInt8) → Nat → Prop := fun groups sig =>
  groups = groupsT ∧ sig = multiSign groupsT

/-- `Crypto::verify`: a committee key's signature 77 over the compiled bytes of `a0`. -/
def verifyT : CompiledFormTcProgram.Verify := fun pk m sig => decide (pk < 4) && m == tmoBytes a0 && sig == 77

/-- The single-signature verifications the receiver ran: over the bytes of `a0`. -/
def vreachedT : Nat → List UInt8 → Nat → Prop := fun _ m _ => m = tmoBytes a0

theorem tlogOriginT : VerifierContracts.TimeoutOrigin C4 v0 5 tmoBytes multi treachedT CompiledRulesWitness.tlog := by
  intro groups sig seen _ ks a mem _ _ _ _ key _ _ _
  obtain ⟨rfl, _⟩ := seen
  simp only [groupsT, List.mem_cons, List.mem_nil_iff, or_false, Prod.mk.injEq] at mem
  obtain ⟨_, bytes⟩ := mem
  obtain rfl := tmo_injective bytes
  exact ⟨2, rfl⟩

theorem sigOriginT : CompiledFormTc.SignatureOrigin C4 v0 5 tmoBytes verifyT vreachedT CompiledRulesWitness.tlog := by
  intro pk a sig seen _ _ _ _ _ _ _
  obtain rfl := tmo_injective seen
  exact ⟨2, rfl⟩

/-- **The settings with the compiled encoder**, from the `TmoBase` builder. -/
def TB : TmoBase C4 CompiledRulesWitness.H where
  height := 5
  ctx := fun _ => v0
  members := fun _ => rfl
  bound := by decide
  agg := RouteOrigin.Witness.backend
  reached := CompiledRulesWitness.reached
  sigs := fun _ _ => 0
  origin := routeOrigin_of _ CompiledRulesWitness.logRecorded CompiledRulesWitness.logOrigin
  multi := multi
  treached := treachedT
  timeoutOrigin := timeoutOrigin_of CompiledRulesWitness.tlogRecorded tlogOriginT
  verify := verifyT
  vreached := vreachedT
  signatureOrigin := signatureOrigin_of CompiledRulesWitness.tlogRecorded sigOriginT

/-- `CompiledRules.Base` with `tmo :=` the compiled `tmo_preimage`. -/
def BT : Base C4 CompiledRulesWitness.H := TB.toBase

theorem BT_tmo : BT.tmo = tmoBytes := rfl

/-- **Neither timeout premise is vacuous**: the receiver reached and accepted a multi-aggregate
and a single-signature verification over the compiled bytes. -/
theorem TB_exercised :
    TB.treached groupsT (multiSign groupsT) ∧ TB.multi groupsT (multiSign groupsT) = true ∧
      TB.vreached 0 (tmoBytes a0) 77 ∧ TB.verify 0 (tmoBytes a0) 77 = true :=
  ⟨⟨rfl, rfl⟩, by simp [TB, multi], rfl, by simp [TB, verifyT]⟩

/-- The two timeout premises read one log entry for these bytes. -/
theorem TB_agree : (a0.view.toNat, a0.hq.map UInt64.toNat) = ((0 : Nat), some (0 : Nat)) ∧
    ∀ b, BT.tmo b = BT.tmo a0 → b = a0 :=
  ⟨rfl, fun _ same => tmo_injective same⟩

/-! ## 2. `Entry.restored'` -/

/-- The record identity in key 0's slot: height 5. -/
def recordR : CompiledEnter.Record := ⟨5, 0⟩

/-- Key 0 holds it. -/
def keyR : CompiledEnter.Key := ⟨0, true, 0, false, some recordR⟩

/-- The restart's entry inputs: `CompiledRulesWitness.inputs` with key 0's slot holding `recordR`,
which matches the tip. -/
def inputsR : CompiledEnter.Inputs :=
  {CompiledRulesWitness.inputs with
    probe := ⟨[keyR], [], fun _ => none, none, fun _ _ _ _ => false⟩
    matchesTip := fun _ => true}

/-- `restore_round`'s record reads are those of the witness (`signalsOf rR controls`). -/
def envR : CompiledEnter.Recovery Unit :=
  ⟨fun _ => CompiledRulesRestoredWitness.s, fun _ => 0, fun _ _ rx => (rx, [])⟩

/-- **The compiled `take_restore` returns key 0's record.** -/
theorem foundR : (CompiledEnter.taken inputsR CompiledRulesWitness.cfg 5).2.2 = some recordR := by decide

/-- The projection from the compiled programs is the witness's. -/
theorem recOf_witness : EntryCases.recOf = CompiledRulesRestoredWitness.recOf := rfl

theorem recOf_xR : EntryCases.recOf CompiledRulesRestartWitness.xR = CompiledRulesRestoredWitness.rR := rfl

/-- The signals the compiled entry passes are the witness's. -/
theorem signals_eq : entrySignals inputsR CompiledRulesWitness.cfg 5 envR recordR = CompiledRulesRestoredWitness.s := by
  decide

/-- **`Entry.restored'`, applied**: the restart from the pre-crash run, with the record of
`RecordIn B coreR xR`. -/
theorem entryRestored :
    Entry CompiledRulesWitness.B CompiledRulesWitness.D (RestartSigning.lost CompiledRulesRestoredWitness.raw 5) 5
      (RestoredViewInvariant.restoredEntry true true false (some 0) 0 CompiledRulesWitness.σpre uncheckedCommit
        CompiledRulesRestoredWitness.ctx CompiledRulesRestoredWitness.ctx 0 0 CompiledRulesRestoredWitness.sign
        CompiledRulesRestoredWitness.R (EntryCases.recOf CompiledRulesRestartWitness.xR)
        (entrySignals inputsR CompiledRulesWitness.cfg 5 envR recordR)) :=
  Entry.restored' CompiledRulesWitness.entry CompiledRulesRestoredWitness.raw CompiledRulesRestoredWitness.preRun 5
    CompiledRulesRestoredWitness.R inputsR CompiledRulesWitness.cfg 5 envR recordR foundR
    CompiledRulesRestartWitness.coreR CompiledRulesRestartWitness.xR CompiledRulesRestartWitness.rinR
    true true false (some 0) 0 CompiledRulesWitness.σpre uncheckedCommit
    CompiledRulesRestoredWitness.ctx CompiledRulesRestoredWitness.ctx 0 0 CompiledRulesRestoredWitness.sign
    CompiledRulesRestoredWitness.summary (by rw [signals_eq]; exact reads_signalsOf _ _) (images_imageOf _ _ _)

/-- It is the witness's restored entry state. -/
theorem entryRestored_state :
    RestoredViewInvariant.restoredEntry true true false (some 0) 0 CompiledRulesWitness.σpre uncheckedCommit
        CompiledRulesRestoredWitness.ctx CompiledRulesRestoredWitness.ctx 0 0 CompiledRulesRestoredWitness.sign
        CompiledRulesRestoredWitness.R (EntryCases.recOf CompiledRulesRestartWitness.xR)
        (entrySignals inputsR CompiledRulesWitness.cfg 5 envR recordR) =
      CompiledRulesRestoredWitness.start := by
  rw [signals_eq]
  rfl

/-- Key 0's slot names `xR`, which the compiled `decode` returned. -/
theorem slotsR : ∀ k ∈ inputsR.probe.rawKeys, ∀ r, k.restore = some r →
    Slot (fun _ => CompiledRulesRestartWitness.xR) r := by
  intro k mk r hr
  simp only [inputsR, List.mem_singleton] at mk
  subst mk
  cases hr
  exact ⟨⟨CompiledRulesRestartWitness.chkAll, _, _, _, 0, CompiledRulesRestartWitness.xR_decodes⟩, rfl⟩

/-- `Entry.restoredCompiled`: `RecordIn` derived from the slot and the tip link. -/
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

/-- **Its entry**, from `entry_unrestored` (not `Entry.fresh`, whose premise fails). -/
theorem entryUnclaimed :
    Entry CompiledRulesWitness.B CompiledRulesWitness.D (fun _ => .idle) 0
      ⟨(CompiledEnter.steps inputsU CompiledRulesWitness.cfg 5).foldl
        (SigningTraceEntry.entryWrite (CompiledEnter.selected inputsU CompiledRulesWitness.cfg 5).2.2
          (CompiledEnter.selected inputsU CompiledRulesWitness.cfg 5).2.1 0) CompiledRulesWitness.σpre, 0⟩ :=
  entry_unrestored _ _ inputsU CompiledRulesWitness.cfg 5 0 CompiledRulesWitness.σpre
    (by rw [unclaimed_example.2.1])

end Sumeragi.EntryCasesWitness
