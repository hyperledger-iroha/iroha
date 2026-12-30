import ParliamentUpgrade.RustRefinement
import ParliamentUpgrade.ScheduleAdmissionRefinement

/-! Sufficient conditions on the actual G3 scheduling branch and on receipt custody.
The rollback child may be unavailable on a successful schedule. -/
-- Rust: crates/iroha_core/src/governance/parliament_anonymous/world_pass/runtime_upgrade.rs::pub(super) fn apply(
-- Rust: crates/iroha_core/src/runtime/change_set/anonymous.rs::pub(crate) fn enact(
-- Rust: crates/iroha_core/src/state/governance_start.rs::pub(crate) fn publish_parliament_enactment(

namespace ParliamentUpgrade.SchedulePublication
open Enactment
open Iroha.Isi.Runtime.ChangeSets (ChangeSet Notice)

/-- Native outcomes needed on the successful path. The active authority must be
readable only for a bootstrap certificate. -/
structure Available (h : G3Rust.Host) (purpose : Purpose) : Prop where
  preflightChild : h.preflightChild
  effectChild : h.effectChild
  stored : h.storedAttempt
  kind : h.runtimeKind
  authority : ∀ auth plan, purpose = .bootstrap auth plan → h.authorityReadable
  head : h.headReadable
  global : h.globalReadable
  digest : h.digestAvailable
  mark : h.markingAllowed
  prepared : h.preparedStorage
  receipt : h.receiptStorage
  state : h.finalStateReady
  triggers : h.triggerReady
  execution : h.executionReady

structure Ready (ctx : Context) (world : ScheduleAdmission.Host) (g : G3Rust.Host)
    (cert : Certificate) (cs : ChangeSet) (existingReceipt : Option Receipt) : Prop where
  requested : ctx.requestedAttempt = cert.attempt
  authorized : Enactment.authorized ctx cert.purpose
  due : Enactment.due cert.closed ctx.atPass cert.delay
  selected : ctx.selected
  available : Available g cert.purpose
  global : ctx.global
  network : cs.network = ctx.network
  universal : cs.root = .universal
  future : Iroha.Isi.Runtime.satAdd ctx.atPass.height 1 ≤ cs.effective
  width : ctx.supportWindow cs = ScheduleAdmission.projectedWindow world cs
  admitted : ScheduleAdmission.Admitted world cs
  fresh : ScheduleAdmission.findRow world cs.id = none
  firstReceipt : existingReceipt = none

def receipt (c : Context) (cert : Certificate) : Receipt := ⟨cert.attempt, c.atPass, .enacted⟩

def after (c : Context) (cert : Certificate) (cs : ChangeSet) (proposed : Nat) (notice : Notice) : Rows :=
  ⟨some (scheduled c.atPass cs proposed notice (c.supportWindow cs)), some .enacted, some (receipt c cert)⟩

/-- The model constructs the exact World, receipt and custody append directly from
the positive branch's inputs. No publication or outcome is assumed. -/
theorem publish {ctx world g cert cs existingReceipt proposed notice} {e : ReceiptRefinement.Env α}
    {xs : List (ReceiptRefinement.Raw α)} {payload : Receipt → α}
    (conditions : Ready ctx world g cert cs existingReceipt)
    (action : cert.action = .schedule cs proposed notice) (head : cert.expected = none)
    (space : ReceiptCustody.admits (RustRefinement.blockView e payload)
      (ReceiptRefinement.viewVec xs) (receipt ctx cert)) :
    G3Rust.rustG3Item g (RustRefinement.custodyContext (ScheduleAdmission.context world ctx) e xs payload)
      cert ⟨ScheduleAdmission.findRow world cs.id, none, existingReceipt⟩ =
      ⟨true, after ctx cert cs proposed notice, some (receipt ctx cert)⟩ ∧
    ReceiptRefinement.admit e (RustRefinement.raw payload (receipt ctx cert)) xs =
      (none, xs ++ [RustRefinement.raw payload (receipt ctx cert)]) := by
  let c := RustRefinement.custodyContext (ScheduleAdmission.context world ctx) e xs payload
  have accept : c.admitReceipt (receipt ctx cert) = true := by
    simpa [c, RustRefinement.custody_context_exact, ReceiptCustody.withCustody] using space
  have positive : ctx.atPass.height ≠ 0 := Nat.ne_of_gt (of_decide_eq_true space).1
  have due : G3Rust.rustDue cert c.atPass = some () := (G3Rust.due_refines ..).2 conditions.due
  have production : G3Rust.rustProduction c cert.purpose = true := by
    have ok := conditions.authorized
    cases hp : cert.purpose <;> simp_all [G3Rust.rustProduction, G3Rust.rustValidate,
      G3Rust.rustRecognized, authorized, c, RustRefinement.custodyContext, ScheduleAdmission.context]
  have authority : (match cert.purpose with
      | .bootstrap _ plan => g.authorityReadable && c.activeBootstrap == some plan
      | _ => true) = true := by
    have ok := conditions.authorized
    cases hp : cert.purpose with
    | candidate | qualified => rfl
    | bootstrap a p =>
      have read := conditions.available.authority a p hp
      have active : (ctx.activeBootstrap == some p) = true := by
        simp only [hp, Enactment.authorized, Bool.and_eq_true] at ok
        exact ok.2
      exact Bool.and_eq_true_iff.mpr ⟨read, active⟩
  have admit : c.admitSchedule cs = .accept := by
    change ScheduleAdmission.admission (ScheduleAdmission.check world cs) = .accept
    rw [(ScheduleAdmission.check_iff ..).2 conditions.admitted]
    rfl
  have envelope : G3Rust.rustEnvelope c cs 1 = true := by
    simp [G3Rust.rustEnvelope, c, RustRefinement.custodyContext, ScheduleAdmission.context,
      conditions.network, conditions.universal, Nat.not_lt_of_ge conditions.future]
  have gate : G3Rust.rustGate c cert ⟨none, none, none⟩ = some () := by
    have id : c.requestedAttempt = cert.attempt := conditions.requested
    simp [G3Rust.rustGate, id, production, due, guard]
  have scope : c.global = true := conditions.global
  have selected : c.selected = true := conditions.selected
  have width : c.supportWindow cs = ctx.supportWindow cs := conditions.width.symm
  have native : G3Rust.rustNative g c cert.action none =
      .ok (some (scheduled ctx.atPass cs proposed notice (ctx.supportWindow cs))) := by
    simp [G3Rust.rustNative, action, conditions.available.global, scope, envelope, admit, scheduled, width]
    exact ⟨rfl, rfl⟩
  have prepared : G3Rust.rustPrepare g c cert ⟨none, none, none⟩ =
      some (⟨some (scheduled ctx.atPass cs proposed notice (ctx.supportWindow cs)), some .enacted, none⟩, receipt ctx cert) := by
    have pos : c.atPass.height ≠ 0 := positive
    cases hp : cert.purpose <;> simp only [hp] at authority <;>
      simp [G3Rust.rustPrepare, G3Rust.rustHead, gate, head, native, conditions.available.effectChild,
      conditions.available.stored, hp, authority, conditions.available.kind, conditions.available.head,
      conditions.available.mark, conditions.available.digest, conditions.available.prepared, pos,
      G3Rust.markedEnacted, receipt, guard] <;> rfl
  have published : G3Rust.rustApply g c cert ⟨ScheduleAdmission.findRow world cs.id, none, existingReceipt⟩ =
      ⟨true, after ctx cert cs proposed notice, some (receipt ctx cert)⟩ := by
    rw [conditions.firstReceipt, conditions.fresh]
    have anchor : (receipt ctx cert).atPass = c.atPass := rfl
    simp [G3Rust.rustApply, conditions.available.preflightChild, conditions.available.stored,
      gate, selected, prepared, G3Rust.rustPublish, G3Rust.rustPhysical, G3Rust.rustPreflight,
      G3Rust.rustStateApplyPrepared, G3Rust.rustWorldApply, conditions.available.state,
      conditions.available.triggers, conditions.available.execution, conditions.available.receipt,
      accept, after, anchor]
  exact ⟨published, (RustRefinement.published_custody published).2.2⟩

end ParliamentUpgrade.SchedulePublication
