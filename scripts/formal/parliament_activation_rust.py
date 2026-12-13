#!/usr/bin/env python3
"""Translate the production readiness predicates and the per-row activation dispatch to Lean.

rustc matches complete items in their owning Rust scopes and exports the operands and
constructors of the rules. Unknown syntax fails closed. The transition engine, native
checks, identity encoders, signatures and World callbacks are the named external operations.
"""
from __future__ import annotations

import argparse
import re
import subprocess
import tempfile
from pathlib import Path

from sumeragi_rust_source import _scope, _source_code, read_body

ROOT = Path(__file__).resolve().parents[2]
LIFECYCLE = "crates/iroha_data_model/src/runtime/lifecycle.rs"
CORE = "crates/iroha_core/src/runtime/change_set.rs"
OUTPUT = ROOT / "formal/lean/ParliamentUpgrade/ActivationRustSource.lean"

# Each fragment is matched by rustc's own token matcher. The names in braces below
# identify the ONLY holes; a different branch, caller operand or effect needs review.
RULES = {
    "counts": (LIFECYCLE, "SupportAttestationV1", "pub fn counts_for(", """
        pub fn counts_for(&self, change_set: ChangeSetId, height: u64, committee: [u8; 32]) -> bool {
            @counts@
        }"""),
    "notice": (LIFECYCLE, "ChangeSetRecordV1", "pub fn notice_elapsed(", """
        pub fn notice_elapsed(&self, now_ms: u64) -> bool { @notice@ }"""),
    "digest": (LIFECYCLE, None, "pub fn committee_digest(", """
        pub fn committee_digest(committee: &[PublicKey]) -> Result<[u8; 32], LifecycleSignatureError> {
            let mut members = committee.to_vec(); members.sort(); members.dedup();
            let bytes = norito::encode_canonical(&members)
                .map_err(|error| LifecycleSignatureError::Encoding(error.to_string()))?;
            Ok(Hash::new_from_chunks(&[COMMITTEE_DOMAIN, &bytes]).into())
        }"""),
    "payload": (LIFECYCLE, None, "fn signing_payload(", """
        fn signing_payload(domain: &[u8], value: &impl norito::core::NoritoSerialize,)
            -> Result<Vec<u8>, LifecycleSignatureError> {
            let bytes = norito::encode_canonical(value)
                .map_err(|error| LifecycleSignatureError::Encoding(error.to_string()))?;
            let mut payload = Vec::with_capacity(domain.len() + bytes.len());
            payload.extend_from_slice(domain);
            payload.extend_from_slice(&bytes);
            Ok(payload)
        }"""),
    "verify": (LIFECYCLE, None, "impl SignedSupportAttestationV1", """
        impl SignedSupportAttestationV1 {
            $(#[doc = $_doc:literal])*
            pub fn verify(&self) -> Result<(), LifecycleSignatureError> {
                let payload = signing_payload(SUPPORT_ATTESTATION_DOMAIN, &self.attestation)?;
                self.signature.verify(&self.attestation.validator, &payload)
                    .map_err(|_| LifecycleSignatureError::BadSignature)
            }
        }"""),
    "support": (LIFECYCLE, None, "pub fn committee_supports(", """
        pub fn committee_supports(committee: &[PublicKey], attestations: &[SignedSupportAttestationV1],
            change_set: ChangeSetId, height: u64,) -> bool {
            let Ok(digest) = committee_digest(committee) else { return $digest_failure:literal; };
            committee.iter().$outer:ident(|member| {
                attestations.iter().$inner:ident(|signed| { @witness@ })
            })
        }"""),
    "ready": (CORE, None, "pub fn ready(", """
        pub fn ready(record: &ChangeSetRecordV1, id: ChangeSetId, height: u64, now_ms: u64,
            committee: &[PublicKey],) -> bool { @ready@ }"""),
    "apply": (LIFECYCLE, "ChangeSetV1", "pub fn apply(", """
        pub fn apply(&self, predecessor: &RootSelectionV1, published: &impl DefinitionLookup,)
            -> Result<AppliedChangeSet, ChangeSetError> {
            self.apply_with_identities(predecessor, published,
                |selection| selection.id().map_err(ChangeSetError::from),
                |definition| definition.id().map_err(ChangeSetError::from),
                |change, kernel| Ok(super::keyed_state::imports_existing_storage(change, kernel)),)
        }"""),
    "engine": (LIFECYCLE, "ChangeSetV1", "fn apply_with_identities(", """
        fn apply_with_identities(&self, predecessor: &RootSelectionV1, published: &impl DefinitionLookup,
            selection_id: impl Fn(&RootSelectionV1) -> Result<SelectionId, ChangeSetError>,
            definition_id: impl Fn(&DefinitionDescriptorV1) -> Result<DefinitionId, ChangeSetError>,
            import_source: impl Fn(&ChangeSetV1, DefinitionId) -> Result<bool, ChangeSetError>,)
            -> Result<AppliedChangeSet, ChangeSetError> {
            if selection_id(predecessor)? $pred_op:tt self.predecessor {
                return Err(ChangeSetError::PredecessorMismatch); }
            let mut added = BTreeMap::new();
            let mut previous = None;
            for descriptor in &self.publish {
                let id = definition_id(descriptor)?;
                if previous.is_some_and(|previous| @order@) || published.definition(&id).$occupied:ident() {
                    return Err(ChangeSetError::NonCanonicalPublication); }
                previous = Some(id);
                added.insert(id, descriptor.clone());
            }
            let lookup = Overlay { base: published, added: &added, };
            let mut installed: BTreeSet<DefinitionId> = predecessor.installed_storage.iter().copied().collect();
            let mut active: BTreeSet<DefinitionId> = predecessor.active.iter().copied().collect();
            let mut bindings: BTreeMap<String, BindingV1> = predecessor.bindings.iter()
                .map(|binding| (binding.wire_id.clone(), binding.clone())).collect();
            let mut restrictions: BTreeMap<DefinitionId, RestrictionV1> = predecessor.restrictions.iter()
                .map(|entry| (entry.definition, entry.restriction)).collect();
            let mut closures: BTreeMap<[u8; 32], CompletionClosureV1> = predecessor.completion_closures.iter()
                .map(|closure| (closure.obligation, closure.clone())).collect();
            let mut kernel = predecessor.kernel;
            let mut commitment_profile = predecessor.commitment_profile;
            let mut services_profile = predecessor.services_profile;
            let import_existing = std::cell::OnceCell::new();
            for (index, transition) in self.transitions.iter().enumerate() { @transition_engine@ }
            let selection = RootSelectionV1 { kernel, commitment_profile, services_profile,
                installed_storage: installed.into_iter().collect(), active: active.into_iter().collect(),
                bindings: bindings.into_values().collect(),
                restrictions: restrictions.into_iter()
                    .map(|(definition, restriction)| RestrictionEntryV1 { definition, restriction, }).collect(),
                completion_closures: closures.into_values().collect(), };
            selection.check_closure(&lookup)?;
            if selection_id(&selection)? $succ_op:tt self.successor {
                return Err(ChangeSetError::SuccessorMismatch); }
            Ok(AppliedChangeSet { selection, published: added, })
        }"""),
    "scheduled": (CORE, None, "fn scheduled(", """
        fn scheduled(state_transaction: &crate::state::StateTransaction<'_, '_>,
            id: &ChangeSetId,) -> Result<ChangeSetRecordV1, Error> {
            match state_transaction.world.runtime_change_sets.get(id) {
                Some(record) if record.status == ChangeSetStatusV1::Scheduled => Ok(record.clone()),
                _ => Err(Error::InvariantViolation(format!($message:literal).into(),)),
            }
        }"""),
    "check_attestation": (CORE, None, "pub fn check_attestation(", """
        pub fn check_attestation(record: &ChangeSetRecordV1, id: ChangeSetId,
            signed: &SignedSupportAttestationV1, committee: &[PublicKey],) -> Result<(), Error> {
            let invalid = |reason: &str| Error::InvariantViolation(format!($prefix:literal).into());
            if record.status != ChangeSetStatusV1::Scheduled { return Err(invalid($schedule_error:literal)); }
            let attestation = &signed.attestation;
            let change_set = &record.change_set;
            if attestation.$f_id:ident != id
                || attestation.$f_pred:ident != change_set.$c_pred:ident
                || attestation.$f_succ:ident != change_set.$c_succ:ident
                || attestation.$f_network:ident != change_set.$c_network:ident
                || attestation.$f_root:ident != change_set.$c_root:ident { return Err(invalid($identity_error:literal)); }
            if !committee.contains(&attestation.validator) { return Err(invalid($member_error:literal)); }
            let digest = committee_digest(committee).map_err(|error| invalid(&error.to_string()))?;
            if attestation.committee != digest { return Err(invalid($digest_error:literal)); }
            if !attestation.counts_for(id, change_set.effective_height, digest) {
                return Err(invalid($interval_error:literal)); }
            signed.verify().map_err(|_| invalid($sig_error:literal))
        }"""),
    "record": (CORE, None, "pub fn record_attestation(", """
        pub fn record_attestation(record: &mut ChangeSetRecordV1, signed: SignedSupportAttestationV1) {
            let validator = signed.attestation.validator.clone();
            match record.attestations.binary_search_by(|existing| existing.attestation.validator.cmp(&validator)) {
                Ok(index) => record.attestations[index] = signed,
                Err(index) => record.attestations.insert(index, signed),
            }
        }"""),
    "submit": (CORE, None, "pub fn attest(", """
        pub fn attest(state_transaction: &mut crate::state::StateTransaction<'_, '_>,
            signed: SignedSupportAttestationV1,) -> Result<(), Error> {
            use iroha_data_model::events::data::runtime_upgrade::{RuntimeUpgradeAttested, RuntimeUpgradeEvent,};
            let id = signed.attestation.change_set;
            let mut record = scheduled(state_transaction, &id)?;
            let committee: Vec<PublicKey> = state_transaction.commit_topology().get().iter()
                .map(|peer| peer.public_key().clone()).collect();
            check_attestation(&record, id, &signed, &committee)?;
            let validator = signed.attestation.validator.clone();
            record_attestation(&mut record, signed);
            state_transaction.world.runtime_change_sets.insert(id, record);
            state_transaction.world.emit_events(Some(RuntimeUpgradeEvent::Attested(
                RuntimeUpgradeAttested { id, validator },)));
            Ok(())
        }"""),
    "activate": (CORE, None, "pub fn activate_due(", """
        pub fn activate_due(wtx: &mut crate::state::WorldTransaction<'_, '_>, height: u64,
            now_ms: u64, committee: &[PublicKey],) -> Result<(), crate::state::StateStorageAdmissionError> {
            use iroha_data_model::events::data::runtime_upgrade::{
                RuntimeUpgradeActivated, RuntimeUpgradeEvent, RuntimeUpgradeLapsed, };
            let mut due: Vec<(u64, ChangeSetId)> = wtx.runtime_change_sets.iter()
                .filter(|(_, record)| { @due@ })
                .map(|(id, record)| (record.change_set.effective_height, *id)).collect();
            due.sort_unstable();
            let catalog = crate::runtime::release_catalog().map_err(|error| {
                crate::state::StateStorageAdmissionError::UnsupportedRuntime { height, reason: error.to_string(), }
            })?;
            let holding = super::containment::holding(wtx);
            let live = if due.is_empty() { super::obligations::LiveObligations::default() }
                else { super::obligations::LiveObligations::of(wtx).with_registered(wtx, now_ms) };
            for (_, id) in due {
                let Some(mut record) = wtx.runtime_change_sets.get(&id).cloned() else { continue; };
                let current = wtx.runtime_selection.get().clone();
                let mut support_refusal = None;
                let mut replication_index = std::collections::BTreeMap::new();
                let applied = if ready(@call_ready@) {
                    record.change_set.apply(&current, &PublishedDefinitions(&wtx.runtime_definitions))
                        .ok().filter(|applied| { @common@ }).filter(|applied| {
                            match super::attestation::release_support_with_definitions(
                                catalog, &applied.selection,
                                &Staged { published: &PublishedDefinitions(&wtx.runtime_definitions),
                                    added: &applied.published }, ) {
                                Ok(super::attestation::ReleaseSupport::Missing(_)) => return $missing:literal,
                                Ok(super::attestation::ReleaseSupport::Supported) => {},
                                Err(original) => { support_refusal = Some(original); return false; }
                            }
                            @native@
                        })
                } else { None };
                if let Some(original) = support_refusal { return Err(original.into_block_start(height)); }
                let event = if let Some(applied) = applied {
                    for (key, value) in replication_index {
                        wtx.smart_contract_state.insert(key, value);
                    }
                    for (definition, descriptor) in applied.published {
                        wtx.runtime_definitions.insert(definition, descriptor);
                    }
                    super::committed_policy::install(wtx, &applied.selection, catalog, height)?;
                    *wtx.runtime_selection.get_mut() = applied.selection;
                    install_cells(wtx, &record.change_set, catalog, height)?;
                    super::retirement::record_governed_exclusions(wtx, &current, &record.change_set,
                        height, now_ms,)?;
                    super::migration::activated(wtx, &record.change_set, height);
                    record.status = ChangeSetStatusV1::$passed_status:ident(height);
                    RuntimeUpgradeEvent::$passed_event:ident(RuntimeUpgradeActivated {
                        id, height, successor: record.change_set.successor, })
                } else {
                    record.status = ChangeSetStatusV1::$failed_status:ident(height);
                    RuntimeUpgradeEvent::$failed_event:ident(RuntimeUpgradeLapsed { id, height })
                };
                wtx.runtime_change_sets.insert(id, record);
                wtx.emit_events(Some(event));
            }
            super::containment::resolve_taken_over(wtx, height, &holding);
            let selection = wtx.runtime_selection.get();
            let support = super::attestation::release_support_with_definitions(catalog, selection,
                &PublishedDefinitions(&wtx.runtime_definitions),)
                .map_err(|original| original.into_block_start(height))?;
            if let super::attestation::ReleaseSupport::Missing(definition) = support {
                let named = selection.id().map_or_else(|error| format!($encoding_error:literal), |id| id.to_string(),);
                return Err(crate::state::StateStorageAdmissionError::UnsupportedRuntime {
                    height, reason: format!($missing_message:literal), },);
            }
            let block = wtx.parameters.get().block();
            super::lifecycle_support::selected_output_support(wtx.runtime_selection.get(),
                block.execution_output(), block.fastpq_source(),)
                .map_err(|reason| crate::state::StateStorageAdmissionError::UnsupportedRuntime {
                    height, reason },)?;
            super::retirement::record_block(wtx, height, now_ms)?;
            Ok(())
        }"""),
}

