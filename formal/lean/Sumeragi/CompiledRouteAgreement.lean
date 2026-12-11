import Sumeragi.CompiledAgreement
import Sumeragi.CompiledValidateHeight
import Sumeragi.RouteFeedback
import Sumeragi.RouteOccurrence

/-! Agreement for applied heights whose certificates arrive by any modelled
installation route, joined to the compiled guard, install, flush and window.

`CompiledAgreement.agreement` covers only a certificate formed locally from a
selected remote vote. Here a worker step carries a `RouteInstall.Route`:
local formation from a remote vote (`formed`), a verified wire, proposal-parent
or Status QC (`received`), a verified sync carrier (`buffered`) or a restart
recommit (`restored`). For every route `Route.gate` derives that the compiled
commit_height guard (`CompiledCommitHeight.install`) or the recommit check
admitted the certificate, and `Route.compiledInstall` that the installation is
the compiled install_commit with the compiled flush loop
(`CompiledInstall.runWith_eq_install`, `CompiledFlush.refines`). `sourceOf`
joins this to the compiled configuration window (`CompiledWindow.consume_eq`).

* `agreement`: two receipts with any two routes have equal applied heights,
  block hashes and certified values. Its queue link is membership, exactly as
  in `FeedbackAgreement.Inputs`.
* `localAgreement`: the statement of `CompiledAgreement.agreement`, proved
  from `agreement` through `Step.ofLocal`.
* `agreementAt`: the same conclusion for positional receipts (`Observed`),
  whose notice is the selection at a run index of a queue built from worker
  batches. `located` returns the arrival index of the worker step, its rank
  among queued arrivals, that it arrived no later than the selecting turn, and
  the compiled Core::handle dispatch of that occurrence. `distinct` shows that
  selections at different run indices of the same batches are bound to
  different arrivals.
* `feedbackOccurrence`, `feedbackAt` and `feedbackAgreementAt`: the
  cumulative `RouteFeedback` chain with a positional queue occurrence and the
  route admission of the job's certificate. `feedbackAt` adds the compiled
  window observation for applications whose validator is the compiled one.

Nothing ties a receipt to a particular node; the two receipts may come from
the same node or from different nodes of one committee and domain.

Hypotheses that remain. C: cryptographic or fault-bound assumption.
R: statement about repository Rust that is not derived here. O: the
observation itself.

* `rules : HonestMemberRules h`. R: `Core::try_prepare`, `Core::try_commit`,
  `Core::sign_timeout`, `Core::record_vote` and the persist order (`signing`),
  `Core::on_qc` (`learned`), the TC justification checked before a positive
  view Prepare (`justified`). Certificates in `learned` and `justified` are
  known from their honest members only (`HonestSafety`). C: the fault bound
  carried by the committee. `Witness.rules` instantiates `HonestRules`, which
  implies it, for one fixed history; nothing here derives it from the reducer.
* Receipt queue link (`Seen.steps`, `queue`, `turns`, `inputs`, or the batches
  of `Observed`). R: `ExecSched::take_events`, `Kernel::collect` and
  `Kernel::next_input` (iroha_core `sumeragi/driver`) deliver exactly these
  worker events, and each worker event is the output of the recorded step.
* `selected` (and `Observed.index`). O, relative to `DriverFeedback.run`,
  which is R as a model of `Kernel::next_input`.
* `raw`, `decode`, `event`, `decoded`, `height`, `prior`, `after`, `observed`.
  O: the compiled on_block_applied window, whose validator is fixed to the
  compiled `validate_height` (`CompiledValidateHeight.valid`) by
  `CompiledWindow.applyNotice`. `headers` is a free projection. R: header
  admission.
* `feedbackWindow`, `feedbackAt`: `compiled : v.valid =
  CompiledValidateHeight.valid`. `RouteFeedback.Application.valid` is a free
  field of the model, so the window conclusion holds only for applications
  that use the compiled validator. `feedbackOccurrence` and
  `feedbackAgreementAt` do not use the window and take no validator
  hypothesis.
* `Step.env`, `Step.state`. R: they are the receiving Core's state at the
  install_commit call. Only `formed` relates them to the receiver
  (`Site.tipHeight`).
* `Step.available`. R: body admission and the body store (`Stored`, `Ready`).
* `Step.backoff` to `Step.input`. R: the `ExecSched` worker session; the
  durable mark is the modelled append response.
* `Route.formed`: `Formation.origin` C (`VoteOrigin.HonestOrigin` over the
  reached events `Formation.reached`); `seenHeld`, `seenReentry`, `arrival` R
  (each pooled share was verified by this receiver before pooling); `recorded`
  R (`record_vote`, `persist`); `held`, `reentry`, `formed` R (`pool_insert`,
  `raise_stage`, `try_form_qc`); `path` R (send, transport, ingress) with the delivery O;
  `members`, `installed`, `usesBackend` R (configuration projection);
  `Site.tipHeight`, `Site.kind` R.
* `Route.received`: `Trust.logOrigin` C (`RouteOrigin.HonestOrigin` over the
  reached aggregate verifications) and R (`Recorded`); `seen` R (on a cache
  miss the receiver ran this aggregate verification); `Trust.cache` R (the `cert_cache` insertions of
  `verify_qc_cached`, `cache_cert_qc` and local formation); `Binds` C (digest
  binding); `installed` O. `Validator.cached` and `verify` are R as models of
  `verify_qc_cached` and `Verifier::verify_qc`. `Trust.cache` must also cover
  the insertions of `verify_tc_cached` (the high PrepareQC of a verified TC),
  of the local TC formation in `timeout.rs` and of `restore_round` (restored
  lock and parent CommitQC). The intake that hands the QC to commit_height
  (`on_qc`, `on_proposal` for the parent QC, `on_status`) is R.
* `Route.buffered`: `Trust`, `Binds` as above; `installed` O, with
  `RouteInstall.sync` R as a model of `on_sync_response` and
  `process_sync_buffer`.
* `Route.restored`: `Trust.logOrigin` as above; `next`, `records` R (R1 record
  checks, `restore_round`, `recommit_candidate`, `check_recommit`);
  `installed` O.

