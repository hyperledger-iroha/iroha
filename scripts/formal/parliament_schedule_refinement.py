#!/usr/bin/env python3
"""Lower the production G3 schedule admission timeline, typed errors and eventual World write."""
import argparse
from pathlib import Path

from parliament_activation_rust import capture
from sumeragi_rust_source import _declaration, _source_code, read_body

ROOT = Path(__file__).resolve().parents[2]
OUTPUT = ROOT / "formal/lean/ParliamentUpgrade/ScheduleAdmissionRustSource.lean"
NATIVE = "crates/iroha_core/src/runtime/change_set/anonymous.rs"
CORE = "crates/iroha_core/src/runtime/change_set.rs"
CODEC = "crates/iroha_core/src/execution_attempt.rs"
CHECKED = "crates/iroha_data_model/src/runtime/lifecycle/checked.rs"

RULES = {
    "window_check": (CORE, None, 'pub(super) fn checked_support_window(', """
pub(super) fn checked_support_window(
    change: &ChangeSetV1,
    width: NonZeroU64,
) -> Result<NonZeroU64, Error> {
    change
        .effective_height
        .checked_add(width.get())
        .ok_or_else(|| {
            Error::InvariantViolation("the runtime support window exceeds the height range".into())
        })?;
    Ok(width)
}"""),
    "cutover": (CORE, None, 'fn spartan_cutover(', """
fn spartan_cutover(
    previous: &RootSelectionV1,
    applied: &AppliedChangeSet,
    published: &impl DefinitionLookup,
) -> bool {
    use iroha_data_model::{
        isi::kagemusha_wallet::KagemushaWalletLedgerV1, runtime::definition::ImplementationCodeV1,
    };

    let owner = |selection: &RootSelectionV1| {
        selection
            .bindings
            .iter()
            .find(|binding| binding.wire_id == KagemushaWalletLedgerV1::WIRE_ID)
            .map(|binding| binding.implementation)
    };
    let Some(next) = owner(&applied.selection) else {
        return false;
    };
    if owner(previous) == Some(next) {
        return false;
    }
    let Some(DefinitionDescriptorV1::Implementation(implementation)) = applied
        .published
        .get(&next)
        .or_else(|| published.definition(&next))
    else {
        return false;
    };
    matches!(
        &implementation.code,
        ImplementationCodeV1::Native { module, .. }
            if module == super::catalog::additions::KAGEMUSHA_SPARTAN.module
    )
}"""),
    "policy_owner": (NATIVE, None, 'pub(super) fn upgrade_policy(', """
pub(super) fn upgrade_policy(state: &StateTransaction<'_, '_>) -> Attempt<RuntimeUpgradePolicyV1> {
    let custom = state.world.parameters().custom();
    let notice: RuntimeUpgradePolicyV1 = policy(
        custom
            .get(RuntimeUpgradePolicyV1::parameter_id())
            .ok_or_else(|| invalid("the runtime upgrade policy is not committed"))?,
        RuntimeUpgradePolicyV1::MAX_PAYLOAD_BYTES,
    )?;
    notice.validate().map_err(invalid)?;
    Ok(notice)
}"""),
    "global": (NATIVE, None, 'pub(crate) fn require_global(', """
        pub(crate) fn require_global(state: &StateTransaction<'_, '_>) -> Attempt<()> {
            let scope = crate::sumeragi::lanes::routing::read_routing_root_scope(&*state.world)
                .map_err(ExecutionAttemptError::Deferred)?;
            if scope != Some(iroha_data_model::block::consensus::SumeragiRootScope::Global) {
                return Err(invalid(
                    "SORA Parliament runtime admission requires the authenticated global root",
                )
                .into());
            }
            Ok(())
        }"""),
    "identity": (NATIVE, None, 'fn id(', """
        fn id(change: &ChangeSetV1) -> Attempt<ChangeSetId> {
            checked_change_set_id_v1(change)
                .map_err(|original| canonical_decode_attempt_error(original, invalid))
        }"""),
    "codec": (NATIVE, None, 'fn codec<T>(', """
        fn codec<T>(operation: impl FnOnce() -> Result<T, norito::Error>) -> Attempt<T> {
            norito::core::classify_decode_attempt(operation)
                .map_err(|original| canonical_decode_attempt_error(original, invalid))
        }"""),
    "checked": (NATIVE, None, 'fn apply_checked(', """
        fn apply_checked(
            change: &ChangeSetV1,
            predecessor: &RootSelectionV1,
            lookup: &impl DefinitionLookup,
        ) -> Attempt<AppliedChangeSet> {
            change
                .apply_checked_v1(predecessor, lookup)
                .map_err(|error| match error {
                    CheckedChangeSetErrorV1::Rejected(reason) => {
                        ExecutionAttemptError::Rejected(invalid(reason))
                    }
                    CheckedChangeSetErrorV1::Codec(original) => {
                        canonical_decode_attempt_error(original, invalid)
                    }
                })
        }"""),
    "transition": (NATIVE, None, 'fn transition(', """
        fn transition(
            change: &ChangeSetV1,
            current: &RootSelectionV1,
            previous: &RootSelectionV1,
            applied: &AppliedChangeSet,
            published: &impl DefinitionLookup,
        ) -> Attempt<()> {
            struct Added<'a, L> {
                base: &'a L,
                added: &'a BTreeMap<DefinitionId, DefinitionDescriptorV1>,
            }
            impl<L: DefinitionLookup> DefinitionLookup for Added<'_, L> {
                fn definition(&self, id: &DefinitionId) -> Option<&DefinitionDescriptorV1> {
                    self.added.get(id).or_else(|| self.base.definition(id))
                }
            }
            crate::runtime::catalog::ivm_c10::validate_transition(previous, &applied.selection)
                .map_err(invalid)?;
            crate::runtime::keyed_state::checked::validate(
                previous,
                &applied.selection,
                &Added {
                    base: published,
                    added: &applied.published,
                },
            )
            .map_err(|error| match error {
                ExecutionAttemptError::Deferred(original) => ExecutionAttemptError::Deferred(original),
                ExecutionAttemptError::Rejected(reason) => ExecutionAttemptError::Rejected(invalid(reason)),
            })?;
            check_transition_support_after_keyed(change, current, previous, applied, published)?;
            Ok(())
        }"""),
    "admit": (NATIVE, None, 'fn admit(', """
        fn admit(
            change: &ChangeSetV1,
            notice: RuntimeNoticeV1,
            state: &StateTransaction<'_, '_>,
        ) -> Attempt<(ChangeSetId, bool)> {
            if change.network != state.network_id || change.root != RootScopeV1::Universal {
                return Err(invalid("runtime proposal names another network or non-universal root").into());
            }
            if change.effective_height
                $notice_cmp:tt state
                    ._curr_block
                    .height()
                    .get()
                    .saturating_add(notice.blocks)
            {
                return Err(invalid("runtime change set takes effect before its required notice").into());
            }
            let identity = id(change)?;
            let due = |record: &ChangeSetRecordV1| {
                record.status $scheduled:tt ChangeSetStatusV1::Scheduled
                    && record.change_set.effective_height $earlier:tt change.effective_height
            };
            let count = state
                .world
                .runtime_change_sets
                .iter()
                .filter(|(_, record)| due(record))
                .count();
            let mut records = codec(|| {
                let bytes = count
                    .checked_mul(core::mem::size_of::<(&ChangeSetId, &ChangeSetRecordV1)>())
                    .ok_or(norito::Error::LengthMismatch)?;
                norito::core::reserve_decode_allocation(bytes)?;
                let mut records = Vec::new();
                records
                    .try_reserve_exact(count)
                    .map_err(|_| norito::Error::AllocationFailed {
                        bytes: u64::try_from(bytes).unwrap_or(u64::MAX),
                    })?;
                Ok(records)
            })?;
            records.extend(
                state
                    .world
                    .runtime_change_sets
                    .iter()
                    .filter(|(_, record)| due(record)),
            );
            records.sort_unstable_by_key(|(id, record)| (record.change_set.effective_height, **id));
            let current = state.world.runtime_selection.canonical();
            let mut meets = current.clone();
            let mut staged = BTreeMap::new();
            let published = PublishedDefinitions(&state.world.runtime_definitions);
            for (_, record) in records {
                let lookup = Staged {
                    published: &published,
                    added: &staged,
                };
                let applied = apply_checked(&record.change_set, &meets, &lookup)?;
                transition(&record.change_set, current, &meets, &applied, &lookup)?;
                staged.extend(applied.published);
                meets = applied.selection;
            }
            let lookup = Staged {
                published: &published,
                added: &staged,
            };
            let applied = apply_checked(change, &meets, &lookup)?;
            transition(change, current, &meets, &applied, &lookup)?;
            if crate::runtime::ironwood::enabled_with_definitions(&meets, &lookup) {
                let target = Staged {
                    published: &published,
                    added: &staged,
                };
                struct Added<'a, L> {
                    base: L,
                    added: &'a BTreeMap<DefinitionId, DefinitionDescriptorV1>,
                }
                impl<L: DefinitionLookup> DefinitionLookup for Added<'_, L> {
                    fn definition(&self, id: &DefinitionId) -> Option<&DefinitionDescriptorV1> {
                        self.added.get(id).or_else(|| self.base.definition(id))
                    }
                }
                crate::runtime::ironwood::validate_admitted_successor(
                    &applied.selection,
                    &Added {
                        base: target,
                        added: &applied.published,
                    },
                )
                .map_err(invalid)?;
            }
            Ok((identity, spartan_cutover(&meets, &applied, &lookup)))
        }"""),
    "enact": (NATIVE, None, 'pub(crate) fn enact(', """
        pub(crate) fn enact(
            state: &mut StateTransaction<'_, '_>,
            proposal: &RuntimeUpgradeProposal,
        ) -> Attempt<()> {
            use iroha_data_model::events::data::runtime_upgrade::{
                RuntimeUpgradeCanceled, RuntimeUpgradeEvent, RuntimeUpgradeScheduled,
            };
            require_global(state)?;
            let height = state._curr_block.height().get();
            let now_ms = block_ms(state);
            let event = match &proposal.action {
                RuntimeUpgradeActionV1::Schedule(change) => {
                    let (id, spartan) = admit(
                        change,
                        RuntimeNoticeV1 {
                            blocks: $blocks:literal,
                            ..proposal.notice
                        },
                        state,
                    )?;
                    let support_window_blocks = checked_support_window(
                        change,
                        if spartan {
                            NonZeroU64::MIN
                        } else {
                            upgrade_policy(state)?.support_window_blocks
                        },
                    )?;
                    if state.world.runtime_change_sets.get(&id).$used:ident() {
                        return Err(invalid("change set already recorded").into());
                    }
                    state.world.runtime_change_sets.insert(
                        id,
                        ChangeSetRecordV1 {
                            change_set: change.clone(),
                            status: ChangeSetStatusV1::Scheduled,
                            proposed_ms: proposal.proposed_ms,
                            approved_height: height,
                            approved_ms: now_ms,
                            notice: proposal.notice,
                            support_window_blocks,
                            attestations: Vec::new(),
                        },
                    );
                    crate::runtime::containment::record_review(&mut state.world, id, change, height);
                    RuntimeUpgradeEvent::Scheduled(RuntimeUpgradeScheduled {
                        id,
                        effective_height: change.effective_height,
                    })
                }
                RuntimeUpgradeActionV1::Cancel(id) => {
                    let mut record = scheduled(state, id)?;
                    record.status = ChangeSetStatusV1::Cancelled(height);
                    state.world.runtime_change_sets.insert(*id, record);
                    RuntimeUpgradeEvent::Canceled(RuntimeUpgradeCanceled { id: *id, height })
                }
            };
            state.world.emit_events(core::iter::once(event));
            Ok(())
        }"""),
    "error_class": (CODEC, None, 'pub(crate) fn canonical_decode_attempt_error<E>(', """
        pub(crate) fn canonical_decode_attempt_error<E>(
            error: norito::core::DecodeAttemptError,
            rejected: impl FnOnce(norito::core::DecodeAttemptError) -> E,
        ) -> ExecutionAttemptError<E> {
            match canonical_decode_deferral(&error) {
                Some(original) => ExecutionAttemptError::Deferred(original),
                None => ExecutionAttemptError::Rejected(rejected(error)),
            }
        }"""),
    "decode_deferral": (CODEC, None, 'pub(crate) fn canonical_decode_deferral(', """
        pub(crate) fn canonical_decode_deferral(
            error: &norito::core::DecodeAttemptError,
        ) -> Option<ExecutionDeferred> {
            classify_canonical_decode_deferral(error, crypto_public_key_decode_deferred)
        }"""),
    "classify": (CODEC, None, 'fn classify_canonical_decode_deferral(', """
        fn classify_canonical_decode_deferral(
            error: &norito::core::DecodeAttemptError,
            key_parser_unavailable: impl FnOnce(&norito::Error) -> Option<ExecutionDeferred>,
        ) -> Option<ExecutionDeferred> {
            if cfg!(all(test, sumeragi_core_mutation = "HC32")) {
                return None;
            }
            error.local_refusal().map(Into::into)
                .or_else(|| key_parser_unavailable(error.error()))
        }"""),
    "missing_parser": (CODEC, None, '#[must_use] pub fn crypto_public_key_decode_deferred(', """
        #[must_use]
        pub fn crypto_public_key_decode_deferred(error: &norito::Error) -> Option<ExecutionDeferred> {
            iroha_crypto::UnsupportedImplementation::from_public_key_decode_error(error)
                .map(|original| ExecutionDeferral::CryptoImplementationUnavailable(original).into())
        }"""),
    "parser_error": ("crates/iroha_crypto/src/implementation.rs", "UnsupportedImplementation",
                     '#[must_use] pub fn from_public_key_decode_error(', """
        #[must_use]
        pub fn from_public_key_decode_error(error: &norito::Error) -> Option<Self> {
            let norito::Error::UnsupportedFeature(name) = error else {
                return None;
            };
            let algorithm = Algorithm::ALL
                .iter()
                .copied()
                .find(|algorithm| algorithm.as_static_str() == *name)?;
            algorithm
                .require_implementation(CryptoOperation::ParsePublicKey)
                .err()
        }"""),
    "native": (CORE, None, 'fn check_transition_support_after_keyed(', """
        fn check_transition_support_after_keyed(
            change_set: &ChangeSetV1,
            committed: &RootSelectionV1,
            previous: &RootSelectionV1,
            applied: &AppliedChangeSet,
            published: &impl DefinitionLookup,
        ) -> Result<(), Error> {

                $(#[doc = $_doc:literal])*
            struct WithPublished<'a, L> {
                published: &'a L,
                added: &'a BTreeMap<DefinitionId, DefinitionDescriptorV1>,
            }
            impl<L: DefinitionLookup> DefinitionLookup for WithPublished<'_, L> {
                fn definition(&self, id: &DefinitionId) -> Option<&DefinitionDescriptorV1> {
                    self.added.get(id).or_else(|| self.published.definition(id))
                }
            }
            if change_set.transitions.iter().any(|transition| {
                matches!(
                    transition,
                    SelectionTransitionV1::RetainCompletion(_)
                        | SelectionTransitionV1::ReleaseCompletion(_)
                )
            }) {
                return Err(Error::InvariantViolation(
                    $unsupported:literal
                        .into(),
                ));
            }
            let identity_cutover = super::ironwood::supports_identity_cutover(
                previous,
                &applied.selection,
                published,
                &applied.published,
            );
            match super::migration::unsupported_transition(
                change_set,
                identity_cutover,
                committed,
                previous,
                &applied.selection,
                &WithPublished {
                    published,
                    added: &applied.published,
                },
            ) {
                Some(reason) => Err(Error::InvariantViolation(reason.into())),
                None => Ok(()),
            }
        }"""),
    "staged": (CORE, None, "impl<S> DefinitionLookup for Staged<'_, '_, S>", """
        impl<S> DefinitionLookup for Staged<'_, '_, S>
        where
            S: StorageReadOnly<DefinitionId, DefinitionDescriptorV1>,
        {
            fn definition(&self, id: &DefinitionId) -> Option<&DefinitionDescriptorV1> {
                self.added.get(id).or_else(|| self.published.definition(id))
            }
        }"""),
    "engine": (CHECKED, 'ChangeSetV1', 'pub fn apply_checked_v1(', """
        pub fn apply_checked_v1(
                &self,
                predecessor: &RootSelectionV1,
                published: &impl DefinitionLookup,
            ) -> Result<AppliedChangeSet, CheckedChangeSetErrorV1> {
                let original = RefCell::new(None);
                let retain = |error| {
                    *original.borrow_mut() = Some(error);
                    ChangeSetError::Encoding("original refusal retained by checked lifecycle owner".into())
                };
                let result = self.apply_with_identities(
                    predecessor,
                    published,
                    |selection| checked_selection_id_v1(selection).map_err(&retain),
                    |definition| {
                        definition.validate()?;
                        super::super::carrier::carrier_definition_id_v1(definition).map_err(&retain)
                    },
                    |change, previous| {
                        if !change.transitions.iter().any(|step| {
                            *step
                                == SelectionTransitionV1::SetCommitmentProfile(
                                    super::super::keyed_state::profile_id(),
                                )
                        }) {
                            return Ok(false);
                        }
                        let mut storage: Vec<_> = change
                            .transitions
                            .iter()
                            .filter_map(|step| match step {
                                SelectionTransitionV1::InstallStorage(id) => Some(*id),
                                _ => None,
                            })
                            .collect();
                        storage.sort_unstable();
                        if storage.is_empty() {
                            return Ok(false);
                        }
                        super::super::carrier::carrier_definition_id_v1(
                            &super::super::keyed_state::adoption_kernel(&storage),
                        )
                        .map(|id| id == previous)
                        .map_err(&retain)
                    },
                );
                match original.into_inner() {
                    Some(error) => Err(CheckedChangeSetErrorV1::Codec(error)),
                    None => result.map_err(CheckedChangeSetErrorV1::Rejected),
                }
            }"""),
}


