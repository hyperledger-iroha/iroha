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
-- Rust: crates/iroha_core/src/runtime/taira_parliament_bootstrap.rs::fn names(
-- Rust: crates/iroha_core/src/runtime/taira_parliament_bootstrap.rs::fn decision(
-- Rust: crates/iroha_core/src/runtime/taira_parliament_bootstrap.rs::pub(super) fn may_schedule(
-- Rust: crates/iroha_data_model/src/runtime/taira_parliament_bootstrap.rs::fn matches_2536_decision(
-- Rust: crates/iroha_core/src/smartcontracts/isi/parliament_anonymous/runtime_upgrade.rs::impl Execute for CreateAnonymousRuntimeUpgradeAttemptV1
-- Rust: crates/iroha_core/src/smartcontracts/isi/world.rs::pub(crate) fn has_exact_permission(

namespace ParliamentUpgrade.BootstrapRust
open Iroha Iroha.Isi Iroha.Isi.Runtime.ChangeSets

inductive Fault | invalid | unavailable deriving DecidableEq
abbrev Read := Except Fault

/-- Who decides the one activation: a recorded owner decision, or the operator that the signed
genesis of a later network fixed. -/
inductive Decision | owner | operator (account : AccountId)

/-- `input` is the entry at the fixed bootstrap certificate State path. `named` holds for the two
deployments with a recorded decision. `operator` is the committed genesis parameter: `invalid`
denotes a malformed value, which names nobody. Successful signed-plan encoding includes validation
of the deployment's digest. On 2536 it also checks the fixed predecessor, proposer commitment and
notice. Encoded identities on successful reads are represented by the identity fields of the
argument itself. -/
structure Host where
  input : Option Nat
  length : Nat → Nat
  decode : Nat → Read Certificate
  frameSize : Certificate → Read Unit
  signingBytes : Certificate → Read Nat
  signedAt : Certificate → Fin 4 → Nat → Bool
  named : Nat → Nat → Bool
  tairaChain : Nat
  operator : Read (Option AccountId)
  operatorRule : Nat
  global : Read Bool
  changeIdentity : ChangeSet → Read Unit
  planIdentity : Certificate → Read Unit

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

def decision (h : Host) (chain network : Nat) : Read (Option Decision) := do
  if h.named chain network then return some .owner
  if chain != h.tairaChain then return none
  let some account := (← verified h.operator).join | return none
  return some (.operator account)

def names (h : Host) (cert : Certificate) : Decision → Bool
  | .owner => cert.authorization != h.operatorRule
  | .operator account => cert.authorization == h.operatorRule && cert.runtimeProposer == account

def maySchedule (h : Host) (s : State) (cert : Certificate) (sender : AccountId) : Read Bool := do
  let some d ← decision h s.chain s.network | return false
  return names h cert d && match d with
    | .owner => true
    | .operator account => account == sender

def scopedPlan (h : Host) (s : State) : Read (Option Certificate) := do
  let some d ← decision h s.chain s.network | return none
  let some cert := (← verified (retained h)).join | return none
  if cert.chain != s.chain || cert.network != s.network || !names h cert d then return none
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
  return (← verified (h.planIdentity cert)).map fun _ => (cert.authorization, cert.plan)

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