rustc, the translators, collection semantics and the hash and signature
implementations stay trusted, and only normal returns are covered. Local
formation on the node's own cast, on retry or from restored shares is not a
`Route` constructor and is not covered. -/
namespace Sumeragi.CompiledRouteAgreement

open CommitInstall (Env State Installed Applied Body Entry Via)
open RouteInstall (Route)
open CertifiedApply (head notice)
open DriverFeedback (Queue Turn Item)
open CommitApply (Mark appliedEvent)
open VotePoolAgreement (Domain)
open VotePool (QC)
open RouteOccurrence (batchQueue batchTurns queued stream consumed)

variable {c : Committee} {h : History c} {d : Domain}

/-! ## Compiled entry of every route -/

/-- The compiled commit_height guard followed by the compiled install_commit
and flush loop. -/
def compiledCommit (env : Env) (s : State) (awaiting : Bool) (current : UInt64) (via : Via)
    (verified : Bool) (qc : QC) : Option Installed :=
  if (CompiledCommitHeight.run awaiting qc.fields.kind qc.fields.height current via verified).2 then
    some (CompiledCycle.install env s qc) else none

theorem compiledCommit_eq (env : Env) (s : State) (awaiting : Bool) (current : UInt64) (via : Via)
    (verified : Bool) (qc : QC) :
    compiledCommit env s awaiting current via verified qc =
      CommitInstall.commitHeight env s awaiting current via verified qc := by
  unfold compiledCommit
  rw [CompiledCycle.install_eq]
  exact CompiledCommitHeight.install env s awaiting current via verified qc

/-- The certificate reached install_commit through the compiled commit_height
guard, or through the restart recommit check that calls install_commit
directly. -/
def Gate (env : Env) (s : State) (q : QC) (result : Installed) : Prop :=
  (∃ awaiting current via verified, compiledCommit env s awaiting current via verified q = some result) ∨
  ∃ covers verifyNext, CommitInstall.recommit env s (some q) covers verifyNext = some result

theorem Route.gate {env s q result} (r : Route h d env s q result) : Gate env s q result := by
  cases r with
  | formed f site same owner =>
    subst same
    subst owner
    exact Or.inl ⟨_, _, .formed, false, (compiledCommit_eq ..).trans site.installation.1⟩
  | received v reached trust source awaiting active p binds seen installed =>
    exact Or.inl ⟨awaiting, d.height, source.via, v.cached active p, (compiledCommit_eq ..).trans installed⟩
  | buffered v reached trust awaiting halted e binds seen installed =>
    refine Or.inl ⟨awaiting, d.height, .sync, false, (compiledCommit_eq ..).trans ?_⟩
    simp only [RouteInstall.sync, guard] at installed
    split at installed <;> try contradiction
    split at installed <;> try contradiction
    split at installed <;> try contradiction
    exact installed
  | restored v reached trust cfg next records seen installed =>
    cases rec : RouteInstall.candidate records s.tip.height with
    | none => simp [RouteInstall.restart, rec] at installed
    | some record =>
      cases parent : record.parent with
      | none => simp [RouteInstall.restart, rec, parent, guard] at installed
      | some packet =>
        cases out : CommitInstall.recommit env s (some packet.qc) v.covers
            (fun _ => RouteCertificate.verify c d v.backend packet) with
        | none => simp [RouteInstall.restart, rec, parent, out, guard] at installed
        | some recovered =>
          simp [RouteInstall.restart, rec, parent, out, guard] at installed
          split at installed <;> try contradiction
          simp only [Option.bind_some, Option.some.injEq, Prod.mk.injEq] at installed
          obtain ⟨rfl, rfl⟩ := installed
          exact Or.inr ⟨_, _, out⟩

theorem Route.compiledInstall {env s q result} (r : Route h d env s q result) :
    result = CompiledCycle.install env s q := by
  rw [CompiledCycle.install_eq]
  exact r.provenance.2.2.2

/-! ## Route steps -/

/-- Every older pending entry and this exact authenticated body are ready at
the installation state, so the installation itself emits the job. -/
structure Available (s : State) (q : QC) where
  body : Body
  older : List (Entry × Body)
  queue : s.pending = older.map Prod.fst
  ready : CommitInstall.Ready s.blocks (older ++ [(Entry.forQC s.tip q, body)])
  authenticated : Body → Prop
  custody : CommitInstall.Stored authenticated s.blocks

def Available.item {s : State} {q : QC} (a : Available s q) : Applied := ⟨a.body, q⟩

theorem Available.output {s : State} {q : QC} (a : Available s q) (env : Env)
    (kind : q.fields.kind = .commit) :
    (CommitInstall.install env s q).result.emitted[a.older.length]? = some a.item ∧
      a.body.hash = q.fields.value.blockHash ∧ a.body.height = q.fields.height ∧
      a.body.parent = s.tip.value ∧ a.authenticated a.body := by
  obtain ⟨_, output, _, _⟩ := CommitInstall.commitProgress env s _ false q a.body a.older a.queue kind rfl a.ready
  have mem : (Entry.forQC s.tip q, a.body) ∈ a.older ++ [(Entry.forQC s.tip q, a.body)] := by simp
  obtain ⟨found, ok⟩ := a.ready.2 _ _ mem
  obtain ⟨bh, auth⟩ := a.custody _ _ found
  obtain ⟨height, parent⟩ := CommitInstall.matchesHeader_iff.mp ok
  exact ⟨by simp [output, Available.item], bh, height, parent, auth⟩

/-- One worker input for a job whose certificate came by `route`. -/
structure Step (h : History c) (d : Domain) where
  env : Env
  state : State
  qc : QC
  installed : Installed
  route : Route h d env state qc installed
  available : Available state qc
  backoff : DriverPersistence.Backoff
  previous : UInt64
  phase : CommitApply.Phase
  cursor : CommitApply.Cursor
  log : List Mark
  prior : CommitApply.Trace backoff previous (head available.item) phase cursor log
  input : CommitApply.Input

def Step.job (w : Step h d) := head w.available.item
def Step.result (w : Step h d) :=
  CommitApply.run w.backoff w.previous w.job w.phase w.cursor w.input
def Step.marks (w : Step h d) := w.log ++ w.result.edge.marks w.job

