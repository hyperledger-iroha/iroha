#!/usr/bin/env python3
"""Translate the offline Rust bootstrap authority path for proposal creation and G3 execution."""
from __future__ import annotations

import argparse
import hashlib
import json
from pathlib import Path
import re

from parliament_activation_rust import capture
from sumeragi_rust_source import _declaration, _scope, _source_code, read_body

ROOT = Path(__file__).resolve().parents[2]
OUTPUT = ROOT / "formal/lean/ParliamentUpgrade/BootstrapRustSource.lean"
CORE = "crates/iroha_core/src/runtime/taira_parliament_bootstrap.rs"
DEPLOY = "crates/iroha_core/src/runtime/taira_activation.rs"
DATA = "crates/iroha_data_model/src/runtime/taira_parliament_bootstrap.rs"
PURPOSE = "crates/iroha_data_model/src/governance/anonymous_ballot/purpose.rs"
CREATOR = "crates/iroha_core/src/smartcontracts/isi/parliament_anonymous/runtime_upgrade.rs"
WORLD = "crates/iroha_core/src/smartcontracts/isi/world.rs"
REPAIR = "crates/iroha_core/src/runtime/sorafs_repair.rs"

RULES = {
    "path": (CORE, None, 'fn certificate_path(', """
        fn certificate_path() -> StatePath {
            "runtime/taira_parliament_bootstrap/certificate"
                .parse()
                .expect("fixed certificate path")
        }"""),
    "retained": (CORE, None, 'pub(crate) fn retained(', """
        pub(crate) fn retained(
            world: &impl WorldReadOnly,
        ) -> Result<Option<TairaParliamentBootstrapCertificateV1>, TairaParliamentBootstrapErrorV1> {
            world
                .smart_contract_state()
                .get(&certificate_path())
                .map(|bytes| TairaParliamentBootstrapCertificateV1::from_bytes(bytes))
                .transpose()
        }"""),
    "verified": (CORE, None, 'fn verified<T>(', """
        fn verified<T>(
            result: Result<T, TairaParliamentBootstrapErrorV1>,
        ) -> Result<Option<T>, ExecutionDeferred> {
            match result {
                Ok(value) => Ok(Some(value)),
                Err(TairaParliamentBootstrapErrorV1::Unavailable(original)) => Err(original.into()),
                Err(_) => Ok(None),
            }
        }"""),
    "change": (CORE, None, 'fn change_id(', """
        fn change_id(change: &ChangeSetV1) -> Result<Option<ChangeSetId>, ExecutionDeferred> {
            match checked_change_set_id_v1(change) {
                Ok(id) => Ok(Some(id)),
                Err(error) => match error.into_local_refusal() {
                    Ok(original) => Err(original.into()),
                    Err(_) => Ok(None),
                },
            }
        }"""),
    "scoped": (CORE, None, 'fn scoped_plan(', """
        fn scoped_plan(
            world: &impl WorldReadOnly,
            chain_id: &ChainId,
            network: NetworkId,
        ) -> Result<Option<TairaParliamentBootstrapPlanV1>, ExecutionDeferred> {
            let Some(decision) = decision(world, chain_id, network)? else {
                return Ok(None);
            };
            let Some(certificate) = verified(retained(world))?.flatten() else {
                return Ok(None);
            };
            let plan = certificate.plan;
            if &plan.chain_id != chain_id
                || plan.network_id != network
                || !decision.names(&plan)
                || crate::sumeragi::lanes::routing::read_routing_root_scope(world)?
                    != Some(iroha_data_model::block::consensus::SumeragiRootScope::Global)
            {
                return Ok(None);
            }
            Ok(Some(plan))
        }"""),
    "row": (CORE, None, 'fn plan_record_matches(', """
        fn plan_record_matches(
            world: &impl WorldReadOnly,
            id: ChangeSetId,
            plan: &TairaParliamentBootstrapPlanV1,
            status: ChangeSetStatusV1,
        ) -> bool {
            world.runtime_change_sets().get(&id).is_some_and(|record| {
                record.status $status_cmp:tt status
                    && record.change_set $change_cmp:tt plan.change_set
                    && record.notice $notice_cmp:tt plan.notice
                    && record.support_window_blocks == std::num::NonZeroU64::MIN
            })
        }"""),
    "activated": (CORE, None, 'fn activated(', """
        fn activated(
            world: &impl WorldReadOnly,
            chain_id: &ChainId,
            network: NetworkId,
            height: u64,
        ) -> Result<Option<TairaParliamentBootstrapPlanV1>, ExecutionDeferred> {
            let Some(plan) = scoped_plan(world, chain_id, network)? else {
                return Ok(None);
            };
            let activation = plan.change_set.effective_height;
            if activation $future:tt height {
                return Ok(None);
            }
            let Some(id) = change_id(&plan.change_set)? else {
                return Ok(None);
            };
            Ok(
                plan_record_matches(world, id, &plan, ChangeSetStatusV1::$accepted_status:ident(activation))
                    .then_some(plan),
            )
        }"""),
    "source": (CORE, None, 'pub(crate) fn purpose_authority(', """
        pub(crate) fn purpose_authority(
            world: &impl WorldReadOnly,
            chain_id: &ChainId,
            network: NetworkId,
            height: u64,
        ) -> Result<Option<ParliamentNetworkBootstrapV1>, ExecutionDeferred> {
            let Some(plan) = activated(world, chain_id, network, height)? else {
                return Ok(None);
            };
            Ok(verified(plan.id())?.map(|id| ParliamentNetworkBootstrapV1 {
                authorization_digest: plan.authorization_digest, plan: id,
            }))
        }"""),
    "named": (CORE, None, 'pub(crate) fn certified_runtime_proposer(', """
        pub(crate) fn certified_runtime_proposer(
            state: &StateTransaction<'_, '_>,
            authority: &AccountId,
        ) -> Result<bool, ExecutionDeferred> {
            Ok(activated(
                &*state.world,
                &state.chain_id,
                state.network_id,
                state.block_height(),
            )?
            .is_some_and(|plan| plan.runtime_proposer $account_cmp:tt *authority))
        }"""),
    "taira": (DEPLOY, None, 'pub(super) fn is_taira(', """
        pub(super) fn is_taira(chain_id: &ChainId, network: NetworkId) -> bool {
            #[cfg(test)]
            if fixture_deployment::accepts(chain_id, network) {
                return true;
            }
            chain_id.to_string() == TAIRA_CHAIN && network.as_bytes() == &TAIRA_NETWORK
        }"""),
    "size": (DATA, None, 'fn check_input_size(', """
        fn check_input_size(bytes: &[u8]) -> Result<(), TairaParliamentBootstrapErrorV1> {
            if bytes.len() $oversize:tt TAIRA_PARLIAMENT_BOOTSTRAP_MAX_CERTIFICATE_BYTES_V1 {
                return Err(TairaParliamentBootstrapErrorV1::TooLarge);
            }
            Ok(())
        }"""),
    "decode": (DATA, None, 'impl TairaParliamentBootstrapCertificateV1', """
        impl TairaParliamentBootstrapCertificateV1 {

            $(#[doc = $_doc0:literal])*
            pub fn verify(&self) -> Result<(), TairaParliamentBootstrapErrorV1> {
                check_size(self)?;
                let bytes = self.plan.signing_bytes()?;
                for (index, (signature, key)) in
                    self.signatures.iter().zip(&self.plan.committee).enumerate()
                {
                    signature
                        .verify(key, &bytes)
                        .map_err(|_| TairaParliamentBootstrapErrorV1::BadSignature(index))?;
                }
                Ok(())
            }

            $(#[doc = $_doc1:literal])*
            pub fn to_bytes(&self) -> Result<Vec<u8>, TairaParliamentBootstrapErrorV1> {
                self.verify()?;
                codec(|| norito::encode_canonical(self))
            }

            $(#[doc = $_doc2:literal])*
            pub fn from_bytes(bytes: &[u8]) -> Result<Self, TairaParliamentBootstrapErrorV1> {
                check_input_size(bytes)?;
                let certificate: Self = codec(|| norito::decode_canonical(bytes))?;
                certificate.verify()?;
                Ok(certificate)
            }
        }"""),
    "plan": (DATA, None, 'impl TairaParliamentBootstrapPlanV1', """
        impl TairaParliamentBootstrapPlanV1 {
            fn matches_2536_decision(&self, proposer_sha256: [u8; 32]) -> bool {
                @scope_body@
            }

            $(#[doc = $_doc3:literal])*
            pub fn validate(&self) -> Result<(), TairaParliamentBootstrapErrorV1> {
                use TairaParliamentBootstrapErrorV1::Shape;
                if self.version != TAIRA_PARLIAMENT_BOOTSTRAP_VERSION_V1 {
                    return Err(Shape($_version_message:literal));
                }
                if self.network_id.as_bytes() == &TAIRA_2536_NETWORK {
                    use sha2::{Digest, Sha256};
                    let proposer = Sha256::digest(self.runtime_proposer.id_bytes().as_bytes());
                    if !self.matches_2536_decision(proposer.into()) {
                        return Err(Shape($_scope_message:literal));
                    }
                } else if self.authorization_digest
                    == GENESIS_OPERATOR_PARLIAMENT_BOOTSTRAP_AUTHORIZATION_V1
                {
                    if self.chain_id.as_str() != TAIRA_CHAIN {
                        return Err(Shape($_operator_message:literal));
                    }
                } else if self.authorization_digest != TAIRA_PARLIAMENT_BOOTSTRAP_AUTHORIZATION_V1 {
                    return Err(Shape($_owner_message:literal,));
                }
                @validate_shape@
            }

            $(#[doc = $_doc4:literal])*
            pub fn to_bytes(&self) -> Result<Vec<u8>, TairaParliamentBootstrapErrorV1> {
                self.validate()?;
                codec(|| norito::encode_canonical(self))
            }

            $(#[doc = $_doc5:literal])*
            pub fn from_bytes(bytes: &[u8]) -> Result<Self, TairaParliamentBootstrapErrorV1> {
                check_input_size(bytes)?;
                let plan: Self = codec(|| norito::decode_canonical(bytes))?;
                plan.validate()?;
                Ok(plan)
            }

            $(#[doc = $_doc6:literal])*
            pub fn signing_bytes(&self) -> Result<Vec<u8>, TairaParliamentBootstrapErrorV1> {
                let bytes = self.to_bytes()?;
                let mut payload =
                    Vec::with_capacity(TAIRA_PARLIAMENT_BOOTSTRAP_SIGNATURE_DOMAIN_V1.len() + bytes.len());
                payload.extend_from_slice(TAIRA_PARLIAMENT_BOOTSTRAP_SIGNATURE_DOMAIN_V1);
                payload.extend_from_slice(&bytes);
                Ok(payload)
            }

            $(#[doc = $_doc7:literal])*
            pub fn id(&self) -> Result<[u8; 32], TairaParliamentBootstrapErrorV1> {
                Ok(
                    Hash::new_from_chunks(&[TAIRA_PARLIAMENT_BOOTSTRAP_ID_DOMAIN_V1, &self.to_bytes()?])
                        .into(),
                )
            }
        }"""),
    "deployments": (CORE, None, 'pub(super) fn is_deployment(', """
        pub(super) fn is_deployment(chain_id: &ChainId, network: NetworkId) -> bool {
            super::taira_activation::is_taira(chain_id, network)
               || iroha_data_model::runtime::taira_parliament_bootstrap::is_taira_2536_parliament_deployment(chain_id, network)
        }"""),
    "genesis2536": (DATA, None, 'pub fn is_taira_2536_parliament_deployment(', """
        pub fn is_taira_2536_parliament_deployment(chain: &ChainId, network: NetworkId) -> bool {
            chain.as_str() == TAIRA_CHAIN && network.as_bytes() == &TAIRA_2536_NETWORK
        }"""),
    "names": (CORE, "Decision", 'fn names(', """
        fn names(&self, plan: &TairaParliamentBootstrapPlanV1) -> bool {
            let by_operator =
                plan.authorization_digest == GENESIS_OPERATOR_PARLIAMENT_BOOTSTRAP_AUTHORIZATION_V1;
            match self {
                Self::Owner => !by_operator,
                Self::GenesisOperator(operator) => by_operator && plan.runtime_proposer == *operator,
            }
        }"""),
    "decision": (CORE, None, 'fn decision(', """
        fn decision(
            world: &impl WorldReadOnly,
            chain_id: &ChainId,
            network: NetworkId,
        ) -> Result<Option<Decision>, ExecutionDeferred> {
            if is_deployment(chain_id, network) {
                return Ok(Some(Decision::Owner));
            }
            if chain_id.as_str() != super::sorafs_repair::TAIRA_CHAIN {
                return Ok(None);
            }
            let Some(parameter) = world
                .parameters()
                .custom()
                .get(sccp_operator::parameter_id())
            else {
                return Ok(None);
            };
            match sccp_operator::account_id(parameter) {
                Ok(operator) => Ok(Some(Decision::GenesisOperator(operator))),
                Err(error) => match json_decode_attempt_error(error, |_| ()) {
                    ExecutionAttemptError::Deferred(original) => Err(original),
                    ExecutionAttemptError::Rejected(()) => Ok(None),
                },
            }
        }"""),
    "sender": (CORE, None, 'pub(super) fn may_schedule(', """
        pub(super) fn may_schedule(
            world: &impl WorldReadOnly,
            chain_id: &ChainId,
            network: NetworkId,
            plan: &TairaParliamentBootstrapPlanV1,
            sender: &AccountId,
        ) -> Result<bool, ExecutionDeferred> {
            Ok(decision(world, chain_id, network)?.is_some_and(|decision| {
                decision.names(plan)
                    && match decision {
                        Decision::Owner => true,
                        Decision::GenesisOperator(operator) => operator == *sender,
                    }
            }))
        }"""),
    "scope2536": (DATA, "TairaParliamentBootstrapPlanV1", 'fn matches_2536_decision(', """
        fn matches_2536_decision(&self, proposer_sha256: [u8; 32]) -> bool {
            is_taira_2536_parliament_deployment(&self.chain_id, self.network_id)
                && self.authorization_digest == TAIRA_2536_PARLIAMENT_BOOTSTRAP_AUTHORIZATION_V1
                && self.change_set.predecessor.0 == TAIRA_2536_PREDECESSOR
                && self.notice == TAIRA_2536_NOTICE
                && proposer_sha256 == TAIRA_2536_PROPOSER_SHA256
        }"""),
    "creator": (CREATOR, None, 'impl Execute for CreateAnonymousRuntimeUpgradeAttemptV1', """
        impl Execute for CreateAnonymousRuntimeUpgradeAttemptV1 {
            fn execute(
                self,
                authority: &AccountId,
                state: &mut StateTransaction<'_, '_>,
            ) -> Result<(), Error> {
                state
                    .consume_direct_parliament_runtime(&self)
                    .map_err(|error| match error {
                        ExecutionAttemptError::Deferred(original) => {
                            attempt_refusal(state, ExecutionAttemptError::Deferred(original))
                        }
                        ExecutionAttemptError::Rejected(reason) => refused(reason),
                    })?;
                crate::runtime::change_set::anonymous::require_global(state)
                    .map_err(|error| attempt_refusal(state, error))?;
                let permission: Permission = CanProposeRuntimeChangeSet.into();
                if !has_exact_permission(&state.world, authority, &permission)
                    && !crate::runtime::taira_parliament_bootstrap::certified_runtime_proposer(
                        state, authority,
                    )
                    .map_err(|reason| attempt_refusal(state, ExecutionAttemptError::Deferred(reason)))?
                {
                    return Err(refused(
                        "not permitted: CanProposeRuntimeChangeSet required",
                    ));
                }
                @authorized_body@
            }
        }"""),
    "permission": (WORLD, 'pub mod isi', 'pub(crate) fn has_exact_permission(', """
        pub(crate) fn has_exact_permission(
                world: &WorldTransaction<'_, '_>,
                who: &AccountId,
                required: &Permission,
            ) -> bool {
                if world
                    .account_permissions
                    .get(who)
                    .is_some_and(|permissions| permissions.iter().any(|permission| permission == required))
                {
                    return true;
                }
                world
                    .account_roles_iter(who)
                    .filter_map(|role_id| world.roles.get(role_id))
                    .any(|role| {
                        role.permissions
                            .iter()
                            .any(|permission| permission == required)
                    })
            }"""),
}