COMMON = """
    if let Err(reason) = super::retirement::check_publication_capacity(
        &*wtx, &applied.selection, &applied.published, &record.change_set.transitions,) {
        iroha_logger::warn!(change_set = %id, %reason, $capacity_log:literal); return false; }
    if let Err(reason) = check_transition_support(&record.change_set, &current, &current, applied,
        &PublishedDefinitions(&wtx.runtime_definitions),) {
        iroha_logger::warn!(change_set = %id, %reason, $transition_log:literal); return false; }
    if let Some(reason) = super::migration::blocked(wtx, &record.change_set, &current,
        &Staged {published: &PublishedDefinitions(&wtx.runtime_definitions), added: &applied.published,},) {
        iroha_logger::warn!(change_set = %id, %reason, $migration_log:literal); return false; }
    if !super::catalog::sccp::retains_profiles(&*wtx, &applied.selection) {
        iroha_logger::warn!(change_set = %id, $sccp_verifier_log:literal); return false; }
    let stranded = super::obligations::stranded(&current, &applied.selection,
        &PublishedDefinitions(&wtx.runtime_definitions), &live,);
    if let Some(reason) = &stranded { iroha_logger::warn!(change_set = %id, %reason, $stranded_log:literal); }
    stranded.$absence:ident()
"""



