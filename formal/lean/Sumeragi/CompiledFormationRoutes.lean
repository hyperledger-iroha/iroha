import Sumeragi.CompiledFormation
import Sumeragi.CompiledRouteAgreement

/-! # Installation routes for certificates formed on any local path

`RouteInstall.Route.formed` takes a `VoteOrigin.Formation`: a certificate the
receiver formed when a remote vote completed a quorum. `LocalRoute` embeds
every existing `Route` and adds `formed` for a `FormationReentry.Formation`,
which covers own-cast (`ofOwnCast`), retry (`ofRetry`) and restored-share
(`ofRestored`) formation, and remote-vote formation through
`FormationReentry.Formation.ofOrigin`. The installation is `try_form_qc`'s
consumer `commit_height(qc, Via::Formed)` at the formation height.

For every `LocalRoute`: `provenance` (domain, CommitQC, honest-member
certificate, installed state), `gate` (the compiled commit_height guard
admitted it, `CompiledRouteAgreement.Gate`), `compiledInstall` (the compiled
install_commit), and `agreement` with any other `LocalRoute` or `Route`.

`Step`, `Seen`, `Bound`, `Receipt` and `Source` are the receipt layer of
`CompiledRouteAgreement` over `LocalRoute`, with the same compiled
observations (`CompiledCycle.install`, the compiled window
`CompiledWindow.applyNotice`). `Receipt.ofRoute` embeds every
`CompiledRouteAgreement.Receipt`; `agreement` relates two receipts of local
routes and `mixedAgreement` a receipt of a local route with a receipt of any
existing route.

Hypotheses beyond those of `CompiledRouteAgreement` and `CompiledFormation`:
`formed.installed` O (the consumer's commit_height returned this
installation); its height argument is the formation height R (the Core's
height at the call). -/
namespace Sumeragi.CompiledFormationRoutes

open CommitInstall (Env State Installed Applied Body Entry Via)
open RouteInstall (Route)
open CertifiedApply (head notice)
open DriverFeedback (Queue Turn Item)
open CommitApply (Mark appliedEvent)
open VotePoolAgreement (Domain)
open VotePool (QC)
open CompiledRouteAgreement (Gate Available compiledCommit_eq)

variable {c : Committee} {h : History c} {d : Domain}

/-! ## Routes -/

/-- Every existing route, and local formation on any path followed by
`commit_height(qc, Via::Formed)` at the formation height. -/
inductive LocalRoute (h : History c) (d : Domain) (env : Env) (s : State) : QC → Installed → Prop where
  | route {q result} (r : Route h d env s q result) : LocalRoute h d env s q result
  | formed (f : FormationReentry.Formation h d) (awaiting : Bool) {result}
      (installed : CommitInstall.commitHeight env s awaiting d.height .formed false f.qc = some result) :
      LocalRoute h d env s f.qc result

theorem LocalRoute.provenance {env : Env} {s : State} {q : QC} {result : Installed}
    (r : LocalRoute h d env s q result) :
    d.matches q.fields ∧ q.fields.kind = .commit ∧ HonestCommitQC h q.fields.view.toNat q.fields.value ∧
      result = CommitInstall.install env s q := by
  cases r with
  | route r => exact r.provenance
  | formed f awaiting installed =>
    obtain ⟨_, kind, _, _, eq⟩ := CommitInstall.commits_iff.mp installed
    obtain ⟨same, dom, cert⟩ := f.certified
    rw [← same] at dom cert
    exact ⟨dom, kind, by simpa [VotePoolAgreement.event, kind, HonestCommitQC] using cert, eq⟩

theorem LocalRoute.gate {env : Env} {s : State} {q : QC} {result : Installed}
    (r : LocalRoute h d env s q result) : Gate env s q result := by
  cases r with
  | route r => exact CompiledRouteAgreement.Route.gate r
  | formed f awaiting installed =>
    exact Or.inl ⟨awaiting, d.height, .formed, false, (compiledCommit_eq ..).trans installed⟩