def check_decision_2536(code):
    """The signed plan must check the commitments retained in the owner decision."""
    record = (ROOT / "specs/runtime/owner-authorization-parliament-bootstrap-2536-20261228.json").read_bytes()
    decision = json.loads(record)
    digest = hashlib.sha256(record).hexdigest()
    if digest != "1905168a84688aab19aabdc64edc9bb965674cfbf9e5c3e3cec20e30636b8840":
        raise ValueError("review the Taira 2536 owner decision before changing its scope")
    superseded = (ROOT / "specs/runtime/owner-authorization-parliament-bootstrap-2536-20261226.json").read_bytes()
    if hashlib.sha256(superseded).hexdigest() != decision["supersedes_unspent_sha256"]:
        raise ValueError("the replaced Taira 2536 decision must remain intact")
    prior = json.loads(superseded)
    if any(decision[key] != value for key, value in prior.items()
           if key not in ("date_utc", "owner_confirmation", "notice")):
        raise ValueError("the 2536 replacement can change only the notice")
    if decision["notice"] != {"blocks": 1, "ms": 1_800_000, "approval_cushion_ms": 0}:
        raise ValueError("the Taira 2536 owner decision must bind the exact notice")
    for src, name, expected in [
        (_source_code((ROOT / PURPOSE).read_text()), "TAIRA_2536_PARLIAMENT_BOOTSTRAP_AUTHORIZATION_V1", digest),
        (code, "TAIRA_2536_NETWORK", decision["genesis"].split(":")[1].split("#")[0]),
        (code, "TAIRA_2536_PREDECESSOR", decision["predecessor"]),
        (code, "TAIRA_2536_PROPOSER_SHA256", decision["runtime_proposer"]["account_id_bytes_sha256"]),
    ]:
        declaration = "pub " if "AUTHORIZATION" in name else ""
        values = ", ".join(f"0x{v:02x}" for v in bytes.fromhex(expected))
        _declaration(src, f"{declaration}const {name}: [u8; 32] = [{values},];", None, name)
    _declaration(code, """const TAIRA_2536_NOTICE: RuntimeNoticeV1 = RuntimeNoticeV1 {
        blocks: 1, ms: 1_800_000, approval_cushion_ms: 0,
    };""", None, DATA)