def native_checks():
    """Recognize each release-dependent rejection and declare the observations it consumes."""
    bindings = """
        let scoped_before = super::state_scope_permission::selected(&current);
        let scoped_after = super::state_scope_permission::selected(&applied.selection);
        if scoped_after && !super::keyed_state::selected(&applied.selection) {
          iroha_logger::warn!(change_set = %id, $keyed_log:literal); return false; }
        let loses_revoke = scoped_before && scoped_after
            && super::state_scope_permission::revocation_executable(&current)
            && !super::state_scope_permission::revocation_executable(&applied.selection);
    """
    parts, names, guards = [], [], []

    def check(label, condition, success):
        names.append(label)
        parts.append("if " + condition + " { iroha_logger::warn!(change_set = %id, %reason, "
                     + f"${label}_log:literal); return false; }}")
        guards.append(success)

    parts.append("""
        if !crate::smartcontracts::isi::sccp::risk::preserves_obligations(&*wtx, &applied.selection) {
            iroha_logger::warn!(change_set = %id, $sccp_accounting_log:literal); return false; }
    """)
    names.append("sccpAccounting")
    guards.append("n .sccpAccounting")
    check("soracloud", "let Err(reason) = super::soracloud_service_permission::check_transition("
          "&*wtx, &current, &applied.selection,)", "n .soracloud")
    parts.append(bindings)
    names.extend(["scopeBefore", "scopeAfter", "keyed", "revokeBefore", "revokeAfter"])
    guards.append("(!n .scopeAfter || n .keyed)")
    check("scopeInventory", "(scoped_before != scoped_after || loses_revoke) && let Err(reason) = "
          "super::state_scope_permission::validate_activation_inventory(&*wtx)",
          "(!(n .scopeBefore != n .scopeAfter || (n .scopeBefore && n .scopeAfter && n .revokeBefore && !n .revokeAfter)) || n .scopeInventory)")
    for module, label in [("state_row_permission", "row"), ("content_publish_permission", "content")]:
        names.extend([label + "Before", label + "After"])
        check(label + "Inventory", f"!super::{module}::selected(&current) && super::{module}::selected(&applied.selection) "
              f"&& let Err(reason) = super::{module}::validate_activation_inventory(&*wtx)",
              f"(n .{label}Before || !n .{label}After || n .{label}Inventory)")
    parts.append("""if matches!((super::sorafs_authority_enabled(&current),
        super::sorafs_authority_enabled(&applied.selection),), (Ok(false), Ok(true))) {""")
    names.append("sorafsNewlyEnabled")
    check("sorafsInventory", "let Err(reason) = crate::smartcontracts::isi::sorafs_authority::validate_activation_inventory(&*wtx)",
          "(!n .sorafsNewlyEnabled || n .sorafsInventory)")
    parts.append("}")
    names.append("spartanCutover")
    check("spartanTransition", """let Err(reason) = crate::kagemusha_wallet_v1::spartan::validate_cutover(
        &current, &applied.selection, record.change_set.effective_height)
        .and_then(|()| crate::kagemusha_wallet_v1::spartan::check_transition(&*wtx, &applied.selection))""",
          "(n .spartanCutover && n .spartanTransition)")
    for label, module, method in [
        ("parliament", "catalog::parliament_runtime_enactment", "check_transition"),
        ("consent", "deferred_consent", "check_transition"),
        ("padding", "catalog::private_settlement_padding", "check_transition"),
    ]:
        check(label, f"let Err(reason) = super::{module}::{method}(&*wtx, &current, &applied.selection $(,)?)", f"n .{label}")
    # The complete enclosing rule pins the index writes to the activated branch.
    # These writes are outside the projection of the definition store.
    parts.append("""replication_index = match super::sorafs_reliability::check_transition(
        &*wtx, &current, &applied.selection, now_ms) {
        Ok(index) => index,
        Err(reason) => {
            iroha_logger::warn!(change_set = %id, %reason, $replication_log:literal);
            return false;
        }
    };""")
    names.append("replication")
    guards.append("n .replication")
    for label, module, method in [
        ("amx", "native_amx_capture", "check_transition"),
        ("game", "native_game_capture", "check_transition"),
        ("retirement", "retirement", "check_transition"),
        ("escrow", "native_escrow_capture", "check_transition"),
        ("policy", "committed_policy", "check_retirement"),
        ("contentRetires", "content_publish_permission", "check_retirement"),
        ("cleanup", "content_publish_permission", "check_cleanup"),
    ]:
        check(label, f"let Err(reason) = super::{module}::{method}(&*wtx, &current, &applied.selection $(,)?)", f"n .{label}")
    parts.append("""super::ironwood::validate_cutover(&current, &applied.selection,
        &Staged {published: &PublishedDefinitions(&wtx.runtime_definitions), added: &applied.published,},)
        .is_ok()""")
    names.append("ironwood")
    guards.append("n .ironwood")
    return " ".join(parts), names, guards