/-- The local-formation step of `FeedbackAgreement` as a route step. -/
def Step.ofLocal (w : FeedbackAgreement.Step h d) : Step h d where
  env := w.site.env
  state := w.site.state
  qc := w.formation.qc
  installed := w.site.installed
  route := .formed w.formation w.site rfl rfl
  available := ⟨w.available.body, w.available.older, w.available.queue, w.available.ready,
    w.available.authenticated, w.available.custody⟩
  backoff := w.backoff
  previous := w.previous
  phase := w.phase
  cursor := w.cursor
  log := w.log
  prior := w.prior
  input := w.input

/-- Membership provenance, as in `FeedbackAgreement.Inputs`. -/
def Inputs (steps : List (Step h d)) (q : Queue) (turns : List Turn) : Prop :=
  ∀ hash header cfg,
    let e := CommitApply.Event.blockApplied d.height hash header cfg
    (Item.worker e ∈ q.pending ∨ ∃ t ∈ turns, Item.worker e ∈ t.incoming) →
      ∃ w ∈ steps, w.result.event = some e

structure Seen (h : History c) (d : Domain) where
  steps : List (Step h d)
  queue : Queue
  turns : List Turn
  inputs : Inputs steps queue turns
  raw : CommitApply.Event
  decode : Nat → Option AppliedNotice.Update
  event : AppliedNotice.Event
  selected : DriverFeedback.Dispatch.notice raw ∈ DriverFeedback.run queue turns
  decoded : notice decode raw = some event
  height : event.height = d.height

/-- The fields of `FeedbackAgreement.Bound`, for a step of any route. -/
structure Bound (a : Seen h d) (w : Step h d) : Prop where
  recorded : w ∈ a.steps
  emitted : w.result.event = some a.raw
  installed : w.installed.tip.commitQC = some w.qc
  offered : w.installed.result.emitted[w.available.older.length]? = some w.available.item
  domain : d.matches w.job.qc.fields
  certified : HonestCommitQC h w.job.qc.fields.view.toNat w.job.qc.fields.value
  authenticated : w.available.authenticated w.available.body
  parent : w.available.body.parent = w.state.tip.value
  height : a.event.height = w.job.height
  hash : a.event.blockHash = w.job.qc.fields.value.blockHash
  bodyHash : a.event.blockHash = w.available.body.hash
  header : a.event.header = w.job.header
  ordered : [Mark.checked w.job,.durable w.job,.applied a.raw].Sublist w.marks
  published : ∃ cfg, a.raw = appliedEvent w.job cfg ∧ a.decode cfg = some a.event.config ∧
    CommitApply.Trace w.backoff w.previous w.job (.applied cfg) w.result.cursor w.marks

theorem noticeFields {decode : Nat → Option AppliedNotice.Update} {raw : CommitApply.Event}
    {e : AppliedNotice.Event} (ok : notice decode raw = some e) :
    ∃ cfg, raw = .blockApplied e.height e.blockHash e.header cfg ∧ decode cfg = some e.config := by
  cases raw with
  | recovery | diverged => contradiction
  | blockApplied height hash header cfg =>
    cases found : decode cfg with
    | none => simp [notice, found] at ok
    | some update =>
      simp only [notice, found, Option.map_some, Option.some.injEq] at ok
      subst e
      exact ⟨cfg, rfl, found⟩

/-- A recorded step that emitted the dispatched event is bound to it, whatever
its route. -/
theorem boundOf (a : Seen h d) {w : Step h d} (recorded : w ∈ a.steps)
    (out : w.result.event = some a.raw) : Bound a w := by
  have emitted := out
  obtain ⟨cfg, raw, config⟩ := noticeFields a.decoded
  rw [raw] at out
  obtain ⟨phase, height, hash, header, order⟩ := CommitApply.observedApplied w.prior (i := w.input) out
  have same : a.raw = appliedEvent w.job cfg := by
    rw [raw, height, hash, header]
    rfl
  obtain ⟨domain, kind, cert, result⟩ := w.route.provenance
  obtain ⟨offered, bodyHash, _, parent, auth⟩ := w.available.output w.env kind
  have trace : CommitApply.Trace w.backoff w.previous w.job w.result.phase w.result.cursor w.marks :=
    w.prior.step w.input
  change w.result.phase = .applied cfg at phase
  rw [phase] at trace
  have tip : w.installed.tip.commitQC = some w.qc := by
    rw [result]
    exact (CommitInstall.installedTip w.env w.state w.qc).2.2.1
  have output : w.installed.result.emitted[w.available.older.length]? = some w.available.item := by
    rw [result]
    exact offered
  exact ⟨recorded, emitted, tip, output, domain, cert, auth, parent, height, hash,
    hash.trans bodyHash.symm, header, same.symm ▸ order, ⟨cfg, same, config, trace⟩⟩

theorem dispatched (a : Seen h d) : ∃ w, Bound a w := by
  obtain ⟨cfg, raw, _⟩ := noticeFields a.decoded
  have source := DriverFeedback.origin a.selected
  rw [raw, a.height] at source
  obtain ⟨w, mem, out⟩ := a.inputs _ _ _ source
  rw [← a.height, ← raw] at out
  exact ⟨w, boundOf a mem out⟩

/-- Value agreement for two bound steps of any routes. -/
theorem sameValue (rules : HonestMemberRules h) {a b : Seen h d} {x y : Step h d}
    (left : Bound a x) (right : Bound b y) :
    a.event.blockHash = b.event.blockHash ∧ x.job.qc.fields.value = y.job.qc.fields.value := by
  have eq : x.job.qc.fields.value = y.job.qc.fields.value :=
    honestAgreement rules left.certified right.certified
  exact ⟨by rw [left.hash, right.hash, eq], eq⟩

/-! ## Receipts with compiled observations -/

structure Receipt (h : History c) (d : Domain) extends Seen h d where
  prior : AppliedNotice.State
  headers : AppliedNotice.Headers
  after : AppliedNotice.State
  observed : CompiledWindow.applyNotice prior headers event = some (after, event.header)

/-- The fields of `CompiledAgreement.Source`, plus the compiled route entry. -/
structure Source (r : Receipt h d) (w : Step h d) : Prop extends Bound r.toSeen w where
  compiledEntry : Gate w.env w.state w.qc w.installed
  compiledInstall : w.installed = CompiledCycle.install w.env w.state w.qc
  compiledTip : (CompiledCycle.install w.env w.state w.qc).tip.commitQC = some w.qc
  compiledOutput : (CompiledCycle.install w.env w.state w.qc).result.emitted[
      w.available.older.length]? = some w.available.item
  advances : r.after.applied.toNat = r.prior.applied.toNat + 1
  publishedHeight : r.after.applied = d.height

