import Sumeragi.CompiledIntakeProgram
import Sumeragi.CompiledCommitHeight
import Sumeragi.CompiledDispatch
import Sumeragi.CompiledRouteAgreement
import Sumeragi.WitnessBase

/-! How a CommitQC reaches `install_commit` in the compiled reducer.

`CompiledIntakeProgram` is generated from the reducer MIR. It lists every call
site of `commit_height` and `install_commit`, every function on a call chain
from them back to `Core::handle` or `Core::new` (only direct calls; any other
reference to one of these functions is rejected by the translator), the `via`
and the QC argument passed at each site, and three compiled paths: `on_qc` up
to `commit_height`, the loop body of `process_sync_buffer` up to
`commit_height`, and the recommit step of `restore` up to `install_commit`.

This module proves:

* the site table is complete for the route model: each site is a `Route`
  constructor, or it is a formation entry that is not modelled (`complete`,
  `formation_entries`);
* for each received route, a compiled run that installs gives the hypotheses
  of the matching `RouteInstall.Route` constructor (`received`, `wire`,
  `buffered`, `restored`);
* the join `route`, from the compiled intake `Intake` to `Route`, and
  `agreement` from it;
* instances on four validators (`Witness`).

The cached verifier's result is an input (`verdict`), in the shape
`CompiledCommitHeight` uses: the verifier result passed to `commit_height`. -/
namespace Sumeragi.CompiledIntake

open CommitInstall (State Env Installed)
open RouteCertificate (Packet Validator Binds hit keys)
open RouteOrigin (Trust Reached)
open RouteInstall (Route Peer SyncEntry Record)
open VotePool (QC)
open VotePoolAgreement (Domain)

/-! ## The call graph -/

theorem functions_complete (f : Fn) : f ∈ functions := by cases f <;> decide

/-- `Core::handle` and `Core::new` are exactly the functions on the graph
with no caller on it. -/
theorem roots_exact (f : Fn) : f ∈ roots ↔ ∀ e ∈ calls, e.2 ≠ f := by
  cases f <;> decide

/-- The callees of `Core::handle` on the graph are `finish_call` and the
handlers its dispatcher invokes. -/
theorem handle_callees : ∀ e ∈ calls, e.1 = .handle →
    e.2 = .finishCall ∨ e.2 ∈ served.map Prod.fst := by
  decide

/-- Each of those handlers is the dispatcher's invocation for its event when
the Core is not stopped (`CompiledDispatch.handle_eq`). -/
theorem served_dispatched : ∀ e ∈ served,
    CompiledDispatch.dispatch e.2 = .invoke e.2 (List.range e.2.arity) ∧
      CompiledDispatch.dispatch e.2 ∈ CompiledDispatch.handle e.2 false := by
  decide

/-- The callee of `finish_call` on the graph is the sync step that every
turn of a running Core makes (`CompiledDispatch.finish`). -/
theorem maintained_finish : ∀ e ∈ maintained,
    e.2 ∈ CompiledDispatch.finish false false ∧ e.2 ∈ CompiledDispatch.finish false true := by
  decide

/-- `install_commit` has two callers: `commit_height`, with its own QC
argument, and `restore`, with the candidate record's parent QC. -/
theorem install_sites : installSites = [(.commitHeight, .argument), (.restore, .recordParent)] := rfl

/-! ## Completeness of the route list -/

/-- The route constructor for a `commit_height` call: `received` with its
peer source, `buffered` (sync), or local formation. `restored` is the
`install_commit` call in `restore`. -/
inductive Model where
  | received (source : Peer)
  | buffered
  | formation
  deriving DecidableEq

def Model.ofVia : CommitInstall.Via → Model
  | .qc => .received .wire
  | .parentQC => .received .parent
  | .status => .received .status
  | .sync => .buffered
  | .formed => .formation

theorem Model.ofVia_received {via : CommitInstall.Via} {source : Peer}
    (eq : Model.ofVia via = .received source) : source.via = via ∧ via.trusted = false := by
  cases via <;> cases source <;> first | decide | (simp [Model.ofVia] at eq)

/-- Every way a CommitQC is passed to `commit_height`: a site with a constant
via, or the `on_qc` site paired with each call of `on_qc`. -/
def entries : List (CommitSite × Option (Fn × PqcVia)) :=
  commitSites.flatMap fun site =>
    match site.via with
    | .const _ => [(site, none)]
    | .pqc => pqcCalls.map fun call => (site, some call)