def check_module_wiring():
    """Bind the ordinary module paths and ready's imported lifecycle function."""
    for path, declaration in [
        ("crates/iroha_core/src/lib.rs", "pub mod runtime;"),
        ("crates/iroha_core/src/runtime.rs", "pub(crate) mod change_set;"),
        ("crates/iroha_data_model/src/lib.rs", "pub mod runtime;"),
        ("crates/iroha_data_model/src/runtime/mod.rs", "pub mod lifecycle;"),
    ]:
        code = _source_code((ROOT / path).read_text())
        if code.count(declaration) != 1:
            raise ValueError(f"{path}: expected unique {declaration}")
        offset = code.index(declaration)
        groups, start = _scope(code, offset)
        attributes = "".join(code[start:offset].split())
        if groups or attributes not in ("", "#[cfg_attr(test,deny(clippy::large_stack_arrays))]"):
            raise ValueError(f"{path}: unexpected module owner or path for {declaration}")
    code = _source_code((ROOT / CORE).read_text())
    for use in re.finditer(r"\bcommittee_supports\s*,", code):
        groups, _ = _scope(code, use.start())
        if len(groups) == 3 and all(delimiter == "{" for delimiter, _, _ in groups):
            owners = ["".join(code[start:opening].split()) for _, start, opening in groups]
            if owners[0] == "useiroha_data_model::" and owners[1].endswith(",runtime::") and owners[2].endswith("lifecycle::"):
                return
    raise ValueError("ready no longer imports committee_supports from the production lifecycle module")