theorem sourceOf (r : Receipt h d) {w : Step h d} (b : Bound r.toSeen w) : Source r w := by
  have seen := r.observed
  rw [CompiledWindow.consume_eq] at seen
  cases consumed : AppliedNotice.consume r.headers CompiledValidateHeight.valid r.prior r.event with
  | none => simp [consumed] at seen
  | some xs =>
    simp only [consumed, Option.map_some, Option.some.injEq, Prod.mk.injEq] at seen
    have eq := seen.1
    have next := (AppliedNotice.advanced consumed).1
    rw [consumed] at next
    have same := Route.compiledInstall w.route
    refine ⟨b, Route.gate w.route, same, ?_, ?_, ?_, ?_⟩
    · rw [← same]
      exact b.installed
    · rw [← same]
      exact b.offered
    · simpa only [← eq] using next
    · rw [← eq]
      exact r.toSeen.height

theorem source (r : Receipt h d) : ∃ w, Source r w := by
  obtain ⟨w, b⟩ := dispatched r.toSeen
  exact ⟨w, sourceOf r b⟩

/-- Both published heights come from the same certified block hash and
execution result, whichever routes installed the two certificates. -/
theorem agreement (rules : HonestMemberRules h) (a b : Receipt h d) :
    ∃ x y, Source a x ∧ Source b y ∧ a.after.applied = b.after.applied ∧
      a.event.blockHash = b.event.blockHash ∧ x.job.qc.fields.value = y.job.qc.fields.value := by
  obtain ⟨x, left⟩ := source a
  obtain ⟨y, right⟩ := source b
  exact ⟨x, y, left, right, left.publishedHeight.trans right.publishedHeight.symm,
    sameValue rules left.toBound right.toBound⟩

/-! ## The local-formation route -/

def Seen.ofLocal (a : FeedbackAgreement.Seen h d) : Seen h d where
  steps := a.steps.map Step.ofLocal
  queue := a.queue
  turns := a.turns
  inputs := by
    intro hash header cfg e found
    obtain ⟨w, mem, out⟩ := a.inputs hash header cfg found
    exact ⟨Step.ofLocal w, List.mem_map_of_mem mem, out⟩
  raw := a.raw
  decode := a.decode
  event := a.event
  selected := a.selected
  decoded := a.decoded
  height := a.height

def Receipt.ofLocal (r : CompiledAgreement.Receipt h d) : Receipt h d :=
  { Seen.ofLocal r.toSeen with
    prior := r.prior, headers := r.headers, after := r.after, observed := r.observed }

theorem Source.toLocal {r : CompiledAgreement.Receipt h d} {w : FeedbackAgreement.Step h d}
    (mem : w ∈ r.steps) (s : Source (Receipt.ofLocal r) (Step.ofLocal w)) :
    CompiledAgreement.Source r w :=
  { recorded := mem, emitted := s.emitted, installed := s.installed, offered := s.offered,
    domain := s.domain, certified := s.certified, authenticated := s.authenticated,
    parent := s.parent, height := s.height, hash := s.hash, bodyHash := s.bodyHash,
    header := s.header, ordered := s.ordered, published := s.published,
    compiledTip := s.compiledTip, compiledOutput := s.compiledOutput,
    advances := s.advances, publishedHeight := s.publishedHeight }

/-- `CompiledAgreement.agreement` is the local-formation instance of `agreement`. -/
theorem localAgreement (rules : HonestMemberRules h) (a b : CompiledAgreement.Receipt h d) :
    ∃ x y, CompiledAgreement.Source a x ∧ CompiledAgreement.Source b y ∧
      a.after.applied = b.after.applied ∧ a.event.blockHash = b.event.blockHash ∧
      x.job.qc.fields.value = y.job.qc.fields.value := by
  obtain ⟨x', y', sx, sy, applied, hash, value⟩ := agreement rules (Receipt.ofLocal a) (Receipt.ofLocal b)
  have mx : x' ∈ a.steps.map Step.ofLocal := sx.recorded
  have my : y' ∈ b.steps.map Step.ofLocal := sy.recorded
  obtain ⟨x, inA, rfl⟩ := List.mem_map.mp mx
  obtain ⟨y, inB, rfl⟩ := List.mem_map.mp my
  exact ⟨x, y, sx.toLocal inA, sy.toLocal inB, applied, hash, value⟩

/-! ## Positional receipts -/

/-- One arrival in a drained worker batch: a route step, or a local item that
is not a BlockApplied at this height. -/
inductive Arrival (h : History c) (d : Domain) where
  | worker (step : Step h d)
  | other (item : Item) (outside : ∀ hash header cfg, item ≠ .worker (.blockApplied d.height hash header cfg))

def Arrival.item : Arrival h d → Option Item
  | .worker w => w.result.event.map Item.worker
  | .other e _ => some e

def Arrival.record : Arrival h d → Option (Step h d)
  | .worker w => some w
  | .other .. => none

/-- A receipt whose notice is the selection at run index `index` of a queue
built from an initial batch and one batch per turn. -/
structure Observed (h : History c) (d : Domain) where
  halted : Bool
  initial : List (Arrival h d)
  later : List (Turn × List (Arrival h d))
  index : Nat
  raw : CommitApply.Event
  decode : Nat → Option AppliedNotice.Update
  event : AppliedNotice.Event
  selected : (DriverFeedback.run (batchQueue Arrival.item halted initial)
    (batchTurns Arrival.item later))[index]? = some (.notice raw)
  decoded : notice decode raw = some event
  height : event.height = d.height
  prior : AppliedNotice.State
  headers : AppliedNotice.Headers
  after : AppliedNotice.State
  observed : CompiledWindow.applyNotice prior headers event = some (after, event.header)

namespace Observed

variable (r : Observed h d)

def queue := batchQueue Arrival.item r.halted r.initial
def turns := batchTurns Arrival.item r.later
def arrivals := r.initial ++ r.later.flatMap Prod.snd
/-- The stream position of the selected occurrence. -/
def position := consumed r.queue r.turns r.index