/-- The via passed with a CommitQC on an entry (`onQcCall` for `on_qc`). -/
def entryVia : CommitSite × Option (Fn × PqcVia) → Option CommitInstall.Via
  | (⟨_, .const via, _⟩, _) => some via
  | (⟨_, .pqc, _⟩, some (_, pqc)) => onQcCall ⟨.commit, pqc⟩
  | (⟨_, .pqc, _⟩, none) => none

/-- What a route constructor needs of the entry it is assigned: a received
route never carries a formed QC, the sync bypass is used only by the sync
loop on the buffered entry's QC, and the formed bypass only by formation. -/
def Model.fits : Model → CommitSite × Option (Fn × PqcVia) → Bool
  | .received _, (site, call) => site.source != .formed && call.all (·.1 != .tryFormQc)
  | .buffered, (site, _) => site == ⟨.processSyncBuffer, .const .sync, .syncEntry⟩
  | .formation, (site, call) => site.source == .formed || call.any (·.1 == .tryFormQc)

/-- Each entry passes a via, and the constructor of that via fits it. -/
theorem complete : ∀ e ∈ entries, (entryVia e).any (fun via => (Model.ofVia via).fits e) = true := by
  decide

theorem complete' {e} (member : e ∈ entries) :
    ∃ via, entryVia e = some via ∧ (Model.ofVia via).fits e = true := by
  have := complete e member
  cases found : entryVia e with
  | none => simp [found] at this
  | some via => exact ⟨via, rfl, by simpa [found] using this⟩

/-- The formation entries: callers of `pool_insert`, and the caller of
`try_form_qc` other than `pool_insert`. -/
inductive Formation where
  | remote | ownCast | restoredShare | retry
  deriving DecidableEq

def formationEntry : Fn → Option Formation
  | .onVote => some .remote
  | .castVote => some .ownCast
  | .restoreRound => some .restoredShare
  | .retryCertificates => some .retry
  | _ => none

/-- Only a remote vote has a route constructor (`Route.formed`, which
`CompiledPool.stableFormation` supplies on its stable path). Own cast,
restored shares and retry are not modelled. -/
def Formation.modelled : Formation → Bool
  | .remote => true
  | _ => false

theorem formation_entries : ∀ e ∈ calls,
    (e.2 == .poolInsert || (e.2 == .tryFormQc && e.1 != .poolInsert)) = true →
      (formationEntry e.1).isSome = true := by
  decide

/-- `try_form_qc` is the only caller passing `PqcVia::Formed` to `on_qc`. -/
theorem pqc_formed : ∀ e ∈ pqcCalls, e.2 = .formed → e.1 = .tryFormQc := by decide

/-! ## The received routes -/

variable {c : Committee} {h : History c} {d : Domain}

/-- A peer-supplied CommitQC that reaches `commit_height` with its peer's via
and is installed there satisfies `Route.received`. `commit_height` is
compiled in `CompiledCommitHeight`; `verified` is the result of the cached
verifier it called. -/
theorem received {env : Env} {s : State} (v : Validator c d) (reached : Reached)
    (trust : Trust v h reached) (source : Peer) (p : Packet) (binds : Binds v.cache p)
    (seen : hit v.cache p = false → reached (keys c p) (VotePreimage.encode p.fields) p.signature)
    (awaiting active : Bool) (current : UInt64) (height : current = d.height)
    (verified : Bool) (verdict : verified = v.cached active p)
    (installs : (CompiledCommitHeight.run awaiting p.qc.fields.kind p.qc.fields.height current
      source.via verified).2 = true) :
    Route h d env s p.qc (CommitInstall.install env s p.qc) := by
  have model := CompiledCommitHeight.install env s awaiting current source.via verified p.qc
  rw [if_pos installs, height, verdict] at model
  exact .received v reached trust source awaiting active p binds seen model.symm

/-- `on_qc` called with any PqcVia but the formation one reaches
`commit_height` only with `Via::Qc`, the wire peer's via. -/
theorem onQc_peer {kind : VotePool.Kind} {pqc : PqcVia} {via : CommitInstall.Via}
    (peer : pqc ≠ .formed) (reach : onQcCall ⟨kind, pqc⟩ = some via) : via = Peer.wire.via := by
  revert reach
  cases pqc <;> cases kind <;> cases via <;> first | decide | exact absurd rfl peer