def check_operator_rule(code):
    """The pinned digest is the retained rule, which leaves both recorded decisions alone."""
    record = (ROOT / "specs/runtime/parliament-bootstrap-genesis-operator-v1.json").read_bytes()
    rule = json.loads(record)
    digest = hashlib.sha256(record).hexdigest()
    if digest != "443c458059db21224d731723a99c6f90c453f80404a4d36ca4f4bee00a1edfd8":
        raise ValueError("review the genesis operator rule before changing its scope")
    if rule["kind"] != "rule" or rule["operator_parameter"] != "sccp_test_network_operator":
        raise ValueError("the operator rule is no owner decision and names the genesis parameter")
    values = ", ".join(f"0x{v:02x}" for v in bytes.fromhex(digest))
    name = "GENESIS_OPERATOR_PARLIAMENT_BOOTSTRAP_AUTHORIZATION_V1"
    _declaration(_source_code((ROOT / PURPOSE).read_text()),
                 f"pub const {name}: [u8; 32] = [{values},];", None, name)
    # `_source_code` blanks string literals, so the chain label is read from the original text.
    for path, visibility in ((DATA, ""), (REPAIR, "pub(super) ")):
        line = f'{visibility}const TAIRA_CHAIN: &str = "{rule["chain_id"]}";'
        if (ROOT / path).read_text().count(line) != 1:
            raise ValueError(f"{path} must name the Taira chain of the operator rule")