def read_items() -> dict[str, str]:
    """Read the live items, disallowing conditional definitions or duplicate owners."""
    check_module_wiring()
    items = {}
    for name, (path, owner, declaration, _) in RULES.items():
        source = (ROOT / path).read_text()
        code = _source_code(source)
        code = re.sub(r"#\s*\[\s*must_use\s*\]", lambda m: " " * len(m[0]), code)
        items[name] = read_body(source, code, declaration, owner, path)
    return items


def capture(patterns: dict[str, tuple[str, str]]) -> dict[str, str]:
    """Let rustc decompose the full token trees. We only execute stringify! printers."""
    macros, calls = [], []
    for name, (pattern, item) in patterns.items():
        names = re.findall(r"@(\w+)@", pattern)
        singles = re.findall(r"\$([a-z]\w*):(?:ident|literal|expr|tt)", pattern)
        pattern = re.sub(r"@(\w+)@", lambda m: f"$(${m[1]}:tt)*", pattern)
        captures = [(n, f"$(${n})*") for n in names] + [(n, f"${n}") for n in singles]
        prints = "".join(f'print!("{n}\\x1f{{}}\\x1e", stringify!({value}));' for n, value in captures)
        macros.append(f"macro_rules! {name} {{ ({pattern}) => {{{{{prints}}}}}; }}")
        calls.append(f"{name}!{{{item}}};")
    with tempfile.TemporaryDirectory(prefix="parliament-activation-") as tmp:
        binary = str(Path(tmp) / "read")
        source = "\n".join(macros) + "\nfn main() {\n" + "\n".join(calls) + "\n}"
        subprocess.run(["rustc", "--edition=2024", "--crate-name=read_activation", "-o", binary, "-"],
                       cwd=ROOT, input=source, text=True, check=True)
        result = subprocess.check_output([binary], text=True)
    return dict(item.split("\x1f", 1) for item in result.split("\x1e") if item)