theorem LocalRoute.compiledInstall {env : Env} {s : State} {q : QC} {result : Installed}
    (r : LocalRoute h d env s q result) : result = CompiledCycle.install env s q := by
  rw [CompiledCycle.install_eq]
  exact r.provenance.2.2.2

/-- Two installations by local routes install the same value. -/
theorem agreement {env₁ env₂ : Env} {s₁ s₂ : State} {q₁ q₂ : QC} {a b : Installed}
    (rules : HonestMemberRules h)
    (left : LocalRoute h d env₁ s₁ q₁ a) (right : LocalRoute h d env₂ s₂ q₂ b) :
    a.tip.value = b.tip.value := by
  obtain ⟨_, _, cert₁, rfl⟩ := left.provenance
  obtain ⟨_, _, cert₂, rfl⟩ := right.provenance
  exact honestAgreement rules cert₁ cert₂

/-- A locally formed certificate on any path and a certificate of any existing
route install the same value. -/
theorem routeAgreement {env₁ env₂ : Env} {s₁ s₂ : State} {q₁ q₂ : QC} {a b : Installed}
    (rules : HonestMemberRules h)
    (left : LocalRoute h d env₁ s₁ q₁ a) (right : Route h d env₂ s₂ q₂ b) :
    a.tip.value = b.tip.value :=
  agreement rules left (.route right)

/-! ## The three local paths -/

open FormationReentry (Context Counted Own FreshLogged RetainedLogged Reentry liftAt ownShare attempt)
open CompiledSigningProgram (RecordInput OwnVote recordVote)

/-- Own-cast formation (`CompiledFormation.ownFormation`) installed by the
consumer's commit_height. -/
theorem ofOwnCast {env : Env} {s : State} {awaiting : Bool} {result : Installed}
    (x : Context c d) (origin : VoteOrigin.HonestOrigin c d x.backend x.log x.reached)
    (recorded : VoteAuthentication.Recorded h d x.log) (agg : VotePool.Aggregate)
    (raise : FormationReentry.State → FormationReentry.State) (t : FormationReentry.State)
    (i : RecordInput) {v : OwnVote} (issued : (recordVote i).vote = some v) (record : t.record = i.safety)
    (signer : t.signer = some i.memberIndex.toNat)
    (domain : i.data.instanceId = d.instanceId ∧ i.data.epoch = d.epoch ∧ i.data.height = d.height)
    (fresh : FreshLogged x i) (kept : RetainedLogged x i)
    (current : t.site.height = d.height) (held : VotePool.Custody c.members.length t.pool (Counted x))
    (raised : Reentry c.members.length x
      {t with record := (recordVote i).safety, pool := VotePool.put c.members.length t.pool (ownShare v)}
      (raise {t with record := (recordVote i).safety, pool := VotePool.put c.members.length t.pool (ownShare v)}))
    {qc : QC}
    (formed : (CompiledPoolProgram.insert (fun n => CompiledPoolProgram.formQC n agg) c.members.length
      (liftAt raise {t with record := (recordVote i).safety}) t.site t.pool (ownShare v)).2 = some qc)
    (installed : CommitInstall.commitHeight env s awaiting d.height .formed false qc = some result) :
    LocalRoute h d env s qc result := by
  obtain ⟨f, _, _, _, rfl, _⟩ := CompiledFormation.ownFormation x origin recorded agg raise t i issued record
    signer domain fresh kept current held raised formed
  exact .formed f awaiting installed