def layout():
    code = _source_code((ROOT / DATA).read_text())
    check_decision_2536(code)
    check_operator_rule(code)
    for constant, value in (("TAIRA_PARLIAMENT_BOOTSTRAP_COMMITTEE_SIZE_V1", "4"),
                            ("TAIRA_PARLIAMENT_BOOTSTRAP_MAX_CERTIFICATE_BYTES_V1", "8 * 1024 * 1024")):
        _declaration(code, f"pub const {constant}: usize = {value};", None, DATA)
    for name, field in (("TairaParliamentBootstrapPlanV1", r"committee: \[PublicKey"),
                        ("TairaParliamentBootstrapCertificateV1", r"signatures: \[Signature")):
        hits = list(re.finditer(r"pub\s+" + field + r";\s*TAIRA_PARLIAMENT_BOOTSTRAP_COMMITTEE_SIZE_V1\]", code))
        if len(hits) != 1:
            raise ValueError(f"{name} requires one fixed four-seat array")
        groups, _ = _scope(code, hits[0].start())
        if len(groups) != 1 or not re.search(r"pub\s+struct\s+" + name + r"\s*$", code[:groups[0][2]]):
            raise ValueError(f"roster or signatures no longer belong to {name}")


def sources():
    layout()
    items = {}
    for name, (path, owner, decl, _) in RULES.items():
        src = (ROOT / path).read_text()
        if name == "permission":
            # This following sibling is the first declaration after the target.
            src = src[:src.index("    fn can_manage_verifying_keys(")]
        code = re.sub(r"#\s*\[\s*must_use\s*\]", lambda m: " " * len(m[0]), _source_code(src))
        if name == "permission":
            # The permission implementation is a direct free function of world::isi.
            start = _declaration(code, "#[allow(clippy::used_underscore_binding)] pub mod isi {", None, path).end()
            src, code, owner = src[start:], code[start:], None
        items[name] = read_body(src, code, decl, owner, path)
    return items


