import Iroha.Isi.Soracloud.Assignments
import Iroha.Isi.Soracloud.Admit
import Iroha.Isi.Soracloud.ReconcileFacts

/-! # `UpgradeSoracloudService` -/

namespace Iroha.Isi.Soracloud.Upgrade
open Admit

/-- A fresh roster forced to roll over may repartition all finalized bytes.
Until then every revision still draws from the current slot shares. -/
def hasEgress (l : Lease) (v slot budget : Nat) : Bool :=
  if l.needsRollover v && l.checkpoints.all (fun c => c.final && c.version != v) then
    decide (l.epoch < maxU64) && ({ l with settled := l.accounted } : Lease).covers budget 1
  else l.covers budget (l.slotBytes slot + 1)

/-- `require_inrou_revision_capacity`. An in-term reservation can recover from an
unavailable old revision. Evaluate the new resource envelope, guest and remaining
slot allowance on the exact pinned validator and peer. V1 allows one slot per host. -/
def capacity (s : State) (d : Deployment) (b : Bundle) (next : Option Lease) : Bool :=
  if b.runtime != .inrou then true else
  match next, s.placementRecordAt d.service d.version false, Usage.add {} b, d.storage with
  | some l, some (some r), some usage, some storage =>
    l.status == .active && r.placements.map (·.slot) == List.range' 1 b.replicas &&
    l.reportersFit b.version r.placements &&
    match l.egressBudget storage with
    | none => false
    | some budget => r.placements.all fun p =>
        p.leaseStarted == l.started && s.exactEligible b p usage && decide (p.slot ≤ l.replicas) &&
        hasEgress l b.version p.slot budget
  | _, _, _, _ => false

/-- Compute and validate the proposed lease before publishing a revision. -/
def switchLease (s : State) (d : Deployment) (b : Bundle) (extend : Bool) :
    Option (Option Lease) := do
  let l ← buildLease b (some d) s.env.height extend
  if capacity s d b l then some l else none

theorem switchLease_ok {s d b extend l} (h : switchLease s d b extend = some l) :
    buildLease b (some d) s.env.height extend = some l ∧ capacity s d b l = true := by
  unfold switchLease at h
  cases hb : buildLease b (some d) s.env.height extend with
  | none => simp [hb] at h
  | some lease =>
    by_cases hc : capacity s d b lease = true
    · simp [hb, hc] at h
      subst l
      exact ⟨rfl, hc⟩
    · simp [hb, hc] at h

/-- `next_service_process_generation`. -/
def nextProcess (g : Nat) : Option Nat := if g = 0 then none else addMax maxU64 g 1

theorem nextProcess_eq {g p : Nat} (h : nextProcess g = some p) : 0 < g ∧ p = g + 1 := by
  unfold nextProcess at h
  split at h
  · cases h
  · exact ⟨by omega, (addMax_eq_some.1 h).2⟩

/-- Scoped releases preserve the authorized allocation even on a return to an older revision. -/
def termsAllowed (manager : Bool) (cur cand : Bundle) : Bool :=
  manager || (cur.economics == cand.economics && cur.resourcesId == cand.resourcesId &&
    cur.capabilitiesId == cand.capabilitiesId && cur.replicas == cand.replicas)

/-- Inrou cutover may stop all replicas, which the signed candidate must allow. -/
def revisionAllowed (manager : Bool) (cur cand : Bundle) : Bool :=
  cur.sameIdentity cand && termsAllowed manager cur cand &&
    (cand.runtime != .inrou || decide (cand.replicas ≤ cand.maxUnavailable))