/-- Retry formation (`CompiledFormation.retryFormation`) installed by the
consumer's commit_height. -/
theorem ofRetry {env : Env} {s : State} {awaiting : Bool} {result : Installed}
    (x : Context c d) (origin : VoteOrigin.HonestOrigin c d x.backend x.log x.reached)
    (recorded : VoteAuthentication.Recorded h d x.log) (agg : VotePool.Aggregate)
    (consume : QC → FormationReentry.State → FormationReentry.State)
    (order : List (Value × Nat × VotePool.Vote) → List (Value × Nat × VotePool.Vote)) (perm : ∀ m, (order m).Perm m)
    (q : Nat) (rows : List (List (Option VotePool.Vote))) (t₀ : FormationReentry.State)
    (current : t₀.site.height = d.height) (held : VotePool.Custody c.members.length t₀.pool (Counted x))
    (slots : ∀ row ∈ rows, ∀ v, some v ∈ row → ∃ k w i, t₀.pool k w i = some v)
    (consumed : ∀ u w qc, Reentry c.members.length x t₀ u →
      VotePool.tryForm c.members.length u.pool u.site.high agg w = some qc →
      Reentry c.members.length x u (consume qc u))
    {t : FormationReentry.State} {v : VotePool.Vote}
    (call : (t, v) ∈ CompiledFormationProgram.retryCertificates FormationReentry.State.site
      (attempt c.members.length agg consume) order q rows t₀)
    {qc : QC}
    (formed : CompiledPoolProgram.tryForm (fun n => CompiledPoolProgram.formQC n agg) c.members.length
      t.pool t.site.high v = some qc)
    (installed : CommitInstall.commitHeight env s awaiting d.height .formed false qc = some result) :
    LocalRoute h d env s qc result := by
  obtain ⟨_, f, _, _, _, rfl⟩ := CompiledFormation.retryFormation x origin recorded agg consume order perm q rows
    t₀ current held slots consumed call formed
  exact .formed f awaiting installed

/-- Restored-share formation (`CompiledFormation.restoredFormation`, under
the restart obligation `RestoredSignature`) installed by commit_height. -/
theorem ofRestored {env : Env} {s : State} {awaiting : Bool} {result : Installed}
    (x : Context c d) (origin : VoteOrigin.HonestOrigin c d x.backend x.log x.reached)
    (recorded : VoteAuthentication.Recorded h d x.log) (agg : VotePool.Aggregate)
    (raise : FormationReentry.State → FormationReentry.State) (t : FormationReentry.State)
    (i : RecordInput) {v : OwnVote} (issued : (recordVote i).vote = some v) (record : t.record = i.safety)
    (signer : t.signer = some i.memberIndex.toNat)
    (domain : i.data.instanceId = d.instanceId ∧ i.data.epoch = d.epoch ∧ i.data.height = d.height)
    (fresh : FreshLogged x i) (restored : CompiledFormation.RestoredSignature x i)
    (current : t.site.height = d.height) (held : VotePool.Custody c.members.length t.pool (Counted x))
    (raised : Reentry c.members.length x
      {t with record := (recordVote i).safety, pool := VotePool.put c.members.length t.pool (ownShare v)}
      (raise {t with record := (recordVote i).safety, pool := VotePool.put c.members.length t.pool (ownShare v)}))
    {qc : QC}
    (formed : (CompiledPoolProgram.insert (fun n => CompiledPoolProgram.formQC n agg) c.members.length
      (liftAt raise {t with record := (recordVote i).safety}) t.site t.pool (ownShare v)).2 = some qc)
    (installed : CommitInstall.commitHeight env s awaiting d.height .formed false qc = some result) :
    LocalRoute h d env s qc result := by
  obtain ⟨f, _, _, _, rfl, _⟩ := CompiledFormation.restoredFormation x origin recorded agg raise t i issued record
    signer domain fresh restored current held raised formed
  exact .formed f awaiting installed

/-- A remote-vote formation of the old interface, as a local route. -/
theorem ofOrigin {env : Env} {s : State} {awaiting : Bool} {result : Installed} (f : VoteOrigin.Formation h d)
    (installed : CommitInstall.commitHeight env s awaiting d.height .formed false f.qc = some result) :
    LocalRoute h d env s f.qc result :=
  .formed (FormationReentry.Formation.ofOrigin f) awaiting installed

/-! ## Receipts -/

/-- One worker input for a job whose certificate came by a local route. -/
structure Step (h : History c) (d : Domain) where
  env : Env
  state : State
  qc : QC
  installed : Installed
  route : LocalRoute h d env state qc installed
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

