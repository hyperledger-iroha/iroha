import Sumeragi.CompiledIntake
import Sumeragi.CompiledCertCache
import Sumeragi.CompiledVerifier
import Sumeragi.CompiledTcVerifier
import Sumeragi.RestartSigning

/-! # The compiled certificate cache and verifier behind the compiled intakes

`CompiledIntake.Intake` takes the cached verifier's result and the certificate
cache as premises about Rust: `verdict` (the result is `Validator.cached`),
`seen` (a miss ran the aggregate verification), `reachedOf` and the sync and
restore `verdict`s, `binds`, and `Trust.cache` (`RouteOrigin.CacheHistory` for
the cache). This module derives them from the compiled programs.

* `Reads` projects what the compiled `verify_qc_cached` reads of the `Core`:
  `Core::config`, `Core.instance`, `Qc::digest` and the aggregate verdicts. The
  observations of one call are `Reads.qcCall` (the template of
  `CompiledCertCacheProgram.verifyQcCached` shows both configuration lookups at
  `qc.height`, the digest of `qc` and `Core::verifier(config).verify_qc(qc)`;
  `sumeragi_cache_writers_mir.py` checks `Core::verifier` and `Verifier::new`).
* `Labels` names the certificate each cached digest stands for. The projected
  cache is `L.cache c = c.set.map L.label`; `hit` on it is membership in the
  compiled set (`hit_cache`).
* `verdict`: the compiled `verify_qc_cached` over the compiled `verify_qc` is
  `Validator.cached` of the projected validator. `seen`: a miss that returned
  `true` ran the compiled `verify_qc`, whose aggregate call is a reached event.
* `syncVerdict`, `syncReached`, `restoreVerdict`, `restoreReached`: the same
  for the direct verifier calls on the sync and restore paths; `buffered` and
  `restored` restate the two routes with them.
* `history_run` and `trust`: after `enter_height`'s `reset`, a run of compiled
  cache operations keeps `RouteOrigin.CacheHistory` of the projected cache when
  every digest an operation adds has a `Reason` (`AdmitsRun`). `admits_qc`,
  `admits_tc`, `admits_formedQc`, `admits_formedTc`, `admits_restore` and
  `admits_lookup` supply the reasons from the compiled programs: a verified
  insertion at the history's height is `checked`, one at another height is
  `outside`, a TC digest is `timeout`, and re-insertion, promotion and eviction
  are `keep`. `restore_verified` answers whether `restore_round` caches anything
  this start did not verify (it does not). The one insertion the existing
  inductive cannot express is a QC that `try_form_qc` formed without a
  `VoteOrigin.Formation` (own cast, retry, restored shares): `CacheHistory'`,
  `Trust'`, `admits_formedQc'` and `admits_formedReentry` take it, with the consumers' lemmas
  `CacheHistory'.sound`, `Trust'.direct`, `Trust'.accepted` and `Trust'.fromCache`.
* `candidate_eq`, `candidate_instance`, `restoredScan`: `recommit_candidate` and
  the R1 record scan, compiled in `CompiledRestoreProgram`, give the `candidate`
  premise of the restore route.
* `Intake'`, `route'`, `agreement'`: `CompiledIntake.Intake` with these premises
  derived (`CompiledIntakeCacheWitness` is a four-validator instance).

Observations ([obs]) are named where they are taken. The cryptographic premises
([crypto]) are the digest bindings: `Labels.Bound`, which replaces `Binds`, and
the TC labels of `TcLink`, `RestoreLink` and `admits_formedTc`. -/
namespace Sumeragi.CompiledIntakeCache

open CompiledCertCacheProgram (Cache QcCall TcCall Op verifyQcCached verifyTcCached)
open CompiledVerifierProgram (Verifier Qc Aggregate verifyQc isOk qcPreimage)
open CompiledVerifier (toQC packetOf domain)
open RouteCertificate (Entry Packet Validator Binds hit keys)
open RouteOrigin (Trust Reached HonestOrigin Authenticated)
open VotePoolAgreement (Domain)
open VoteAuthentication (byteIdentity project)

/-! ## The `Core` reads of the cached verifier -/

/-- `types::HeightConfig` as `Core::verifier` and the cache read it: the complete `EpochId`,
the committee keys and `EpochConfig::contains`. -/
structure Cfg where
  epoch : UInt64
  epochContext : VotePreimage.Hash32
  members : List Nat
  contains : UInt64 → Bool

/-- **[obs]** What the compiled cached verifier reads of the `Core`. -/
structure Reads where
  /-- `Core.instance`. -/
  instanceId : VotePreimage.Hash32
  /-- `Core::config(h)`: the authenticated configuration of height `h`, if ready. -/
  config : UInt64 → Option Cfg
  /-- `Core.cfg`: the configuration of the current height. -/
  cfg : Cfg
  /-- The verdicts of `Crypto::verify_aggregate`. -/
  agg : Aggregate
  /-- `Qc::digest(crypto)`. -/
  digest : Qc → Nat

/-- `Core::verifier(cfg)` = `Verifier::new(crypto, &self.instance, &cfg.epoch.id, &cfg.committee)`. -/
def Reads.verifier (R : Reads) (cfg : Cfg) : Verifier :=
  ⟨R.instanceId, cfg.epoch, cfg.epochContext, cfg.members⟩

/-- An `EpochId` as the projected certificate fields identify it. -/
def epochId (epoch : UInt64) (context : VotePreimage.Hash32) : Nat :=
  byteIdentity (VotePreimage.be64 epoch ++ context.toList)

/-- The observations of one `verify_qc_cached(&q)` call on a `Core` with these reads. Both
configuration lookups are `self.config(qc.height)`; the verifier is built from the second. -/
def Reads.qcCall (R : Reads) (q : Qc) : QcCall :=
  match R.config q.fields.height with
  | none =>
    { active := false, qcEpoch := epochId q.fields.epoch q.fields.epochContext, activeEpoch := 0,
      covers := false, digest := R.digest q, config := false, verified := false }
  | some cfg =>
    { active := true, qcEpoch := epochId q.fields.epoch q.fields.epochContext,
      activeEpoch := epochId cfg.epoch cfg.epochContext, covers := cfg.contains q.fields.height,
      digest := R.digest q, config := true, verified := isOk (verifyQc (R.verifier cfg) R.agg q) }

/-- `EpochConfig::contains` of the configuration of each height (`false` without one). -/
def Reads.covers (R : Reads) (h : UInt64) : Bool :=
  match R.config h with
  | some cfg => cfg.contains h
  | none => false

/-- **[obs]** A configuration is the schedule's for committee `C` and domain `d`: its keys are
`C`'s and its instance and complete epoch identify `d`'s. -/
def Reads.Fits (R : Reads) (C : Committee) (d : Domain) (cfg : Cfg) : Prop :=
  cfg.members = C.members ∧ byteIdentity R.instanceId.toList = d.instanceId ∧
    epochId cfg.epoch cfg.epochContext = d.epoch

/-- **[obs]** The configuration the `Core` holds for height `k`, if any, is the schedule's. -/
def Reads.Schedules (R : Reads) (C : Committee) (d : Domain) (k : UInt64) : Prop :=
  ∀ cfg, R.config k = some cfg → R.Fits C d cfg

/-! ## The projected cache -/

/-- The certificate each cached digest stands for. -/
structure Labels where
  label : Nat → Entry
  hash : ∀ x, (label x).hash = x

/-- The model cache of a compiled cache: the labels of its digests. -/
def Labels.cache (L : Labels) (c : Cache) : List Entry := c.set.map L.label

/-- **[crypto]** `q`'s digest stands for `q` (collision resistance of `Qc::digest` over the
certificates of the run). -/
def Labels.Bound (L : Labels) (R : Reads) (q : Qc) : Prop :=
  L.label (R.digest q) = .qc (toQC q) (R.digest q)

theorem hit_cache (L : Labels) (c : Cache) (p : Packet) :
    hit (L.cache c) p = decide (p.digest ∈ c.set) := by
  unfold hit Labels.cache
  rw [List.any_map]
  apply Bool.eq_iff_iff.mpr
  simp only [List.any_eq_true, Function.comp, beq_iff_eq, L.hash, decide_eq_true_eq]
  constructor
  · rintro ⟨x, member, rfl⟩
    exact member
  · intro member
    exact ⟨p.digest, member, rfl⟩

/-- `Binds` from the digest binding of the looked-up certificate. -/
theorem binds (L : Labels) (R : Reads) (c : Cache) (C : Committee) (q : Qc) (bound : L.Bound R q) :
    Binds (L.cache c) (packetOf C q (R.digest q)) := by
  intro entry member same
  obtain ⟨x, _, rfl⟩ := List.mem_map.mp member
  rw [L.hash] at same
  show L.label x = .qc (toQC q) (R.digest q)
  rw [← show R.digest q = x from same]
  exact bound

/-- The validator `RouteInstall` sees: the aggregate verdicts, the coverage of each height's
configuration and the projected cache. -/
def Reads.validator (R : Reads) (L : Labels) (c : Cache) {C : Committee} {d : Domain} : Validator C d :=
  ⟨R.agg, R.covers, L.cache c⟩

/-! ## The compiled verifier is the route verifier -/

theorem isOk_eq_iff {r : Except CompiledVerifierProgram.CertError Unit} {b : Bool}
    (iff : r = .ok () ↔ b = true) : isOk r = b := by
  apply Bool.eq_iff_iff.mpr
  rw [CompiledTcVerifier.isOk_iff]
  exact iff