/-- The wire QC route: an `on_qc` call from a handler other than
`try_form_qc`, on a QC that `on_qc` forwards to `commit_height`. -/
theorem wire {env : Env} {s : State} (v : Validator c d) (reached : Reached)
    (trust : Trust v h reached) (p : Packet) (binds : Binds v.cache p)
    (seen : hit v.cache p = false → reached (keys c p) (VotePreimage.encode p.fields) p.signature)
    (caller : Fn) (pqc : PqcVia) (call : (caller, pqc) ∈ pqcCalls) (peer : caller ≠ .tryFormQc)
    (via : CommitInstall.Via) (reach : onQcCall ⟨p.qc.fields.kind, pqc⟩ = some via)
    (awaiting active : Bool) (current : UInt64) (height : current = d.height)
    (verified : Bool) (verdict : verified = v.cached active p)
    (installs : (CompiledCommitHeight.run awaiting p.qc.fields.kind p.qc.fields.height current
      via verified).2 = true) :
    Route h d env s p.qc (CommitInstall.install env s p.qc) := by
  have notFormed : pqc ≠ .formed := fun formed => peer (pqc_formed _ call formed)
  have same := onQc_peer notFormed reach
  subst same
  exact received v reached trust .wire p binds seen awaiting active current height verified verdict installs

/-! ## The sync route -/

theorem syncReaches_iff (r : SyncReads) : syncReaches r = true ↔
    r.awaiting = false ∧ r.halted = false ∧ r.height = TipWindow.sat r.tipHeight 1 ∧
      r.present = true ∧ r.parentHash = r.tipHash ∧ r.parentResult = r.tipResult ∧
      r.headerEpoch = r.configEpoch ∧ (r.cached = true ∨ r.verified = true) ∧ r.held = true := by
  unfold syncReaches
  cases r.awaiting <;> cases r.halted <;> cases r.present <;> cases r.cached <;>
    cases r.verified <;> cases r.held <;> simp [and_assoc]

/-- The sync route. The compiled loop body reached `commit_height` on the
removed entry's QC with `Via::Sync`, and `commit_height` installed it. The
remaining hypotheses project the Rust values the path read onto the model;
`reachedOf` says that a verifier call that returned `Ok` is a reached
aggregate verification. -/
theorem buffered {env : Env} {s : State} (v : Validator c d) (reached : Reached)
    (trust : Trust v h reached) (e : SyncEntry) (binds : Binds v.cache e.packet)
    (r : SyncReads) (reaches : syncReaches r = true)
    (reachedOf : r.verified = true →
      reached (keys c e.packet) (VotePreimage.encode e.packet.fields) e.packet.signature)
    (height : r.height = d.height) (tip : r.tipHeight = s.tip.height)
    (parent : e.parent = ⟨r.parentHash, r.parentResult⟩) (tipValue : s.tip.value = ⟨r.tipHash, r.tipResult⟩)
    (epoch : r.headerEpoch = e.headerEpoch) (configEpoch : r.configEpoch = d.epoch)
    (cached : r.cached = hit v.cache e.packet)
    (verdict : r.cached = false → r.verified = RouteCertificate.verify c d v.backend e.packet)
    (held : r.held = (s.blocks e.packet.qc.fields.value.blockHash).isSome)
    (installs : (CompiledCommitHeight.run r.awaiting e.packet.qc.fields.kind e.packet.qc.fields.height
      r.height .sync false).2 = true) :
    Route h d env s e.packet.qc (CommitInstall.install env s e.packet.qc) := by
  obtain ⟨aw, ha, hh, _, ph, pr, ep, acc, hd⟩ := (syncReaches_iff r).mp reaches
  have seen : hit v.cache e.packet = false →
      reached (keys c e.packet) (VotePreimage.encode e.packet.fields) e.packet.signature := by
    intro miss
    have notCached : r.cached = false := cached.trans miss
    exact reachedOf (acc.resolve_left (by simp [notCached]))
  have accept : v.accept e.packet = true := by
    unfold RouteCertificate.Validator.accept
    cases hc : r.cached
    · have ok := acc.resolve_left (by simp [hc])
      rw [verdict hc] at ok
      simp [ok]
    · rw [← cached, hc]
      rfl
  have model := CompiledCommitHeight.install env s r.awaiting r.height .sync false e.packet.qc
  rw [if_pos installs, height] at model
  have g1 : (!r.awaiting && !r.halted && d.height == TipWindow.sat s.tip.height 1) = true := by
    rw [aw, ha, ← height, hh, tip]
    simp
  have g2 : (e.parent == s.tip.value && e.headerEpoch == d.epoch && v.accept e.packet) = true := by
    rw [parent, tipValue, ph, pr, ← epoch, ep, configEpoch, accept]
    simp
  have g3 : (s.blocks e.packet.qc.fields.value.blockHash).isSome = true := held ▸ hd
  have installed : RouteInstall.sync env s v r.awaiting r.halted e =
      some (CommitInstall.install env s e.packet.qc) := by
    simp only [RouteInstall.sync, g1, g2, g3, guard, if_true]
    exact model.symm
  exact .buffered v reached trust r.awaiting r.halted e binds seen installed

