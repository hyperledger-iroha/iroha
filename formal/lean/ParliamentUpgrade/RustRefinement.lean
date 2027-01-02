import ParliamentUpgrade.ActivationRust
import ParliamentUpgrade.BootstrapRefinement
import ParliamentUpgrade.CorpusClosure
import ParliamentUpgrade.CertificateRefinement
import ParliamentUpgrade.AttestationRust
import ParliamentUpgrade.G3Rust
import ParliamentUpgrade.ReceiptRefinement
import ParliamentUpgrade.Examples

/-! Composition over a World attempt and subject. Use the returned custody decision in the
handler, and carry the actual row written by that handler to the later activation call. -/

-- Rust: crates/iroha_core/src/governance/parliament_anonymous/world_pass/runtime_upgrade.rs::pub(super) fn apply(
-- Rust: crates/iroha_core/src/runtime/change_set.rs::pub fn activate_due(
-- Rust: crates/iroha_data_model/src/governance/anonymous_ballot/runtime_enactment.rs::pub fn admit(

namespace ParliamentUpgrade.RustRefinement
open Enactment
open ReceiptRefinement (Raw Env)
open Iroha.Isi.Runtime.ChangeSets (ChangeSet Notice Attestation)

open Iroha.Isi.Runtime.ChangeSets (State Crypto activeBootstrap)

/-- Project the pair read by G3 from the retained bootstrap certificate. A refused
read or a different authorization identity supplies no usable plan. -/
def bootstrapContext (ctx : Context) (reader : BootstrapRust.Host) (s : State) : Context :=
  { ctx with ownerAuthorization := reader.ownerAuthorization, activeBootstrap := do
      let (owner, plan) ← (BootstrapRust.authority reader s).toOption.join
      guard (owner = reader.ownerAuthorization)
      return plan }

/-- A bootstrap-purpose G3 publication requires the very same plan returned by the
retained-certificate reader, including successful change and plan identity computations. -/
theorem bootstrap_publication {h ctx reader s before after receipt owner plan} {cert : Certificate}
    (crypto : Crypto) (purpose : cert.purpose = .bootstrap owner plan)
    (ok : G3Rust.rustApply h (bootstrapContext ctx reader s) cert before = ⟨true, after, some receipt⟩) :
    owner = reader.ownerAuthorization ∧ plan ≠ 0 ∧
    ∃ stored, activeBootstrap (BootstrapRust.modelCrypto reader crypto) (BootstrapRust.modelState reader s) = some stored ∧
      reader.changeIdentity stored.changeSet = .ok () ∧ reader.planIdentity stored = .ok () ∧ stored.plan = plan := by
  obtain refused | ⟨_, _, published, step, _⟩ := G3Rust.apply_refines h (bootstrapContext ctx reader s) cert before
  · rw [ok] at refused
    cases refused
  have gate := (committed_iff.mp step).1
  simp only [eligible, Bool.and_eq_true] at gate
  have auth := gate.1.1.2
  rw [purpose] at auth
  simp only [authorized, Bool.and_eq_true, beq_iff_eq, bne_iff_ne] at auth
  obtain ⟨⟨identity, nonzero⟩, active⟩ := auth
  refine ⟨identity, nonzero, ?_⟩
  cases read : BootstrapRust.authority reader s with
  | error why => simp [bootstrapContext, read, Except.toOption, Option.join] at active
  | ok answer =>
    cases answer with
    | none => simp [bootstrapContext, read, Except.toOption, Option.join] at active
    | some pair =>
      obtain ⟨a, id⟩ := pair
      by_cases eq : a = reader.ownerAuthorization
      · simp [bootstrapContext, read, Except.toOption, Option.join, guard, eq] at active
        subst id
        obtain ⟨stored, activePlan, change, encoded, _, same⟩ := (BootstrapRust.authority_refines crypto).mp read
        exact ⟨stored, activePlan, change, encoded, same⟩
      · simp [bootstrapContext, read, Except.toOption, Option.join, guard, eq, failure] at active

/-- Restore the raw status and retain the caller's remaining receipt payload. -/
def raw (payload : Receipt → α) (r : Receipt) : Raw α :=
  ⟨r.attempt, r.atPass, match r.verdict with
    | .enacted => .Enacted | .superseded => .Superseded | .failed => .ExecutionFailed, payload r⟩

private theorem raw_view (payload : Receipt → α) (r : Receipt) :
    (raw payload r).view = r := by
  obtain ⟨_, _, v⟩ := r
  cases v <;> rfl

def custodyContext (c : Context) (e : Env α) (xs : List (Raw α)) (payload : Receipt → α) :
    Context := { c with admitReceipt := fun r => (ReceiptRefinement.admit e (raw payload r) xs).1.isNone }

def blockView (e : Env α) (payload : Receipt → α) : ReceiptCustody.Block :=
  ⟨e.height, e.time, fun r => e.frameLen (raw payload r), fun _ => e.reserve 1⟩

/-- The allocator and the length of the full canonical frame are taken at this call.
The same block predicate handles every receipt in the chronological Rust vector. -/
theorem custody_context_exact (c : Context) (e : Env α) (xs : List (Raw α)) (payload : Receipt → α) :
    custodyContext c e xs payload =
      ReceiptCustody.withCustody (blockView e payload) (ReceiptRefinement.viewVec xs) c := by
  have f : (custodyContext c e xs payload).admitReceipt =
      ReceiptCustody.admits (blockView e payload) (ReceiptRefinement.viewVec xs) := by
    funext r
    apply Bool.eq_iff_iff.mpr
    change (ReceiptRefinement.admit e (raw payload r) xs).1.isNone = true ↔ _
    rw [Option.isNone_iff_eq_none, ReceiptRefinement.admit_refines]
    have terminal : (raw payload r).status.verdict.isSome = true := by
      obtain ⟨_, _, v⟩ := r
      cases v <;> rfl
    simp only [terminal, true_and, raw_view]
    rfl
  cases c
  simp only [custodyContext, ReceiptCustody.withCustody] at f ⊢
  rw [f]

/-- A successful projected Rust handler produced the same abstract World and appended
the full receipt (including the payload erased by the model) exactly once. -/
theorem published_custody {payload : Receipt → α} {e : Env α} {xs : List (Raw α)}
    {h c cert before after r}
    (ok : G3Rust.rustApply h (custodyContext c e xs payload) cert before =
      ⟨true, after, some r⟩) :
    execute (ReceiptCustody.withCustody (blockView e payload) (ReceiptRefinement.viewVec xs) c)
      cert before = some after ∧ after.receipt = some r ∧
    ReceiptRefinement.admit e (raw payload r) xs = (none, xs ++ [raw payload r]) := by
  obtain refused | ⟨out, receipt, pub, step, emitted⟩ :=
    G3Rust.apply_refines h (custodyContext c e xs payload) cert before
  · rw [ok] at refused
    cases refused
  · rw [ok] at pub
    cases pub
    refine ⟨custody_context_exact .. ▸ step, emitted, ?_⟩
    obtain ⟨_, v, row, _, _, _, accepted, final⟩ := committed_iff.mp step
    rw [final] at emitted
    cases emitted
    have yes := Option.isNone_iff_eq_none.mp accepted
    exact Prod.ext yes (by rw [ReceiptRefinement.elements_after, yes]; rfl)

/-- Relate a stored jury to the actual ballot entry, with its original full-record
projection and its network, attempt, content and digest claims. -/
def juryIn (rows : List (CertificateRust.SealInput × CertificateRust.Payload))
    (role : Nat) (j : BallotBinding.BoundJury) : Prop :=
  ∃ s b, (s, .ballot b) ∈ rows ∧ s.role.val = role ∧
    j = ⟨s.jury b.record b.position, b.claims⟩

/-- Inputs shared by Core's closure acceptance and the certificate validator. The
callbacks carry the actual results of the canonical identity, seal and policy providers. -/
structure CheckedCertificate (p : Proposal) (network : Nat) (calls : BindingRust.ClosureCalls) where
  bodyCalls : CertificateRust.BodyCalls
  risk : Fin 4
  preamble : Bool
  required : List Nat
  rows : List (CertificateRust.SealInput × CertificateRust.Payload)
  tier : decide (risk.val = 3) = p.emergency
  accepted : CertificateRust.validateCertificate bodyCalls p.origin.content p.attempt risk preamble
    required rows p.delay = some p.evidence
  closes : ∀ s b, (s, .ballot b) ∈ rows →
    BindingRust.closure calls s.seal p.origin p.attempt network b.closure = some ()
  policy : juryIn rows 8 p.ballots.policy
  confirmation : ∀ j, p.ballots.confirmation = some j → juryIn rows 9 j

/-- Recover the certificate validator's view of the exact record written by the board. -/
def ballotOfClosure (closed : CorpusClosure.Built) (position root : Nat) : CertificateRust.BallotInput where
  record := closed.record
  claims := ⟨closed.extra.network, closed.extra.attempt, closed.extra.content, closed.extra.proposalDigest⟩
  election := closed.extra.election
  instanceId := closed.extra.instanceId
  listDigest := closed.extra.listDigest
  position := position
  root := root

private theorem checked_jury {p network calls} (c : CheckedCertificate p network calls) {role j}
    (member : juryIn c.rows role j) : BindingRust.checkedJury calls p.origin p.attempt network j := by
  obtain ⟨s, b, mem, _, rfl⟩ := member
  exact ⟨s.seal, b.closure, c.closes s b mem, rfl⟩

theorem certificate_valid {p network calls} (cert : CheckedCertificate p network calls) :
    Parliament.certificateOK p.emergency p.evidence = true :=
  cert.tier ▸ CertificateRust.rust_raw_certificate_refines cert.accepted

/-- If the Policy row of the checked certificate came from closing this ballot board,
a recount of the actual journal satisfies every Policy approval requirement. Its nullifiers
are distinct and its corpus digest is exactly the one stored in that closure. -/
theorem certificate_approves_journal {p network calls h board pack inputs out}
    (cert : CheckedCertificate p network calls)
    (coherent : CorpusRust.Coherent h board)
    (built : CorpusClosure.build pack inputs board.state = some out)
    (stored : ∀ s b, (s, .ballot b) ∈ cert.rows → s.role.val = 8 →
      b = ballotOfClosure out b.position b.root) :
    let entries := (CorpusRust.project board).entries
    Parliament.ApprovalRule .policy p.emergency
      ⟨board.state.ctx.seats.toNat, Parliament.countChoice .aye entries,
        Parliament.countChoice .nay entries, Parliament.countChoice .abstain entries⟩ ∧
    (entries.map Parliament.Entry.nullifier).Nodup ∧
    CorpusRust.journalRoot h board.state.ctx board.journal.reverse = some out.extra.corpusRoot := by
  obtain ⟨ayes, nays, abstentions, _, digest, _, _, seats, _⟩ :=
    CorpusClosure.builder_refines coherent built
  have approval := ((Parliament.certificate_iff ..).mp (certificate_valid cert)).2.1
  change Parliament.ApprovalRule .policy p.emergency p.ballots.policy.jury.tally at approval
  obtain ⟨s, b, member, role, selected⟩ := cert.policy
  have recEq : b.record = out.record := congrArg CertificateRust.BallotInput.record (stored s b member role)
  rw [selected] at approval
  simp only [CertificateRust.SealInput.jury, BindingRust.BallotRecord.tally] at approval
  rw [recEq, ayes, nays, abstentions, seats] at approval
  exact ⟨approval, (Parliament.reachable_corpus_invariant coherent.reachable).unique, digest⟩

/-- A successfully published Rust enactment is an enactment of the certificate checked
against the original proposal and the claims returned by Core's closing-jury checks. -/
theorem certified_step {h : G3Rust.Host} {ctx : Context} {d : BindingRust.Digests}
    {calls : BindingRust.ClosureCalls} {input : BindingRust.Inputs} {p : Proposal}
    {before after : Rows} {receipt : Receipt}
    (origin : BindingRust.bindings d input p.origin p.action p.attempt = some ())
    (certificate : CheckedCertificate p ctx.network calls)
    (ok : G3Rust.rustApply h ctx p.certificate before = ⟨true, after, some receipt⟩) :
    enactCertified p ⟨ctx, d.model⟩ before = some after := by
  have bound := BindingRust.rust_bindings_refine d input calls ctx p.origin p.action p.attempt
    p.ballots origin (checked_jury certificate certificate.policy)
    (fun j hj => checked_jury certificate (certificate.confirmation j hj))
  obtain failed | ⟨out, r, pub, step, _⟩ := G3Rust.apply_refines h ctx p.certificate before
  · rw [ok] at failed
    cases failed
  · rw [ok] at pub
    cases pub
    simpa [enactCertified, bound, certificate_valid certificate] using step

/-- The same scheduled record is read at activation, with just its signed attestations
updated. Join the two source-derived transitions through the model's certificate theorem. -/
theorem activated_certificate {h : G3Rust.Host} {ctx : Context} {d : BindingRust.Digests}
    {e : Env α} {xs : List (Raw α)} {payload : Receipt → α}
    {calls : BindingRust.ClosureCalls} {input : BindingRust.Inputs} {p : Proposal}
    {before after : Rows} {receipt : Receipt} {cs : ChangeSet} {proposed : Nat} {notice : Notice}
    {votes : List Attestation} {b : Upgrade.Block} {s : Upgrade.Store}
    {x : ActivationRust.Observations} {row : ActivationRust.RowResult}
    (action : p.action = .schedule cs proposed notice)
    (origin : BindingRust.bindings d input p.origin p.action p.attempt = some ())
    (certificate : CheckedCertificate p ctx.network calls)
    (ok : G3Rust.rustApply h (custodyContext ctx e xs payload) p.certificate before = ⟨true, after, some receipt⟩)
    (enacted : after.terminal = some .enacted)
    (signed : AttestationRust.Trace (scheduled ctx.atPass cs proposed notice (ctx.supportWindow cs)) votes)
    (activate : ActivationRust.runRow b cs.id
      { scheduled ctx.atPass cs proposed notice (ctx.supportWindow cs) with attestations := votes } s x = some row)
    (activated : row.outcome = .activated) :
    Parliament.ApprovalRule .policy p.emergency p.evidence.policy.tally ∧
    after.receipt = some ⟨p.attempt, ctx.atPass, .enacted⟩ ∧
    ReceiptRefinement.admit e (raw payload receipt) xs = (none, xs ++ [raw payload receipt]) ∧
    s.selection = cs.predecessor ∧ row.store.selection = cs.successor ∧ cs.effective ≤ b.height ∧
    b.height < Upgrade.windowEnd (Enactment.scheduled ctx.atPass cs proposed notice (ctx.supportWindow cs)) ∧
    ∀ v ∈ b.committee, ∃ a ∈ votes,
      Upgrade.Counted b.verify v cs.id b.height a ∧ BoundTo a cs := by
  let actual := custodyContext ctx e xs payload
  have appended := (published_custody (c := ctx) ok).2.2
  have run := certified_step (p := p) (ctx := actual) origin certificate ok
  have exactRow := (enacted_schedule (p := p) (c := ⟨actual, d.model⟩) action run enacted).2.2.2.2.2.2.2.1
  have settled := ActivationRust.completed_row activate
  rw [activated] at settled
  have blockStep : activateScheduled after votes b s (ActivationRust.checks x) =
      some (.activated, row.store) := by
    simpa [activateScheduled, exactRow, scheduled] using settled
  obtain ⟨approval, _, _, _, _, _, custody, _, _, pred, succ, started, inWindow, _, _, counted⟩ :=
    certified_activation (p := p) (c := ⟨actual, d.model⟩) action run enacted (AttestationRust.trace_recorded signed) blockStep
  exact ⟨approval, custody, appended, pred, succ, started, inWindow, counted⟩

theorem runRows_append (b : Upgrade.Block) (start : Upgrade.Store)
    (xs ys : List ActivationRust.Work) (clear : ActivationRust.Clear b start xs) :
    ActivationRust.runRows b start (xs ++ ys) =
      (ActivationRust.runRows b start xs).bind (fun s => ActivationRust.runRows b s ys) := by
  induction xs generalizing start with
  | nil => rfl
  | cons w xs ih =>
    simp only [List.cons_append, ActivationRust.runRows, ActivationRust.runRowsFrom]
    cases h : ActivationRust.stepRow b false start w with
    | none => rfl
    | some row =>
      obtain ⟨noWait, rest⟩ := clear row h
      simpa [noWait, ActivationRust.runRows] using ih row.store rest

/-- If the certified activation is the final processed row, a successfully finished
block publishes exactly its successor. Every old descriptor keeps its contents. -/
theorem last_activation_published {b : Upgrade.Block} {start before final : Upgrade.Store}
    {prefixRows : List ActivationRust.Work} {w : ActivationRust.Work} {row : ActivationRust.RowResult}
    {finish : Upgrade.Store → ActivationRust.FinalChecks} {catalog : Bool}
    (earlier : ActivationRust.runRows b start prefixRows = some before)
    (clear : ActivationRust.Clear b start prefixRows)
    (step : ActivationRust.runRow b w.id w.record before (w.observations before) = some row)
    (activated : row.outcome = .activated)
    (finished : ActivationRust.runBlock catalog b start (prefixRows ++ [w]) finish = some final) :
    final = row.store ∧ final.selection = w.record.changeSet.successor ∧
    (∀ key descriptor, before.definitions key = some descriptor →
      final.definitions key = some descriptor) ∧
    (∀ pair ∈ ActivationRust.publications (w.observations before).descriptors,
      final.definitions pair.1 = some pair.2) := by
  have settled := ActivationRust.completed_row step
  rw [activated] at settled
  obtain ⟨checks, store⟩ := Upgrade.activated_iff.mp settled
  have exactStore : row.store = final := by
    unfold ActivationRust.runBlock at finished
    rw [runRows_append _ _ _ _ clear, earlier] at finished
    cases catalog <;> simp [ActivationRust.runRows, ActivationRust.runRowsFrom, ActivationRust.stepRow,
      step] at finished
    exact finished.2
  subst final
  rw [store]
  exact ⟨rfl, rfl, fun _ _ old => Upgrade.published_immutable checks.fresh old,
    fun (key, descriptor) mem => Upgrade.published_new checks.fresh mem⟩

namespace Witness

open Examples (change votes block store proposal context empty enacted)

private def environment (allocate : Bool) : ReceiptRefinement.Env Unit :=
  ⟨6, 600, fun _ => some 1024, fun _ => allocate⟩

private def hostContext (allocate : Bool) : Context :=
  custodyContext context.toContext (environment allocate) [] fun _ => ()

private def checks : ActivationRust.Observations :=
  { predecessorEncodes := true, descriptors := [(some 19, 42)], resolved := some 31
    capacity := true, transitions := true, migration := true, sccpVerifiers := true
    stranded := none, support := .supported, native := fun _ => true
    installs := true }

/-- Even unanimous support cannot drop the verifier or strand outstanding accounting. -/
theorem sccp_lapse :
    let run := fun obs => (ActivationRust.runRow block change.id
      { Examples.scheduled with attestations := votes } store obs).map fun row =>
        (row.outcome, row.store.selection, row.store.definitions 19)
    run { checks with sccpVerifiers := false } = some (.lapsed, 30, none) ∧
    run { checks with native := fun check => check != .sccpAccounting } =
      some (.lapsed, 30, none) := ⟨rfl, rfl⟩

private def outcome (x : ActivationRust.Observations) :=
  (ActivationRust.runRow block change.id { Examples.scheduled with attestations := votes }
    store x).map fun row => (row.outcome, row.store.selection, row.store.definitions 19)

/-- Unanimous support cannot install an infeasible ballot policy. A local refusal to
measure capacity stops the block before publishing even a lapse. -/
theorem ballot_capacity_lapse_or_refusal :
    outcome { checks with native := fun check => check != .ballotCapacity } =
      some (.lapsed, 30, none) ∧
    outcome { checks with support := .refusal } = none :=
  ⟨rfl, rfl⟩

/-- The shared verifier check can lapse a change before release support is needed.
An otherwise applicable successor missing a definition stops the node before
the accounting check or any row writes, even if the final check would pass. -/
theorem sccp_missing_release_stops :
    let unsupported := { checks with
      support := .missing
      native := fun check => check != .sccpAccounting }
    outcome { checks with support := .missing, sccpVerifiers := false } = some (.lapsed, 30, none) ∧
    outcome unsupported = none ∧
    ActivationRust.runBlock true block store
      [⟨change.id, { Examples.scheduled with attestations := votes }, fun _ => unsupported⟩]
      (fun _ => ⟨.supported, true, true⟩) = none :=
  ⟨rfl, rfl, rfl⟩

/-- A vault deposit query rejection lapses the row and leaves the predecessor selected
without publishing the new definition. An unsupported release stops before this guard. -/
theorem vault_deposit_lapse :
    let rejected := { checks with native := fun check => check != .vaultDeposit }
    outcome rejected = some (.lapsed, 30, none) ∧
    outcome { rejected with support := .missing } = none :=
  ⟨rfl, rfl⟩

/-- A failed private sponsorship transition lapses even a unanimously supported row
without selecting the successor or publishing its new definition. -/
theorem private_sponsorship_lapse :
    outcome { checks with native := fun check => check != .privateSponsorship } =
      some (.lapsed, 30, none) := rfl

theorem service_checks_can_lapse :
    outcome { checks with native := fun check => check != .soracloud } = some (.lapsed, 30, none) ∧
    outcome { checks with native := fun check => check != .replication } = some (.lapsed, 30, none) :=
  ⟨rfl, rfl⟩

/-- These source-derived functions can really publish. The same fixture also exercises
the receipt allocator's refusal and the missing-validator lapse. -/
theorem published_then_activated :
    G3Rust.rustApply (G3Rust.available none) (hostContext true) proposal.certificate empty =
      ⟨true, enacted, some ⟨17, context.atPass, .enacted⟩⟩ ∧
    ((ActivationRust.runRow block change.id { Examples.scheduled with attestations := votes }
      store checks).map fun row => (row.outcome, row.store.selection, row.store.definitions 19)) =
      some (.activated, 31, some 42) := ⟨rfl, rfl⟩

theorem refusal_and_lapse :
    G3Rust.rustApply (G3Rust.available none) (hostContext false) proposal.certificate empty =
      ⟨false, empty, none⟩ ∧
    ((ActivationRust.runRow block change.id { Examples.scheduled with attestations := votes.take 3 }
      store checks).map fun row => (row.outcome, row.store.selection, row.store.definitions 19)) =
      some (.lapsed, 30, none) := ⟨rfl, rfl⟩

end Witness

end ParliamentUpgrade.RustRefinement