def exec (a : AccountId) (x : Args) : Prog State Unit := do
  preflight true a x
  let w ← view
  let d ← expect (w.fam.deployment x.bundle.service) .notFound
  require (exactMatches x.precondition d) .policy
  require d.active.isNone .policy
  let cur ← expect (w.fam.activeBundle d) .notFound
  require (revisionAllowed (w.authz.holds a manage) cur x.bundle) .policy
  let p ← expect (nextProcess d.process) .policy
  expectNone (w.fam.svc.revisions x.bundle.service x.bundle.version) .alreadyExists
  require (d.version != x.bundle.version) .policy
  let n ← expect w.fam.next .policy
  let cg ← expect (nextGen x.configs.isEmpty d.configGen) .policy
  let sg ← expect (nextGen x.secrets.isEmpty d.secretGen) .policy
  require (x.bundle.materialsOk (x.mergeConfigs d.configs n) (x.mergeSecrets d.secrets n)) .malformed
  let rev ← expect (addMax maxU32 d.revisions 1) .policy
  require (newRollout x.bundle d.version n).valid .malformed
  let l ← expect (switchLease w.fam d x.bundle true) .arithmetic
  require (w.fam.baselineReady (upgradeRow x d n p cg sg rev l)) .policy
  require (x.fmtOk && (upgradeRow x d n p cg sg rev l).matches x.bundle) .malformed
  let s ← expect (placeUpgrade (addRevision w.fam x.bundle (upgradeRow x d n p cg sg rev l))
    x.bundle d.version) .policy
  require (admitEvent (upgradeRow x d n p cg sg rev l) .upgrade (some d.version) n
    w.fam.env).valid .malformed
  setFam (log s (admitEvent (upgradeRow x d n p cg sg rev l) .upgrade (some d.version) n
    w.fam.env))

/-- The computed pieces of one accepted upgrade. -/
structure Plan where
  cur : Bundle
  p : Nat
  n : Nat
  cg : Nat
  sg : Nat
  rev : Nat
  lease : Option Lease
  placed : State

def Plan.row (q : Plan) (x : Args) (d : Deployment) : Deployment :=
  upgradeRow x d q.n q.p q.cg q.sg q.rev q.lease
def Plan.event (q : Plan) (x : Args) (d : Deployment) (env : Env) : ServiceEvent :=
  admitEvent (q.row x d) .upgrade (some d.version) q.n env

def Accepts (manager : Bool) (s : State) (x : Args) (d : Deployment) (q : Plan) : Prop :=
  exactMatches x.precondition d = true ∧ d.active.isNone = true ∧
  s.activeBundle d = some q.cur ∧ revisionAllowed manager q.cur x.bundle = true ∧
  nextProcess d.process = some q.p ∧ s.svc.revisions x.bundle.service x.bundle.version = none ∧
  (d.version != x.bundle.version) = true ∧ s.next = some q.n ∧
  nextGen x.configs.isEmpty d.configGen = some q.cg ∧
  nextGen x.secrets.isEmpty d.secretGen = some q.sg ∧
  x.bundle.materialsOk (x.mergeConfigs d.configs q.n) (x.mergeSecrets d.secrets q.n) = true ∧
  addMax maxU32 d.revisions 1 = some q.rev ∧
  (newRollout x.bundle d.version q.n).valid = true ∧
  switchLease s d x.bundle true = some q.lease ∧
  s.baselineReady (q.row x d) = true ∧ x.fmtOk = true ∧
  (q.row x d).matches x.bundle = true ∧
  placeUpgrade (addRevision s x.bundle (q.row x d)) x.bundle d.version = some q.placed ∧
  (q.event x d s.env).valid = true