/-- `RouteCertificate.verify` reads only the instance and epoch of the domain. -/
theorem verify_congr {C : Committee} {d d' : Domain} (agg : Aggregate) (p : Packet)
    (inst : d.instanceId = d'.instanceId) (epoch : d.epoch = d'.epoch) :
    RouteCertificate.verify C d agg p = RouteCertificate.verify C d' agg p := by
  simp only [RouteCertificate.verify, inst, epoch]

/-- Under a configuration that fits the schedule, the compiled `verify_qc` is
`RouteCertificate.verify` of the packet the certificate denotes, in the schedule's domain. -/
theorem verify_eq (R : Reads) {C : Committee} {d : Domain} {cfg : Cfg} (fits : R.Fits C d cfg)
    (bound : C.members.length ≤ 1024) (q : Qc) (digest : Nat) :
    isOk (verifyQc (R.verifier cfg) R.agg q) = RouteCertificate.verify C d R.agg (packetOf C q digest) := by
  obtain ⟨members, inst, epoch⟩ := fits
  rw [verify_congr R.agg _ (d' := domain (R.verifier cfg) d.height) inst.symm epoch.symm]
  exact isOk_eq_iff (CompiledVerifier.verifyQc_ok_iff_route C bound (R.verifier cfg) members R.agg q d.height digest)

/-- The keys and bytes of an accepted certificate are the packet's. -/
theorem keys_of_ok (R : Reads) {C : Committee} {cfg : Cfg} (members : cfg.members = C.members)
    (bound : C.members.length ≤ 1024) {q : Qc} (ok : verifyQc (R.verifier cfg) R.agg q = .ok ()) (digest : Nat) :
    CompiledSignerKeys.keysOf (R.verifier cfg).members q.signers = some (keys C (packetOf C q digest)) := by
  have wf := ((CompiledVerifier.verifyQc_ok_iff _ _ _).mp ok).2.2.2.1
  have members' : (R.verifier cfg).members = C.members := members
  rw [members'] at wf
  rw [CompiledVerifier.keysOf_eq, members', wf, if_pos rfl, CompiledVerifier.verifyQc_keys C bound q digest wf]

/-- **[obs]** The aggregate call of a `verify_qc` run that returned `Ok`: `verify_aggregate` on
the keys `keys_of` returned, the vote preimage and the aggregate signature is a reached event. -/
def Ran (reached : Reached) (v : Verifier) (agg : Aggregate) (q : Qc) : Prop :=
  verifyQc v agg q = .ok () →
    ∀ ks, CompiledSignerKeys.keysOf v.members q.signers = some ks → reached ks (qcPreimage q) q.aggSig

/-- `VerifierContracts.Seen` gives `Ran`. -/
theorem Ran.ofSeen {reached : Reached} {v : Verifier} {agg : Aggregate} {q : Qc}
    (seen : ∀ ks, CompiledSignerKeys.keysOf v.members q.signers = some ks → reached ks (qcPreimage q) q.aggSig) :
    Ran reached v agg q := fun _ => seen

/-- A reached accepted run is the reached event `RouteInstall` asks for. -/
theorem reached_of_ran (R : Reads) {C : Committee} {cfg : Cfg} (members : cfg.members = C.members)
    (bound : C.members.length ≤ 1024) {reached : Reached} {q : Qc} (ran : Ran reached (R.verifier cfg) R.agg q)
    (ok : verifyQc (R.verifier cfg) R.agg q = .ok ()) (digest : Nat) :
    reached (keys C (packetOf C q digest)) (VotePreimage.encode (packetOf C q digest).fields)
      (packetOf C q digest).signature := by
  have := ran ok _ (keys_of_ok R members bound ok digest)
  rw [CompiledVerifier.qcPreimage_eq] at this
  exact this

/-! ## Item 1: `verdict` and `seen` of the wire and site routes -/

/-- **The cached verifier is `Validator.cached`.** The compiled `verify_qc_cached`, with the
compiled `verify_qc` as its verifier, returns `Validator.cached` of the projected validator,
with `active` the presence of `config(qc.height)`, on the packet the certificate denotes. -/
theorem verdict (R : Reads) (L : Labels) (c : Cache) (q : Qc) {C : Committee} {d : Domain}
    (sched : R.Schedules C d q.fields.height) (bound : C.members.length ≤ 1024) :
    (verifyQcCached (R.qcCall q) c).1 =
      (R.validator L c : Validator C d).cached (R.config q.fields.height).isSome (packetOf C q (R.digest q)) := by
  unfold Reads.qcCall
  cases hc : R.config q.fields.height with
  | none => simp [verifyQcCached, Validator.cached]
  | some cfg =>
    have fits := sched cfg hc
    have hv := verify_eq R fits bound q (R.digest q)
    have he : (epochId cfg.epoch cfg.epochContext) = d.epoch := fits.2.2
    have hcov : R.covers q.fields.height = cfg.contains q.fields.height := by simp [Reads.covers, hc]
    simp only [verifyQcCached, Validator.cached, Validator.accept, Reads.validator, hit_cache,
      Option.isSome_some, Bool.not_true, Bool.false_eq_true, ite_false, Bool.true_and]
    rw [he]
    have hq : (packetOf C q (R.digest q)).qc.fields.epoch = epochId q.fields.epoch q.fields.epochContext := rfl
    have hh : (packetOf C q (R.digest q)).qc.fields.height = q.fields.height := rfl
    have hd : (packetOf C q (R.digest q)).digest = R.digest q := rfl
    rw [hq, hh, hd, ← hv, hcov]
    by_cases ep : epochId q.fields.epoch q.fields.epochContext = d.epoch
    · simp only [ep, bne_self_eq_false, Bool.false_eq_true, ite_false, beq_self_eq_true, Bool.true_and]
      cases cv : cfg.contains q.fields.height
      · simp
      · simp only [Bool.not_true, Bool.false_eq_true, ite_false, Bool.true_and]
        unfold CompiledCertCacheProgram.hit
        by_cases m : R.digest q ∈ c.set
        · simp [m]
        · cases hok : isOk (verifyQc (R.verifier cfg) R.agg q) <;> simp [m]
    · have ne : (epochId q.fields.epoch q.fields.epochContext != d.epoch) = true := by simpa using ep
      simp [ne, ep]

/-- The compiled `verify_qc_cached(q)` reached its `verify_qc` call under `cfg`: a miss with a
configuration, past the epoch and coverage guards. -/
def Reads.Calls (R : Reads) (c : Cache) (q : Qc) (cfg : Cfg) : Prop :=
  R.config q.fields.height = some cfg ∧ cfg.contains q.fields.height = true ∧ R.digest q ∉ c.set

/-- **A miss ran the verifier.** If the compiled `verify_qc_cached(q)` returned `true` and the
projected cache misses, the call ran the compiled `verify_qc`, which returned `Ok`; its aggregate
call (`ran`, **[obs]**) is the reached event of the packet's keys, bytes and signature. -/
theorem seen (R : Reads) (L : Labels) (c : Cache) (q : Qc) {C : Committee} {d : Domain}
    (sched : R.Schedules C d q.fields.height) (bound : C.members.length ≤ 1024) {reached : Reached}
    (ran : ∀ cfg, R.Calls c q cfg → Ran reached (R.verifier cfg) R.agg q)
    (ok : (verifyQcCached (R.qcCall q) c).1 = true) :
    hit (L.cache c) (packetOf C q (R.digest q)) = false →
      reached (keys C (packetOf C q (R.digest q))) (VotePreimage.encode (packetOf C q (R.digest q)).fields)
        (packetOf C q (R.digest q)).signature := by
  intro miss
  rw [hit_cache] at miss
  have notMem : R.digest q ∉ c.set := by simpa using miss
  have dg : (R.qcCall q).digest = R.digest q := by unfold Reads.qcCall; split <;> rfl
  obtain ⟨_, _, covers, found | ⟨_, config, verified⟩⟩ := CompiledCertCache.verifyQc_true ok
  · exact absurd (dg ▸ found) notMem
  · unfold Reads.qcCall at config verified covers
    cases hc : R.config q.fields.height with
    | none => rw [hc] at config; cases config
    | some cfg =>
      rw [hc] at verified covers
      have okv : verifyQc (R.verifier cfg) R.agg q = .ok () := CompiledTcVerifier.isOk_iff.mp verified
      exact reached_of_ran R (sched cfg hc).1 bound (ran cfg ⟨hc, covers, notMem⟩) okv (R.digest q)

/-! ### The restated wire and site routes -/

theorem run_height {awaiting : Bool} {kind : VotePool.Kind} {qh h : UInt64} {via : CommitInstall.Via} {v : Bool}
    (installs : (CompiledCommitHeight.run awaiting kind qh h via v).2 = true) : qh = h := by
  unfold CompiledCommitHeight.run at installs
  by_cases e : qh = h
  · exact e
  · cases awaiting <;> cases kind <;> simp_all

theorem run_verified {awaiting : Bool} {kind : VotePool.Kind} {qh h : UInt64} {via : CommitInstall.Via} {v : Bool}
    (installs : (CompiledCommitHeight.run awaiting kind qh h via v).2 = true) (untrusted : via.trusted = false) :
    v = true := by
  rw [← CompiledCommitHeight.route] at untrusted
  unfold CompiledCommitHeight.run at installs
  by_cases e : qh = h <;> cases awaiting <;> cases kind <;> cases v <;> simp_all

variable {C : Committee} {h : History C} {d : Domain}

open CompiledIntake (Fn PqcVia pqcCalls onQcCall commitSites CommitSite Source)
open RouteInstall (Route Peer)
open CommitInstall (State Env)

/-- **The wire route over the compiled cache and verifier.** `CompiledIntake.wire` with its
`verdict`, `seen` and `binds` derived: the verifier result passed to `commit_height` is the
compiled `verify_qc_cached` on the `Core`'s reads and cache at the call. -/
theorem wire {env : Env} {s : State} (R : Reads) (L : Labels) (cache : Cache) (q : Qc) (reached : Reached)
    (trust : Trust (R.validator L cache : Validator C d) h reached) (bindsQ : L.Bound R q)
    (sched : R.Schedules C d d.height) (bound : C.members.length ≤ 1024)
    (ran : ∀ cfg, R.Calls cache q cfg → Ran reached (R.verifier cfg) R.agg q)
    (caller : Fn) (pqc : PqcVia) (call : (caller, pqc) ∈ pqcCalls) (peer : caller ≠ .tryFormQc)
    (via : CommitInstall.Via) (reach : onQcCall ⟨q.fields.kind, pqc⟩ = some via)
    (awaiting : Bool) (current : UInt64) (height : current = d.height)
    (installs : (CompiledCommitHeight.run awaiting q.fields.kind q.fields.height current via
      (verifyQcCached (R.qcCall q) cache).1).2 = true) :
    Route h d env s (toQC q) (CommitInstall.install env s (toQC q)) := by
  have qh : q.fields.height = d.height := (run_height installs).trans height
  have sched' : R.Schedules C d q.fields.height := qh ▸ sched
  have notFormed : pqc ≠ .formed := fun formed => peer (CompiledIntake.pqc_formed _ call formed)
  have isWire := CompiledIntake.onQc_peer notFormed reach
  have ok := run_verified installs (by rw [isWire]; rfl)
  exact CompiledIntake.wire (R.validator L cache) reached trust (packetOf C q (R.digest q))
    (binds L R cache C q bindsQ) (seen R L cache q sched' bound ran ok) caller pqc call peer via reach
    awaiting (R.config q.fields.height).isSome current height _ (verdict R L cache q sched' bound) installs

/-- **The parent and Status sites over the compiled cache and verifier.** -/
theorem site {env : Env} {s : State} (R : Reads) (L : Labels) (cache : Cache) (q : Qc) (reached : Reached)
    (trust : Trust (R.validator L cache : Validator C d) h reached) (bindsQ : L.Bound R q)
    (sched : R.Schedules C d d.height) (bound : C.members.length ≤ 1024)
    (ran : ∀ cfg, R.Calls cache q cfg → Ran reached (R.verifier cfg) R.agg q)
    (source : Peer) (caller : Fn) (origin : Source)
    (onSite : (⟨caller, .const source.via, origin⟩ : CommitSite) ∈ commitSites)
    (awaiting : Bool) (current : UInt64) (height : current = d.height)
    (installs : (CompiledCommitHeight.run awaiting q.fields.kind q.fields.height current source.via
      (verifyQcCached (R.qcCall q) cache).1).2 = true) :
    Route h d env s (toQC q) (CommitInstall.install env s (toQC q)) := by
  have qh : q.fields.height = d.height := (run_height installs).trans height
  have sched' : R.Schedules C d q.fields.height := qh ▸ sched
  have ok := run_verified installs source.untrusted
  have _site := onSite
  exact CompiledIntake.received (R.validator L cache) reached trust source (packetOf C q (R.digest q))
    (binds L R cache C q bindsQ) (seen R L cache q sched' bound ran ok)
    awaiting (R.config q.fields.height).isSome current height _ (verdict R L cache q sched' bound) installs

/-! ## Item 2: the direct verifier calls of the sync and restore routes -/

open CompiledIntake (SyncReads syncReaches RestoreReads restoreReaches)
open RouteInstall (SyncEntry Record)

/-- **[obs]** What the compiled `process_sync_buffer` read of the removed entry's QC `q`:
`cached` is `cert_cache.contains(&q.digest(crypto))`; `verified`, read only on a miss, is
`Verifier::new(crypto, instance, cfg.epoch.id, cfg.committee).verify_qc(q)` under `Core.cfg`
(`R.verifier R.cfg`); `configEpoch` is `Core.cfg.epoch.id`. -/
structure SyncCall (R : Reads) (c : Cache) (q : Qc) (r : SyncReads) : Prop where
  cached : r.cached = decide (R.digest q ∈ c.set)
  verified : r.cached = false → r.verified = isOk (verifyQc (R.verifier R.cfg) R.agg q)
  configEpoch : r.configEpoch = epochId R.cfg.epoch R.cfg.epochContext

/-- The sync reads with the verifier result cleared on a hit, where the compiled path does not
call the verifier. -/
def syncReads (r : SyncReads) : SyncReads := {r with verified := !r.cached && r.verified}

theorem syncReaches_reads {r : SyncReads} (reaches : syncReaches r = true) :
    syncReaches (syncReads r) = true := by
  obtain ⟨aw, ha, hh, pr, ph, pres, ep, acc, hd⟩ := (CompiledIntake.syncReaches_iff r).mp reaches
  apply (CompiledIntake.syncReaches_iff _).mpr
  refine ⟨aw, ha, hh, pr, ph, pres, ep, ?_, hd⟩
  show r.cached = true ∨ (!r.cached && r.verified) = true
  cases hc : r.cached
  · rcases acc with c | v
    · rw [hc] at c; cases c
    · right; simp [v]
  · left; rfl

/-- **`verdict` of the sync route.** On a miss the sync path's verifier call is
`RouteCertificate.verify` of the packet, under the current configuration. -/
theorem syncVerdict (R : Reads) (c : Cache) (q : Qc) {C : Committee} {d : Domain} {r : SyncReads}
    (call : SyncCall R c q r) (fits : R.Fits C d R.cfg) (bound : C.members.length ≤ 1024) :
    (syncReads r).cached = false →
      (syncReads r).verified = RouteCertificate.verify C d R.agg (packetOf C q (R.digest q)) := by
  intro miss
  have miss' : r.cached = false := miss
  show (!r.cached && r.verified) = _
  rw [miss', Bool.not_false, Bool.true_and, call.verified miss', verify_eq R fits bound]

/-- **`reachedOf` of the sync route.** A sync verifier result that counts (a miss that returned
`Ok`) ran the compiled `verify_qc`, whose aggregate call is the packet's reached event. -/
theorem syncReached (R : Reads) (c : Cache) (q : Qc) {C : Committee} {d : Domain} {r : SyncReads}
    (call : SyncCall R c q r) (fits : R.Fits C d R.cfg) (bound : C.members.length ≤ 1024) {reached : Reached}
    (ran : R.digest q ∉ c.set → Ran reached (R.verifier R.cfg) R.agg q) :
    (syncReads r).verified = true →
      reached (keys C (packetOf C q (R.digest q))) (VotePreimage.encode (packetOf C q (R.digest q)).fields)
        (packetOf C q (R.digest q)).signature := by
  intro yes
  have yes' : (!r.cached && r.verified) = true := yes
  have miss : r.cached = false := by cases hc : r.cached <;> simp_all
  have v : r.verified = true := by simpa [miss] using yes'
  have notMem : R.digest q ∉ c.set := by
    have := call.cached
    rw [miss] at this
    simpa using this.symm
  rw [call.verified miss] at v
  exact reached_of_ran R fits.1 bound (ran notMem) (CompiledTcVerifier.isOk_iff.mp v) (R.digest q)

/-- **The sync route over the compiled cache and verifier.** `CompiledIntake.buffered` with its
`binds`, `reachedOf`, `cached`, `verdict` and `configEpoch` derived from the compiled reads. The
entry is the removed entry, with the QC `q`. -/
theorem buffered {env : Env} {s : State} (R : Reads) (L : Labels) (cache : Cache) (q : Qc) (reached : Reached)
    (trust : Trust (R.validator L cache : Validator C d) h reached) (bindsQ : L.Bound R q)
    (sched : R.Schedules C d d.height) (bound : C.members.length ≤ 1024)
    (current : R.config d.height = some R.cfg)
    (ran : R.digest q ∉ cache.set → Ran reached (R.verifier R.cfg) R.agg q)
    (parentValue : Value) (headerEpoch : Nat)
    (r : SyncReads) (reaches : syncReaches r = true) (call : SyncCall R cache q r)
    (height : r.height = d.height) (tip : r.tipHeight = s.tip.height)
    (parent : parentValue = ⟨r.parentHash, r.parentResult⟩) (tipValue : s.tip.value = ⟨r.tipHash, r.tipResult⟩)
    (epoch : r.headerEpoch = headerEpoch)
    (held : r.held = (s.blocks (toQC q).fields.value.blockHash).isSome)
    (installs : (CompiledCommitHeight.run r.awaiting q.fields.kind q.fields.height r.height .sync false).2 = true) :
    Route h d env s (toQC q) (CommitInstall.install env s (toQC q)) := by
  have fits := sched R.cfg current
  let e : SyncEntry := ⟨packetOf C q (R.digest q), parentValue, headerEpoch⟩
  have cached : (syncReads r).cached = hit (R.validator L cache : Validator C d).cache e.packet := by
    show r.cached = hit (L.cache cache) (packetOf C q (R.digest q))
    rw [hit_cache, call.cached]
    rfl
  have configEpoch : (syncReads r).configEpoch = d.epoch := call.configEpoch.trans fits.2.2
  exact CompiledIntake.buffered (R.validator L cache) reached trust e (binds L R cache C q bindsQ)
    (syncReads r) (syncReaches_reads reaches) (syncReached R cache q call fits bound ran) height tip parent
    tipValue epoch configEpoch cached (syncVerdict R cache q call fits bound) held installs

/-- `ahead t 1 = some q` makes `q` the saturated successor `sat t 1` the compiled reads use. -/
theorem sat_of_ahead {t q : UInt64} (adv : some q = AppliedNotice.ahead t 1) : TipWindow.sat t 1 = q := by
  have hq := CompiledIntake.ahead_one adv
  have lt := q.toNat_lt
  apply UInt64.toNat_inj.mp
  rw [TipWindow.sat_nat, hq]
  omega

/-- **[obs]** What the compiled restore path read, with `check_recommit` inlined, of the
candidate record's parent QC `q`: `next` is `config(tip.height.saturating_add(1))`; `contains` is
`next.epoch.contains(q.height)`; `verified` is `Verifier::new(crypto, record.instance,
next.epoch.id, next.committee).verify_qc(q)`, which is `R.verifier next` because the record scan
admitted the record only with `record.instance == Core.instance` (`scan_instance`). -/
structure RestoreCall (R : Reads) (q : Qc) (r : RestoreReads) : Prop where
  nextConfig : r.nextConfig = (R.config (TipWindow.sat r.tipHeight 1)).isSome
  contains : ∀ cfg, R.config (TipWindow.sat r.tipHeight 1) = some cfg → r.contains = cfg.contains q.fields.height
  verified : ∀ cfg, R.config (TipWindow.sat r.tipHeight 1) = some cfg →
    r.verified = isOk (verifyQc (R.verifier cfg) R.agg q)
  kind : r.kind = q.fields.kind
  qcHeight : r.qcHeight = q.fields.height

/-- The configuration of the recommitted QC's height, which the restore path reached. -/
theorem restoreConfig {R : Reads} {q : Qc} {r : RestoreReads} (reaches : restoreReaches r = true)
    (call : RestoreCall R q r) :
    TipWindow.sat r.tipHeight 1 = q.fields.height ∧ ∃ cfg, R.config q.fields.height = some cfg := by
  obtain ⟨_, _, _, nc, _, _, adv, _, _⟩ := (CompiledIntake.restoreReaches_iff r).mp reaches
  have same : TipWindow.sat r.tipHeight 1 = q.fields.height := (sat_of_ahead adv).trans call.qcHeight
  refine ⟨same, ?_⟩
  have some' := call.nextConfig ▸ nc
  rw [same] at some'
  exact Option.isSome_iff_exists.mp some'

/-- **`verdict` and `contains` of the restore route.** The restore path's verifier call is
`RouteCertificate.verify` in the domain of the QC's height, and its coverage read is the
projected validator's. -/
theorem restoreVerdict (R : Reads) (q : Qc) {C : Committee} {d : Domain} {r : RestoreReads}
    (reaches : restoreReaches r = true) (call : RestoreCall R q r) (sched : R.Schedules C d d.height)
    (domain : d.height = q.fields.height) (bound : C.members.length ≤ 1024) :
    r.verified = RouteCertificate.verify C d R.agg (packetOf C q (R.digest q)) ∧
      r.contains = R.covers q.fields.height := by
  obtain ⟨same, cfg, hc⟩ := restoreConfig reaches call
  have hc' : R.config (TipWindow.sat r.tipHeight 1) = some cfg := same ▸ hc
  have fits := sched cfg (domain ▸ hc)
  refine ⟨(call.verified cfg hc').trans (verify_eq R fits bound q _), ?_⟩
  rw [call.contains cfg hc']
  simp [Reads.covers, hc]

/-- **`reachedOf` of the restore route.** -/
theorem restoreReached (R : Reads) (q : Qc) {C : Committee} {d : Domain} {r : RestoreReads}
    (reaches : restoreReaches r = true) (call : RestoreCall R q r) (sched : R.Schedules C d d.height)
    (domain : d.height = q.fields.height) (bound : C.members.length ≤ 1024) {reached : Reached}
    (ran : ∀ cfg, R.config q.fields.height = some cfg → Ran reached (R.verifier cfg) R.agg q) :
    r.verified = true →
      reached (keys C (packetOf C q (R.digest q))) (VotePreimage.encode (packetOf C q (R.digest q)).fields)
        (packetOf C q (R.digest q)).signature := by
  intro yes
  obtain ⟨same, cfg, hc⟩ := restoreConfig reaches call
  have hc' : R.config (TipWindow.sat r.tipHeight 1) = some cfg := same ▸ hc
  rw [call.verified cfg hc'] at yes
  exact reached_of_ran R (sched cfg (domain ▸ hc)).1 bound (ran cfg hc) (CompiledTcVerifier.isOk_iff.mp yes) _

/-- **The restart recommit route over the compiled verifier.** `CompiledIntake.restored` with its
`kind`, `qcHeight`, `contains`, `verdict` and `reachedOf` derived from the compiled reads. -/
theorem restored {env : Env} {s : State} (R : Reads) (L : Labels) (cache : Cache) (q : Qc) (reached : Reached)
    (trust : Trust (R.validator L cache : Validator C d) h reached)
    (sched : R.Schedules C d d.height) (bound : C.members.length ≤ 1024)
    (ran : ∀ cfg, R.config q.fields.height = some cfg → Ran reached (R.verifier cfg) R.agg q)
    (records : List (Option Record)) (record : Record)
    (r : RestoreReads) (reaches : restoreReaches r = true) (call : RestoreCall R q r)
    (candidate : RouteInstall.candidate records s.tip.height = some record)
    (tip : r.tipHeight = s.tip.height)
    (config : r.recordConfig = record.roundConfigPresent) (certs : r.roundCerts = record.hasRoundCerts)
    (round : r.roundVerified = record.roundVerified) (parent : record.parent = some (packetOf C q (R.digest q)))
    (domain : d.height = q.fields.height) :
    Route h d env s (toQC q) (CommitInstall.install env s (toQC q)) := by
  obtain ⟨verdict, contains⟩ := restoreVerdict R q reaches call sched domain bound
  exact CompiledIntake.restored (R.validator L cache) reached trust records record (packetOf C q (R.digest q))
    r reaches candidate tip config certs round parent call.kind call.qcHeight contains verdict
    (restoreReached R q reaches call sched domain bound ran) domain

/-! ## Item 3: a cache history for every compiled insertion -/

open VotePool (QC)
open VoteAuthentication (Log Recorded)
open RouteOrigin (CacheHistory)

/-- Why an entry may join the cache history of `d`: the reasons of the constructors of
`RouteOrigin.CacheHistory` that add an entry. -/
inductive Reason (h : History C) (d : Domain) : Entry → Prop where
  | checked (p : Packet) (agg : Aggregate) (log : Log) (reached : Reached)
      (origin : HonestOrigin C d agg log reached) (recorded : Recorded h d log)
      (seen : reached (keys C p) (VotePreimage.encode p.fields) p.signature)
      (ok : RouteCertificate.verify C d agg p = true) : Reason h d (.qc p.qc p.digest)
  | formed (f : VoteOrigin.Formation h d) (digest : Nat) : Reason h d (.qc f.qc digest)
  | outside (q : QC) (digest : Nat) (other : q.fields.height ≠ d.height) : Reason h d (.qc q digest)
  | timeout (id : Nat) : Reason h d (.tc id)

theorem Reason.add {e : Entry} {cache : List Entry} (why : Reason h d e) (prior : CacheHistory h d cache) :
    CacheHistory h d (e :: cache) := by
  cases why with
  | checked p agg log reached origin recorded seen ok => exact .checked prior p agg log reached origin recorded seen ok
  | formed f digest => exact .formed prior f digest
  | outside q digest other => exact .outside prior q digest other
  | timeout id => exact .timeout prior id

/-- `Reason` and a locally formed certificate whose quorum is authenticated without a
`VoteOrigin.Formation`: a QC that `try_form_qc` formed from its own cast, retried or restored
shares (`VoteOrigin.certified` over `FormationReentry.authenticated`). -/
inductive Reason' (h : History C) (d : Domain) : Entry → Prop where
  | base {e : Entry} (why : Reason h d e) : Reason' h d e
  | authenticated (q : QC) (digest : Nat) (auth : RouteOrigin.Authenticated h d q) : Reason' h d (.qc q digest)

/-- **The extended cache history.** `RouteOrigin.CacheHistory` cannot record a certificate formed
from the node's own shares (it has no `VoteOrigin.Formation`); this relation can. -/
inductive CacheHistory' (h : History C) (d : Domain) : List Entry → Prop where
  | start : CacheHistory' h d []
  | add {e : Entry} {cache : List Entry} (prior : CacheHistory' h d cache) (why : Reason' h d e) :
      CacheHistory' h d (e :: cache)
  | keep {cache next : List Entry} (prior : CacheHistory' h d cache) (subset : ∀ e ∈ next, e ∈ cache) :
      CacheHistory' h d next

theorem extendHistory {cache : List Entry} (history : CacheHistory h d cache) : CacheHistory' h d cache := by
  induction history with
  | start => exact .start
  | checked _ p agg log reached origin recorded seen ok ih =>
    exact .add ih (.base (.checked p agg log reached origin recorded seen ok))
  | formed _ f digest ih => exact .add ih (.base (.formed f digest))
  | outside _ q digest other ih => exact .add ih (.base (.outside q digest other))
  | timeout _ id ih => exact .add ih (.base (.timeout id))
  | keep _ subset ih => exact .keep ih subset

/-- The consumers' lemma: the extended history is `RouteOrigin.Sound`. -/
theorem CacheHistory'.sound {cache : List Entry} (history : CacheHistory' h d cache) :
    RouteOrigin.Sound h d cache := by
  induction history with
  | start => exact RouteOrigin.empty
  | add _ why ih =>
    cases why with
    | base why =>
      cases why with
      | checked _ _ _ _ origin recorded seen ok =>
        exact RouteOrigin.remember ih fun height => RouteOrigin.checked origin recorded height seen ok
      | formed f _ => exact RouteOrigin.remember ih fun _ => RouteOrigin.formed f
      | outside _ _ other => exact RouteOrigin.remember ih fun height => absurd height other
      | timeout id => exact RouteOrigin.rememberTC ih id
    | authenticated _ _ auth => exact RouteOrigin.remember ih fun _ => auth
  | keep _ subset ih => exact RouteOrigin.retain ih subset

/-- `RouteOrigin.Trust` over the extended history. -/
structure Trust' (v : Validator C d) (h : History C) (reached : Reached) : Prop where
  logOrigin : ∃ log, HonestOrigin C d v.backend log reached ∧ Recorded h d log
  cache : CacheHistory' h d v.cache

theorem extendTrust {v : Validator C d} {reached : Reached} (trust : Trust v h reached) : Trust' v h reached :=
  ⟨trust.logOrigin, extendHistory trust.cache⟩

/-- `RouteOrigin.Trust.direct` for the extended history. -/
theorem Trust'.direct {v : Validator C d} {reached : Reached} (trust : Trust' v h reached) {p : Packet}
    (height : p.qc.fields.height = d.height)
    (seen : reached (keys C p) (VotePreimage.encode p.fields) p.signature)
    (ok : RouteCertificate.verify C d v.backend p = true) : RouteOrigin.Authenticated h d p.qc := by
  obtain ⟨log, source, records⟩ := trust.logOrigin
  exact RouteOrigin.checked source records height seen ok

/-- `RouteOrigin.Trust.accepted` for the extended history. -/
theorem Trust'.accepted {v : Validator C d} {reached : Reached} (trust : Trust' v h reached) {p : Packet}
    (binds : Binds v.cache p) (height : p.qc.fields.height = d.height)
    (seen : hit v.cache p = false → reached (keys C p) (VotePreimage.encode p.fields) p.signature)
    (ok : v.accept p = true) : RouteOrigin.Authenticated h d p.qc := by
  cases found : hit v.cache p with
  | true => exact RouteOrigin.hitSound trust.cache.sound height binds found
  | false =>
    have direct : RouteCertificate.verify C d v.backend p = true := by
      simpa [RouteCertificate.Validator.accept, found] using ok
    obtain ⟨log, source, records⟩ := trust.logOrigin
    exact RouteOrigin.checked source records height (seen found) direct

/-- `RouteOrigin.Trust.fromCache` for the extended history. -/
theorem Trust'.fromCache {v : Validator C d} {reached : Reached} (trust : Trust' v h reached) {active : Bool}
    {p : Packet} (binds : Binds v.cache p) (height : p.qc.fields.height = d.height)
    (seen : hit v.cache p = false → reached (keys C p) (VotePreimage.encode p.fields) p.signature)
    (ok : v.cached active p = true) : RouteOrigin.Authenticated h d p.qc :=
  trust.accepted binds height seen (Bool.and_eq_true_iff.mp ok).2

/-! ### Histories of compiled cache runs -/

/-- A relation on projected caches that takes good entries and keeps subsets. -/
structure Closed (P : List Entry → Prop) (good : Entry → Prop) : Prop where
  add : ∀ {e : Entry} {cache : List Entry}, good e → P cache → P (e :: cache)
  keep : ∀ {cache next : List Entry}, P cache → (∀ e ∈ next, e ∈ cache) → P next

theorem closed_history : Closed (CacheHistory h d) (Reason h d) :=
  ⟨fun why prior => why.add prior, fun prior subset => .keep prior subset⟩

theorem closed_ext : Closed (CacheHistory' h d) (Reason' h d) :=
  ⟨fun why prior => .add prior why, fun prior subset => .keep prior subset⟩

theorem addAll {P : List Entry → Prop} {good : Entry → Prop} (closed : Closed P good) (L : Labels) :
    ∀ (A : List Nat) {base : List Entry}, (∀ x ∈ A, good (L.label x)) → P base → P (A.map L.label ++ base)
  | [], _, _, prior => prior
  | x :: xs, _, all, prior =>
    closed.add (all x (List.mem_cons_self ..)) (addAll closed L xs (fun y m => all y (List.mem_cons_of_mem _ m)) prior)

/-- One step of a compiled cache keeps the history if every digest it adds is good. -/
theorem history_mono {P : List Entry → Prop} {good : Entry → Prop} (closed : Closed P good) (L : Labels)
    {c c' : Cache} (prior : P (L.cache c)) (fresh : ∀ x ∈ c'.set, x ∉ c.set → good (L.label x)) :
    P (L.cache c') := by
  have big := addAll closed L (c'.set.filter (fun x => decide (x ∉ c.set))) (fun x m => by
    obtain ⟨m1, m2⟩ := List.mem_filter.mp m
    exact fresh x m1 (by simpa using m2)) prior
  apply closed.keep big
  intro e m
  obtain ⟨x, mx, rfl⟩ := List.mem_map.mp m
  by_cases old : x ∈ c.set
  · exact List.mem_append_right _ (List.mem_map.mpr ⟨x, old, rfl⟩)
  · exact List.mem_append_left _ (List.mem_map.mpr ⟨x, List.mem_filter.mpr ⟨mx, by simpa using old⟩, rfl⟩)

/-- Every digest the operation adds to the cache `c` is good. -/
def Admits (L : Labels) (good : Entry → Prop) (o : Op) (c : Cache) : Prop :=
  ∀ x ∈ (o.apply c).set, x ∉ c.set → good (L.label x)

/-- Every operation of a run admits its additions, each at the cache it runs on. -/
def AdmitsRun (L : Labels) (good : Entry → Prop) : Cache → List Op → Prop
  | _, [] => True
  | c, o :: os => Admits L good o c ∧ AdmitsRun L good (o.apply c) os

theorem history_run {P : List Entry → Prop} {good : Entry → Prop} (closed : Closed P good) (L : Labels) :
    ∀ {c : Cache} {ops : List Op}, P (L.cache c) → AdmitsRun L good c ops →
      P (L.cache (CompiledCertCacheProgram.run c ops))
  | _, [], prior, _ => prior
  | c, o :: os, prior, ⟨admits, rest⟩ =>
    history_run closed L (c := o.apply c) (ops := os) (history_mono closed L (c' := o.apply c) prior admits) rest

/-- **`Trust` from the compiled cache.** The cache after `reset` (`enter_height`) and a run of
compiled operations whose additions have reasons is a `RouteOrigin.CacheHistory`. -/
theorem trust (R : Reads) (L : Labels) (c₀ : Cache) (cap : Nat) (ops : List Op) {reached : Reached}
    (logOrigin : ∃ log, HonestOrigin C d R.agg log reached ∧ Recorded h d log)
    (admits : AdmitsRun L (Reason h d) (CompiledCertCacheProgram.reset c₀ cap) ops) :
    Trust (R.validator L (CompiledCertCacheProgram.run (CompiledCertCacheProgram.reset c₀ cap) ops) : Validator C d)
      h reached :=
  ⟨logOrigin, history_run closed_history L (c := CompiledCertCacheProgram.reset c₀ cap) CacheHistory.start admits⟩

/-- `trust` for runs with formed certificates that only have an authenticated quorum. -/
theorem trust' (R : Reads) (L : Labels) (c₀ : Cache) (cap : Nat) (ops : List Op) {reached : Reached}
    (logOrigin : ∃ log, HonestOrigin C d R.agg log reached ∧ Recorded h d log)
    (admits : AdmitsRun L (Reason' h d) (CompiledCertCacheProgram.reset c₀ cap) ops) :
    Trust' (R.validator L (CompiledCertCacheProgram.run (CompiledCertCacheProgram.reset c₀ cap) ops) : Validator C d)
      h reached :=
  ⟨logOrigin, history_run closed_ext L (c := CompiledCertCacheProgram.reset c₀ cap) CacheHistory'.start admits⟩

theorem Admits.ext {L : Labels} {o : Op} {c : Cache} (admits : Admits L (Reason h d) o c) :
    Admits L (Reason' h d) o c := fun x member fresh => .base (admits x member fresh)

theorem AdmitsRun.ext {L : Labels} : ∀ {c : Cache} {ops : List Op}, AdmitsRun L (Reason h d) c ops →
    AdmitsRun L (Reason' h d) c ops
  | _, [], _ => trivial
  | _, _ :: _, ⟨admits, rest⟩ => ⟨admits.ext, AdmitsRun.ext rest⟩

/-! ### What each compiled insertion checked -/

/-- A certificate the compiled `verify_qc` accepted under `Core::config` of its height has a
reason: it is `checked` at the history's height and `outside` elsewhere. -/
theorem reason_of_verified (R : Reads) (L : Labels) (q : Qc) {reached : Reached}
    (logOrigin : ∃ log, HonestOrigin C d R.agg log reached ∧ Recorded h d log)
    (sched : R.Schedules C d d.height) (bound : C.members.length ≤ 1024) (bindsQ : L.Bound R q)
    {cfg : Cfg} (config : R.config q.fields.height = some cfg) (ok : verifyQc (R.verifier cfg) R.agg q = .ok ())
    (ran : Ran reached (R.verifier cfg) R.agg q) : Reason h d (L.label (R.digest q)) := by
  rw [bindsQ]
  by_cases same : q.fields.height = d.height
  · obtain ⟨log, origin, recorded⟩ := logOrigin
    have fits := sched cfg (same ▸ config)
    have verified : RouteCertificate.verify C d R.agg (packetOf C q (R.digest q)) = true := by
      rw [← verify_eq R fits bound q (R.digest q)]
      exact CompiledTcVerifier.isOk_iff.mpr ok
    exact Reason.checked (packetOf C q (R.digest q)) R.agg log reached origin recorded
      (reached_of_ran R fits.1 bound ran ok (R.digest q)) verified
  · exact Reason.outside (toQC q) (R.digest q) same

/-- What a fresh digest of `verify_qc_cached` passed. -/
theorem qc_fresh {i : QcCall} {c : Cache} {x : Nat} (member : x ∈ (verifyQcCached i c).2.set) (fresh : x ∉ c.set) :
    x = i.digest ∧ i.covers = true ∧ i.config = true ∧ i.verified = true := by
  rcases CompiledCertCache.verifyQc_cases i c with refused | ⟨_, _, covers, c₁, ⟨heq, hv⟩ | ⟨heq, hv⟩⟩
  · rw [refused] at member; exact absurd member fresh
  · rw [hv] at member; exact absurd (CompiledCertCache.hit_eq_set heq ▸ member) fresh
  · rw [hv] at member
    cases hcv : (i.config && i.verified)
    · rw [hcv] at member; exact absurd (CompiledCertCache.hit_eq_set heq ▸ member) fresh
    · rw [hcv] at member
      obtain ⟨config, verified⟩ := Bool.and_eq_true_iff.mp hcv
      rcases CompiledCertCache.insert_mem member with old | same
      · exact absurd (CompiledCertCache.hit_eq_set heq ▸ old) fresh
      · exact ⟨same, covers, config, verified⟩

/-- **`verify_qc_cached` admits its insertion.** -/
theorem admits_qc (R : Reads) (L : Labels) (c : Cache) (q : Qc) {reached : Reached}
    (logOrigin : ∃ log, HonestOrigin C d R.agg log reached ∧ Recorded h d log)
    (sched : R.Schedules C d d.height) (bound : C.members.length ≤ 1024) (bindsQ : L.Bound R q)
    (ran : ∀ cfg, R.Calls c q cfg → Ran reached (R.verifier cfg) R.agg q) :
    Admits L (Reason h d) (.qc (R.qcCall q)) c := by
  intro x member fresh
  obtain ⟨same, covers, config, verified⟩ := qc_fresh member fresh
  have dg : (R.qcCall q).digest = R.digest q := by unfold Reads.qcCall; split <;> rfl
  have notMem : R.digest q ∉ c.set := by rw [← dg, ← same]; exact fresh
  rw [same, dg]
  unfold Reads.qcCall at config verified covers
  cases hc : R.config q.fields.height with
  | none => rw [hc] at config; cases config
  | some cfg =>
    rw [hc] at verified covers
    exact reason_of_verified R L q logOrigin sched bound bindsQ hc (CompiledTcVerifier.isOk_iff.mp verified)
      (ran cfg ⟨hc, covers, notMem⟩)

theorem highCached_set {i : TcCall} {c c₁ : Cache} (same : c₁.set = c.set) :
    CompiledCertCacheProgram.highCached i c₁ = CompiledCertCacheProgram.highCached i c := by
  unfold CompiledCertCacheProgram.highCached
  have contains : CompiledCertCacheProgram.contains c₁ = CompiledCertCacheProgram.contains c := by
    funext x
    simp [CompiledCertCacheProgram.contains, same]
  rw [contains]

/-- What a fresh digest of `verify_tc_cached` passed: it is the TC's own digest, or the digest of
its high PrepareQC, not cached before, after `verify_tc` (with the high QC check) accepted. -/
theorem tc_fresh {i : TcCall} {c : Cache} {x : Nat} (member : x ∈ (verifyTcCached i c).2.set) (fresh : x ∉ c.set) :
    i.tcHeight = i.height ∧ i.digest ∉ c.set ∧
      (x = i.digest ∨ (i.high = some x ∧ CompiledCertCacheProgram.highCached i c = false ∧ i.full = true)) := by
  rcases CompiledCertCache.verifyTc_cases i c with refused | ⟨_, th, _, c₁, ⟨heq, hv⟩ | ⟨heq, hv⟩⟩
  · rw [refused] at member; exact absurd member fresh
  · rw [hv] at member; exact absurd (CompiledCertCache.hit_eq_set heq ▸ member) fresh
  · have hs := CompiledCertCache.hit_eq_set heq
    have miss : i.digest ∉ c.set := by
      have := CompiledCertCache.hit_eq_fst heq
      intro m
      simp [m] at this
    rw [hv] at member
    refine ⟨th, miss, ?_⟩
    cases hok : (if CompiledCertCacheProgram.highCached i c₁ then i.withHigh else i.full)
    · rw [hok] at member; exact absurd (hs ▸ member) fresh
    · rw [hok] at member
      rcases CompiledCertCache.insert_mem member with inner | same
      · cases hh : i.high with
        | none => rw [hh] at inner; exact absurd (hs ▸ inner) fresh
        | some hd =>
          rw [hh] at inner
          rcases CompiledCertCache.insert_mem inner with old | same
          · exact absurd (hs ▸ old) fresh
          · have notCached : CompiledCertCacheProgram.highCached i c₁ = false := by
              simp only [CompiledCertCacheProgram.highCached, CompiledCertCacheProgram.contains, hh, hs,
                Option.any, ← same]
              simpa using fresh
            rw [notCached] at hok
            rw [highCached_set hs] at notCached
            refine Or.inr ⟨by rw [same], notCached, ?_⟩
            simpa using hok
      · exact Or.inl same

/-- **[obs]** The reads of one `verify_tc_cached(&tc)` call on the compiled certificate `tc`:
`high` is the digest of `tc.high_pqc`, `full` is `Core::verifier(&self.cfg).verify_tc(tc)`, the
TC and `Core` heights, and the two digest bindings (**[crypto]**). -/
structure TcLink (R : Reads) (L : Labels) (d : Domain) (multi : CompiledTcVerifierProgram.MultiAggregate)
    (tmo : CompiledTcVerifierProgram.TmoArgs → List UInt8) (tc : CompiledTcVerifierProgram.TimeoutCert)
    (i : TcCall) : Prop where
  high : i.high = tc.highPqc.map R.digest
  full : i.full = isOk (CompiledTcVerifierProgram.verifyTc (R.verifier R.cfg) R.agg multi tmo tc)
  tcHeight : i.tcHeight = tc.height
  height : i.height = d.height
  label : L.label i.digest = .tc i.digest
  bound : ∀ qc, tc.highPqc = some qc → L.Bound R qc

/-- **`verify_tc_cached` admits its insertions**, the TC's high PrepareQC included: a fresh high
QC was checked by `verify_tc` (`CompiledTcVerifier.highCheck_ok`) at the TC's height, which is
the `Core`'s; a high QC already cached is kept. -/
theorem admits_tc (R : Reads) (L : Labels) (c : Cache) (i : TcCall)
    {multi : CompiledTcVerifierProgram.MultiAggregate} {tmo : CompiledTcVerifierProgram.TmoArgs → List UInt8}
    {tc : CompiledTcVerifierProgram.TimeoutCert} {reached : Reached} (link : TcLink R L d multi tmo tc i)
    (logOrigin : ∃ log, HonestOrigin C d R.agg log reached ∧ Recorded h d log)
    (sched : R.Schedules C d d.height) (current : R.config d.height = some R.cfg) (bound : C.members.length ≤ 1024)
    (ran : i.digest ∉ c.set → CompiledCertCacheProgram.highCached i c = false →
      ∀ qc, tc.highPqc = some qc → Ran reached (R.verifier R.cfg) R.agg qc) :
    Admits L (Reason h d) (.tc i) c := by
  intro x member fresh
  obtain ⟨th, miss, which⟩ := tc_fresh member fresh
  rcases which with same | ⟨high, notCached, full⟩
  · rw [same, link.label]; exact .timeout _
  · rw [link.full] at full
    have ok : CompiledTcVerifierProgram.verifyTcInner (R.verifier R.cfg) R.agg multi tmo tc true = .ok () :=
      CompiledTcVerifier.isOk_iff.mp full
    obtain ⟨_, _, _, _, _, _, hc, _⟩ := CompiledTcVerifier.verifyTcInner_ok ok
    rw [link.high] at high
    obtain ⟨qc, hq, dq⟩ := Option.map_eq_some_iff.mp high
    rcases CompiledTcVerifier.highCheck_ok hc with ⟨_, none⟩ | ⟨_, qc', _, some', _, _, _, _, height, _, checked⟩
    · rw [none] at hq; cases hq
    · rw [some'] at hq
      cases hq
      have tcH : tc.height = d.height := link.tcHeight.symm.trans (th.trans link.height)
      have hc' : R.config qc.fields.height = some R.cfg := by rw [height, tcH]; exact current
      rw [← dq]
      exact reason_of_verified R L qc logOrigin sched bound (link.bound qc some') hc' (checked rfl)
        (ran miss notCached qc some')

/-- **`try_form_qc` admits its `cache_cert_qc` insertion** when the formed certificate has a
`VoteOrigin.Formation` (a quorum completed by a remote vote) or another height. -/
theorem admits_formedQc (L : Labels) (c : Cache) (digest : Nat) (q : QC) (label : L.label digest = .qc q digest)
    (why : (∃ f : VoteOrigin.Formation h d, f.qc = q) ∨ q.fields.height ≠ d.height) :
    Admits L (Reason h d) (.formedQc digest) c := by
  intro x member fresh
  rcases CompiledCertCache.apply_mem member with old | same
  · exact absurd old fresh
  · have same : x = digest := same
    rw [same, label]
    rcases why with ⟨f, rfl⟩ | other
    · exact .formed f digest
    · exact .outside q digest other

/-- `admits_formedQc` for a formed certificate with an authenticated quorum (own cast, retry,
restored shares), in the extended history. -/
theorem admits_formedQc' (L : Labels) (c : Cache) (digest : Nat) (q : QC) (label : L.label digest = .qc q digest)
    (auth : RouteOrigin.Authenticated h d q) : Admits L (Reason' h d) (.formedQc digest) c := by
  intro x member fresh
  rcases CompiledCertCache.apply_mem member with old | same
  · exact absurd old fresh
  · have same : x = digest := same
    rw [same, label]
    exact .authenticated q digest auth

/-- A certificate formed on one of the local paths of `CompiledFormationRoutes` (own cast, retry,
restored shares: a `FormationReentry.Formation`) has an authenticated quorum. -/
theorem reentry_authenticated (f : FormationReentry.Formation h d) : RouteOrigin.Authenticated h d f.qc := by
  obtain ⟨same, dom, cert⟩ := f.certified
  rw [← same] at dom cert
  exact ⟨dom, cert⟩

/-- **`try_form_qc` on a local path admits its insertion** into the extended history. -/
theorem admits_formedReentry (L : Labels) (c : Cache) (digest : Nat) (f : FormationReentry.Formation h d)
    (label : L.label digest = .qc f.qc digest) : Admits L (Reason' h d) (.formedQc digest) c :=
  admits_formedQc' L c digest f.qc label (reentry_authenticated f)

/-- **`try_form_tc` admits its insertion**: a TC digest (**[crypto]** `label`). -/
theorem admits_formedTc (L : Labels) (c : Cache) (i : CompiledCertCacheProgram.FormTcCall)
    (label : ∀ x, i.formed = some x → L.label x = .tc x) : Admits L (Reason h d) (.formedTc i) c := by
  intro x member fresh
  rcases CompiledCertCache.apply_mem member with old | ⟨_, _, formed⟩
  · exact absurd old fresh
  · rw [label x formed]; exact .timeout x

theorem admits_lookup (L : Labels) (c : Cache) (digest : Nat) : Admits L (Reason h d) (.lookup digest) c :=
  fun _ member fresh => absurd member fresh

/-! ### `restore_round` (question 1) -/

theorem ite_true_false {p : Prop} [Decidable p] {a : Bool} (h : (if p then false else a) = true) :
    ¬p ∧ a = true := by
  by_cases hp : p <;> simp_all

/-- The parent CommitQC that `restore_round` caches passed the verifier in `record_matches_tip`:
under the configuration of its height, which covers it. -/
theorem restoredParentVerified {σ : Type} {core : CompiledRestore.CoreView σ} {r : CompiledRestore.Record σ}
    {q : CompiledRestore.Qc} (tip : CompiledRestore.matchesTip core r = true) (held : r.parentCommitQc = some q) :
    ∃ cfg, core.config q.height = some cfg ∧ cfg.contains q.height = true ∧ core.verifyQc cfg q = true := by
  unfold CompiledRestore.matchesTip at tip
  obtain ⟨-, tip⟩ := ite_true_false tip
  obtain ⟨-, tip⟩ := ite_true_false tip
  obtain ⟨-, tip⟩ := RestartSigning.ite_false_true tip
  obtain ⟨parent, -⟩ := RestartSigning.ite_false_true tip
  rw [held] at parent
  obtain ⟨-, parent⟩ := RestartSigning.ite_false_true parent
  obtain ⟨-, parent⟩ := RestartSigning.ite_false_true parent
  obtain ⟨-, parent⟩ := RestartSigning.ite_false_true parent
  obtain ⟨-, parent⟩ := RestartSigning.ite_false_true parent
  revert parent
  cases hc : core.config q.height with
  | none => simp
  | some cfg =>
    intro checked
    obtain ⟨contains, ok⟩ := RestartSigning.ite_false_true checked
    exact ⟨cfg, rfl, contains, ok⟩

/-- The high TC that `restore_round` caches passed `verify_tc` in `record_matches_tip`. -/
theorem restoredHighTcVerified {σ : Type} {core : CompiledRestore.CoreView σ} {r : CompiledRestore.Record σ}
    {t : CompiledRestore.Tc} (tip : CompiledRestore.matchesTip core r = true) (held : r.highTc = some t) :
    ∃ cfg, core.config t.height = some cfg ∧ cfg.contains t.height = true ∧ core.verifyTc cfg t = true := by
  have hv : CompiledRestore.roundVerify core r = true := by
    cases hrv : CompiledRestore.roundVerify core r
    · simp [CompiledRestore.matchesTip, hrv] at tip
    · rfl
  unfold CompiledRestore.roundVerify at hv
  have consistent : core.consistent r = true := by
    cases h : core.consistent r <;> simp [h] at hv ⊢
  simp only [consistent, Bool.not_true, Bool.false_eq_true, ite_false] at hv
  obtain ⟨-, hv⟩ := RestartSigning.ite_false_true hv
  obtain ⟨-, hv⟩ := RestartSigning.ite_false_true hv
  obtain ⟨-, hv⟩ := RestartSigning.ite_false_true hv
  obtain ⟨-, hv⟩ := RestartSigning.ite_false_true hv
  have := List.all_eq_true.mp hv t (by simp [held])
  revert this
  cases hc : core.config t.height with
  | none => simp
  | some cfg =>
    intro checked
    obtain ⟨contains, ok⟩ := RestartSigning.ite_false_true checked
    exact ⟨cfg, rfl, contains, ok⟩

/-- **[obs]** A record certificate as both restore programs read it: `rq` in `CompiledRestore`'s
projection, `q` the compiled `Qc`. `CoreView.verifyQc` at the configuration of `rq`'s height is
the compiled `verify_qc` of `q` under `Core::config(q.height)` (both are
`Core::verifier(cfg).verify_qc(qc).is_ok()` on the same `&Core`). -/
def RecordQc (R : Reads) {σ : Type} (core : CompiledRestore.CoreView σ) (rq : CompiledRestore.Qc) (q : Qc) : Prop :=
  ∀ rcfg, core.config rq.height = some rcfg → core.verifyQc rcfg rq = true →
    ∃ cfg, R.config q.fields.height = some cfg ∧ verifyQc (R.verifier cfg) R.agg q = .ok ()

/-- The digest `CompiledCertCacheProgram.RestoreCall` holds for an optional record certificate,
with the observations of that certificate. -/
def RecordDigest (R : Reads) (L : Labels) {σ : Type} (core : CompiledRestore.CoreView σ) (reached : Reached) :
    Option CompiledRestore.Qc → Option Nat → Prop
  | none, none => True
  | some rq, some x => ∃ q, R.digest q = x ∧ RecordQc R core rq q ∧ L.Bound R q ∧
      ∀ cfg, R.config q.fields.height = some cfg → Ran reached (R.verifier cfg) R.agg q
  | _, _ => False

/-- **[obs]** One `restore_round(record)` call as both compiled programs see it: the
`record_matches_tip(&record)` result is `CompiledRestore.matchesTip` on the same `&Core`, and the
digests of the record's lock, parent CommitQC and high TC (**[crypto]** `highTc`). -/
structure RestoreLink (R : Reads) (L : Labels) {σ : Type} (core : CompiledRestore.CoreView σ)
    (record : CompiledRestore.Record σ) (reached : Reached) (r : CompiledCertCacheProgram.RestoreCall) : Prop where
  tipMatches : r.tipMatches = CompiledRestore.matchesTip core record
  lock : RecordDigest R L core reached record.lock r.lock
  parent : RecordDigest R L core reached record.parentCommitQc r.parent
  highTc : ∀ x, r.highTc = some x → L.label x = .tc x ∧ ∃ t, record.highTc = some t

theorem recordDigest_verified {R : Reads} {L : Labels} {σ : Type} {core : CompiledRestore.CoreView σ}
    {reached : Reached} {rq : Option CompiledRestore.Qc} {x : Nat}
    {digest : Option Nat} (held : RecordDigest R L core reached rq digest) (some' : digest = some x)
    (verified : ∀ q, rq = some q → ∃ cfg, core.config q.height = some cfg ∧ cfg.contains q.height = true ∧
      core.verifyQc cfg q = true) :
    ∃ q, R.digest q = x ∧ L.Bound R q ∧ ∃ cfg, R.config q.fields.height = some cfg ∧
      verifyQc (R.verifier cfg) R.agg q = .ok () ∧ Ran reached (R.verifier cfg) R.agg q := by
  subst some'
  cases rq with
  | none => exact absurd held id
  | some rq =>
    obtain ⟨q, dq, link, bindsQ, ran⟩ := held
    obtain ⟨rcfg, hc, _, ok⟩ := verified rq rfl
    obtain ⟨cfg, config, okq⟩ := link rcfg hc ok
    exact ⟨q, dq, bindsQ, cfg, config, okq, ran cfg config⟩

/-- **Question 1: `restore_round` caches only what this start verified.** Every digest that
`restore_round` adds to the cache is (a) the record's lock or parent CommitQC, which
`record_matches_tip` passed through the compiled `verify_qc` under `Core::config` of its height on
the same `&Core` before the insertion (`RestartSigning.restoredLockVerified`,
`restoredParentVerified`), or (b) the record's high TC digest, which it passed through
`verify_tc` (`restoredHighTcVerified`). -/
theorem restore_verified (R : Reads) (L : Labels) {σ : Type} (core : CompiledRestore.CoreView σ)
    (record : CompiledRestore.Record σ) (reached : Reached) (r : CompiledCertCacheProgram.RestoreCall) (c : Cache)
    (link : RestoreLink R L core record reached r) {x : Nat}
    (member : x ∈ (CompiledCertCacheProgram.restoreCache r c).set) (fresh : x ∉ c.set) :
    (∃ q, R.digest q = x ∧ L.Bound R q ∧ ∃ cfg, R.config q.fields.height = some cfg ∧
      verifyQc (R.verifier cfg) R.agg q = .ok () ∧ Ran reached (R.verifier cfg) R.agg q) ∨
    (L.label x = .tc x ∧ ∃ t, record.highTc = some t ∧ ∃ cfg, core.config t.height = some cfg ∧
      cfg.contains t.height = true ∧ core.verifyTc cfg t = true) := by
  rcases CompiledCertCache.apply_mem (o := .restore r) member with old | ⟨tipMatches, _, which⟩
  · exact absurd old fresh
  · have tip : CompiledRestore.matchesTip core record = true := link.tipMatches ▸ tipMatches
    rcases which with lock | parent | highTc
    · exact Or.inl (recordDigest_verified link.lock lock fun _ held => RestartSigning.restoredLockVerified tip held)
    · exact Or.inl (recordDigest_verified link.parent parent fun _ held => restoredParentVerified tip held)
    · obtain ⟨label, t, held⟩ := link.highTc x highTc
      exact Or.inr ⟨label, t, held, restoredHighTcVerified tip held⟩

/-- **`restore_round` admits its insertions.** -/
theorem admits_restore (R : Reads) (L : Labels) {σ : Type} (core : CompiledRestore.CoreView σ)
    (record : CompiledRestore.Record σ) {reached : Reached} (r : CompiledCertCacheProgram.RestoreCall) (c : Cache)
    (link : RestoreLink R L core record reached r)
    (logOrigin : ∃ log, HonestOrigin C d R.agg log reached ∧ Recorded h d log)
    (sched : R.Schedules C d d.height) (bound : C.members.length ≤ 1024) :
    Admits L (Reason h d) (.restore r) c := by
  intro x member fresh
  rcases restore_verified R L core record reached r c link member fresh with
    ⟨q, dq, bindsQ, cfg, config, ok, ran⟩ | ⟨label, _⟩
  · rw [← dq]
    exact reason_of_verified R L q logOrigin sched bound bindsQ config ok ran
  · rw [label]; exact .timeout x

/-! ## Item 4: `recommit_candidate` and the R1 record scan

Both are compiled in `CompiledRestoreProgram` (`sumeragi_restore_mir.py`, package `restart`):
`recommitCandidate` is `safety::recommit_candidate` and `readLoop` is the record scan at the
start of `Core::restore`, with `readRecord`'s instance and key checks. -/

/-- A compiled record as `RouteInstall.Record` sees it, with the `CoreView` reads of the restore
path: `config(record.height)`, `record_has_round_certificates` and
`record_round_certificates_verify`. `parent` is the packet the record's `parent_commit_qc`
denotes. -/
def project {σ : Type} (core : CompiledRestore.CoreView σ) (parent : CompiledRestore.Record σ → Option Packet)
    (r : CompiledRestore.Record σ) : Record :=
  ⟨r.height, parent r, CompiledRestore.hasRoundCertificates r, (core.config r.height).isSome,
    CompiledRestore.roundVerify core r⟩

theorem checkedAdd_two (t : UInt64) : CompiledRestore.checkedAdd t 2 = AppliedNotice.ahead t 2 := by
  unfold CompiledRestore.checkedAdd AppliedNotice.ahead
  have two : (2 : UInt64).toNat = 2 := rfl
  rw [two]
  by_cases fits : t.toNat + 2 < 2 ^ 64
  · rw [if_pos fits, if_pos fits]
    congr 1
  · rw [if_neg fits, if_neg fits]

theorem findSome_map {σ : Type} (f : CompiledRestore.Record σ → Record) (hf : ∀ r, (f r).height = r.height)
    (target : UInt64) : ∀ records : List (Option (CompiledRestore.Record σ)),
      (records.map (Option.map f)).findSome? (fun r => r.filter (fun x => x.height == target)) =
        ((records.filterMap id).find? (fun r => r.height == target)).map f
  | [] => rfl
  | none :: rs => by
    simp only [List.map_cons, Option.map_none, List.findSome?_cons, Option.filter_none, List.filterMap_cons,
      id]
    exact findSome_map f hf target rs
  | some x :: rs => by
    by_cases hx : x.height = target
    · simp [Option.filter, hf, hx]
    · have left : ((some x :: rs).map (Option.map f)).findSome? (fun r => r.filter (fun y => y.height == target)) =
          (rs.map (Option.map f)).findSome? (fun r => r.filter (fun y => y.height == target)) := by
        simp [Option.filter, hf, hx]
      have right : ((some x :: rs).filterMap id).find? (fun r => r.height == target) =
          (rs.filterMap id).find? (fun r => r.height == target) := by
        simp [hx]
      rw [left, right]
      exact findSome_map f hf target rs

/-- **`recommit_candidate` is `RouteInstall.candidate`** on the projected records. -/
theorem candidate_eq {σ : Type} (core : CompiledRestore.CoreView σ) (parent : CompiledRestore.Record σ → Option Packet)
    (records : List (Option (CompiledRestore.Record σ))) (t : UInt64) :
    RouteInstall.candidate (records.map (Option.map (project core parent))) t =
      (CompiledRestore.recommitCandidate records t).map (project core parent) := by
  unfold RouteInstall.candidate CompiledRestore.recommitCandidate
  rw [checkedAdd_two]
  cases AppliedNotice.ahead t 2 with
  | none => rfl
  | some target => exact findSome_map (project core parent) (fun _ => rfl) target records

/-- The record scan admits a record only for this node's instance (R1). -/
theorem scan_instance {σ : Type} (core : CompiledRestore.CoreView σ)
    (decode : Nat → Except CompiledRestore.RecordError (CompiledRestore.Record σ)) :
    ∀ (keys : List Nat) (states : List CompiledRestore.RecordState) (acc out : List (Option (CompiledRestore.Record σ))),
      CompiledRestore.readLoop core decode keys states acc = .ok out →
      (∀ r ∈ acc, ∀ x, r = some x → x.instanceId = core.instanceId) →
      ∀ r ∈ out, ∀ x, r = some x → x.instanceId = core.instanceId
  | k :: ks, s :: ss, acc, out, scan, before => by
    unfold CompiledRestore.readLoop at scan
    cases hr : CompiledRestore.readRecord decode core.instanceId k s with
    | error e => rw [hr] at scan; cases scan
    | ok v =>
      rw [hr] at scan
      refine scan_instance core decode ks ss (acc ++ [v]) out scan ?_
      intro r member x same
      rcases List.mem_append.mp member with old | new
      · exact before r old x same
      · rw [List.mem_singleton.mp new] at same
        subst same
        unfold CompiledRestore.readRecord at hr
        split at hr
        · split at hr
          · rename_i v2 _
            by_cases ne : (v2.instanceId != core.instanceId) = true
            · rw [if_pos ne] at hr; cases hr
            · rw [if_neg ne] at hr
              split at hr
              · cases hr
              · cases hr
                simpa using ne
          · cases hr
        · cases hr
  | [], _, acc, out, scan, before => by
    unfold CompiledRestore.readLoop at scan
    cases scan
    exact before
  | _ :: _, [], acc, out, scan, before => by
    unfold CompiledRestore.readLoop at scan
    cases scan
    exact before

theorem recommitCandidate_mem {σ : Type} {records : List (Option (CompiledRestore.Record σ))} {t : UInt64}
    {x : CompiledRestore.Record σ} (found : CompiledRestore.recommitCandidate records t = some x) : some x ∈ records := by
  unfold CompiledRestore.recommitCandidate at found
  split at found
  · obtain ⟨a, member, same⟩ := List.mem_filterMap.mp (List.mem_of_find?_eq_some found)
    rw [show a = some x from same] at member
    exact member
  · cases found

/-- The candidate of a completed record scan has this node's instance, so `check_recommit`'s
`Verifier::new(crypto, &record.instance, ..)` is `Core::verifier`'s (`RestoreCall`). -/
theorem candidate_instance {σ : Type} (core : CompiledRestore.CoreView σ)
    (decode : Nat → Except CompiledRestore.RecordError (CompiledRestore.Record σ)) (keys : List Nat)
    (states : List CompiledRestore.RecordState) {records : List (Option (CompiledRestore.Record σ))}
    (scan : CompiledRestore.readLoop core decode keys states [] = .ok records) {t : UInt64}
    {x : CompiledRestore.Record σ} (found : CompiledRestore.recommitCandidate records t = some x) :
    x.instanceId = core.instanceId :=
  scan_instance core decode keys states [] records scan (by simp) (some x) (recommitCandidate_mem found) x rfl

/-- **The restart recommit route over the compiled scan, candidate and verifier.** `restored`
with `candidate`, `config`, `certs` and `round` derived from the compiled `recommit_candidate`
over the compiled record scan's output. -/
theorem restoredScan {env : Env} {s : State} (R : Reads) (L : Labels) (cache : Cache) (q : Qc) (reached : Reached)
    (trust : Trust (R.validator L cache : Validator C d) h reached)
    (sched : R.Schedules C d d.height) (bound : C.members.length ≤ 1024)
    (ran : ∀ cfg, R.config q.fields.height = some cfg → Ran reached (R.verifier cfg) R.agg q)
    {σ : Type} (core : CompiledRestore.CoreView σ) (parentOf : CompiledRestore.Record σ → Option Packet)
    (records : List (Option (CompiledRestore.Record σ))) (x : CompiledRestore.Record σ)
    (found : CompiledRestore.recommitCandidate records core.tipHeight = some x)
    (r : RestoreReads) (reaches : restoreReaches r = true) (call : RestoreCall R q r)
    (tipCore : core.tipHeight = s.tip.height) (tip : r.tipHeight = s.tip.height)
    (config : r.recordConfig = (core.config x.height).isSome)
    (certs : r.roundCerts = CompiledRestore.hasRoundCertificates x)
    (round : r.roundVerified = CompiledRestore.roundVerify core x)
    (parent : parentOf x = some (packetOf C q (R.digest q)))
    (domain : d.height = q.fields.height) :
    Route h d env s (toQC q) (CommitInstall.install env s (toQC q)) := by
  have candidate : RouteInstall.candidate (records.map (Option.map (project core parentOf))) s.tip.height =
      some (project core parentOf x) := by
    rw [← tipCore, candidate_eq, found]
    rfl
  exact restored R L cache q reached trust sched bound ran _ _ r reaches call candidate tip config certs round
    parent domain

/-! ## Item 5: the restated intake -/

/-- **A compiled intake with the verifier and cache premises derived.** Each constructor is a
`CompiledIntake.Intake` constructor in which the validator is the projection of the compiled
reads `R` and of the compiled cache after `enter_height`'s `reset` and the run `ops`, and the
cache history is derived from what each operation of the run checked (`admits`). The remaining
premises are classified in the package report. -/
inductive Intake' (h : History C) (d : Domain) (env : Env) (s : State) : QC → CommitInstall.Installed → Prop where
  | wire (R : Reads) (L : Labels) (c₀ : Cache) (cap : Nat) (ops : List Op) (q : Qc) (reached : Reached)
      (logOrigin : ∃ log, HonestOrigin C d R.agg log reached ∧ Recorded h d log)
      (admits : AdmitsRun L (Reason h d) (CompiledCertCacheProgram.reset c₀ cap) ops)
      (bindsQ : L.Bound R q) (sched : R.Schedules C d d.height) (bound : C.members.length ≤ 1024)
      (ran : ∀ cfg, R.Calls (CompiledCertCacheProgram.run (CompiledCertCacheProgram.reset c₀ cap) ops) q cfg →
        Ran reached (R.verifier cfg) R.agg q)
      (caller : Fn) (pqc : PqcVia) (call : (caller, pqc) ∈ pqcCalls) (peer : caller ≠ .tryFormQc)
      (via : CommitInstall.Via) (reach : onQcCall ⟨q.fields.kind, pqc⟩ = some via)
      (awaiting : Bool) (current : UInt64) (height : current = d.height)
      (installs : (CompiledCommitHeight.run awaiting q.fields.kind q.fields.height current via
        (verifyQcCached (R.qcCall q) (CompiledCertCacheProgram.run (CompiledCertCacheProgram.reset c₀ cap) ops)).1).2
          = true) :
      Intake' h d env s (toQC q) (CommitInstall.install env s (toQC q))
  | site (R : Reads) (L : Labels) (c₀ : Cache) (cap : Nat) (ops : List Op) (q : Qc) (reached : Reached)
      (logOrigin : ∃ log, HonestOrigin C d R.agg log reached ∧ Recorded h d log)
      (admits : AdmitsRun L (Reason h d) (CompiledCertCacheProgram.reset c₀ cap) ops)
      (bindsQ : L.Bound R q) (sched : R.Schedules C d d.height) (bound : C.members.length ≤ 1024)
      (ran : ∀ cfg, R.Calls (CompiledCertCacheProgram.run (CompiledCertCacheProgram.reset c₀ cap) ops) q cfg →
        Ran reached (R.verifier cfg) R.agg q)
      (source : Peer) (caller : Fn) (origin : Source)
      (onSite : (⟨caller, .const source.via, origin⟩ : CommitSite) ∈ commitSites)
      (awaiting : Bool) (current : UInt64) (height : current = d.height)
      (installs : (CompiledCommitHeight.run awaiting q.fields.kind q.fields.height current source.via
        (verifyQcCached (R.qcCall q) (CompiledCertCacheProgram.run (CompiledCertCacheProgram.reset c₀ cap) ops)).1).2
          = true) :
      Intake' h d env s (toQC q) (CommitInstall.install env s (toQC q))
  | buffered (R : Reads) (L : Labels) (c₀ : Cache) (cap : Nat) (ops : List Op) (q : Qc) (reached : Reached)
      (logOrigin : ∃ log, HonestOrigin C d R.agg log reached ∧ Recorded h d log)
      (admits : AdmitsRun L (Reason h d) (CompiledCertCacheProgram.reset c₀ cap) ops)
      (bindsQ : L.Bound R q) (sched : R.Schedules C d d.height) (bound : C.members.length ≤ 1024)
      (current : R.config d.height = some R.cfg)
      (ran : R.digest q ∉ (CompiledCertCacheProgram.run (CompiledCertCacheProgram.reset c₀ cap) ops).set →
        Ran reached (R.verifier R.cfg) R.agg q)
      (parentValue : Value) (headerEpoch : Nat)
      (r : SyncReads) (reaches : syncReaches r = true)
      (call : SyncCall R (CompiledCertCacheProgram.run (CompiledCertCacheProgram.reset c₀ cap) ops) q r)
      (height : r.height = d.height) (tip : r.tipHeight = s.tip.height)
      (parent : parentValue = ⟨r.parentHash, r.parentResult⟩) (tipValue : s.tip.value = ⟨r.tipHash, r.tipResult⟩)
      (epoch : r.headerEpoch = headerEpoch)
      (held : r.held = (s.blocks (toQC q).fields.value.blockHash).isSome)
      (installs : (CompiledCommitHeight.run r.awaiting q.fields.kind q.fields.height r.height .sync false).2 = true) :
      Intake' h d env s (toQC q) (CommitInstall.install env s (toQC q))
  | restored (R : Reads) (L : Labels) (c₀ : Cache) (cap : Nat) (ops : List Op) (q : Qc) (reached : Reached)
      (logOrigin : ∃ log, HonestOrigin C d R.agg log reached ∧ Recorded h d log)
      (admits : AdmitsRun L (Reason h d) (CompiledCertCacheProgram.reset c₀ cap) ops)
      (sched : R.Schedules C d d.height) (bound : C.members.length ≤ 1024)
      (ran : ∀ cfg, R.config q.fields.height = some cfg → Ran reached (R.verifier cfg) R.agg q)
      {σ : Type} (core : CompiledRestore.CoreView σ) (parentOf : CompiledRestore.Record σ → Option Packet)
      (records : List (Option (CompiledRestore.Record σ))) (x : CompiledRestore.Record σ)
      (found : CompiledRestore.recommitCandidate records core.tipHeight = some x)
      (r : RestoreReads) (reaches : restoreReaches r = true) (call : RestoreCall R q r)
      (tipCore : core.tipHeight = s.tip.height) (tip : r.tipHeight = s.tip.height)
      (config : r.recordConfig = (core.config x.height).isSome)
      (certs : r.roundCerts = CompiledRestore.hasRoundCertificates x)
      (round : r.roundVerified = CompiledRestore.roundVerify core x)
      (parent : parentOf x = some (packetOf C q (R.digest q)))
      (domain : d.height = q.fields.height) :
      Intake' h d env s (toQC q) (CommitInstall.install env s (toQC q))
  | formed (f : VoteOrigin.Formation h d) (site : CertifiedApply.Site f)
      (state : site.state = s) (owner : site.env = env) : Intake' h d env s f.qc site.installed

/-- **`route'`: a restated compiled intake gives a route value.** -/
theorem route' {env : Env} {s : State} {q : QC} {result : CommitInstall.Installed} :
    Intake' h d env s q result → Route h d env s q result
  | .wire R L c₀ cap ops q reached logOrigin admits bindsQ sched bound ran caller pqc call peer via reach
      awaiting current height installs =>
    wire R L _ q reached (trust R L c₀ cap ops logOrigin admits) bindsQ sched bound ran caller pqc call peer via
      reach awaiting current height installs
  | .site R L c₀ cap ops q reached logOrigin admits bindsQ sched bound ran source caller origin onSite awaiting
      current height installs =>
    site R L _ q reached (trust R L c₀ cap ops logOrigin admits) bindsQ sched bound ran source caller origin onSite
      awaiting current height installs
  | .buffered R L c₀ cap ops q reached logOrigin admits bindsQ sched bound current ran parentValue headerEpoch r
      reaches call height tip parent tipValue epoch held installs =>
    buffered R L _ q reached (trust R L c₀ cap ops logOrigin admits) bindsQ sched bound current ran parentValue
      headerEpoch r reaches call height tip parent tipValue epoch held installs
  | .restored R L c₀ cap ops q reached logOrigin admits sched bound ran core parentOf records x found r reaches call
      tipCore tip config certs round parent domain =>
    restoredScan R L _ q reached (trust R L c₀ cap ops logOrigin admits) sched bound ran core parentOf records x found
      r reaches call tipCore tip config certs round parent domain
  | .formed f site state owner => .formed f site state owner

/-- **`agreement'`: two restated compiled intakes in one domain install the same value.** -/
theorem agreement' {env₁ env₂ : Env} {s₁ s₂ : State} {q₁ q₂ : QC} {a b : CommitInstall.Installed}
    (rules : HonestMemberRules h) (left : Intake' h d env₁ s₁ q₁ a) (right : Intake' h d env₂ s₂ q₂ b) :
    a.tip.value = b.tip.value :=
  RouteInstall.agreement rules (route' left) (route' right)

end Sumeragi.CompiledIntakeCache