theorem inputs : Inputs (r.arrivals.filterMap Arrival.record) r.queue r.turns := by
  intro hash header cfg e source
  have mem : Item.worker e ∈ r.arrivals.filterMap Arrival.item := by
    rw [arrivals, List.filterMap_append, List.mem_append]
    rcases source with queued | ⟨t, seen, arrived⟩
    · rw [queue, batchQueue, DriverFeedback.collected] at queued
      exact Or.inl (List.mem_filter.mp queued).1
    · obtain ⟨⟨u, batch⟩, present, rfl⟩ := List.mem_map.mp seen
      obtain ⟨x, inBatch, output⟩ := List.mem_filterMap.mp arrived
      exact Or.inr (List.mem_filterMap.mpr ⟨x, List.mem_flatMap.mpr ⟨(u, batch), present, inBatch⟩, output⟩)
  obtain ⟨x, inLog, output⟩ := List.mem_filterMap.mp mem
  cases x with
  | worker w =>
    exact ⟨w, List.mem_filterMap.mpr ⟨.worker w, inLog, rfl⟩, by simpa [Arrival.item] using output⟩
  | other item outside => exact False.elim (outside hash header cfg (Option.some.inj output))

/-- The membership receipt that forgets the positions. -/
def toReceipt : Receipt h d where
  steps := r.arrivals.filterMap Arrival.record
  queue := r.queue
  turns := r.turns
  inputs := r.inputs
  raw := r.raw
  decode := r.decode
  event := r.event
  selected := List.mem_of_getElem? r.selected
  decoded := r.decoded
  height := r.height
  prior := r.prior
  headers := r.headers
  after := r.after
  observed := r.observed

end Observed

/-- The step at arrival index `m` produced the occurrence selected by `r`. -/
structure At (r : Observed h d) (m : Nat) (w : Step h d) : Prop where
  arrival : r.arrivals[m]? = some (.worker w)
  inStream : (stream r.queue r.turns)[r.position]? = some (.worker r.raw)
  rank : ((r.arrivals.take m).filterMap (queued Arrival.item)).length = r.position
  arrived : m < r.initial.length + ((r.later.take (r.index+1)).flatMap Prod.snd).length
  dispatched : ∃ ready t, CompiledDispatch.turnAt r.queue r.turns r.index = some (ready,t) ∧
    ready.halted = false ∧
    CompiledDispatch.appliedCall (CompiledDispatch.handle .blockApplied ready.halted) r.raw = some r.raw
  source : Source r.toReceipt w

theorem located (r : Observed h d) : ∃ m w, At r m w := by
  obtain ⟨m, x, arrival, item, rank, arrived⟩ :=
    RouteOccurrence.batchOccurrence Arrival.item r.halted r.initial r.later r.selected
  have inStream := (RouteOccurrence.occurrence r.selected).1
  obtain ⟨cfg, raw, _⟩ := noticeFields r.decoded
  have hit : (DriverFeedback.run r.queue r.turns)[r.index]? =
      some (.notice (.blockApplied r.event.height r.event.blockHash r.event.header cfg)) := by
    rw [← raw]
    exact r.selected
  obtain ⟨ready, t, found, live, call⟩ := CompiledDispatch.selectedCall hit
  have called : CompiledDispatch.appliedCall (CompiledDispatch.handle .blockApplied ready.halted) r.raw =
      some r.raw := by
    rw [raw]
    exact call
  cases x with
  | other value outside =>
    exfalso
    apply outside r.event.blockHash r.event.header cfg
    have same : value = .worker r.raw := Option.some.inj item
    rw [same, raw, r.height]
  | worker w =>
    have out : w.result.event = some r.raw := by simpa [Arrival.item] using item
    have mem : w ∈ r.toReceipt.steps :=
      List.mem_filterMap.mpr ⟨.worker w, List.mem_of_getElem? arrival, rfl⟩
    exact ⟨m, w, arrival, inStream, rank, arrived, ⟨ready, t, found, live, called⟩,
      sourceOf r.toReceipt (boundOf r.toReceipt.toSeen mem out)⟩

/-- Agreement with exact positions: each published height is bound to the
worker step at a specific arrival index whose output is the selected queue
occurrence. -/
theorem agreementAt (rules : HonestMemberRules h) (a b : Observed h d) :
    ∃ m n x y, At a m x ∧ At b n y ∧ a.after.applied = b.after.applied ∧
      a.event.blockHash = b.event.blockHash ∧ x.job.qc.fields.value = y.job.qc.fields.value := by
  obtain ⟨m, x, ax⟩ := located a
  obtain ⟨n, y, byy⟩ := located b
  exact ⟨m, n, x, y, ax, byy, ax.source.publishedHeight.trans byy.source.publishedHeight.symm,
    sameValue rules ax.source.toBound byy.source.toBound⟩

/-- Two receipts over the same batches, selected at different run indices,
are bound to different arrivals, even when the steps or items are equal. -/
theorem distinct {r s : Observed h d} (sameHalted : r.halted = s.halted)
    (sameInitial : r.initial = s.initial) (sameLater : r.later = s.later) (diff : r.index ≠ s.index)
    {m n : Nat} {x y : Step h d} (left : At r m x) (right : At s n y) : m ≠ n := by
  have rankRight := right.rank
  have selectedRight := s.selected
  simp only [Observed.arrivals, Observed.position, Observed.queue, Observed.turns,
    ← sameHalted, ← sameInitial, ← sameLater] at rankRight selectedRight
  exact RouteOccurrence.batchDistinct Arrival.item r.halted r.initial r.later r.selected selectedRight
    left.rank rankRight diff

/-! ## The cumulative route chain -/

/-- An accepted `RouteFeedback` application whose validator is the compiled
one is an observation of the compiled configuration window. -/
theorem feedbackWindow {a : RouteInstall.Schedule} (v : RouteFeedback.Application a)
    (compiled : v.valid = CompiledValidateHeight.valid) :
    CompiledWindow.applyNotice v.state v.headers ⟨v.height, v.hash, v.header, v.update⟩ =
      some (v.after, v.header) := by
  rw [CompiledWindow.consume_eq, ← compiled, v.accepted]
  rfl