def generate(items=None):
    actual = sources() if items is None else items
    fields = capture({k: (rule[3], actual[k]) for k, rule in RULES.items()})
    anchors = "\n".join(f"-- Rust: {path}::{decl}" for path, _, decl, _ in RULES.values())
    compare = {"==": "==", "!=": "!="}
    order = {"<": "<", "<=": "≤", ">": ">", ">=": "≥"}
    status = {"Activated": "activated", "Lapsed": "lapsed", "Cancelled": "cancelled"}
    return f'''import ParliamentUpgrade.BootstrapAuthority

/-! Generated from the production bootstrap authority reader and the creator's grant check.
`Fault` preserves malformed data versus an unavailable local codec. Exact identities and
canonical bytes use injective representations. Signature validation takes its real result
at the signature/key slot of this plan's four-entry roster. -/
{anchors}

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
  if h.length bytes {order[fields["oversize"]]} 8388608 then throw .invalid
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
  r.status {compare[fields["status_cmp"]]} .{status[fields["accepted_status"]]} cert.changeSet.effective &&
    r.changeSet {compare[fields["change_cmp"]]} cert.changeSet && r.notice {compare[fields["notice_cmp"]]} cert.notice && r.window == 1

def activated (h : Host) (s : State) : Read (Option Certificate) := do
  let some cert ← scopedPlan h s | return none
  if cert.changeSet.effective {order[fields["future"]]} s.height then return none
  let some _ ← verified (h.changeIdentity cert.changeSet) | return none
  return if (s.records cert.changeSet.id).any (matchesRow · cert) then some cert else none

def proposer (h : Host) (s : State) (account : AccountId) : Read Bool := do
  return (← activated h s).any (fun cert => cert.runtimeProposer {compare[fields["account_cmp"]]} account)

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
'''


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--check", action="store_true")
    mode.add_argument("--write", action="store_true")
    args = parser.parse_args()
    text = generate()
    if args.write:
        OUTPUT.write_text(text)
    elif OUTPUT.read_text() != text:
        parser.exit(1, "BootstrapRustSource.lean differs from the Rust authority translation\n")
    print("Checked Taira bootstrap authority decisions.")


if __name__ == "__main__":
    main()