/-- A step of any existing route as a local-route step. -/
def Step.ofRoute (w : CompiledRouteAgreement.Step h d) : Step h d where
  env := w.env
  state := w.state
  qc := w.qc
  installed := w.installed
  route := .route w.route
  available := w.available
  backoff := w.backoff
  previous := w.previous
  phase := w.phase
  cursor := w.cursor
  log := w.log
  prior := w.prior
  input := w.input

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

theorem boundOf (a : Seen h d) {w : Step h d} (recorded : w ∈ a.steps)
    (out : w.result.event = some a.raw) : Bound a w := by
  have emitted := out
  obtain ⟨cfg, raw, config⟩ := CompiledRouteAgreement.noticeFields a.decoded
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
  obtain ⟨cfg, raw, _⟩ := CompiledRouteAgreement.noticeFields a.decoded
  have source := DriverFeedback.origin a.selected
  rw [raw, a.height] at source
  obtain ⟨w, mem, out⟩ := a.inputs _ _ _ source
  rw [← a.height, ← raw] at out
  exact ⟨w, boundOf a mem out⟩

structure Receipt (h : History c) (d : Domain) extends Seen h d where
  prior : AppliedNotice.State
  headers : AppliedNotice.Headers
  after : AppliedNotice.State
  observed : CompiledWindow.applyNotice prior headers event = some (after, event.header)

/-- The fields of `CompiledRouteAgreement.Source` for a local-route step. -/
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
    have same := w.route.compiledInstall
    refine ⟨b, w.route.gate, same, ?_, ?_, ?_, ?_⟩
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

/-- Two receipts of local routes: equal applied heights, block hashes and
certified values. -/
theorem receiptAgreement (rules : HonestMemberRules h) (a b : Receipt h d) :
    ∃ x y, Source a x ∧ Source b y ∧ a.after.applied = b.after.applied ∧
      a.event.blockHash = b.event.blockHash ∧ x.job.qc.fields.value = y.job.qc.fields.value := by
  obtain ⟨x, left⟩ := source a
  obtain ⟨y, right⟩ := source b
  have eq : x.job.qc.fields.value = y.job.qc.fields.value :=
    honestAgreement rules left.certified right.certified
  exact ⟨x, y, left, right, left.publishedHeight.trans right.publishedHeight.symm,
    by rw [left.hash, right.hash, eq], eq⟩

def Seen.ofRoute (a : CompiledRouteAgreement.Seen h d) : Seen h d where
  steps := a.steps.map Step.ofRoute
  queue := a.queue
  turns := a.turns
  inputs := by
    intro hash header cfg e found
    obtain ⟨w, mem, out⟩ := a.inputs hash header cfg found
    exact ⟨Step.ofRoute w, List.mem_map_of_mem mem, out⟩
  raw := a.raw
  decode := a.decode
  event := a.event
  selected := a.selected
  decoded := a.decoded
  height := a.height

/-- Every receipt of an existing route is a receipt of a local route. -/
def Receipt.ofRoute (r : CompiledRouteAgreement.Receipt h d) : Receipt h d :=
  { Seen.ofRoute r.toSeen with
    prior := r.prior, headers := r.headers, after := r.after, observed := r.observed }

/-- A receipt of a local route (own cast, retry, restored share, remote vote
or any existing route) and a receipt of any existing route publish the same
height, block hash and certified value. -/
theorem mixedAgreement (rules : HonestMemberRules h) (a : Receipt h d) (b : CompiledRouteAgreement.Receipt h d) :
    ∃ x y, Source a x ∧ CompiledRouteAgreement.Source b y ∧ a.after.applied = b.after.applied ∧
      a.event.blockHash = b.event.blockHash ∧ x.job.qc.fields.value = y.job.qc.fields.value := by
  obtain ⟨x, left⟩ := source a
  obtain ⟨y, right⟩ := CompiledRouteAgreement.source b
  have eq : x.job.qc.fields.value = y.job.qc.fields.value :=
    honestAgreement rules left.certified right.certified
  exact ⟨x, y, left, right, left.publishedHeight.trans right.publishedHeight.symm,
    by rw [left.hash, right.hash, eq], eq⟩

end Sumeragi.CompiledFormationRoutes