class Expression:
    """Precedence parser for the side-effect-free expression language of these four methods."""

    fields = {"change_set": "changeSet", "effective_height": "effective", "valid_from": "validFrom",
              "valid_until": "validUntil", "proposed_ms": "proposedMs", "approved_ms": "approvedMs",
              "notice": "notice", "ms": "ms", "approval_cushion_ms": "cushion", "attestations": "attestations",
              "validator": "validator", "committee": "committee", "status": "status",
              "predecessor": "predecessor", "successor": "successor", "network": "network", "root": "root"}
    variables = {"record": "r", "height": "height", "now_ms": "nowMs", "signed": "a", "member": "v",
                 "committee": "committee", "id": "id", "change_set": "id", "digest": "d",
                 "previous": "prev"}
    relations = {"==": "==", "!=": "!=", "<=": "≤", ">=": "≥", "<": "<", ">": ">"}
    precedence = {"||": 1, "&&": 2, **dict.fromkeys(relations, 3)}

    def __init__(self, source: str, receiver: str = ""):
        self.tokens = re.findall(r"\w+|::|&&|\|\||==|!=|<=|>=|[^\s]", source)
        self.variables = dict(self.variables)
        if receiver == "admission":
            self.variables.update(attestation="a", change_set="r.changeSet")
        self.receiver = receiver
        self.pos = 0

    def peek(self):
        return self.tokens[self.pos] if self.pos < len(self.tokens) else ""

    def take(self, expected=None):
        word = self.peek()
        if not word or (expected is not None and word != expected):
            raise ValueError(f"expected {expected}, found {word!r} in {self.tokens}")
        self.pos += 1
        return word

    def expression(self, precedence=0):
        lhs = self.atom()
        while (op := self.peek()) in self.precedence and self.precedence[op] >= precedence:
            self.take()
            rhs = self.expression(self.precedence[op] + 1)
            symbol = self.relations.get(op, op)
            lhs = f"(decide ({lhs} {symbol} {rhs}))" if op in ("<", ">", "<=", ">=") else f"({lhs} {symbol} {rhs})"
        return lhs

    def arguments(self):
        self.take("(")
        args = []
        if self.peek() != ")":
            args.append(self.expression())
            while self.peek() == ",":
                self.take()
                args.append(self.expression())
        self.take(")")
        return args

    def atom(self):
        word = self.take()
        if word in ("&", "*"):
            return self.atom()
        if word == "(":
            result = self.expression()
            self.take(")")
        elif word == "ChangeSetStatusV1":
            self.take("::")
            self.take("Scheduled")
            result = "Status.scheduled"
        elif word == "self" and self.receiver:
            result = self.receiver
        elif word == "committee_supports":
            args = self.arguments()
            if len(args) != 4:
                raise ValueError("committee_supports arity")
            result = "(committeeSupports verify digest " + " ".join(args) + ")"
        else:
            result = self.variables[word]
        while self.peek() == ".":
            self.take()
            field = self.take()
            if self.peek() == "(":
                args = self.arguments()
                arity = {"verify": 0, "is_ok": 0, "counts_for": 3, "notice_elapsed": 1, "saturating_add": 1}
                if len(args) != arity[field]:
                    raise ValueError(f"unsupported arity for {field}")
                if field == "is_ok":
                    if result != "(verify a)":
                        raise ValueError("is_ok outside the signature verifier")
                else:
                    function = {"verify": "verify", "counts_for": "countsFor", "notice_elapsed": "noticeElapsed",
                                "saturating_add": "u64SatAdd"}[field]
                    result = "(" + " ".join([function, result, *args]) + ")"
            elif field == "attestation" and result == "a":
                # The model's attestation contains the signed payload and a signature identity.
                continue
            else:
                result += "." + self.fields[field]
        return result

    def lower(self):
        result = self.expression()
        if self.peek():
            raise ValueError(f"unexpected trailing token {self.peek()!r}")
        return result


def guard(source, receiver=""):
    return Expression(source, receiver).lower()


