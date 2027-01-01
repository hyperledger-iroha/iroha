import Iroha.Isi.Privacy.Schedules

/-! Generic Exact12 protocol-limit updates and the private IVM closure drain. The original
parameter graph is a retained, already projected graph. Editing this one custom key does not
change the inputs to gas, fraud, ZK, crypto, fee or staking projections. The configuration
notification (old and new canonical parameter payloads) is omitted. This model describes
consensus transitions with available local allocation, excluding allocator deferrals. -/
namespace Iroha.Isi.Privacy.Closure

structure Limits where
  participants : Nat
  expiry : Nat
  audit : Nat
  prepare : Nat
  commit : Nat
  paddingMask : Nat
  proofBytes : Nat
  capsuleBytes : Nat
  carrierBytes : Nat
  retention : Nat
  approvals : Nat
  deriving DecidableEq, Inhabited

def Limits.defaultPolicy : Limits :=
  ⟨255,7200,1200,1200,1200,15,8*1024*1024,1024*1024,4*1024*1024,1000000,1⟩

def Limits.valid (l : Limits) : Bool :=
  decide (2 ≤ l.participants && l.participants ≤ 255) &&
  [l.expiry,l.audit,l.prepare,l.commit,l.proofBytes,l.capsuleBytes,l.carrierBytes,l.retention,l.approvals].all
    (fun n => decide (0 < n ∧ n ≤ u64Max)) &&
  decide (l.proofBytes ≤ 8*1024*1024 ∧ l.capsuleBytes ≤ 16*1024*1024 ∧
    l.carrierBytes ≤ 4*1024*1024 ∧ l.approvals ≤ 32 ∧ 0 < l.paddingMask ∧ l.paddingMask < 16 ∧
    l.audit+l.prepare+l.commit ≤ l.expiry ∧ l.expiry ≤ l.retention) &&
  ([4096,16384,65536,262144] : List Nat).zipIdx.all (fun (padding,bit) =>
    !l.paddingMask.testBit bit || decide (padding + 16 + 8192 + 8192*l.approvals ≤ l.capsuleBytes))

def drainValid (scheduled expiry effective : Nat) : Bool :=
  scheduled != 0 && expiry != 0 && decide (effective ≤ u64Max) &&
  (if scheduled == 1 then decide (1 < effective) else decide (scheduled+expiry < effective))

structure Drain where
  protocol : Protocol
  scheduled : Nat
  effective : Nat
  hash : Nat
  originalExpiry : Nat
  deriving DecidableEq, Inhabited

def Drain.valid (d : Drain) : Bool := d.protocol == .ivm && drainValid d.scheduled d.originalExpiry d.effective

structure Extension where
  limits : Limits
  pending : Option (Pending Limits)
  drain : Option Drain
  deriving DecidableEq, Inhabited

def Extension.baseline : Extension := ⟨Limits.defaultPolicy,none,none⟩

def Extension.valid (p : Extension) : Bool :=
  p.limits.valid && p.pending.all (fun u => u.future && u.next.valid && u.next != p.limits &&
    drainValid u.scheduled p.limits.expiry u.effective) && p.drain.all Drain.valid

def Extension.validAt (p : Extension) (h : Nat) : Bool :=
  p.valid && p.pending.all (fun u => decide (u.scheduled ≤ h ∧ h < u.effective)) &&
    p.drain.all (fun u => decide (u.scheduled ≤ h ∧ h < u.effective))

structure Codec where
  decode : List UInt8 → Option Extension
  encode : Extension → Option (List UInt8)
  hashLimits : ProtocolLimits → Option Nat

def capture (c : Codec) (p : Protocol) (u : Pending ProtocolLimits) (expiry : Nat) : Option Drain := do
  if u.next.protocol != p then none else
    let digest ← c.hashLimits u.next
    let d : Drain := ⟨p,u.scheduled,u.effective,digest,expiry⟩
    if d.valid then some d else none