/-- `RouteFeedback.Origin` for a given worker that emitted the dispatched event. -/
theorem originOf {a : RouteInstall.Schedule} (v : RouteFeedback.Dispatch a) {w : RouteFeedback.Worker a}
    (source : RouteFeedback.Arrival.worker w ∈ v.initial ++ v.later.flatMap Prod.snd)
    (output : w.completion.event = some v.raw) : RouteFeedback.Origin v w := by
  obtain ⟨_, height, hash, header, order⟩ := CommitApply.observedApplied w.trace output
  obtain ⟨domain, _, cert⟩ := w.run.emitted w.emitted
  have body := w.run.bodyBound w.emitted
  have same := height.trans body.1
  have sameEvent : v.raw = CommitApply.appliedEvent (CertifiedApply.head w.job) v.config := by
    unfold RouteFeedback.Dispatch.raw
    rw [height, hash, header]
    rfl
  exact ⟨source, output, same, hash, header, body, same.symm ▸ domain, same.symm ▸ cert,
    sameEvent.symm ▸ order⟩

/-- The positional form of `RouteFeedback.Application.bound`: the selected
occurrence at run index `i` is the output of the worker at arrival index `m`,
and the job's certificate was admitted by a route at a reachable state with
exactly `k` earlier installations, where `k` is a position of the job in that
worker's delivery log. -/
theorem feedbackOccurrence {a : RouteInstall.Schedule} (v : RouteFeedback.Application a) {i : Nat}
    (hit : (DriverFeedback.run v.queue v.turns)[i]? = some (.notice v.raw)) :
    ∃ m w, (v.initial ++ v.later.flatMap Prod.snd)[m]? = some (RouteFeedback.Arrival.worker w) ∧
      RouteFeedback.Origin v.toDispatch w ∧
      (((v.initial ++ v.later.flatMap Prod.snd).take m).filterMap
        (queued RouteFeedback.Arrival.item)).length =
        consumed v.queue v.turns i ∧
      m < v.initial.length + ((v.later.take (i+1)).flatMap Prod.snd).length ∧
      ∃ k s' qs' jobs' env result height, w.jobs[k]? = some w.job ∧
        RouteInstall.Run a s' qs' jobs' ∧ qs'.length = k ∧
        Route (a.history height) (a.domain height) env s' w.job.qc result := by
  have turnsEq : v.turns = batchTurns RouteFeedback.Arrival.item v.later := rfl
  have queueEq : v.queue = batchQueue RouteFeedback.Arrival.item v.halted v.initial := rfl
  rw [turnsEq, queueEq] at hit
  obtain ⟨m, x, arrival, item, rank, arrived⟩ :=
    RouteOccurrence.batchOccurrence RouteFeedback.Arrival.item v.halted v.initial v.later hit
  cases x with
  | other value outside =>
    exact False.elim (outside v.height v.hash v.header v.config (Option.some.inj item))
  | worker w =>
    have output : w.completion.event = some v.raw := by simpa [RouteFeedback.Arrival.item] using item
    have origin := originOf v.toDispatch (List.mem_of_getElem? arrival) output
    obtain ⟨k, pos⟩ := List.mem_iff_getElem?.mp w.emitted
    obtain ⟨s', qs', jobs', env, result, height, reach, len, route⟩ :=
      RouteOccurrence.Run.deliveredAt w.run pos
    exact ⟨m, w, arrival, origin, rank, arrived,
      k, s', qs', jobs', env, result, height, pos, reach, len, route⟩

/-- `feedbackOccurrence` with the compiled window observation, for an
application whose validator is the compiled one. -/
theorem feedbackAt {a : RouteInstall.Schedule} (v : RouteFeedback.Application a)
    (compiled : v.valid = CompiledValidateHeight.valid) {i : Nat}
    (hit : (DriverFeedback.run v.queue v.turns)[i]? = some (.notice v.raw)) :
    ∃ m w, (v.initial ++ v.later.flatMap Prod.snd)[m]? = some (RouteFeedback.Arrival.worker w) ∧
      RouteFeedback.Origin v.toDispatch w ∧
      (((v.initial ++ v.later.flatMap Prod.snd).take m).filterMap
        (queued RouteFeedback.Arrival.item)).length =
        consumed v.queue v.turns i ∧
      m < v.initial.length + ((v.later.take (i+1)).flatMap Prod.snd).length ∧
      CompiledWindow.applyNotice v.state v.headers ⟨v.height, v.hash, v.header, v.update⟩ =
        some (v.after, v.header) ∧
      ∃ k s' qs' jobs' env result height, w.jobs[k]? = some w.job ∧
        RouteInstall.Run a s' qs' jobs' ∧ qs'.length = k ∧
        Route (a.history height) (a.domain height) env s' w.job.qc result := by
  obtain ⟨m, w, arrival, origin, rank, arrived, rest⟩ := feedbackOccurrence v hit
  exact ⟨m, w, arrival, origin, rank, arrived, feedbackWindow v compiled, rest⟩

/-- Positional agreement over the cumulative route chain. -/
theorem feedbackAgreementAt {a : RouteInstall.Schedule} (left right : RouteFeedback.Application a)
    {i j : Nat}
    (leftHit : (DriverFeedback.run left.queue left.turns)[i]? = some (.notice left.raw))
    (rightHit : (DriverFeedback.run right.queue right.turns)[j]? = some (.notice right.raw))
    (same : left.height = right.height) (rules : HonestMemberRules (a.history right.height)) :
    ∃ m n : Nat, ∃ x y,
      (left.initial ++ left.later.flatMap Prod.snd)[m]? = some (RouteFeedback.Arrival.worker x) ∧
      (right.initial ++ right.later.flatMap Prod.snd)[n]? = some (RouteFeedback.Arrival.worker y) ∧
      RouteFeedback.Origin left.toDispatch x ∧ RouteFeedback.Origin right.toDispatch y ∧
      left.hash = right.hash ∧
      x.job.qc.fields.value.result = y.job.qc.fields.value.result := by
  obtain ⟨m, x, ax, ox, _⟩ := feedbackOccurrence left leftHit
  obtain ⟨n, y, ay, oy, _⟩ := feedbackOccurrence right rightHit
  have cert := ox.certified
  rw [same] at cert
  have value := honestAgreement rules cert oy.certified
  exact ⟨m, n, x, y, ax, ay, ox, oy, by rw [ox.block, oy.block, value], congrArg Value.result value⟩