/-! ## The restart recommit route -/

theorem restoreReaches_iff (r : RestoreReads) : restoreReaches r = true ↔
    r.candidate = true ∧ (r.recordConfig = true ∨ r.roundCerts = false) ∧ r.roundVerified = true ∧
      r.nextConfig = true ∧ r.parentPresent = true ∧ r.kind = .commit ∧
      some r.qcHeight = AppliedNotice.ahead r.tipHeight 1 ∧ r.contains = true ∧ r.verified = true := by
  unfold restoreReaches
  cases r.candidate <;> cases r.recordConfig <;> cases r.roundCerts <;> cases r.roundVerified <;>
    cases r.nextConfig <;> cases r.parentPresent <;> cases r.contains <;> cases r.verified <;> simp

theorem ahead_one {t q : UInt64} (eq : some q = AppliedNotice.ahead t 1) : q.toNat = t.toNat + 1 := by
  unfold AppliedNotice.ahead at eq
  split at eq
  · rename_i fits
    cases eq
    rw [UInt64.toNat_ofNat', Nat.mod_eq_of_lt fits]
  · cases eq

/-- The restart recommit route. The compiled path from the tip read after the
record scan reached `install_commit` on the candidate record's parent QC, with
`check_recommit` inlined. `candidate` is `recommit_candidate`, which is not
compiled here; `domain` says the verifier's domain is that of the QC's height. -/
theorem restored {env : Env} {s : State} (v : Validator c d) (reached : Reached)
    (trust : Trust v h reached) (records : List (Option Record)) (record : Record) (p : Packet)
    (r : RestoreReads) (reaches : restoreReaches r = true)
    (candidate : RouteInstall.candidate records s.tip.height = some record)
    (tip : r.tipHeight = s.tip.height)
    (config : r.recordConfig = record.roundConfigPresent) (certs : r.roundCerts = record.hasRoundCerts)
    (round : r.roundVerified = record.roundVerified) (parent : record.parent = some p)
    (kind : r.kind = p.qc.fields.kind) (qcHeight : r.qcHeight = p.qc.fields.height)
    (contains : r.contains = v.covers p.qc.fields.height)
    (verdict : r.verified = RouteCertificate.verify c d v.backend p)
    (reachedOf : r.verified = true → reached (keys c p) (VotePreimage.encode p.fields) p.signature)
    (domain : d.height = p.qc.fields.height) :
    Route h d env s p.qc (CommitInstall.install env s p.qc) := by
  obtain ⟨_, gate, rv, nc, _, rk, adv, cont, ver⟩ := (restoreReaches_iff r).mp reaches
  have next : p.qc.fields.height.toNat = s.tip.height.toNat + 1 := by
    rw [← qcHeight, ← tip]
    exact ahead_one adv
  have g : ((record.roundConfigPresent || !record.hasRoundCerts) && record.roundVerified && r.nextConfig) = true := by
    rw [← config, ← certs, ← round, rv, nc]
    rcases gate with yes | no
    · simp [yes]
    · simp [no]
  have again : CommitInstall.recommit env s (some p.qc) v.covers
      (fun _ => RouteCertificate.verify c d v.backend p) = some (CommitInstall.install env s p.qc) :=
    CommitInstall.recommit_iff.mpr ⟨p.qc, rfl, kind ▸ rk, next, contains ▸ cont, verdict ▸ ver, rfl⟩
  have installed : RouteInstall.restart env s v r.nextConfig records = some (p, CommitInstall.install env s p.qc) := by
    have gp : ((record.roundConfigPresent = true ∨ record.hasRoundCerts = false) ∧
        record.roundVerified = true) ∧ r.nextConfig = true := by simpa using g
    simp [RouteInstall.restart, candidate, gp, parent, again]
    rfl
  exact .restored v reached trust r.nextConfig (domain ▸ next) records (reachedOf ver) installed

/-! ## The join -/

/-- A compiled handler run that installs a CommitQC, by route. Each
constructor carries the facts the compiled program gives (the site, the
compiled path condition, the compiled `commit_height` admission) and the
hypotheses that remain (classified in the package report). -/
inductive Intake (h : History c) (d : Domain) (env : Env) (s : State) : QC → Installed → Prop where
  /-- `on_qc` called by a peer handler forwarded the QC to `commit_height`. -/
  | wire (v : Validator c d) (reached : Reached) (trust : Trust v h reached) (p : Packet)
      (binds : Binds v.cache p)
      (seen : hit v.cache p = false → reached (keys c p) (VotePreimage.encode p.fields) p.signature)
      (caller : Fn) (pqc : PqcVia) (call : (caller, pqc) ∈ pqcCalls) (peer : caller ≠ .tryFormQc)
      (via : CommitInstall.Via) (reach : onQcCall ⟨p.qc.fields.kind, pqc⟩ = some via)
      (awaiting active : Bool) (current : UInt64) (height : current = d.height)
      (verified : Bool) (verdict : verified = v.cached active p)
      (installs : (CompiledCommitHeight.run awaiting p.qc.fields.kind p.qc.fields.height current
        via verified).2 = true) :
      Intake h d env s p.qc (CommitInstall.install env s p.qc)
  /-- A site that passes a constant peer via: the proposal's parent QC in
  `on_next_proposal`, the committed QC in `on_status`. -/
  | site (v : Validator c d) (reached : Reached) (trust : Trust v h reached) (p : Packet)
      (binds : Binds v.cache p)
      (seen : hit v.cache p = false → reached (keys c p) (VotePreimage.encode p.fields) p.signature)
      (source : Peer) (caller : Fn) (origin : Source)
      (site : (⟨caller, .const source.via, origin⟩ : CommitSite) ∈ commitSites)
      (awaiting active : Bool) (current : UInt64) (height : current = d.height)
      (verified : Bool) (verdict : verified = v.cached active p)
      (installs : (CompiledCommitHeight.run awaiting p.qc.fields.kind p.qc.fields.height current
        source.via verified).2 = true) :
      Intake h d env s p.qc (CommitInstall.install env s p.qc)
  /-- `process_sync_buffer` installed the removed entry's QC. -/
  | buffered (v : Validator c d) (reached : Reached) (trust : Trust v h reached) (e : SyncEntry)
      (binds : Binds v.cache e.packet) (r : SyncReads) (reaches : syncReaches r = true)
      (reachedOf : r.verified = true →
        reached (keys c e.packet) (VotePreimage.encode e.packet.fields) e.packet.signature)
      (height : r.height = d.height) (tip : r.tipHeight = s.tip.height)
      (parent : e.parent = ⟨r.parentHash, r.parentResult⟩) (tipValue : s.tip.value = ⟨r.tipHash, r.tipResult⟩)
      (epoch : r.headerEpoch = e.headerEpoch) (configEpoch : r.configEpoch = d.epoch)
      (cached : r.cached = hit v.cache e.packet)
      (verdict : r.cached = false → r.verified = RouteCertificate.verify c d v.backend e.packet)
      (held : r.held = (s.blocks e.packet.qc.fields.value.blockHash).isSome)
      (installs : (CompiledCommitHeight.run r.awaiting e.packet.qc.fields.kind e.packet.qc.fields.height
        r.height .sync false).2 = true) :
      Intake h d env s e.packet.qc (CommitInstall.install env s e.packet.qc)
  /-- `restore` recommitted the candidate record's parent QC. -/
  | restored (v : Validator c d) (reached : Reached) (trust : Trust v h reached)
      (records : List (Option Record)) (record : Record) (p : Packet)
      (r : RestoreReads) (reaches : restoreReaches r = true)
      (candidate : RouteInstall.candidate records s.tip.height = some record)
      (tip : r.tipHeight = s.tip.height)
      (config : r.recordConfig = record.roundConfigPresent) (certs : r.roundCerts = record.hasRoundCerts)
      (round : r.roundVerified = record.roundVerified) (parent : record.parent = some p)
      (kind : r.kind = p.qc.fields.kind) (qcHeight : r.qcHeight = p.qc.fields.height)
      (contains : r.contains = v.covers p.qc.fields.height)
      (verdict : r.verified = RouteCertificate.verify c d v.backend p)
      (reachedOf : r.verified = true → reached (keys c p) (VotePreimage.encode p.fields) p.signature)
      (domain : d.height = p.qc.fields.height) :
      Intake h d env s p.qc (CommitInstall.install env s p.qc)
  /-- Local formation from a remote vote, as `Route.formed` takes it. -/
  | formed (f : VoteOrigin.Formation h d) (site : CertifiedApply.Site f)
      (state : site.state = s) (owner : site.env = env) : Intake h d env s f.qc site.installed

/-- A compiled intake gives a route value for the CommitQC it installs. -/
theorem route {env : Env} {s : State} {q : QC} {result : Installed} :
    Intake h d env s q result → Route h d env s q result
  | .wire v reached trust p binds seen caller pqc call peer via reach awaiting active current height
      verified verdict installs =>
    wire v reached trust p binds seen caller pqc call peer via reach awaiting active current height
      verified verdict installs
  | .site v reached trust p binds seen source _ _ _ awaiting active current height verified verdict
      installs =>
    received v reached trust source p binds seen awaiting active current height verified verdict installs
  | .buffered v reached trust e binds r reaches reachedOf height tip parent tipValue epoch configEpoch
      cached verdict held installs =>
    buffered v reached trust e binds r reaches reachedOf height tip parent tipValue epoch configEpoch
      cached verdict held installs
  | .restored v reached trust records record p r reaches candidate tip config certs round parent kind
      qcHeight contains verdict reachedOf domain =>
    restored v reached trust records record p r reaches candidate tip config certs round parent kind
      qcHeight contains verdict reachedOf domain
  | .formed f site state owner => .formed f site state owner

/-- Two compiled intakes in one domain install the same value. -/
theorem agreement {env₁ env₂ : Env} {s₁ s₂ : State} {q₁ q₂ : QC} {a b : Installed}
    (rules : HonestMemberRules h) (left : Intake h d env₁ s₁ q₁ a) (right : Intake h d env₂ s₂ q₂ b) :
    a.tip.value = b.tip.value :=
  RouteInstall.agreement rules (route left) (route right)

/-- A `CompiledRouteAgreement` worker step whose route is a compiled intake.
`Route` is a proposition, so this is the given step with its route proof
replaced; `CompiledRouteAgreement.agreement` applies to receipts built from it
unchanged. -/
def Step.ofIntake (w : CompiledRouteAgreement.Step h d)
    (intake : Intake h d w.env w.state w.qc w.installed) : CompiledRouteAgreement.Step h d :=
  {w with route := route intake}

theorem Step.ofIntake_eq (w : CompiledRouteAgreement.Step h d)
    (intake : Intake h d w.env w.state w.qc w.installed) : Step.ofIntake w intake = w := rfl

/-! ## Instances on four validators -/

namespace Witness

abbrev committee := CompiledRouteAgreement.Witness.committee
abbrev history := CompiledRouteAgreement.Witness.history
abbrev dom := CompiledRouteAgreement.Witness.dom
abbrev packet := CompiledRouteAgreement.Witness.packet
abbrev validator := CompiledRouteAgreement.Witness.validator
abbrev env := CompiledRouteAgreement.Witness.env
abbrev live := CompiledRouteAgreement.Witness.live
abbrev trust := CompiledRouteAgreement.Witness.trust
abbrev binds := CompiledRouteAgreement.Witness.binds

/-- The committee has four validators. -/
example : committee.members.length = 4 := rfl

/-- Node A installs the CommitQC from a Wire message: `on_current` calls
`on_qc` with `PqcVia::Wire`. -/
theorem wireIntake : Intake history dom env live packet.qc (CommitInstall.install env live packet.qc) :=
  .wire validator (fun _ _ _ => True) trust packet binds (fun _ => trivial) .onCurrent .wire
    (by decide) (by decide) .qc (by decide) false true 1 rfl true (by decide) (by decide)

/-- Node B installs the same CommitQC from its sync buffer. -/
def entry : SyncEntry := ⟨packet, ⟨7, 9⟩, dom.epoch⟩

def syncReads : SyncReads where
  awaiting := false
  halted := false
  height := 1
  tipHeight := 0
  present := true
  parentHash := 7
  tipHash := 7
  parentResult := 9
  tipResult := 9
  cached := false
  headerEpoch := dom.epoch
  configEpoch := dom.epoch
  verified := true
  held := true

theorem syncIntake : Intake history dom env live entry.packet.qc
    (CommitInstall.install env live entry.packet.qc) :=
  .buffered validator (fun _ _ _ => True) trust entry binds syncReads (by decide) (fun _ => trivial)
    rfl rfl rfl rfl rfl rfl (by decide) (by decide) (by decide) (by decide)

/-- Agreement for the two nodes. -/
theorem wireSyncAgreement :
    (CommitInstall.install env live packet.qc).tip.value =
      (CommitInstall.install env live entry.packet.qc).tip.value :=
  agreement CompiledRouteAgreement.Witness.rules.honestMember wireIntake syncIntake

/-- The proposal's parent QC in `on_next_proposal`. -/
theorem parentIntake : Intake history dom env live packet.qc (CommitInstall.install env live packet.qc) :=
  .site validator (fun _ _ _ => True) trust packet binds (fun _ => trivial) .parent .onNextProposal
    .proposalParent (by decide) false true 1 rfl true (by decide) (by decide)

/-- The committed QC of a Status message in `on_status`. -/
theorem statusIntake : Intake history dom env live packet.qc (CommitInstall.install env live packet.qc) :=
  .site validator (fun _ _ _ => True) trust packet binds (fun _ => trivial) .status .onStatus
    .statusCommitted (by decide) false true 1 rfl true (by decide) (by decide)

/-- Restart: the record at height two carries the CommitQC for height one. -/
def record : Record := ⟨2, some packet, false, false, true⟩
def records : List (Option Record) := [some record]

def restoreReads : RestoreReads where
  roundCerts := false
  candidate := true
  recordConfig := false
  roundVerified := true
  nextConfig := true
  parentPresent := true
  kind := .commit
  qcHeight := 1
  tipHeight := 0
  contains := true
  verified := true

theorem restoreIntake : Intake history dom env live packet.qc (CommitInstall.install env live packet.qc) :=
  .restored validator (fun _ _ _ => True) trust records record packet restoreReads (by decide) rfl rfl
    rfl rfl rfl rfl rfl rfl (by decide) (by decide) (fun _ => trivial) rfl

/-- Every received route and the sync route agree with the wire route. -/
theorem allAgree :
    let installed := CommitInstall.install env live packet.qc
    installed.tip.value = installed.tip.value ∧ installed.tip.value = installed.tip.value ∧
      installed.tip.value = installed.tip.value :=
  let rules := CompiledRouteAgreement.Witness.rules.honestMember
  ⟨agreement rules wireIntake parentIntake, agreement rules wireIntake statusIntake,
    agreement rules wireIntake restoreIntake⟩

/-- Local formation, with the formation instance of `WitnessBase`. -/
theorem formedIntake : Intake WitnessBase.history WitnessBase.domain WitnessBase.site0.env
    WitnessBase.site0.state WitnessBase.formation0.qc WitnessBase.site0.installed :=
  .formed WitnessBase.formation0 WitnessBase.site0 rfl rfl

/-- The wire-route step of `CompiledRouteAgreement.Witness` with its route
taken from `wireIntake` is that step, so its receipt instances apply. -/
example : Step.ofIntake CompiledRouteAgreement.Witness.step wireIntake =
    CompiledRouteAgreement.Witness.step := rfl

end Witness

end Sumeragi.CompiledIntake