def Extension.matches (c : Codec) (ext : Extension) (row : ProtocolPolicy) : Bool :=
  ext.valid && match row.pending.filter (fun u =>
      row.protocol == .ivm && Schedules.opens row.current && !Schedules.opens u.next), ext.drain with
    | some u, some d => capture c row.protocol u d.originalExpiry == some d
    | none, none => true
    | _, _ => false

structure State extends Schedules.State where
  /-- Retained graph and the transaction's original shared allocation pool identities. -/
  graphPool : Nat
  committeePool : Nat
  /-- Identity stored in the custom parameter object at the fixed map key. -/
  privateId : String

abbrev ExactProtocol := { p : Protocol // p ≠ .ironwood }
abbrev ExactLimits := { v : ProtocolLimits // v.protocol ≠ .ironwood }

def extension (c : Codec) (s : State) : Option Extension :=
  match s.privateParameter with
  | none => some Extension.baseline
  | some bytes => c.decode bytes

def captured (c : Codec) (s : State) (p : Protocol) (e : Nat) (v : ProtocolLimits) : Extension :=
  let ext := (extension c s).getD default
  {ext with drain := capture c p (Schedules.pending s.toState e v) ext.limits.expiry}

def companionChecks (c : Codec) (s : State) (p : Protocol) (e : Nat) (v : ProtocolLimits) :
    List (Bool × Err) :=
  let old := Schedules.current s.toState p
  let ext := (extension c s).getD default
  let pending := Schedules.pending s.toState e v
  let new := captured c s p e v
  [(old.protocol == .ivm, .policy), (old.validAt s.ctx.height, .policy)] ++
  (match s.privateParameter with
   | none => []
   | some bytes => [(s.privateId == "private_settlement_policy_v1", .malformed),
      (decide (bytes.length ≤ 4096), .policy), ((c.decode bytes).isSome, .malformed),
      (c.encode ext == some bytes, .malformed), (ext.valid, .policy)]) ++
  [(ext.validAt s.ctx.height, .policy),
   (s.privateParameter.isNone || ext.matches c old, .policy),
   (pending.next.protocol == p, .policy), ((c.hashLimits pending.next).isSome, .malformed),
   (drainValid pending.scheduled ext.limits.expiry pending.effective && p == .ivm, .policy),
   (new.matches c (Schedules.successor s.toState p e v), .policy), (new.valid, .policy),
   ((c.encode new).isSome, .malformed), ((c.encode new).any (fun bytes => decide (bytes.length ≤ 4096)), .policy),
   (s.graphPool == s.committeePool, .policy)]

def project (w : World State) : World Schedules.State := ⟨w.ledger,w.authz,w.fam.toState⟩

def checks (c : Codec) (p : ExactProtocol) (e : Nat) (v : ExactLimits) (w : World State) :
    List (Bool × Err) :=
  Schedules.checks p.val e v.val (project w) ++
    if Schedules.needsCompanion w.fam.toState p.val v.val then companionChecks c w.fam p.val e v.val else []

def after (c : Codec) (p : ExactProtocol) (e : Nat) (v : ExactLimits) (w : World State) : State :=
  let s := w.fam
  let row := Schedules.after p.val e v.val (project w)
  if Schedules.needsCompanion s.toState p.val v.val then
    {s with toState := {row with privateParameter := c.encode (captured c s p.val e v.val)}
            privateId := "private_settlement_policy_v1"}
  else {s with toState := row}

def exec (c : Codec) (a : AccountId) (p : ExactProtocol) (e : Nat) (v : ExactLimits) : Prog State Unit :=
  governedWrite (fun s => s.ctx) a (checks c p e v) (after c p e v)

theorem ok_iff (c : Codec) (a : AccountId) (p : ExactProtocol) (e : Nat) (v : ExactLimits)
    (w w' : World State) :
    (exec c a p e v).run w = .ok ((), w') ↔ Governed (fun s : State => s.ctx) a w ∧
    (∀ g ∈ checks c p e v w, g.1 = true) ∧ w' = {w with fam := after c p e v w} :=
  governedWrite_ok ..

theorem within (c : Codec) (a : AccountId) (p : ExactProtocol) (e : Nat) (v : ExactLimits) :
    (exec c a p e v).Within Effects.tables := governedWrite_within _ _ _ _

theorem authority (h : (exec c a p e v).run w = .ok ((), w')) : Governed (fun s : State => s.ctx) a w :=
  ((ok_iff ..).1 h).1

/-- Outside genesis every obligation within the original expiry window expires before activation. -/
theorem original_drain (h : (exec c a p e v).run w = .ok ((), w'))
    (comp : Schedules.needsCompanion w.fam.toState p.val v.val = true) (notGenesis : w.fam.ctx.height ≠ 1) :
    w.fam.ctx.height + ((extension c w.fam).getD default).limits.expiry < e := by
  have hg := ((ok_iff ..).1 h).2.1
  have hd := hg (drainValid w.fam.ctx.height ((extension c w.fam).getD default).limits.expiry e &&
    p.val == .ivm, .policy) (by simp [checks, comp, companionChecks, Schedules.pending])
  simp [drainValid, notGenesis] at hd
  exact hd.1.2

/-- Scheduling leaves the original lock set intact, on both the ordinary and companion paths. -/
theorem locks_preserved (h : (exec c a p e v).run w = .ok ((), w')) : w'.fam.stagedLocks = w.fam.stagedLocks := by
  obtain ⟨_, _, rfl⟩ := (ok_iff ..).1 h
  cases hc : Schedules.needsCompanion w.fam.toState p.val v.val <;> simp [after, hc, Schedules.after, project]

inductive Reachable (c : Codec) (start : World State) : World State → Prop
  | initial : Reachable c start start
  | next : Reachable c start w → (exec c a p e v).run w = .ok ((), w') → Reachable c start w'

theorem reachable_locks (h : Reachable c start w) : w.fam.stagedLocks = start.fam.stagedLocks := by
  induction h with
  | initial => rfl
  | next _ hs ih => exact (locks_preserved hs).trans ih

isi "iroha.privacy.schedule_protocol_limits_update.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/privacy.rs::impl Execute for SchedulePrivacyProtocolLimitsUpdateV1",
    "crates/iroha_core/src/smartcontracts/isi/privacy.rs::fn schedule_privacy_protocol_limits_v1(",
    "crates/iroha_core/src/private_settlement/policy.rs::pub fn read(",
    "crates/iroha_data_model/src/privacy/private_settlement_policy.rs::impl PrivateSettlementPolicyV1",
    "crates/iroha_data_model/src/privacy/private_settlement_policy.rs::impl PrivateSettlementProtocolClosureDrainV1",
    "crates/iroha_data_model/src/privacy/private_settlement_policy.rs::impl PrivateSettlementValidityLimitsV1",
    "crates/iroha_data_model/src/privacy/private_settlement_policy.rs::pub fn validate_private_settlement_drain_v1(",
    "crates/iroha_core/src/state/parameter_publication.rs::fn prepare_parameter_change_with_events(",
    "crates/iroha_core/src/state/parameter_publication.rs::pub(crate) fn install_parameter_change(",
    "crates/iroha_core/src/pipeline_gas_policy/ingress.rs::pub(crate) fn prepare_parameter_with_cadence(",
    "crates/iroha_core/src/runtime.rs::pub(crate) fn ensure_privacy_protocol_storage_v1(",
    "crates/iroha_data_model/src/privacy/policy.rs::impl PrivacyProtocolPolicyV1",
    "crates/iroha_core/src/smartcontracts/isi/privacy/governance_authorization.rs::pub(super) fn ensure_privacy_governance",
    "crates/iroha_core/src/smartcontracts/isi/privacy/governance_authorization.rs::fn has_exact_permission(",
    "crates/iroha_core/src/smartcontracts/isi/helpers.rs::pub fn account_holds(",
    "crates/iroha_core/src/state.rs::fn account_roles_iter<'slf>(",
    "crates/iroha_core/src/state/range_bounds.rs::impl<'role> RoleIdByAccountBounds<'role> {"]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [authority]
  invariant := [original_drain, locks_preserved]

end Iroha.Isi.Privacy.Closure