/-! ## A concrete positional receipt

The bundled hypotheses of `Observed`, `RouteFeedback.Application` and
`HonestRules` hold together. A verified wire QC at height one and view zero is
installed by the `received` route with its body already stored; the worker
prepares, appends and publishes the job; the only queued item is selected on
the first turn; and the compiled window, with the compiled height validator,
accepts the notice. The ready configuration carries native layout and chain
parameters encoded with `CompiledValidateHeight.encode`. Every key is
honest and signs a Prepare, learns the PrepareQC and signs the Commit. The
aggregate backend is an oracle that accepts exactly one key list, preimage
and signature; the idealised `RouteCertificate.Original` holds for it, every
event counts as reached, and the instance does not show the premise for a real
verifier (`RouteOrigin.Witness` does). -/
namespace Witness

def committee : Committee := ⟨[2,4,8,16], by decide, by decide, fun _ => false, by decide⟩
def fields : VotePreimage.Fields :=
  ⟨.commit, .replicate 32 1, 7, .replicate 32 2, 1, 0, .replicate 32 3, .replicate 32 4⟩
def packet : RouteCertificate.Packet := ⟨fields, [0,2,3], 19, 27, true⟩
def dom : Domain := ⟨packet.qc.fields.instanceId, packet.qc.fields.epoch, 1⟩
def backend : RouteCertificate.Aggregate := fun ks bytes sig =>
  ks == [2,8,16] && bytes == VotePreimage.encode fields && sig == 19
def validator : RouteCertificate.Validator committee dom := ⟨backend, (· == 1), []⟩
def tip : CommitInstall.Tip := ⟨0, ⟨7,9⟩, none, true, none, none, none⟩
def blockBody : Body := ⟨packet.qc.fields.value.blockHash, 52, 24, 1, tip.value⟩
def live : State := ⟨tip, [], fun k => if k == blockBody.hash then some blockBody else none⟩
def env : Env := ⟨fun _ => none, fun _ => some committee.members, fun _ _ => true⟩
def log : VoteAuthentication.Log := fun key atTime =>
  if key ∈ [2,8,16] ∧ atTime = 2 then some (fields, 17) else none

/-- Each key signs a Prepare, learns the PrepareQC and signs the Commit. -/
def round : Nat → Event
  | 0 => .prepare 0 packet.qc.fields.value
  | 1 => .learn 0 packet.qc.fields.value
  | 2 => .commit 0 packet.qc.fields.value
  | _+3 => .idle

def history : History committee := ⟨fun _ t => round t⟩

theorem committed : VotePoolAgreement.event packet.qc.fields = .commit 0 packet.qc.fields.value := by
  decide

def signers : Quorum committee := ⟨fun k => k == 2 || k == 8 || k == 16, by decide⟩

theorem prepared : PrepareQC history 0 packet.qc.fields.value := ⟨signers, fun _ _ => ⟨0, rfl⟩⟩

theorem follows : Signer.Follows round := by
  intro t
  match t with
  | 0 | 1 | 2 | _+3 => simp [round, Signer.Allowed, Signer.before, Signer.update, Signer.rank]

theorem rules : HonestRules history where
  signing _ _ := follows
  learned _ _ t v x event := by
    match t with
    | 0 | 2 | _+3 =>
      first
        | cases event
        | (simp [history, round] at event; omega)
        | simp [history, round] at event
    | 1 =>
      first
        | (cases event; exact prepared)
        | (simp only [history, round, Event.learn.injEq] at event
           obtain ⟨rfl, rfl⟩ := event
           exact prepared)
  justified _ _ t w x event := by
    match t with
    | 0 | 1 | 2 | _+3 =>
      first
        | cases event
        | (simp [history, round] at event; omega)
        | simp [history, round] at event

theorem original : RouteCertificate.Original backend log := by
  intro ks bytes sig ok key member
  simp only [backend, Bool.and_eq_true, beq_iff_eq] at ok
  rcases ok with ⟨⟨rfl, rfl⟩, rfl⟩
  exact ⟨2, fields, 17, by simp [log, member], rfl⟩

theorem recorded : VoteAuthentication.Recorded history dom log := by
  intro key atTime f share found domain
  unfold log at found
  split at found
  · rename_i inside
    obtain ⟨_, rfl⟩ := inside
    cases found
    exact committed.symm.trans rfl
  · cases found

theorem trust : RouteOrigin.Trust validator history (fun _ _ _ => True) :=
  ⟨⟨log, RouteOrigin.honestOrigin_of_original _ original, recorded⟩, .start⟩

theorem binds : RouteCertificate.Binds validator.cache packet := by
  intro entry member
  simp [validator] at member

theorem admitted : RouteInstall.peer env live validator .wire false true packet =
    some (CommitInstall.install env live packet.qc) :=
  CommitInstall.commits_iff.mpr ⟨rfl, rfl, rfl, Or.inr (by decide), rfl⟩

def available : Available live packet.qc where
  body := blockBody
  older := []
  queue := rfl
  ready := by
    refine ⟨by simp, ?_⟩
    intro e b member
    simp only [List.nil_append, List.mem_singleton, Prod.mk.injEq] at member
    obtain ⟨rfl, rfl⟩ := member
    exact ⟨by decide, by decide⟩
  authenticated := fun _ => True
  custody := by
    intro k b found
    simp only [live] at found
    split at found
    · rename_i same
      cases found
      exact ⟨(beq_iff_eq.mp same).symm, trivial⟩
    · cases found

def backoff : DriverPersistence.Backoff := ⟨0, 0⟩

def step : Step history dom where
  env := env
  state := live
  qc := packet.qc
  installed := CommitInstall.install env live packet.qc
  route := .received validator (fun _ _ _ => True) trust .wire false true packet binds (fun _ => trivial) admitted
  available := available
  backoff := backoff
  previous := 0
  phase := _
  cursor := _
  log := _
  prior := (((CommitApply.preparedWorkerTrace backoff 0 (head available.item) [] _ rfl).step
    (.poll 0 (fun _ => false) true)).step (.done 0 (.appended true none))).step
    (.poll 0 (fun _ => false) true)
  input := .done 0 (.published 0)