def Step (a : AccountId) (x : Args) (w w' : W) : Prop :=
  Preflight true a x w ∧ ∃ d, w.fam.deployment x.bundle.service = some d ∧
  ∃ q, Accepts (w.authz.holds a manage) w.fam x d q ∧
    w' = { w with fam := log q.placed (q.event x d w.fam.env) }

theorem ok (a x) (w w' : W) : (exec a x).run w = .ok ((), w') ↔ Step a x w w' := by
  isi_ok [exec, preflight_ok]
  constructor
  · rintro ⟨hp, d, hd, h1, h2, cur, h3, h4, p, h5, h6, h7, n, h8, cg, h9, sg, h10, h11, rev, h12,
      h13, l, h14, h15, h16, h17, s, h18, h19, hw⟩
    exact ⟨hp, d, hd, ⟨cur, p, n, cg, sg, rev, l, s⟩, ⟨h1, h2, h3, h4, h5, h6, h7, h8, h9, h10,
      h11, h12, h13, h14, h15, h16, h17, h18, h19⟩, hw⟩
  · rintro ⟨hp, d, hd, q, ⟨h1, h2, h3, h4, h5, h6, h7, h8, h9, h10, h11, h12, h13, h14, h15, h16,
      h17, h18, h19⟩, hw⟩
    exact ⟨hp, d, hd, h1, h2, _, h3, h4, _, h5, h6, h7, _, h8, _, h9, _, h10, h11, _, h12, h13, _,
      h14, h15, h16, h17, _, h18, h19, hw⟩

theorem within (a x) : (exec a x).Within Effects.tables := by
  unfold exec; effects [preflight_within]

theorem authority {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) :
    authorized true w a x = true ∧ x.signed a = true :=
  ⟨((ok ..).1 h).1.1, ((ok ..).1 h).1.2.1⟩

/-- A release grant alone never authorizes a larger allocation or different capabilities. -/
theorem scoped_terms {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w'))
    (hm : w.authz.holds a manage = false) :
    ∃ d cur, w.fam.deployment x.bundle.service = some d ∧ w.fam.activeBundle d = some cur ∧
      cur.economics = x.bundle.economics ∧ cur.resourcesId = x.bundle.resourcesId ∧
      cur.capabilitiesId = x.bundle.capabilitiesId ∧ cur.replicas = x.bundle.replicas := by
  obtain ⟨_, d, hd, q, ⟨_, _, hc, ha, _⟩, _⟩ := (ok ..).1 h
  simp only [revisionAllowed, termsAllowed, hm, Bool.false_or, Bool.and_eq_true, beq_iff_eq] at ha
  obtain ⟨⟨⟨he, hr⟩, hcap⟩, hn⟩ := ha.1.2
  exact ⟨d, q.cur, hd, hc, he, hr, hcap, hn⟩

theorem atomic_cutover {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w'))
    (hi : x.bundle.runtime = .inrou) : x.bundle.replicas ≤ x.bundle.maxUnavailable := by
  obtain ⟨_, _, _, _, ⟨_, _, _, ha, _⟩, _⟩ := (ok ..).1 h
  simp only [revisionAllowed, Bool.and_eq_true] at ha
  simpa [hi] using ha.2

theorem carry_frame {s s' : State} {sv o nw : Nat} (h : carry s sv o nw = some s') :
    s'.env = s.env ∧ s'.seq = s.seq ∧ s'.svc = s.svc ∧ s'.hf = s.hf ∧ s'.agents = s.agents ∧
      s'.models = s.models := by
  unfold carry at h
  split at h
  · cases h; exact ⟨rfl, rfl, rfl, rfl, rfl, rfl⟩
  · split at h
    · cases h; exact ⟨rfl, rfl, rfl, rfl, rfl, rfl⟩
    · cases h

theorem place_frame {s s' : State} {b : Bundle} {o : Nat} (h : placeUpgrade s b o = some s') :
    s'.env = s.env ∧ s'.seq = s.seq ∧ s'.svc = s.svc ∧ s'.hf = s.hf ∧ s'.agents = s.agents ∧
      s'.models = s.models := by
  unfold placeUpgrade at h
  split at h
  · rw [Option.bind_eq_some_iff] at h
    obtain ⟨m, hm, hr⟩ := h
    obtain ⟨a1, a2, a3, a4, a5, a6⟩ := carry_frame hm
    obtain ⟨b1, b2, b3, b4, b5, b6⟩ := reconcile_frame hr
    exact ⟨b1.trans a1, b2.trans a2, b3.trans a3, b4.trans a4, b5.trans a5, b6.trans a6⟩
  · cases h; exact ⟨rfl, rfl, rfl, rfl, rfl, rfl⟩

theorem step_service {manager x} {w w' : W} {d : Deployment} {q : Plan}
    (hq : Accepts manager w.fam x d q)
    (hw : w' = { w with fam := log q.placed (q.event x d w.fam.env) }) :
    w'.fam.deployment x.bundle.service = some (q.row x d) ∧
    (∀ k, k ≠ x.bundle.service → w'.fam.deployment k = w.fam.deployment k) ∧
    w'.fam.seq = w.fam.seq + 1 := by
  obtain ⟨_, _, _, _, _, _, _, hn, _, _, _, _, _, _, _, _, _, hs, _⟩ := hq
  obtain ⟨_, _, hsvc, _⟩ := place_frame hs
  subst hw
  have dep : ∀ k, (log q.placed (q.event x d w.fam.env)).deployment k =
      if x.bundle.service = k then some (q.row x d) else w.fam.deployment k := by
    intro k
    show q.placed.svc.deployments.find? _ = _
    rw [hsvc]
    exact find_putDeployment _ _ _
  exact ⟨(dep _).trans (if_pos rfl), fun k hk => (dep k).trans (if_neg (Ne.symm hk)),
    (State.next_eq hn).2⟩

/-- An upgrade admits one fresh immutable revision and advances the process generation, the
revision count and the sequence by exactly one; every earlier revision stays as admitted. -/
theorem advances {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) :
    ∃ d d', w.fam.deployment x.bundle.service = some d ∧
      w'.fam.deployment x.bundle.service = some d' ∧ d'.version = x.bundle.version ∧
      d'.version ≠ d.version ∧ d'.process = d.process + 1 ∧ d'.revisions = d.revisions + 1 ∧
      d.configGen ≤ d'.configGen ∧ d.secretGen ≤ d'.secretGen ∧ d'.fhe = d.fhe ∧
      w'.fam.seq = w.fam.seq + 1 ∧
      ∀ sv v b, w.fam.svc.revisions sv v = some b → w'.fam.svc.revisions sv v = some b := by
  obtain ⟨_, d, hd, q, hq, hw⟩ := (ok ..).1 h
  obtain ⟨e1, _, e3⟩ := step_service hq hw
  obtain ⟨_, _, _, _, hp, hr, hv, hn, hcg, hsg, _, hrev, _, _, _, _, _, hs, _⟩ := hq
  obtain ⟨_, _, hsvc, _⟩ := place_frame hs
  have hgen : ∀ {e : Bool} {g g' : Nat}, nextGen e g = some g' → g ≤ g' := by
    intro e g g' hg
    unfold nextGen at hg
    cases e
    · exact (addMax_eq_some.1 hg).2 ▸ Nat.le_succ _
    · exact (Option.some.inj hg) ▸ Nat.le_refl _
  refine ⟨d, q.row x d, hd, e1, rfl, ?_, (nextProcess_eq hp).2, (addMax_eq_some.1 hrev).2,
    hgen hcg, hgen hsg, rfl, e3, ?_⟩
  · intro e; rw [bne_iff_ne] at hv; exact hv e.symm
  · intro sv v b hb
    subst hw
    show q.placed.svc.revisions sv v = some b
    rw [hsvc]
    show (if sv = x.bundle.service ∧ v = x.bundle.version then _ else _) = _
    rw [if_neg ?_]
    · exact hb
    · rintro ⟨rfl, rfl⟩; rw [hr] at hb; cases hb

/-- The existing lease keeps its incarnation, reporting epoch, settled usage and checkpoints.
Credit and duration are lifetime ceilings. Repeating the same declaration cannot add either. -/
theorem lease_kept {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w'))
    {d : Deployment} (hd : w.fam.deployment x.bundle.service = some d) {l : Lease}
    (hl : d.lease = some l) (hp : x.bundle.plane = .http) :
    w'.ledger = w.ledger ∧ ∃ d' l', w'.fam.deployment x.bundle.service = some d' ∧
      d'.lease = some l' ∧ l'.started = l.started ∧ l'.epoch = l.epoch ∧ l'.settled = l.settled ∧
      l'.checkpoints = l.checkpoints ∧ l'.prepaid = max l.prepaid x.bundle.economics.prepaid ∧
      l'.expires = max l.expires (l.started + x.bundle.economics.duration) := by
  obtain ⟨_, d₀, hd₀, q, hq, hw⟩ := (ok ..).1 h
  rw [hd] at hd₀; cases hd₀
  obtain ⟨e1, _, _⟩ := step_service hq hw
  obtain ⟨_, _, _, _, _, _, _, _, _, _, _, _, _, hb, _⟩ := hq
  obtain ⟨l', hl', a1, a2, a3, a4, _, _, _, _, a6, a7⟩ := buildLease_keeps hl hp (switchLease_ok hb).1
  exact ⟨by rw [hw], q.row x d, l', e1, hl', a1, a2, a3, a4, a6, a7⟩

/-- Every successful upgrade checked the candidate against the pre-switch reservations. -/
theorem capacity_checked {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) :
    ∃ d l, w.fam.deployment x.bundle.service = some d ∧
      buildLease x.bundle (some d) w.fam.env.height true = some l ∧
      capacity w.fam d x.bundle l = true := by
  obtain ⟨_, d, hd, q, hq, _⟩ := (ok ..).1 h
  obtain ⟨_, _, _, _, _, _, _, _, _, _, _, _, _, hb, _⟩ := hq
  exact ⟨d, q.lease, hd, switchLease_ok hb⟩

/-- A canary starts only when its baseline finds its required materials in the new row, so the
service can return to it. -/
theorem baseline_kept {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) :
    ∃ d', w'.fam.deployment x.bundle.service = some d' ∧ w.fam.baselineReady d' = true := by
  obtain ⟨_, d, _, q, hq, hw⟩ := (ok ..).1 h
  have hd' := (step_service hq hw).1
  obtain ⟨_, _, _, _, _, _, _, _, _, _, _, _, _, _, hr, _⟩ := hq
  exact ⟨q.row x d, hd', hr⟩

isi "soracloud::UpgradeSoracloudService" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/soracloud.rs::impl Execute for isi::UpgradeSoracloudService {",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn admit_bundle(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn require_inrou_revision_capacity(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn exact_inrou_placement_host_is_eligible(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn checked_inrou_host_reservation_usage(",
    "crates/iroha_core/src/soracloud_runtime.rs::pub fn validate_inrou_revision_reporter_capacity(",
    "crates/iroha_data_model/src/soracloud/schema.rs::pub fn requires_reporting_rollover_for_revision(",
    "crates/iroha_core/src/soracloud_runtime.rs::pub fn resolve_reserved_inrou_placement_record(",
    "crates/iroha_core/src/soracloud_runtime.rs::fn inrou_placement_record_at(",
    "crates/iroha_core/src/soracloud_runtime.rs::pub fn inrou_bundle_per_replica_storage_bytes(",
    "crates/iroha_data_model/src/soracloud/schema.rs::pub fn egress_window_for_slot(",
    "crates/iroha_data_model/src/soracloud/schema.rs::pub fn has_revision_egress(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn require_service_operation(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn enforce_service_release_scope(",
    "crates/iroha_core/src/runtime/soracloud_service_permission.rs::pub fn token(",
    "crates/iroha_core/src/runtime/soracloud_service_permission.rs::pub fn active(",
    "crates/iroha_core/src/runtime/soracloud_service_permission.rs::pub fn selected(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn enforce_service_mutation_precondition(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn require_canary_baseline_materials(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn enforce_service_upgrade_identity(",
    "crates/iroha_core/src/soracloud_runtime.rs::pub fn validate_soracloud_service_revision_identity(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn next_service_process_generation(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn build_rollout_state(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn record_deployment_state(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn carry_inrou_placement_across_revision_change(",
    "crates/iroha_core/src/runtime/catalog/additions.rs::pub const INROU_WATERMARKS:",
    "crates/iroha_core/src/runtime/catalog/single_rebind.rs::pub(crate) fn inrou_watermarks_enabled(",
    "crates/iroha_core/src/runtime/catalog/single_rebind.rs::fn selected(",
    "crates/iroha_core/src/runtime/catalog/single_rebind.rs::fn checked_binding<'a>(",
    "crates/iroha_core/src/runtime/catalog.rs::pub fn native_module(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn reconcile_inrou_service_placements(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::pub(crate) fn refresh_hosted_lease_status(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::pub fn project_http_service_lease_state(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn build_http_service_lease_state("]
  model := exec
  characterization := [ok]
  effects := [within]
  authority := [authority, scoped_terms]
  conservation := [lease_kept]
  invariant := [advances, atomic_cutover, capacity_checked, baseline_kept]

end Iroha.Isi.Soracloud.Upgrade
