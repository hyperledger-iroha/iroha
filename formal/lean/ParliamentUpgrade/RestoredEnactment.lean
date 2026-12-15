import ParliamentUpgrade.RestoreRefinement
import ParliamentUpgrade.SnapshotHeightRefinement
import ParliamentUpgrade.SnapshotCutsRefinement
import ParliamentUpgrade.CertificateHeader
import ParliamentUpgrade.SealRefinement
import ParliamentUpgrade.ScheduleAdmissionRefinement
import ParliamentUpgrade.RustRefinement

/-! Use the full certificate retained by a restored Core attempt. The native equality
compares the complete policy and rows before projecting them into the voting model. -/
-- Rust: crates/iroha_core/src/governance/parliament_anonymous.rs::fn build_certificate(
-- Rust: crates/iroha_core/src/governance/parliament_anonymous.rs::fn validate_restored_bodies(
-- Rust: crates/iroha_core/src/state/parliament_anonymous_tables.rs::pub(crate) fn validate_cut(
-- Rust: crates/iroha_core/src/state/deserialize_world.rs::pub(crate) fn validate_parliament_anonymous_tables(
-- Rust: crates/iroha_core/src/governance/parliament_anonymous/world_pass/runtime_upgrade.rs::pub(super) fn apply(

namespace ParliamentUpgrade.RestoredEnactment
open RestoreRust (Metadata Packet Calls Row)
open BallotBinding (BoundJury Claims Origin)
open Iroha.Isi.Runtime.ChangeSets (ChangeSet Notice)

/-- Getters on full Rust values and observations of the external algorithms. -/
structure Readers (P H D : Type) where
  purpose : P → CertificateHeaderRust.Purpose
  policy : H → CertificateHeaderRust.Policy
  head : D → CertificateHeaderRust.ExpectedHead
  /-- Equality-preserving identifier of a complete present head within the projection. -/
  presentKey : Nat → Nat → Nat → Nat
  presentKey_faithful : ∀ s v h s' v' h', presentKey s v h = presentKey s' v' h' →
    s = s' ∧ v = v' ∧ h = h'
  /-- Canonical identifier computed for the original runtime action's subject. -/
  subject : Enactment.Action → Option Nat
  seals : SealRust.Identities
  fields : Nat → SealRust.Fields

def header (r : Readers P H D) (m : Metadata P H D) : CertificateHeaderRust.Header where
  purpose := r.purpose m.purpose
  content := m.content
  attempt := m.attempt
  sequence := m.sequence
  risk := m.risk
  effect := m.effect
  expectedHead := r.head m.expectedHead
  policy := r.policy m.policy

def calls (r : Readers P H D) (c : Calls S R) (d : BindingRust.Digests)
    (h : CertificateHeaderRust.Header) : CertificateHeaderRust.Calls where
  body := SealRust.bodyCalls c.body r.seals ⟨h.targets, h.maxSortitionRetries.toNat⟩ r.fields
  attemptId := fun content seq => d.attempt content seq.toNat

def bindingInputs (r : Readers P H D) (m : Metadata P H D) (a : Enactment.Action)
    (remaining : BindingRust.Inputs) : BindingRust.Inputs :=
  let h := header r m
  { remaining with
    purposeValid := CertificateHeaderRust.purposeValid h.purpose
    purposeAdmits := RestoreRust.purposeAdmitsRuntime h.purpose
    policyValid := h.policy.valid
    bindingPolicy := h.policy.binding.isSome
    headValid := RestoreRust.headValid h.expectedHead
    headSubject := RestoreRust.headSubject h.expectedHead
    calculatedSubject := r.subject a
    maxRetries := h.policy.sortition.maxGovernanceRetries.toNat
    maxRedraws := h.policy.sortition.redraws }

def bodyContext (r : Readers P H D) (c : Calls S R) (d : BindingRust.Digests)
    (m : Metadata P H D) : Calls S R :=
  let h := header r m
  { c with body := CertificateHeaderRust.bodyCalls (calls r c d h) h }

def validated (r : Readers P H D) (c : Calls S R) (d : BindingRust.Digests)
    (cert : Packet P H D R) : Option Parliament.Evidence :=
  let h := header r cert.toMetadata
  CertificateHeaderRust.validate (calls r c d h) h (cert.rows.map c.view)

def expected (r : Readers P H D) : CertificateHeaderRust.ExpectedHead → Option Nat
  | .absent _ => none
  | .present subject ver root => some (r.presentKey subject ver root)

/-- Once both subjects are checked against the exact action, the projected CAS
comparison agrees in both directions with structural equality of complete Rust heads. -/
theorem expected_eq {r : Readers P H D} {a b : CertificateHeaderRust.ExpectedHead}
    (subjects : RestoreRust.headSubject a = RestoreRust.headSubject b) :
    expected r a = expected r b ↔ a = b := by
  constructor
  · intro eq
    cases a <;> cases b <;> simp_all [expected, RestoreRust.headSubject]
    exact r.presentKey_faithful _ _ _ _ _ _ eq |>.2
  · rintro rfl
    rfl

def proposal (r : Readers P H D) (m : Metadata P H D) (o : Origin) (a : Enactment.Action)
    (network : Nat) (e : Parliament.Evidence) : Proposal :=
  let h := header r m
  let identity : Claims := ⟨network, m.attempt, m.content, o.digest⟩
  { attempt := m.attempt, action := a, origin := m.origin o, delay := h.delay
    emergency := decide (m.risk.val = 3)
    purpose := match h.purpose with
      | .candidate .. => .candidate | .qualified digest => .qualified digest
      | .bootstrap auth plan => .bootstrap auth plan
    expected := expected r h.expectedHead
    ballots := ⟨e.requiredPublic, e.findings, ⟨e.policy, identity⟩,
      e.confirmation.map (fun j => ⟨j, identity⟩)⟩ }

/-- Run the restore validation at the certified branch and read its projected proposal.
The check and the projection observe the same immutable certificate and providers. -/
def restore [DecidableEq S] [DecidableEq P] [DecidableEq H] [DecidableEq D] [DecidableEq R]
    (r : Readers P H D) (c : Calls S R) (d : BindingRust.Digests) (i : BindingRust.Inputs)
    (o : Origin) (action : Enactment.Action) (network : Nat) (m : Metadata P H D)
    (bodies : List (Nat × S)) (results : List (Nat × R)) (cert : Packet P H D R)
    (status : RestoreRust.Status) (aux : RestoreRust.Remaining) : Option Proposal := do
  RestoreRust.validate (bodyContext r c d m) d (bindingInputs r m action i) o action network m bodies results (some cert) status aux
    (fun stored => (validated r c d stored).isSome)
  let e ← validated r c d cert
  return proposal r m o action network e

private theorem projection (r : Readers P H D) (m : Metadata P H D) (o a net e) :
    (proposal r m o a net e).evidence = e := by
  cases e with
  | mk roles findings policy confirmation => cases confirmation <;> rfl

private theorem option_ok {x : Option α} {f : α → Option β} {v : β} :
    (x >>= f) = some v ↔ ∃ a, x = some a ∧ f a = some v := by cases x <;> simp

/-- A successful restore supplies the exact retained packet, origin checks, every closure
and both juries required by the enactment theorem. -/
theorem restore_checked [DecidableEq S] [DecidableEq P] [DecidableEq H] [DecidableEq D] [DecidableEq R]
    {r : Readers P H D} {c : Calls S R} {d i o action network m bodies results cert status aux p}
    (ok : restore r c d i o action network m bodies results cert status aux = some p) :
    cert = RestoreRust.build m results ∧ p.action = action ∧
    p.expected = expected r (r.head m.expectedHead) ∧
    BindingRust.bindings d (bindingInputs r m action i) p.origin p.action p.attempt = some () ∧
    Nonempty (RustRefinement.CheckedCertificate p network c.closure) := by
  simp only [restore, option_ok, Option.pure_def, Option.some.injEq] at ok
  obtain ⟨u, validatedState, e, accepted, rfl⟩ := ok
  cases u
  obtain ⟨origin, tables, rfl, _⟩ := RestoreRust.restored validatedState
  let h := header r m
  let hc := calls r c d h
  let bc := CertificateHeaderRust.bodyCalls hc h
  let raw := (results.map Prod.snd).map c.view
  have valid : CertificateRust.validateCertificate bc m.content m.attempt m.risk
      (CertificateHeaderRust.preamble hc h raw) h.requiredRoles raw h.delay = some e := accepted
  have close : ∀ s b, (s, CertificateRust.Payload.ballot b) ∈ raw →
      BindingRust.closure c.closure s.seal (m.origin o) m.attempt network b.closure = some () :=
    fun _ _ mem => RestoreRust.all_closures (c := bodyContext r c d m) tables mem
  have liftJury {role j} (mem : RestoreRust.Represents raw role j) :
      RustRefinement.juryIn raw role ⟨j, ⟨network, m.attempt, m.content, o.digest⟩⟩ := by
    obtain ⟨s, b, member, tag, rfl⟩ := mem
    exact ⟨s, b, member, tag, by simp only [show b.claims = _ from BindingRust.closure_checked (close s b member), Metadata.origin]⟩
  obtain ⟨policy, confirmation⟩ := RestoreRust.validator_selects valid
  refine ⟨rfl, rfl, rfl, origin, ⟨⟨bc, m.risk, CertificateHeaderRust.preamble hc h raw, h.requiredRoles,
    raw, rfl, ?_, close, liftJury policy, ?_⟩⟩⟩
  · rw [projection]
    exact valid
  · intro j hj
    change e.confirmation.map _ = some j at hj
    obtain ⟨v, hv, rfl⟩ := Option.map_eq_some_iff.mp hj
    exact liftJury (confirmation v hv)

/-- Every restored sealed body uses the frozen roster target and request identity.
The same header supplies the governance delay checked at the certifying closure. -/
theorem restored_request_clocks
    [DecidableEq S] [DecidableEq P] [DecidableEq H] [DecidableEq D] [DecidableEq R]
    {r : Readers P H D} {c : Calls S R} {d i o a network m bodies results cert status aux p}
    (ok : restore r c d i o a network m bodies results cert status aux = some p) :
    let h := header r cert.toMetadata
    p.evidence.requiredPublic = h.requiredRoles.filter (· < 8) ∧
    p.evidence.certifiedTime + h.delay < 2^64 ∧
    ∀ s payload, (s, payload) ∈ cert.rows.map c.view →
      SealRust.SealValid r.seals ⟨h.targets, h.maxSortitionRetries.toNat⟩ h.attempt s (r.fields s.payload) ∧
      s.requestHeight < s.pulseHeight ∧ s.pulseHeight < s.height := by
  simp only [restore, option_ok, Option.pure_def, Option.some.injEq] at ok
  obtain ⟨_, _, e, valid, rfl⟩ := ok
  rw [projection]
  let h := header r cert.toMetadata
  let hc := calls r c d h
  have accepted : CertificateHeaderRust.validate hc h (cert.rows.map c.view) = some e := valid
  have time := CertificateHeaderRust.rust_certification_chronology accepted
  let rawCalls := { c.body with policy := h.ballotPolicy }
  exact ⟨time.1, time.2.1, SealRust.certificate_seals (h := rawCalls)
    (p := ⟨h.targets, h.maxSortitionRetries.toNat⟩) (ids := r.seals) (fields := r.fields)
    (preamble := CertificateHeaderRust.preamble hc h (cert.rows.map c.view))
    (required := h.requiredRoles) (delay := h.delay) (risk := h.risk) (content := h.content) accepted⟩

/-- The height validator observes the same attempt identifier, stored results and
retained certificate that Core passed through structural validation. -/
def cutAttempt (c : Calls S R) (m : Metadata P H D) (results : List (Nat × R))
    (cert : Packet P H D R) (facts : SnapshotHeight.Facts) : SnapshotHeight.StoredAttempt :=
  ⟨m.attempt, facts, results.map (fun row => c.view row.2), some (cert.rows.map c.view)⟩

/-- A decoded certified runtime attempt. The World can also contain attempts of
other purposes and statuses, each subject to its own native validation. -/
structure CertifiedRow (S P H D R : Type) where
  inputs : BindingRust.Inputs
  origin : Origin
  action : Enactment.Action
  metadata : Metadata P H D
  bodies : List (Nat × S)
  results : List (Nat × R)
  cert : Packet P H D R
  remaining : RestoreRust.Remaining
  heights : SnapshotHeight.Facts

/-- Both World passes traverse the same raw rows. For a certified runtime row,
the structural pass calls the Core validator on that row and the supplied network. -/
def worldAccepts [DecidableEq S] [DecidableEq P] [DecidableEq H] [DecidableEq D] [DecidableEq R]
    (r : Readers P H D) (c : Calls S R) (d : BindingRust.Digests) (cut network : Nat)
    (otherHeights : A → SnapshotHeight.StoredAttempt) (otherChecks : Nat → A → Bool)
    (w : SnapshotHeight.WorldChecks (CertifiedRow S P H D R ⊕ A)) (table : List (Nat × (CertifiedRow S P H D R ⊕ A))) :=
  let effective := { w with
    terminal := fun entry => match entry with
      | .inl row => RestoreRust.terminal (r.purpose row.metadata.purpose) .certified
      | .inr _ => w.terminal entry
    purpose := fun entry => match entry with
      | .inl row => match r.purpose row.metadata.purpose with
        | .bootstrap auth plan => some (auth, plan)
        | _ => none
      | .inr _ => w.purpose entry }
  SnapshotHeight.validateWorldCut cut network
    (Sum.elim (fun row => cutAttempt c row.metadata row.results row.cert row.heights) otherHeights)
    (fun net => Sum.elim (fun row =>
      (RestoreRust.validate (bodyContext r c d row.metadata) d (bindingInputs r row.metadata row.action row.inputs)
        row.origin row.action net row.metadata row.bodies row.results (some row.cert) .certified row.remaining
        (fun cert => (validated r c d cert).isSome)).isSome) (otherChecks net)) effective table

/-- Exact table rows and the storage observations at one cut. -/
structure WorldTables (S P H D R A : Type) where
  checks : SnapshotHeight.WorldChecks (CertifiedRow S P H D R ⊕ A)
  attempts : List (Nat × (CertifiedRow S P H D R ⊕ A))

def acceptsCut [DecidableEq S] [DecidableEq P] [DecidableEq H] [DecidableEq D] [DecidableEq R]
    (r : Readers P H D) (c : Calls S R) (d : BindingRust.Digests)
    (otherHeights : A → SnapshotHeight.StoredAttempt) (otherChecks : Nat → A → Bool)
    (tables : WorldTables S P H D R A) (chain network height : Nat) : Bool :=
  worldAccepts r c d height network otherHeights otherChecks { tables.checks with chain := chain } tables.attempts

/-- Read the proposal and retained certificate of a particular certified row after
the two native World passes, before any later governance or activation inputs. -/
theorem certified_in_snapshot
    [DecidableEq S] [DecidableEq P] [DecidableEq H] [DecidableEq D] [DecidableEq R]
    {r : Readers P H D} {c : Calls S R} {d i o m bodies results cert aux action}
    {cut key facts chain network} {otherHeights : A → SnapshotHeight.StoredAttempt} {otherChecks}
    {view : W → WorldTables S P H D R A} {rollback : W → B → Except E (WorldTables S P H D R A)}
    {world : W} {budget : B}
    (snapshot : SnapshotCuts.validate view rollback (SnapshotCuts.checkBool (acceptsCut r c d otherHeights otherChecks))
      () world chain network cut budget = .ok ())
    (stored : (key, Sum.inl ⟨i, o, action, m, bodies, results, cert, aux, facts⟩) ∈ (view world).attempts) :
    ∃ p, restore r c d i o action network m bodies results cert .certified aux = some p ∧
    cert = RestoreRust.build m results ∧ key = cert.attempt ∧
    (∀ row ∈ cert.rows.map c.view, SnapshotHeight.RowBound cut row) ∧
    ∃ prior, rollback world budget = .ok prior ∧ acceptsCut r c d otherHeights otherChecks prior chain network (cut - 1) = true := by
  obtain ⟨current, prior, rolledBack, previous⟩ := SnapshotCuts.successful_cuts snapshot
  have cutAccepted := (SnapshotCuts.checkBool_ok ..).mp current
  obtain ⟨keyMatches, withinCut, checkedRow⟩ := SnapshotHeight.world_attempt cutAccepted stored
  have native : RestoreRust.validate (bodyContext r c d m) d (bindingInputs r m action i)
      o action network m bodies results (some cert) .certified aux
      (fun cert => (validated r c d cert).isSome) = some () := by
    change (RestoreRust.validate ..).isSome = true at checkedRow
    obtain ⟨u, hu⟩ := Option.isSome_iff_exists.mp checkedRow
    cases u
    exact hu
  obtain ⟨evidence, read⟩ := Option.isSome_iff_exists.mp (RestoreRust.restored native).2.2.2
  let p := proposal r m o action network evidence
  have restored : restore r c d i o action network m bodies results cert .certified aux = some p := by
    simp [restore, native, read, p]
  have exactPacket := (restore_checked restored).1
  have keyEq : key = cert.attempt := by rw [exactPacket]; exact keyMatches
  exact ⟨p, restored, exactPacket, keyEq, SnapshotHeight.certificate_rows withinCut,
    ⟨prior, rolledBack, (SnapshotCuts.checkBool_ok ..).mp previous⟩⟩

/-- From Core's successful two-cut snapshot check and a certified attempt at its
current cut, through the G3 write and signed activation. Both cuts must pass on
the same network, even when the committed height is zero. -/
theorem restored_schedule_activates
    [DecidableEq S] [DecidableEq P] [DecidableEq H] [DecidableEq D] [DecidableEq R]
    {r : Readers P H D} {c : Calls S R} {d i o m bodies results cert aux}
    {cut key facts chain} {otherHeights : A → SnapshotHeight.StoredAttempt} {otherChecks}
    {view : W → WorldTables S P H D R A} {rollback : W → B → Except E (WorldTables S P H D R A)}
    {world : W} {budget : B}
    {ctx : Enactment.Context} {schedule : ScheduleAdmission.Host} {g : G3Rust.Host}
    {cs : ChangeSet} {proposed : Nat} {notice : Notice} {after : Enactment.Rows} {existingReceipt : Option Enactment.Receipt}
    {receipt : Enactment.Receipt} {e : ReceiptRefinement.Env α} {xs : List (ReceiptRefinement.Raw α)}
    {payload : Enactment.Receipt → α} {votes} {block : Upgrade.Block} {store obs row}
    (snapshot : SnapshotCuts.validate view rollback (SnapshotCuts.checkBool (acceptsCut r c d otherHeights otherChecks))
      () world chain ctx.network cut budget = .ok ())
    (stored : (key, Sum.inl ⟨i, o, .schedule cs proposed notice, m, bodies, results, cert, aux, facts⟩) ∈ (view world).attempts) :
    ∃ p, restore r c d i o (.schedule cs proposed notice) ctx.network m bodies results cert .certified aux = some p ∧
    cert = RestoreRust.build m results ∧ key = cert.attempt ∧
    (∀ row ∈ cert.rows.map c.view, SnapshotHeight.RowBound cut row) ∧
    (∃ prior, rollback world budget = .ok prior ∧ acceptsCut r c d otherHeights otherChecks prior chain ctx.network (cut - 1) = true) ∧
    (G3Rust.rustApply g (RustRefinement.custodyContext (ScheduleAdmission.context schedule ctx) e xs payload)
      p.certificate ⟨ScheduleAdmission.findRow schedule cs.id, none, existingReceipt⟩ = ⟨true, after, some receipt⟩ →
    after.terminal = some .enacted →
    AttestationRust.Trace (Enactment.scheduled ctx.atPass cs proposed notice (ScheduleAdmission.projectedWindow schedule cs)) votes →
    ActivationRust.runRow block cs.id
      { Enactment.scheduled ctx.atPass cs proposed notice (ScheduleAdmission.projectedWindow schedule cs) with attestations := votes } store obs = some row →
    row.outcome = .activated →
    (∃ subject, r.subject (.schedule cs proposed notice) = some subject ∧
      r.head cert.expectedHead = .absent subject) ∧ ScheduleAdmission.Admitted schedule cs ∧
    ScheduleAdmission.findRow schedule cs.id = none ∧
    Parliament.ApprovalRule .policy p.emergency p.evidence.policy.tally ∧
    after.receipt = some ⟨p.attempt, ctx.atPass, .enacted⟩ ∧
    ReceiptRefinement.admit e (RustRefinement.raw payload receipt) xs =
      (none, xs ++ [RustRefinement.raw payload receipt]) ∧
    store.selection = cs.predecessor ∧ row.store.selection = cs.successor ∧ cs.effective ≤ block.height ∧
    block.height < Upgrade.windowEnd (Enactment.scheduled ctx.atPass cs proposed notice (ScheduleAdmission.projectedWindow schedule cs)) ∧
    ∀ v ∈ block.committee, ∃ a ∈ votes,
      Upgrade.Counted block.verify v cs.id block.height a ∧ BoundTo a cs) := by
  obtain ⟨p, restored, exactPacket, keyEq, withinCut, prior⟩ := certified_in_snapshot snapshot stored
  obtain ⟨_, action, expect, origin, ⟨checked⟩⟩ := restore_checked restored
  refine ⟨p, restored, exactPacket, keyEq, withinCut, prior, ?_⟩
  intro pub enacted signed start active
  let actual := RustRefinement.custodyContext (ScheduleAdmission.context schedule ctx) e xs payload
  have step := RustRefinement.certified_step (ctx := actual) origin checked pub
  obtain ⟨_, _, exec⟩ := certificate_checks step
  obtain ⟨_, v, record, prep, _, _, _, final⟩ := Enactment.committed_iff.mp exec
  have verdict : v = .enacted := by simpa [final] using enacted
  subst v
  have eff := (Enactment.prepare_enacted prep).2
  rw [show p.certificate.action = .schedule cs proposed notice from action] at eff
  have gate := Enactment.schedule_effect_iff.mp eff
  have admit : ScheduleAdmission.admission (ScheduleAdmission.check schedule cs) = .accept := gate.2.2.2.2.1
  have checkedSchedule : ScheduleAdmission.check schedule cs = .ok () := by
    cases h : ScheduleAdmission.check schedule cs with
    | ok u => cases u; rfl
    | error why => cases why <;> simp [h, ScheduleAdmission.admission] at admit
  have emptyHead := (enacted_schedule action step enacted).2.2.2.1
  rw [expect] at emptyHead
  have canonical := (BindingRust.origin_and_subject_checked origin).2.2.2.2.2.2
  change r.subject (.schedule cs proposed notice) = some (RestoreRust.headSubject (r.head m.expectedHead)) at canonical
  have absent : ∃ subject, r.subject (.schedule cs proposed notice) = some subject ∧
      r.head cert.expectedHead = .absent subject := by
    rw [exactPacket]
    change ∃ subject, r.subject _ = _ ∧ r.head m.expectedHead = _
    cases hd : r.head m.expectedHead with
    | absent subj => exact ⟨subj, by simpa only [hd, RestoreRust.headSubject] using canonical, rfl⟩
    | present s v k => simp [hd, expected] at emptyHead
  refine ⟨absent, (ScheduleAdmission.check_iff ..).mp checkedSchedule,
    gate.2.2.2.2.2.1, ?_⟩
  exact RustRefinement.activated_certificate (ctx := ScheduleAdmission.context schedule ctx)
    action origin checked pub enacted signed start active

end ParliamentUpgrade.RestoredEnactment
