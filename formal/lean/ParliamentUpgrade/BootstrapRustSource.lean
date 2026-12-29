import ParliamentUpgrade.BootstrapAuthority

/-! Generated from the production bootstrap authority reader and the creator's grant check.
`Fault` preserves malformed data versus an unavailable local codec. Exact identities and
canonical bytes use injective representations. Signature validation takes its real result
at the signature/key slot of this plan's four-entry roster. -/
-- Rust: crates/iroha_core/src/runtime/taira_parliament_bootstrap.rs::fn certificate_path(
-- Rust: crates/iroha_core/src/runtime/taira_parliament_bootstrap.rs::pub(crate) fn retained(
-- Rust: crates/iroha_core/src/runtime/taira_parliament_bootstrap.rs::fn verified<T>(
-- Rust: crates/iroha_core/src/runtime/taira_parliament_bootstrap.rs::fn change_id(
-- Rust: crates/iroha_core/src/runtime/taira_parliament_bootstrap.rs::fn scoped_plan(
-- Rust: crates/iroha_core/src/runtime/taira_parliament_bootstrap.rs::fn plan_record_matches(
-- Rust: crates/iroha_core/src/runtime/taira_parliament_bootstrap.rs::fn activated(
-- Rust: crates/iroha_core/src/runtime/taira_parliament_bootstrap.rs::pub(crate) fn purpose_authority(
-- Rust: crates/iroha_core/src/runtime/taira_parliament_bootstrap.rs::pub(crate) fn certified_runtime_proposer(
-- Rust: crates/iroha_core/src/runtime/taira_activation.rs::pub(super) fn is_taira(
-- Rust: crates/iroha_data_model/src/runtime/taira_parliament_bootstrap.rs::fn check_input_size(
-- Rust: crates/iroha_data_model/src/runtime/taira_parliament_bootstrap.rs::impl TairaParliamentBootstrapCertificateV1
-- Rust: crates/iroha_data_model/src/runtime/taira_parliament_bootstrap.rs::impl TairaParliamentBootstrapPlanV1
-- Rust: crates/iroha_core/src/runtime/taira_parliament_bootstrap.rs::pub(super) fn is_deployment(
-- Rust: crates/iroha_data_model/src/runtime/taira_parliament_bootstrap.rs::pub fn is_taira_2536_parliament_deployment(
-- Rust: crates/iroha_data_model/src/runtime/taira_parliament_bootstrap.rs::fn matches_2536_decision(
-- Rust: crates/iroha_core/src/smartcontracts/isi/parliament_anonymous/runtime_upgrade.rs::impl Execute for CreateAnonymousRuntimeUpgradeAttemptV1
-- Rust: crates/iroha_core/src/smartcontracts/isi/world.rs::pub(crate) fn has_exact_permission(

namespace ParliamentUpgrade.BootstrapRust
open Iroha Iroha.Isi Iroha.Isi.Runtime.ChangeSets

inductive Fault | invalid | unavailable deriving DecidableEq
abbrev Read := Except Fault

/-- `input` is the entry at the fixed bootstrap certificate State path. The deployment
identifiers and ownerAuthorization parameterize one deployment and its exact retained decision.
On 2536, successful signed-plan encoding checks the predecessor and proposer, and either the
published authorization and notice or the committed authorization with the exact plan identity
from block 2,282. The latter commits to every plan field including the notice. Encoded identities
on successful reads are represented by the identity fields of the argument itself. -/
structure Host where
  input : Option Nat
  length : Nat → Nat
  decode : Nat → Read Certificate
  frameSize : Certificate → Read Unit
  signingBytes : Certificate → Read Nat
  signedAt : Certificate → Fin 4 → Nat → Bool
  chain : Nat
  network : Nat
  global : Read Bool
  changeIdentity : ChangeSet → Read Unit
  planIdentity : Certificate → Read Unit
  ownerAuthorization : Nat

def verify (h : Host) (cert : Certificate) : Read Unit := do
  h.frameSize cert
  let bytes ← h.signingBytes cert
  if (List.ofFn fun i : Fin 4 => h.signedAt cert i bytes).all id then return ()
  else throw .invalid

def inputPlan (h : Host) : Read (Option Certificate) := do
  let some bytes := h.input | return none
  if h.length bytes > 8388608 then throw .invalid
  else return some (← h.decode bytes)

def verified : Read α → Read (Option α)
  | .ok value => .ok (some value)
  | .error .invalid => .ok none
  | .error .unavailable => .error .unavailable

def retained (h : Host) : Read (Option Certificate) := do
  let some cert ← inputPlan h | return none
  verify h cert
  return some cert

def scopedPlan (h : Host) (s : State) : Read (Option Certificate) := do
  if s.chain != h.chain || s.network != h.network then return none
  let some cert := (← verified (retained h)).join | return none
  if cert.chain != s.chain || cert.network != s.network then return none
  if ← h.global then return some cert else return none

def matchesRow (r : Record) (cert : Certificate) : Bool :=
  r.status == .activated cert.changeSet.effective &&
    r.changeSet == cert.changeSet && r.notice == cert.notice && r.window == 1

def activated (h : Host) (s : State) : Read (Option Certificate) := do
  let some cert ← scopedPlan h s | return none
  if cert.changeSet.effective > s.height then return none
  let some _ ← verified (h.changeIdentity cert.changeSet) | return none
  return if (s.records cert.changeSet.id).any (matchesRow · cert) then some cert else none

def proposer (h : Host) (s : State) (account : AccountId) : Read Bool := do
  return (← activated h s).any (fun cert => cert.runtimeProposer == account)

def authority (h : Host) (s : State) : Read (Option (Nat × Nat)) := do
  let some cert ← activated h s | return none
  return (← verified (h.planIdentity cert)).map fun _ => (h.ownerAuthorization, cert.plan)

/-- The queried direct account grants, associated roles and each surviving role's permissions. -/
structure Grants where
  direct : AccountId → Option (List Nat)
  roles : AccountId → List Nat
  permissions : Nat → Option (List Nat)

def holds (g : Grants) (a : AccountId) (required : Nat) : Bool :=
  (g.direct a).any (·.contains required) ||
    (g.roles a).any (fun role => (g.permissions role).any (·.contains required))

/-- Result at entry to the creator's request logic after direct consumption, global-root
admission and exact CanProposeRuntimeChangeSet authorization. Both earlier calls can fail. -/
def creatorGate (h : Host) (s : State) (g : Grants) (a : AccountId) (required : Nat)
    (direct global : Read Unit) : Read Bool := do
  direct
  global
  if holds g a required then return true
  proposer h s a

end ParliamentUpgrade.BootstrapRust