def raw : CommitApply.Event := appliedEvent step.job 0

theorem emits : step.result.event = some raw := by decide

/-- Native layout and chain parameters accepted by the compiled validator. -/
def native : CompiledValidateHeight.Fields := ⟨⟨2,1,1,4,4⟩,⟨1,2,0,0,4,42⟩⟩

def current : AppliedNotice.Config :=
  CompiledValidateHeight.encode ⟨⟨⟨0, 0⟩, 0, 0, 0, 10, 0⟩, [2,4,8,16], 0⟩ native

theorem currentValid : CompiledValidateHeight.valid current = true := by decide +kernel

def update : AppliedNotice.Update := .continuation (.ready current)
def published : AppliedNotice.Event := ⟨1, packet.qc.fields.value.blockHash, 52, update⟩
def window : AppliedNotice.State :=
  ⟨0, ⟨1, packet.qc.fields.value.blockHash, some 7⟩, fun k => if k == 1 then some (.ready current) else none⟩
def headers : AppliedNotice.Headers :=
  ⟨fun _ => 1, fun _ => packet.qc.fields.value.blockHash, fun _ => current.epoch.id⟩

theorem accepted : AppliedNotice.consume headers CompiledValidateHeight.valid window published =
    some [(3, .ready current)] := by decide +kernel

theorem windowed : CompiledWindow.applyNotice window headers published =
    some (AppliedNotice.publish window published (some [(3, .ready current)]), published.header) := by
  rw [CompiledWindow.consume_eq, accepted]
  rfl

def turn : Turn := {now := 4}

theorem picked : (DriverFeedback.run
    (batchQueue (Arrival.item (h := history) (d := dom)) false [.worker step])
    (batchTurns (Arrival.item (h := history) (d := dom)) [(turn, [])]))[0]? = some (.notice raw) := by
  decide +kernel

def observed : Observed history dom where
  halted := false
  initial := [.worker step]
  later := [(turn, [])]
  index := 0
  raw := raw
  decode := fun _ => some update
  event := published
  selected := picked
  decoded := rfl
  height := rfl
  prior := window
  headers := headers
  after := AppliedNotice.publish window published (some [(3, .ready current)])
  observed := windowed

/-- The rules and the positional receipt hold together, so `agreementAt`
applies to it. -/
theorem positionalInstance : ∃ m n x y, At observed m x ∧ At observed n y ∧
    observed.after.applied = observed.after.applied ∧
    observed.event.blockHash = observed.event.blockHash ∧
    x.job.qc.fields.value = y.job.qc.fields.value :=
  agreementAt rules.honestMember observed observed

/-- The same for the membership receipt and `agreement`. -/
theorem receiptInstance : ∃ x y, Source observed.toReceipt x ∧ Source observed.toReceipt y ∧
    observed.toReceipt.after.applied = observed.toReceipt.after.applied ∧
    observed.toReceipt.event.blockHash = observed.toReceipt.event.blockHash ∧
    x.job.qc.fields.value = y.job.qc.fields.value :=
  agreement rules.honestMember observed.toReceipt observed.toReceipt

/-- The positional receipt locates the wire-route step at arrival index zero. -/
example : At observed 0 step := by
  obtain ⟨m, w, at'⟩ := located observed
  have found := at'.arrival
  have single : observed.arrivals = [.worker step] := rfl
  rw [single] at found
  cases m with
  | zero =>
    simp only [List.getElem?_cons_zero, Option.some.injEq, Arrival.worker.injEq] at found
    subst found
    exact at'
  | succ m => simp at found

/-! The same wire-route job in the cumulative `RouteInstall.Run` chain. -/

def schedule : RouteInstall.Schedule :=
  ⟨fun _ => committee, fun _ => history, dom.instanceId, fun _ => dom.epoch⟩

theorem route : Route (schedule.history 1) (schedule.domain 1) env live packet.qc
    (CommitInstall.install env live packet.qc) :=
  .received validator (fun _ _ _ => True) trust .wire false true packet binds (fun _ => trivial) admitted

def worker : RouteFeedback.Worker schedule where
  state := RouteInstall.after live (CommitInstall.install env live packet.qc).tip
    (CommitInstall.install env live packet.qc).result
  installed := [] ++ [packet.qc]
  jobs := [] ++ (CommitInstall.install env live packet.qc).result.emitted
  run := .install (.boot tip live.blocks) available.custody 1 route
  job := available.item
  emitted := List.mem_of_getElem? (available.output env rfl).1
  clock := backoff
  previous := 0
  phase := _
  cursor := _
  log := _
  trace := step.prior
  input := .done 0 (.published 0)

def dispatch : RouteFeedback.Dispatch schedule :=
  ⟨false, [.worker worker], [(turn, [])], 1, packet.qc.fields.value.blockHash, 52, 0⟩

theorem appliedHit : (DriverFeedback.run dispatch.queue dispatch.turns)[0]? =
    some (.notice dispatch.raw) := by decide +kernel

def application : RouteFeedback.Application schedule where
  toDispatch := dispatch
  selected := List.mem_of_getElem? appliedHit
  decode := fun _ => some update
  update := update
  decoded := rfl
  headers := headers
  valid := CompiledValidateHeight.valid
  state := window
  changes := [(3, .ready current)]
  accepted := accepted

/-- The rules and the cumulative-chain application hold together, so
`feedbackAgreementAt` applies to it. -/
theorem feedbackInstance : ∃ m n : Nat, ∃ x y,
    (application.initial ++ application.later.flatMap Prod.snd)[m]? =
      some (RouteFeedback.Arrival.worker x) ∧
    (application.initial ++ application.later.flatMap Prod.snd)[n]? =
      some (RouteFeedback.Arrival.worker y) ∧
    RouteFeedback.Origin application.toDispatch x ∧ RouteFeedback.Origin application.toDispatch y ∧
    application.hash = application.hash ∧
    x.job.qc.fields.value.result = y.job.qc.fields.value.result :=
  feedbackAgreementAt application application appliedHit appliedHit rfl rules.honestMember

/-- The application uses the compiled validator, so `feedbackAt` applies. -/
example := feedbackAt application rfl appliedHit

end Witness

end Sumeragi.CompiledRouteAgreement
