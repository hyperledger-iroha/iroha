import ParliamentUpgrade.G3RustProgram

/-! Forward simulation of the source-derived G3 handler. The public observation retains the
three Parliament World rows and this invocation's addition to receipt custody on both success
and refusal. The Rust lowering matches the block-local AXT next-counter update before World
publication. That update is outside these rows. This proof makes no claim about AXT admission. -/

-- Rust: crates/mv/src/storage/deferred_transaction.rs::pub fn apply_in_place(
-- Rust: crates/iroha_core/src/governance/parliament_anonymous/world_pass/runtime_upgrade.rs::pub(super) fn apply(
-- Rust: crates/iroha_core/src/governance/parliament_anonymous/world_pass/runtime_upgrade.rs::fn with_prepared<
-- Rust: crates/iroha_core/src/governance/parliament_anonymous/world_pass/runtime_upgrade.rs::fn produce(
-- Rust: crates/iroha_core/src/governance/parliament_anonymous/world_pass/runtime_upgrade/sccp.rs::pub(super) fn policy_opening(
-- Rust: crates/iroha_core/src/governance/parliament_anonymous/world_pass/runtime_upgrade/sccp.rs::pub(super) fn authenticate<
-- Rust: crates/iroha_core/src/governance/parliament_anonymous/world_pass/runtime_upgrade/sccp.rs::pub(super) fn enact(

namespace ParliamentUpgrade.G3Rust

open ParliamentUpgrade.Enactment
open Iroha.Isi.Runtime (u64Max satAdd)
open Iroha.Isi.Runtime.ChangeSets (Record)

/-- Only the recorded release qualification and the original, still-open proposal
can pass the SCCP production branch. Board replay is the native opening observation. -/
theorem sccp_authority {c p s} (ok : rustSccpAuthenticate c p s) :
    (∃ digest, p = .qualified digest ∧ c.qualification = some digest) ∧
    s.originalProposal ∧ s.stillProposed ∧ s.sameCertificate ∧ s.originalOpening := by
  cases p <;> simp_all [rustSccpAuthenticate, rustSccpProposal, rustProduction, rustValidate]

/-- Neither an original storage refusal nor deferred execution can turn into a
terminal verdict. Both guards hold even when the authority check refused. -/
theorem sccp_verdict {authority effect storage execution verdict}
    (ok : rustSccpEnact authority effect storage execution = some verdict) :
    storage ∧ execution ∧ (verdict = .enacted ↔ authority ∧ effect) := by
  unfold rustSccpEnact at ok
  split at ok
  · simp_all [Bool.and_eq_true]
    split at ok <;> grind
  · contradiction

/-- A qualified purpose alone is insufficient. The recorded qualification, original
opening and recomputed certificate must also pass in the same economic child. -/
theorem economic_authority {c p s} (ok : rustEconomicAuthenticate c p s) :
    (∃ digest, p = .qualified digest ∧ c.qualification = some digest) ∧
    s.qualifiedRecord ∧ s.dueCertificate ∧ s.economicKind ∧ s.bindings ∧
    s.restoredBodies ∧ s.sameCertificate ∧ s.checkedCertificate ∧
    s.originalOpening ∧ s.certificateId := by
  cases p <;> simp_all [rustEconomicAuthenticate, rustEconomicQualified,
    rustProduction, rustValidate]

/-- A later activation cannot repair an earlier attempt. Activation at the exact
enactment height satisfies this guard. -/
theorem economic_activation_iff (status : Option EconomicUpgrade) (height : Nat) :
    rustEconomicActivation status height = .active ↔
      ∃ h, status = some (.activated h) ∧ h ≤ height := by
  cases status with
  | none => simp [rustEconomicActivation]
  | some state =>
    cases state with
    | scheduled => simp [rustEconomicActivation]
    | activated h | lapsed h | cancelled h =>
      by_cases reached : h ≤ height <;> simp [rustEconomicActivation, reached]

/-- Each constitutional transition uses its own delay and rejects overflow before
comparing the resulting time with the creation time. -/
theorem economic_predecessor_iff (terms same : Bool) (current previous : EconomicStage)
    (interval notice prior created : Nat) :
    rustEconomicPredecessor terms same current previous interval notice prior created ↔
      terms ∧ same ∧
        ((current = .second ∧ previous = .first ∧
          prior + interval ≤ u64Max ∧ prior + interval ≤ created) ∨
         (current = .citizens ∧ previous = .second ∧
          prior + notice ≤ u64Max ∧ prior + notice ≤ created)) := by
  cases current <;> cases previous <;> simp [rustEconomicPredecessor, and_assoc]

/-- On the matching-head branch only a conclusive facility observation and two
successful preflights may produce a verdict. A deferred effect leaves no verdict. -/
theorem economic_verdict_iff (effect : Admission) (storage execution : Bool) (v : Verdict) :
    rustEconomicEnact effect storage execution = some v ↔
      storage ∧ execution ∧
        ((effect = .accept ∧ v = .enacted) ∨ (effect = .reject ∧ v = .failed)) := by
  cases effect <;> cases storage <;> cases execution <;> simp [rustEconomicEnact, eq_comm]

private theorem guard_seq {p : Prop} [Decidable p] (x : Option α) (y : α) :
    ((guard p : Option Unit).bind fun _ => x) = some y ↔ p ∧ x = some y := by
  by_cases hp : p <;> simp [guard, hp, failure]

theorem due_refines (cert : Certificate) (a : Anchor) :
    rustDue cert a = some () ↔ due cert.closed a cert.delay := by
  by_cases fits : cert.closed.time + cert.delay ≤ u64Max
  · simp only [rustDue, rustClock, fits, if_true, pure, due,
      decide_eq_true_eq, Bool.or_eq_true, Bool.and_eq_true, beq_iff_eq, Bool.not_eq_true',
      decide_eq_false_iff_not, Nat.not_lt]
    simp [guard_seq, Bind.bind]
    grind
  · simp [rustDue, rustClock, fits, due]

theorem head_refines (c : Context) (row : Option Record) : rustHead c row = observed c row := by
  cases row with
  | none => rfl
  | some r =>
    cases hh : c.fingerprint r with
    | none => simp [rustHead, observed, hh]
    | some val => by_cases hz : val = 0 <;> simp [rustHead, observed, hh, hz, guard, failure]

private theorem envelope_iff {c cs} : rustEnvelope c cs 1 ↔
    cs.network = c.network ∧ cs.root = .universal ∧ satAdd c.atPass.height 1 ≤ cs.effective := by
  simp [rustEnvelope, Bool.and_eq_true, Nat.not_lt, and_assoc]

/-- Project the native outcome after deterministic errors have discarded their private writes. -/
def nativeVerdict (before : Option Record) : NativeResult → Option (Verdict × Option Record)
  | .ok row => some (.enacted, row)
  | .rejected _ => some (.failed, before)
  | .deferred _ => none

theorem native_refines {h : Host} (readable : h.globalReadable = true) (c : Context) (a : Action)
    (row : Option Record) : nativeVerdict row (rustNative h c a row) = effect c a row := by
  cases hg : c.global <;> simp [effect, rustNative, readable, hg, nativeVerdict, Id.run]
  cases a with
  | schedule cs proposed notice =>
    by_cases good : cs.network = c.network ∧ cs.root = .universal ∧ satAdd c.atPass.height 1 ≤ cs.effective
    · have he := envelope_iff.mpr good
      obtain ⟨hn, hr, hh⟩ := good
      cases ha : c.admitSchedule cs <;> cases row <;> simp [hn, hr, hh, he, ha, scheduled]
    · have he : rustEnvelope c cs 1 = false := Bool.eq_false_iff.mpr (fun ok => good (envelope_iff.mp ok))
      simp [good, he]
  | cancel id =>
    cases row with
    | none => rfl
    | some r => by_cases good : r.status = .scheduled <;> simp [good, rustScheduled]

private theorem gate_accepts {c cert before} (hg : rustGate c cert before = some ()) :
    c.requestedAttempt = cert.attempt ∧ before.terminal.isNone ∧ rustProduction c cert.purpose ∧
      due cert.closed c.atPass cert.delay := by
  cases hd : rustDue cert c.atPass with
  | none => simp [rustGate, hd] at hg
  | some u =>
    cases u
    have ht := (due_refines cert c.atPass).mp hd
    simpa [rustGate, hd, guard_seq, ht] using hg

private def Active (c : Context) (h : Host) : Purpose → Bool
  | .bootstrap owner plan => h.authorityReadable && (owner == c.ownerAuthorization && c.activeBootstrap == some plan)
  | _ => true

private theorem authorized_of_active {h c p} (prod : rustProduction c p)
    (active : Active c h p) : authorized c p := by
  cases p <;> simp_all [rustProduction, rustValidate, rustRecognized, Active, authorized]

private theorem prepared_refines {h c cert before tx receipt}
    (accepted : rustPrepare h c cert before = some (tx, receipt)) :
    ∃ v row, prepare c cert before = some (v, row) ∧
      tx = { before with record := row, terminal := some v } ∧
      receipt = ⟨cert.attempt, c.atPass, v⟩ ∧ c.atPass.height ≠ 0 ∧ Active c h cert.purpose := by
  simp only [rustPrepare, head_refines, markedEnacted, markedFailed, markedSuperseded] at accepted
  cases hg : rustGate c cert before with
  | none => simp [hg] at accepted
  | some u =>
    cases u
    cases ho : observed c before.record with
    | none => simp [hg, ho] at accepted
    | some head =>
      by_cases eqHead : head = cert.expected
      · cases hn : rustNative h c cert.action before.record with
        | deferred _ => simp [hg, ho, eqHead, hn] at accepted
        | ok row =>
          have readable : h.globalReadable := by
            cases hr : h.globalReadable <;> simp_all [rustNative]
          have ref := native_refines readable c cert.action before.record
          rw [hn] at ref
          refine ⟨.enacted, row, ?_, ?_⟩
          · simpa [prepare, ho, eqHead, nativeVerdict] using ref.symm
          · simp [hg, ho, eqHead, hn, guard_seq] at accepted
            grind [Active]
        | rejected dirty =>
          have readable : h.globalReadable := by
            cases hr : h.globalReadable <;> simp_all [rustNative]
          have ref := native_refines readable c cert.action before.record
          rw [hn] at ref
          refine ⟨.failed, before.record, ?_, ?_⟩
          · simpa [prepare, ho, eqHead, nativeVerdict] using ref.symm
          · simp [hg, ho, eqHead, hn, guard_seq] at accepted
            grind [Active]
      · refine ⟨.superseded, before.record, by simp [prepare, ho, eqHead], ?_⟩
        simp [hg, ho, eqHead, guard_seq] at accepted
        grind [Active]

/-- A refusal stutters in both publicly observable places. Success publishes exactly the
abstract step and adds exactly its World receipt to this block's custody. -/
def Refines (c : Context) (cert : Certificate) (before : Rows) (result : Publication) : Prop :=
  result = ⟨false, before, none⟩ ∨
    ∃ after receipt, result = ⟨true, after, some receipt⟩ ∧
      execute c cert before = some after ∧ after.receipt = some receipt

/-- Every projected runtime upgrade at the G3 block-start entry point forward-simulates the model,
including all local refusal choices and all private rows left by a failed native effect. -/
theorem apply_refines (h : Host) (c : Context) (cert : Certificate) (before : Rows) :
    Refines c cert before (rustApply h c cert before) := by
  unfold rustApply
  simp only [Id.run, pure, Bind.bind, Bool.not_eq_true']
  split
  · exact Or.inl rfl
  split
  · exact Or.inl rfl
  cases hg : rustGate c cert before with
  | none => exact Or.inl rfl
  | some u =>
    cases u
    simp only [Option.isNone_some, Bool.false_eq_true, ↓reduceIte]
    cases hs : c.selected with
    | false => exact Or.inl rfl
    | true =>
      cases hp : rustPrepare h c cert before with
      | none => exact Or.inl rfl
      | some pair =>
        obtain ⟨tx, receipt⟩ := pair
        change Refines c cert before (rustPublish h c before tx receipt)
        obtain ⟨v, row, valid, rfl, rfl, height, active⟩ := prepared_refines hp
        obtain ⟨id, terminal, prod, time⟩ := gate_accepts hg
        have eligibleNow : eligible c cert before := by
          simp [eligible, id, terminal, authorized_of_active prod active, time, hs]
        cases prev : before.receipt with
        | some _ => exact Or.inl (by simp [rustPublish])
        | none =>
          cases store : h.receiptStorage with
          | false => exact Or.inl (by simp [rustPublish, store])
          | true =>
            cases ready : rustPreflight h with
            | false => exact Or.inl (by simp [rustPublish, rustPhysical, store, ready])
            | true =>
              have guards : h.finalStateReady ∧ h.triggerReady ∧ h.executionReady := by
                simpa [rustPreflight, Bool.and_eq_true, and_assoc] using ready
              cases admit : c.admitReceipt ⟨cert.attempt, c.atPass, v⟩ with
              | false => exact Or.inl (by simp [rustPublish, rustPhysical, store, ready, admit])
              | true =>
                let receipt : Receipt := ⟨cert.attempt, c.atPass, v⟩
                refine Or.inr ⟨⟨row, some v, some receipt⟩, receipt, ?_, ?_, rfl⟩
                · simp [rustPublish, rustPhysical, rustStateApplyPrepared, rustWorldApply, guards.2.1, guards.2.2, receipt, store, ready, admit]
                exact committed_iff.mpr ⟨eligibleNow, v, row, valid, prev, height, admit, rfl⟩

/-- With all child, lookup, hash and storage owners available, a modeled successful step
is physically published. Native schedule admission and receipt custody remain arbitrary. -/
def available (dirty : Option Record) : Host := by
  constructor <;> first | exact true | exact dirty

private theorem prepare_available {c cert before v row} (dirty : Option Record)
    (isEligible : eligible c cert before) (greater : c.atPass.height ≠ 0)
    (model : prepare c cert before = some (v, row)) :
    rustPrepare (available dirty) c cert before =
      some ({ before with record := row, terminal := some v }, ⟨cert.attempt, c.atPass, v⟩) ∧
    rustGate c cert before = some () ∧ c.selected := by
  obtain ⟨id, terminal, auth, timed, sel⟩ : c.requestedAttempt = cert.attempt ∧
    before.terminal = none ∧ authorized c cert.purpose ∧ due cert.closed c.atPass cert.delay ∧ c.selected := by
    simpa [eligible, Bool.and_eq_true, and_assoc] using isEligible
  have prod : rustProduction c cert.purpose := by
    cases hp : cert.purpose <;> simp_all [rustProduction, rustValidate, rustRecognized, authorized]
  have gate : rustGate c cert before = some () := by
    simp [rustGate, id, terminal, prod, (due_refines _ _).mpr timed, guard]
  refine ⟨?_, gate, sel⟩
  have active : (match cert.purpose with
    | .bootstrap owner plan => owner == c.ownerAuthorization && c.activeBootstrap == some plan
    | _ => true) = true := by
    cases hp : cert.purpose <;> simp_all [authorized]
  cases head : observed c before.record with
  | none => simp [prepare, head] at model
  | some x =>
    by_cases equal : x = cert.expected
    · cases native : rustNative (available dirty) c cert.action before.record <;>
        have ref := native_refines (h := available dirty) (by rfl) c cert.action before.record <;>
        rw [native] at ref <;>
        simp [prepare, head, equal, ← ref, nativeVerdict] at model
      all_goals simp only [available] at native
                obtain ⟨rfl, rfl⟩ := model
                cases purpose : cert.purpose <;> simp_all [rustPrepare, head_refines, available,
                  markedEnacted, markedFailed, guard]
    · simp [prepare, head, equal] at model
      obtain ⟨rfl, rfl⟩ := model
      cases purpose : cert.purpose <;> simp_all [rustPrepare, head_refines, available, markedSuperseded, guard]

theorem available_refines_back {c cert before after} (dirty : Option Record)
    (model : execute c cert before = some after) :
    rustApply (available dirty) c cert before = ⟨true, after, after.receipt⟩ := by
  obtain ⟨eligibleNow, v, row, valid, previous, positive, custody, rfl⟩ := committed_iff.mp model
  obtain ⟨prepared, gate, selected⟩ := prepare_available dirty eligibleNow positive valid
  simp only [available] at prepared
  simp [rustApply, prepared, gate, selected, rustPublish, rustPhysical, rustStateApplyPrepared,
    rustWorldApply, rustPreflight, available, previous, custody]

/-- The pass dispatches its EnactParliament variant to the verified G3 owner. -/
theorem g3_item_refines (h : Host) (c : Context) (cert : Certificate) (before : Rows) :
    Refines c cert before (rustG3Item h c cert before) := apply_refines h c cert before

end ParliamentUpgrade.G3Rust
