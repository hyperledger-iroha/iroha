import Iroha.Isi.Runtime.ChildAdmin

/-! Generated from the authenticated data space administrator Rust gates. -/

-- Rust: crates/iroha_core/src/runtime/child_admin.rs::pub(crate) fn authenticated_identity(
-- Rust: crates/iroha_core/src/runtime/child_admin.rs::fn committed_authority(
-- Rust: crates/iroha_data_model/src/runtime/child_admin.rs::impl ChildRootIdentityV1 {
-- Rust: crates/iroha_data_model/src/runtime/child_admin.rs::impl ChildRuntimeAdminPolicyV1 {
-- Rust: crates/iroha_data_model/src/runtime/child_admin.rs::impl ChildRuntimeAdminStateV1 {
-- Rust: crates/iroha_data_model/src/runtime/child_admin.rs::impl ChildRuntimeAdminPlanV1 {
-- Rust: crates/iroha_data_model/src/runtime/child_admin.rs::impl ChildRuntimeAdminCertificateV1 {
-- Rust: crates/iroha_data_model/src/parameter/runtime_upgrade_policy.rs::impl RuntimeUpgradePolicyV1 {
-- Rust: crates/iroha_data_model/src/parameter/runtime_provenance_policy.rs::impl RuntimeProvenancePolicyV1 {
-- Rust: crates/iroha_core/src/runtime/child_admin/direct.rs::pub(super) fn consume(
-- Rust: crates/iroha_core/src/runtime/child_admin.rs::fn prepare_action(
-- Rust: crates/iroha_core/src/runtime/child_admin.rs::impl Execute for AuthorizeChildRuntimeActionV1 {
-- Rust: crates/iroha_core/src/runtime/child_admin.rs::fn ordinary_context(
-- Rust: crates/iroha_core/src/runtime/child_admin.rs::pub(crate) fn enabled(
-- Rust: crates/iroha_core/src/runtime/child_admin/direct.rs::pub(crate) fn capture_direct(
-- Rust: crates/iroha_core/src/runtime/change_set.rs::pub fn notice_for(
-- Rust: crates/iroha_data_model/src/runtime/lifecycle.rs::pub fn check_change_set_provenance(

namespace ParliamentUpgrade.ChildAdminRefinement

open Iroha.Isi.Runtime (u64Max put)
open Iroha.Isi.Runtime.ChangeSets

inductive SignedScope where
  | universal
  | dataSpace (network parent dataSpace instanceId : Nat)

/-- The data space identity carries the signed parent, its own network and the native
instance derived for the signed scope and chain. A failed scope/instance read refuses. -/
def identityFor : SignedScope → Option ChildRoot
  | .universal => none
  | .dataSpace n parent ds instanceId => some ⟨n, parent, ds, instanceId⟩

def rootValid (root : ChildRoot) : Bool :=
  decide (root.dataspace ≠ 0) && decide (root.instanceId ≠ 0)

def windows (lt : Nat → Nat → Bool) : List Nat → Bool
  | [] | [_] => true
  | a :: b :: xs => lt a b && windows lt (b :: xs)

def rustPolicy (p : AdminPolicy) : Bool :=
  decide (p.revision ≠ 0) && !p.admins.isEmpty && decide (p.admins.length ≤ 64) &&
    windows (fun a b => decide (a < b)) p.admins && p.threshold != 0 &&
    decide (p.threshold ≤ p.admins.length) &&
    p.activation.blocks != 0 && noticeOk p && provenanceOk p.provenance && p.sized

def rustAction (root : ChildRoot) (rev : Nat) : Action → Bool
  | .schedule cs prov => cs.network == root.network && decide (cs.root = .dataspace root.dataspace) &&
    decide (cs.effective ≥ 2) && decide (prov.length ≤ 64)
  | .cancel _ => true
  | .rotate next => rustPolicy next && decide (rev + 1 ≤ u64Max) && next.revision == rev + 1

def rustPlan (p : Plan) : Bool :=
  rootValid p.root && p.revision != 0 && p.policyId != 0 && p.validFrom != 0 &&
    decide (p.validFrom < p.validUntil) && rustAction p.root p.revision p.action && p.sized

/-- Binary search uses the committed strictly ordered roster. Keys.signed verifies the
domain-separated canonical encoding of this plan with the key in each signature. -/
def rustVerify (k : Keys) (cert : Cert) (m : Admin) (height : Nat) : Bool :=
  rootValid m.root && rustPolicy m.policy && decide (cert.plan.root = m.root) &&
    decide (cert.plan.revision = m.policy.revision) &&
    decide (cert.plan.policyId = k.policyId m.policy) &&
    decide (cert.plan.nonce = m.nextNonce) && decide (m.nextNonce ≠ u64Max) &&
    decide (height ≥ cert.plan.validFrom) && decide (height < cert.plan.validUntil) &&
    !cert.sigs.isEmpty && decide (cert.sigs.length ≤ 64) &&
    windows (fun a b => decide (a < b)) (cert.sigs.map Sig.signer) && cert.sized &&
    rustPlan cert.plan && cert.sigs.all (k.signed cert.plan) &&
    decide (cert.sigs.length ≥ m.policy.threshold) &&
    cert.sigs.all (fun sig => m.policy.admins.contains sig.signer)

/-- Ordinary direct context, service selection and validation of the committed foundation are host inputs. -/
def rustAuthority (s : State) : Option Admin := do
  guard s.ordinary
  guard s.childService
  let root ← s.identity
  guard s.foundation
  let committed ← s.admin
  guard (rootValid committed.root && rustPolicy committed.policy)
  guard (committed.root = root)
  pure committed

structure ExecutionContext where
  initialGenesis : Bool
  genesisScope : Bool
  callback : Bool
  completingObligation : Bool
  nativeExecution : Bool
  pendingExpectations : Bool
  canonicalSelection : Bool
  adminService : Bool
  adminStorage : Bool
  lifecycleInstalled : Bool

def ordinary (x : ExecutionContext) : Bool :=
  !x.initialGenesis && !x.genesisScope && !x.callback && !x.completingObligation &&
    !x.nativeExecution && !x.pendingExpectations && x.canonicalSelection

def enabled (x : ExecutionContext) : Bool := x.adminService && x.adminStorage && x.lifecycleInstalled

/-- Observations of the immutable signed envelope, typed instruction and selected State. -/
structure Source where
  direct : Bool
  ordinary : Bool
  nativeVector : Bool
  index : Nat
  count : Nat
  sameInstruction : Bool
  signedBy : Nat
  authority : Nat
  sameNetwork : Bool
  sameNetworkEntry : Bool
  sameCall : Bool
  sameTransaction : Bool
  indexed : Bool
  signedFrameAccepted : Bool
  /-- Authorized/attest tags only. Unsupported instruction types and local hash refusal give none. -/
  typedFingerprint : Option (Nat × Nat)

def rustCapture (s : Source) : Option (Nat × Nat) := do
  let token ← s.typedFingerprint
  guard (s.direct && s.ordinary && s.nativeVector && decide (s.index = 0) &&
    decide (s.count = 1) && s.sameInstruction && decide (s.signedBy = s.authority) &&
    s.sameNetwork && s.sameNetworkEntry && s.sameCall && s.sameTransaction && s.indexed && s.signedFrameAccepted)
  pure token

def rustDirect (k : Keys) (cert : Cert) (s : State) : Bool :=
  match s.childEntry with
  | none => false
  | some (wire, digest) => s.ordinary && decide (wire = authorizeTag) &&
    decide (digest = k.fingerprint cert)

def rustNotice (p : AdminPolicy) (cs : ChangeSet) : Notice :=
  if cs.disables then p.disable else p.activation

def rustProvenance (k : Keys) (p : AdminPolicy) (cs : ChangeSet) (es : List Endorsement) : Bool :=
  match p.provenance with
  | none => es.isEmpty
  | some (signers, need) =>
    let keys := (es.filter (fun e => decide (e.changeSet = cs.id) &&
      signers.contains e.signer && k.endorsed e)).map Endorsement.signer
    decide (keys.eraseDups.length ≥ need)

def byHeightId (a b : Nat × Record) : Bool :=
  decide (a.2.changeSet.effective < b.2.changeSet.effective ∨
    (a.2.changeSet.effective = b.2.changeSet.effective ∧ a.1 ≤ b.1))

def rustDue (s : State) (index : List Nat) (effective : Nat) : List (Nat × Record) :=
  (index.filterMap fun id => match s.records id with
    | some r => if r.status = .scheduled ∧ r.changeSet.effective < effective
      then some (id, r) else none
    | none => none).mergeSort byHeightId

/-- The input index enumerates the World change-set map. Canonical hashing, provenance,
successor validation and chronology use the comparisons and oracles in the source. -/
def rustChildAction (c : Crypto) (k : Keys) (index : List Nat) (m : Admin) (s : State)
    (a : Action) : Option State := do
  let nonce := m.nextNonce + 1
  guard (nonce ≤ u64Max)
  let spent := { m with nextNonce := nonce }
  let s := { s with childEntry := none }
  match a with
  | .schedule cs es =>
    let notice := rustNotice m.policy cs
    guard (s.height ≤ cs.effective && decide (cs.effective - s.height ≥ notice.blocks))
    guard (s.records cs.id).isNone
    guard (rustProvenance k m.policy cs es)
    guard (index.all (fun i => (s.records i).all (fun r => r.status != .scheduled || ownRoot m r.changeSet)))
    guard (c.projects .committed s.selection (rustDue s index cs.effective) cs)
    let width := if cs.spartan then 1 else m.policy.window
    guard (validWindow cs.effective width)
    let record : Record := ⟨cs, .scheduled, s.nowMs, s.height, s.nowMs, notice, width, []⟩
    return { s with admin := some spent, records := put s.records cs.id (some record), containments := reviewed s cs }
  | .cancel id =>
    let record ← s.records id
    guard (record.status = .scheduled && record.changeSet.network == m.root.network &&
      decide (record.changeSet.root = .dataspace m.root.dataspace))
    return { s with admin := some spent, records := put s.records id (some { record with status := .cancelled s.height }) }
  | .rotate policy =>
    return { s with admin := some { spent with policy := policy } }

/-- World projection of AuthorizeChildRuntimeActionV1::execute after successful local resources.
A refused instruction can still consume its disposable direct-entry token. -/
def rustAuthorize (c : Crypto) (k : Keys) (index : List Nat) (cert : Cert) (s : State) : Option State := do
  guard (rustDirect k cert s)
  let committed ← rustAuthority s
  guard (rustVerify k cert committed s.height)
  rustChildAction c k index committed s cert.plan.action

/-- Project the original signed instruction and State read by the Core dispatch. The service
query authenticates the selected closure. Scope and instance-ID derivation are native inputs. -/
def sourceWorld (s : State) (ctx : ExecutionContext) (scope : SignedScope) (source : Source) : State :=
  { s with
    ordinary := ordinary ctx
    childService := enabled ctx
    identity := identityFor scope
    childEntry := rustCapture source }

end ParliamentUpgrade.ChildAdminRefinement