def sources():
    _declaration(_source_code((ROOT / CORE).read_text()), "pub(crate) mod anonymous;", None, CORE)
    return {name: read_body(source, _source_code(source), decl, owner, path)
            for name, (path, owner, decl, _) in RULES.items() for source in [(ROOT / path).read_text()]}


def generate(items=None):
    items = sources() if items is None else items
    result = capture({k: (rule[3], items[k]) for k, rule in RULES.items()})
    compare = {"<": "<", "<=": "≤", ">": ">", ">=": "≥"}
    equality = {"==": "==", "!=": "!="}
    option = {"is_some": "isSome", "is_none": "isNone"}
    anchors = "\n".join(f"-- Rust: {path}::{decl.removeprefix('#[must_use] ')}"
                        for path, _, decl, _ in RULES.values())
    blocks = int(result["blocks"])
    integer = f"({blocks} : Nat)"
    return f'''import ParliamentUpgrade.G3Rust
import ParliamentUpgrade.ActivationRust

/-! Generated from G3's actual schedule admission, staged native transition validation
and row/event writes. An identity on successful encoding projects to the ID of its
canonical bytes. The private failure projection preserves a captured resource refusal first,
then a missing parser for a recognized public-key algorithm. Other failures reject. -/
{anchors}

namespace ParliamentUpgrade.ScheduleAdmission
open Iroha.Isi.Runtime (satAdd)
open Iroha.Isi.Runtime.ChangeSets
open Upgrade (Definitions Publications Store)
open Enactment (Context Anchor)

inductive Fault | reject | localRefusal (original : Nat) deriving DecidableEq
abbrev Attempt := Except Fault

structure Applied where
  selection : Nat
  published : Publications

abbrev Row := Nat × Record

structure Host where
  records : List Row
  current : Store
  /-- Committed policy read at enactment, including the original lookup refusal. -/
  policyWindow : Attempt Nat
  /-- Checked canonical change ID, or its original semantic/local error. -/
  identify : ChangeSet → Attempt Unit
  pointerMax : Nat
  pairBytes : Nat
  reserveDecode : Nat → Attempt Unit
  reserveVec : Nat → Nat → Attempt Unit
  /-- `apply_checked_v1`: ordered descriptors/transitions, closure and identities. -/
  checked : ChangeSet → Store → Attempt Applied
  c10 : Nat → Nat → Bool
  keyed : Nat → Nat → Definitions → Attempt Unit
  completionTransition : ChangeSet → Bool
  identityCutover : Nat → Nat → Definitions → Publications → Bool
  migrationSupported : ChangeSet → Bool → Nat → Nat → Nat → Definitions → Bool
  ironwoodEnabled : Store → Bool
  ironwoodValid : Nat → Definitions → Bool

def afterApply (prev : Store) (a : Applied) : Store :=
  ⟨a.selection, ActivationRust.insertAll prev.definitions a.published⟩

/-- `if rejected {{ return Err(invalid(...).into()); }}` in the native admission owner. -/
def guardOk (rejected : Bool) : Attempt Unit := if rejected then .error .reject else .ok ()

def transition (h : Host) (cs : ChangeSet) (prev : Store) (a : Applied) : Attempt Unit := do
  guardOk (!h.c10 prev.selection a.selection)
  let next := afterApply prev a
  h.keyed prev.selection a.selection next.definitions
  guardOk (h.completionTransition cs)
  let identity := h.identityCutover prev.selection a.selection prev.definitions a.published
  guardOk (!h.migrationSupported cs identity h.current.selection prev.selection a.selection next.definitions)
  return ()

def due (cs : ChangeSet) (r : Record) : Bool :=
  r.status {equality[result["scheduled"]]} .scheduled && decide (r.changeSet.effective {compare[result["earlier"]]} cs.effective)

def order (l r : Row) : Bool :=
  decide (l.2.changeSet.effective < r.2.changeSet.effective ∨
    l.2.changeSet.effective = r.2.changeSet.effective ∧ l.1 ≤ r.1)

def timeline (h : Host) (cs : ChangeSet) : List Row :=
  ((h.records.filter (fun row => due cs row.2)).mergeSort order)

def step (h : Host) (prev : Store) (cs : ChangeSet) : Attempt Store := do
  let a ← h.checked cs prev
  transition h cs prev a
  return afterApply prev a

def replay (h : Host) (prev : Store) : List Row → Attempt Store
  | [] => .ok prev
  | row :: rest => do
    let next ← step h prev row.2.changeSet
    replay h next rest

/-- `Staged` overlays the prior successful rows, then `Added` overlays the proposed row.
A verified final step is used only as an admission witness. Its selection stays uninstalled. -/
def readWindow (h : Host) (cs : ChangeSet) : Attempt Nat :=
  if cs.spartan then .ok 1 else h.policyWindow

/-- The value is installed only on a successful checked read. -/
def projectedWindow (h : Host) (cs : ChangeSet) : Nat :=
  (readWindow h cs).toOption.getD 0

def check (h : Host) (cs : ChangeSet) : Attempt Unit := do
  h.identify cs
  let rows := timeline h cs
  let bytes := rows.length * h.pairBytes
  guardOk (bytes > h.pointerMax)
  h.reserveDecode bytes
  h.reserveVec rows.length bytes
  let meets ← replay h h.current rows
  let next ← step h meets cs
  guardOk (h.ironwoodEnabled meets && !h.ironwoodValid next.selection next.definitions)
  let width ← readWindow h cs
  guardOk (!validWindow cs.effective width)

def envelope (c : Context) (cs : ChangeSet) : Bool :=
  !(cs.network != c.network || cs.root != .universal) &&
  !decide (cs.effective {compare[result["notice_cmp"]]} satAdd c.atPass.height {integer})

/-- The ordered model of World table entries is finite and uniquely keyed. -/
def findRow (h : Host) (id : Nat) : Option Record :=
  (h.records.find? (fun row => row.1 == id)).map Prod.snd

structure Scheduled where
  id : Nat
  record : Record
  review : Nat × ChangeSet × Nat
  event : Nat × Nat

/-- Global scope decoding happens before the schedule branch. A new row stores the frozen
proposal notice, while `envelope` uses the Rust enactment's one-block minimum. -/
def schedule (h : Host) (scope : Attempt Bool) (c : Context) (cs : ChangeSet)
    (proposed : Nat) (notice : Notice) : Attempt Scheduled := do
  guardOk (!(← scope))
  guardOk (!envelope c cs)
  check h cs
  guardOk ((findRow h cs.id).{option[result["used"]]})
  return ⟨cs.id, ⟨cs, .scheduled, proposed, c.atPass.height, c.atPass.time, notice, projectedWindow h cs, []⟩,
    (cs.id, cs, c.atPass.height), (cs.id, cs.effective)⟩

end ParliamentUpgrade.ScheduleAdmission
'''


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--check", action="store_true")
    mode.add_argument("--write", action="store_true")
    args = parser.parse_args()
    output = generate()
    if args.write:
        OUTPUT.write_text(output)
    elif output != OUTPUT.read_text():
        parser.exit(1, "ScheduleAdmissionRustSource.lean differs from Rust admission\n")
    print("Checked G3 runtime schedule admission.")


if __name__ == "__main__":
    main()