def generate(items=None):
    items = read_items() if items is None else items
    fields = capture({k: (RULES[k][3], v) for k, v in items.items()})
    native_pattern, names, guards = native_checks()
    fields.update(capture({"common": (COMMON, fields["common"]), "native": (native_pattern, fields["native"])}))
    native_labels = "\n".join("  | " + name for name in names)
    native_body = " &&\n  ".join(guards)
    # The transition callback may reject or compute the successor's components.
    # Its result cannot bypass either identity check or replace the accumulated publications.
    engine = _source_code(fields["transition_engine"])
    if re.search(r"\b(?:added|published|selection_id|definition_id|Ok|unsafe|break)\b", engine):
        raise ValueError("transition callback can bypass the checked output binding")
    if any(not re.match(r"\s+Err\s*\(", engine[m.end():]) for m in re.finditer(r"\breturn\b", engine)):
        raise ValueError("transition callback can return outside its rejection channel")
    if re.sub(r"\s+", "", fields["call_ready"]) != "&record,id,height,now_ms,committee":
        raise ValueError("different readiness inputs in activate_due")
    convert = lambda field, mapping: mapping[fields[field]]
    iterator = {i: i for i in ("any", "all")}
    boolean = {i: i for i in ("false", "true")}
    option = {"is_some": "isSome", "is_none": "isNone"}
    equality = {"==": "==", "!=": "!="}
    outcome = {"Lapsed": "lapsed", "Activated": "activated"}
    wrong = " || ".join(["attestation." + fields["f_id"] + " != id"] + [
        "attestation." + fields["f_" + field] + " != change_set." + fields["c_" + field]
        for field in ("pred", "succ", "network", "root")])
    anchors = "\n".join(f"-- Rust: {path}::{declaration}" for path, _, declaration, _ in RULES.values())
    return f'''import ParliamentUpgrade.UpgradeHistory

/-! Generated from the production Rust items by `scripts/formal/parliament_activation_rust.py`.
The observation types give meanings to external World, encoding, crypto and native calls. -/
{anchors}

namespace ParliamentUpgrade.ActivationRust
open Iroha.Isi.Runtime.ChangeSets
open Upgrade (Store Block Outcome Definitions Publications)

/-- Rust's unsigned saturating addition, in the natural-number representation of u64. -/
def u64SatAdd (x y : Nat) : Nat := if x + y > 2^64 - 1 then 2^64 - 1 else x + y

def countsFor (a : Attestation) (id height committee : Nat) : Bool :=
  {guard(fields["counts"], "a")}

def noticeElapsed (r : Record) (nowMs : Nat) : Bool :=
  {guard(fields["notice"], "r")}

def committeeSupports (verify : Attestation → Bool) (digest : Option Nat) (committee : List Nat)
    (attestations : List Attestation) (id height : Nat) : Bool :=
  match digest with
  | none => {convert("digest_failure", boolean)}
  | some d => committee.{convert("outer", iterator)} fun v => attestations.{convert("inner", iterator)} fun a =>
      {guard(fields["witness"])}

def ready (verify : Attestation → Bool) (digest : Option Nat) (committee : List Nat)
    (id height nowMs : Nat) (r : Record) : Bool :=
  {guard(fields["ready"])}

def due (r : Record) (height : Nat) : Bool :=
  {guard(fields["due"])}

inductive Support | refusal | missing | supported
  deriving DecidableEq

/-- Named observations at their exact call sites in the release-specific filter. The SoraFS
flag represents the pair of returned results matching `(Ok(false), Ok(true))`. -/
inductive NativeCheck where
{native_labels}
  deriving DecidableEq

def nativePass (n : NativeCheck → Bool) : Bool :=
  {native_body}

/-- The descriptors in publish order carry the exact outcomes of their Rust identity encoders.
Resolved includes the ordered transition computation, closure check and successor encoding. -/
structure Observations where
  predecessorEncodes : Bool
  descriptors : List (Option Nat × Nat)
  resolved : Option Nat
  capacity : Bool
  transitions : Bool
  migration : Bool
  sccpVerifiers : Bool
  stranded : Option Nat
  support : Support
  native : NativeCheck → Bool
  /-- All three fallible activated-branch World writes return successfully. -/
  installs : Bool

/-- Check each encoded identity before inserting its descriptor in the fresh BTreeMap. -/
def collect (defs : Definitions) (previous : Option Nat) : List (Option Nat × Nat) → Option Publications
  | [] => some []
  | (encoded, descriptor) :: tail => do
    let id ← encoded
    if previous.any (fun prev => {guard(fields["order"])}) || (defs id).{convert("occupied", option)} then none
    else return (id, descriptor) :: (← collect defs (some id) tail)

structure Candidate where
  selection : Nat
  published : Publications

def apply (s : Store) (r : Record) (x : Observations) : Option Candidate := do
  if !x.predecessorEncodes || s.selection {convert("pred_op", equality)} r.changeSet.predecessor then none
  else
    let added ← collect s.definitions none x.descriptors
    let resolved ← x.resolved
    if resolved {convert("succ_op", equality)} r.changeSet.successor then none else return ⟨resolved, added⟩

def common (x : Observations) : Bool :=
  x.capacity && x.transitions && x.migration && x.sccpVerifiers && x.stranded.{convert("absence", option)}

/-- The callback returns true immediately for a missing definition. An encoding refusal
escapes the row before any of its writes. The supported case runs the native filter. -/
def filterRelease (x : Observations) (candidate : Option Candidate) : Option (Option Candidate) :=
  match candidate with
  | none => some none
  | some applied =>
    match x.support with
    | .refusal => none
    | .missing => some (if {convert("missing", boolean)} then some applied else none)
    | .supported => some (if nativePass x.native then some applied else none)

/-- Pointwise view of inserting every published key/value into runtime_definitions. -/
def insertAll (defs : Definitions) : Publications → Definitions
  | [] => defs
  | (id, d) :: tail => insertAll (fun k => if k = id then some d else defs k) tail

/-- A skipped row emits no event. The loop writes the new row and event with this worklist
key and block height. The activated event also names the proposed successor. -/
structure RowResult where
  outcome : Outcome
  record : Record
  store : Store
  event : Option (Outcome × Nat × Nat × Option Nat)

def runRow (b : Block) (id : Nat) (r : Record) (s : Store) (x : Observations) : Option RowResult := do
  if !due r b.height then return ⟨.skipped, r, s, none⟩
  let candidate := if ready b.verify b.digest b.committee id b.height b.nowMs r then
    (apply s r x).filter (fun _ => common x) else none
  let accepted ← filterRelease x candidate
  match accepted with
  | none =>
    return ⟨.lapsed, {{r with status := .{convert("failed_status", outcome)} b.height}}, s,
      some (.{convert("failed_event", outcome)}, id, b.height, none)⟩
  | some applied =>
    if !x.installs then none else
      return ⟨.activated, {{r with status := .{convert("passed_status", outcome)} b.height}},
        ⟨applied.selection, insertAll s.definitions applied.published⟩,
        some (.{convert("passed_event", outcome)}, id, b.height, some r.changeSet.successor)⟩

/-- A retrieved row in the due worklist's lexicographic (effective height, change ID) order.
The callback result is relative to the store left by the previous row. -/
structure Work where
  id : Nat
  record : Record
  observations : Store → Observations

def runRows (b : Block) (s : Store) : List Work → Option Store
  | [] => some s
  | w :: ws => do
    let row ← runRow b w.id w.record s (w.observations s)
    runRows b row.store ws

/-- Final release support is recomputed after all rows. Output and retirement are the
two remaining fallible operations on this staged World. -/
structure FinalChecks where
  support : Support
  output : Bool
  retirement : Bool

def canCommit (x : FinalChecks) : Bool :=
  x.support == .supported && x.output && x.retirement

def runBlock (catalogOk : Bool) (b : Block) (s : Store) (ws : List Work)
    (finish : Store → FinalChecks) : Option Store := do
  if !catalogOk then none else
    let t ← runRows b s ws
    if canCommit (finish t) then some t else none

/-- `check_attestation` under its production caller. Digest failure fails admission. -/
def admits (verify : Attestation → Bool) (digest : Option Nat) (committee : List Nat)
    (r : Record) (id : Nat) (a : Attestation) : Bool :=
  r.status == .scheduled && !{guard(wrong, "admission")} &&
    committee.contains a.validator && digest.any (fun d =>
      a.committee == d && countsFor a id r.changeSet.effective d && verify a)

/-- The result of slice::binary_search_by, with the production comparator on validator keys. -/
inductive Search | found (index : Nat) | vacant (index : Nat)

def recordAt (xs : List Attestation) (a : Attestation) : Search → List Attestation
  | .found i => xs.set i a
  | .vacant i => xs.insertIdx i a

structure Submission where
  records : Nat → Option Record
  event : Nat × Nat

/-- Submit against the exact signed ID, producing a row and event together. All failures
leave the transaction without a published attestation. -/
def submit (verify : Attestation → Bool) (digest : Option Nat) (s : State)
    (a : Attestation) (search : Search) : Option Submission := do
  let r ← s.records a.changeSet
  if r.status != .scheduled || !admits verify digest s.committee r a.changeSet a then none
  else return ⟨Iroha.Isi.Runtime.put s.records a.changeSet
    (some {{r with attestations := recordAt r.attestations a search}}), (a.changeSet, a.validator)⟩

end ParliamentUpgrade.ActivationRust
'''


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--check", action="store_true", help="compare the current translation (default)")
    mode.add_argument("--write", action="store_true", help="write the generated Lean source")
    args = parser.parse_args()
    result = generate()
    if args.write:
        OUTPUT.write_text(result)
    elif OUTPUT.read_text() != result:
        parser.exit(1, "ActivationRustSource.lean differs from the production Rust translation\n")
    print("Checked the Rust activation translation.")


if __name__ == "__main__":
    main()
