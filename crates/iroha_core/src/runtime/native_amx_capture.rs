//! Selected native AMX captures, shared-tracker cohorts and automatic deadline custody.

mod funding;

use iroha_allocation::{AllocationBudget, ChargedBuffer};
use iroha_crypto::Hash;
use iroha_data_model::{
    isi::{
        InstructionBox, error::InstructionExecutionError as InstructionError, sumeragi_amx::*,
        wire_id_of,
    },
    runtime::{
        definition::{DefinitionId, DefinitionLookup, RootSelectionV1, SelectionId},
        native_amx::{
            NativeAmxCaptureV1 as Record, NativeAmxKindV1 as Kind, SERVICE, SERVICE_CLOSURE,
        },
        obligation::{CompletionCaptureV1, ObligationError, ObligationId},
    },
    sumeragi_amx::{AmxGlobalEntryV1, AmxRecordV1, AmxVoteV1, NativeAmxParticipantStateV1},
};
use mv::storage::StorageReadOnly as _;

use super::{change_set::PublishedDefinitions, execution::NativeExecution, obligations::Step};
use crate::state::{StateBlock, StateTransaction, WorldReadOnly, WorldTransaction};

/// Keep the original AMX resource refusal through execution, activation and retirement.
#[derive(Debug, thiserror::Error)]
pub(crate) enum Error {
    /// A protocol invariant or selected-context mismatch.
    #[error(transparent)]
    Rejected(InstructionError),
    /// The original proof/codec error, including retained local resource custody.
    #[error(transparent)]
    Amx(iroha_data_model::sumeragi_amx::AmxError),
    /// Local pool or physical allocator refusal while materializing a native context.
    #[error(transparent)]
    Graph(#[from] crate::sumeragi::amx::NativeAmxAdmissionError),
}

impl From<ObligationError> for Error {
    fn from(error: ObligationError) -> Self {
        refused(error)
    }
}
impl Error {
    /// Only a completed protocol check can supply an activation or retirement verdict.
    fn protocol_failure(self) -> Result<Self, crate::state::StateStorageAdmissionError> {
        match self {
            Self::Graph(original) => Err(crate::state::StateStorageAdmissionError::NativeAmx(
                original,
            )),
            Self::Amx(error) => match crate::sumeragi::amx::classified_decode_refusal(&error) {
                Some(original) => Err(crate::state::StateStorageAdmissionError::AmxDecode(
                    original,
                )),
                None => Ok(Self::Amx(error)),
            },
            invalid => Ok(invalid),
        }
    }

    fn into_instruction(self, tx: &mut StateTransaction<'_, '_>) -> InstructionError {
        match self {
            Self::Rejected(error) => error,
            Self::Amx(error) => crate::sumeragi::amx::amx_error(&error, tx),
            Self::Graph(error) => {
                let failure = InstructionError::InvariantViolation(error.to_string().into());
                tx.arm_local_storage_refusal(crate::state::StateStorageAdmissionError::NativeAmx(
                    error,
                ));
                failure
            }
        }
    }
}

fn refused(reason: impl core::fmt::Display) -> Error {
    Error::Rejected(InstructionError::InvariantViolation(
        format!("native AMX capture: {reason}").into(),
    ))
}

/// Whether the exact compiled native AMX service owns this root's execution.
pub(crate) fn enabled(selection: &RootSelectionV1) -> Result<bool, String> {
    // Only the release constant is immutable. Resolve the selected profile on every call.
    static REFERENCE: std::sync::LazyLock<[u8; 32]> =
        std::sync::LazyLock::new(|| Hash::new(SERVICE_CLOSURE).into());
    super::release_catalog()
        .map_err(|error| error.to_string())?
        .service_enabled(selection.services_profile, SERVICE, *REFERENCE)
        .map_err(|error| error.to_string())
}

fn hash_canonical(domain: &[u8], value: &impl norito::NoritoSerialize) -> Result<[u8; 32], Error> {
    norito::core::classify_decode_attempt(|| {
        let mut codec = None;
        let hash = Hash::new_from_writer(|writer| {
            writer.write_all(domain)?;
            norito::core::write_canonical_to_writer(value, writer).map_err(|cause| {
                codec = Some(cause);
                std::io::Error::from(std::io::ErrorKind::Other)
            })
        });
        if let Some(cause) = codec {
            return Err(cause);
        }
        hash.map(Into::into).map_err(norito::Error::Io)
    })
    .map_err(codec_error)
}

fn codec_error(error: norito::core::DecodeAttemptError) -> Error {
    if error.kind() != norito::core::DecodeAttemptErrorKind::Invalid {
        Error::Amx(iroha_data_model::sumeragi_amx::AmxError::Resource(error))
    } else {
        refused(error)
    }
}

fn identity(kind: Kind, tx: [u8; 32]) -> Result<ObligationId, Error> {
    hash_canonical(b"iroha:runtime:native-amx-capture-id:v1\0", &(kind, tx)).map(ObligationId)
}

fn digest(value: &impl norito::NoritoSerialize) -> Result<[u8; 32], Error> {
    hash_canonical(b"iroha:runtime:native-amx-opening:v1\0", value)
}

// The original opening is the canonical five-field tuple below. Its bounded
// participant projections fit on the stack, and the Begin payload is borrowed.
type OpeningParticipant = (
    iroha_model_base::topology::DataSpaceId,
    [u8; 32],
    iroha_data_model::NetworkId,
    iroha_data_model::sumeragi_finality::CertifiedResultScope,
);
type OpeningFields = (
    iroha_data_model::sumeragi_amx::AmxBeginV1,
    u64,
    u64,
    u64,
    Vec<OpeningParticipant>,
);
struct Participants(
    arrayvec::ArrayVec<
        OpeningParticipant,
        { iroha_data_model::sumeragi_amx::MAX_AMX_PARTICIPANTS },
    >,
);
impl norito::core::SerializePayload for Participants {
    fn serialize(&self, writer: &mut norito::core::Encoder<'_>) -> Result<(), norito::Error> {
        norito::core::write_element_slice(writer, &self.0)
    }
    fn encoded_len_hint(&self) -> Option<usize> {
        norito::core::sequence_encoded_len_hint(self.0.iter())
    }
    fn encoded_len_exact(&self) -> Option<usize> {
        norito::core::sequence_encoded_len_exact(self.0.iter())
    }
}

struct Opening<'a>(&'a AmxGlobalEntryV1, Participants);
impl norito::NoritoSchema for Opening<'_> {
    fn nominal_name() -> String {
        <OpeningFields as norito::NoritoSchema>::nominal_name()
    }
    fn frame_name() -> String {
        <OpeningFields as norito::NoritoSchema>::frame_name()
    }
}
impl norito::core::SerializePayload for Opening<'_> {
    fn serialize(&self, writer: &mut norito::core::Encoder<'_>) -> Result<(), norito::Error> {
        (
            norito::core::PayloadRef(&self.0.begin),
            self.0.begun_at,
            self.0.begun_time_ms,
            self.0.original_cadence_ms,
            norito::core::PayloadRef(&self.1),
        )
            .serialize(writer)
    }
}

fn global_opening(world: &impl WorldReadOnly, entry: &AmxGlobalEntryV1) -> Result<[u8; 32], Error> {
    let mut participants = Participants(arrayvec::ArrayVec::new());
    for id in &entry.begin.participants {
        let tracker = &world
            .sumeragi_amx()
            .dataspace(*id)
            .ok_or_else(|| refused("original participant tracker is absent"))?
            .tracker;
        participants
            .0
            .try_push((
                *id,
                tracker.instance,
                tracker.current.network_id,
                tracker.result_scope,
            ))
            .map_err(|_| refused("too many AMX opening participants"))?;
    }
    digest(&Opening(entry, participants))
}

fn participant_opening(
    source: &NativeAmxParticipantStateV1,
    tx: &[u8; 32],
) -> Result<[u8; 32], Error> {
    let entry = source
        .participant
        .entry(tx)
        .ok_or_else(|| refused("Yes vote is absent"))?;
    let escrow = source
        .escrows
        .binary_search_by_key(tx, |row| row.tx)
        .ok()
        .and_then(|slot| source.escrows.get(slot))
        .ok_or_else(|| refused("Yes custody is absent"))?;
    if entry.settled.is_some()
        || escrow.settled.is_some()
        || entry.vote != AmxVoteV1::Yes(escrow.effects_hash)
        || escrow.custody != source.custody
        || iroha_data_model::sumeragi_amx::native_transfer_effects_hash(&escrow.leg)
            .map_err(Error::Amx)?
            != escrow.effects_hash
    {
        return Err(refused(
            "Yes vote and exact original monetary custody disagree",
        ));
    }
    digest(&(
        source.participant.dataspace,
        source.participant.global.instance,
        source.participant.global.current.network_id,
        (
            Hash::new(&source.global_genesis),
            Hash::new(&source.global_successor),
            Hash::new(&source.global_chain_label),
        ),
        *tx,
        escrow.effects_hash,
        escrow.custody.clone(),
        entry.begun_at,
        entry.begun_time_ms,
        entry.deadline,
        entry.expires_at_ms,
    ))
}

fn wires(kind: Kind) -> arrayvec::ArrayVec<&'static str, 4> {
    let mut values = arrayvec::ArrayVec::new();
    let registered = |wire: Option<&'static str>| wire.expect("AMX wire is registered");
    match kind {
        Kind::GlobalDecision => values.extend(
            [
                wire_id_of::<BeginAmxV1>(),
                wire_id_of::<RelayAmxPreparedV1>(),
                wire_id_of::<ExpireAmxV1>(),
                wire_id_of::<RelayAmxHandoffV1>(),
            ]
            .map(registered),
        ),
        Kind::ParticipantSettlement(_) => values.extend(
            [
                wire_id_of::<PrepareAmxV1>(),
                wire_id_of::<SettleAmxV1>(),
                wire_id_of::<RelayGlobalAmxHandoffV1>(),
            ]
            .map(registered),
        ),
    }
    values.sort_unstable();
    values
}

/// Capture new work in the execution pool. A refusal there is [`Error::Graph`], never a
/// rejection of the work.
fn capture_native(
    canonical: &RootSelectionV1,
    definitions: &impl DefinitionLookup,
    terminal: &[&str],
    height: u64,
    budget: &AllocationBudget,
) -> Result<funding::Captured, Error> {
    funding::capture(canonical, definitions, terminal, height, budget)
}

#[cfg(test)]
mod capture_tests {
    use super::*;
    use iroha_data_model::runtime::definition::{
        DefinitionDescriptorV1, HostProfileDescriptorV1, RestrictionEntryV1, RestrictionV1,
    };

    /// Capture at height 50 in a pool of its own, which must get every charge back.
    fn captured(
        selection: &RootSelectionV1,
        definitions: &impl DefinitionLookup,
        terminal: &[&str],
    ) -> Result<CompletionCaptureV1, Error> {
        let pool = AllocationBudget::new(64 << 20);
        let outcome = capture_native(selection, definitions, terminal, 50, &pool)
            .map(|captured| captured.capture);
        assert_eq!(pool.reserved_bytes(), 0);
        outcome
    }

    /// The refusal of a pool that can never admit the request it was asked for.
    fn is_oversized(error: &Error) -> bool {
        matches!(
            error,
            Error::Graph(crate::sumeragi::amx::NativeAmxAdmissionError::Admission(
                iroha_allocation::AllocationRefusal::ExceedsLimit { .. }
            ))
        )
    }

    #[test]
    fn native_amx_capture_charges_its_walk_and_exact_layouts_and_releases_both() {
        use iroha_allocation::AllocationCharge;
        use std::mem::{size_of, size_of_val};
        let catalog = crate::runtime::release_catalog().unwrap();
        let (selection, definitions) = (&catalog.baseline, &catalog.definitions);
        for kind in [
            Kind::GlobalDecision,
            Kind::ParticipantSettlement(iroha_model_base::topology::DataSpaceId::new(7)),
        ] {
            let terminal = wires(kind);
            let pool = AllocationBudget::new(0);
            let error = capture_native(selection, definitions, &terminal, 50, &pool).unwrap_err();
            assert!(is_oversized(&error), "{error:?}");
            assert_eq!(pool.reserved_bytes(), 0);
            pool.set_limit_bytes(64 << 20);
            let captured = capture_native(selection, definitions, &terminal, 50, &pool).unwrap();
            let capture = &captured.capture;
            assert_eq!(
                capture,
                &CompletionCaptureV1::capture_native(selection, definitions, &terminal, 50)
                    .unwrap()
            );
            let bindings = || capture.terminal.iter().chain(&capture.nested);
            assert_eq!(
                pool.reserved_bytes(),
                size_of_val(capture.host_profiles.as_slice())
                    + size_of_val(capture.terminal.as_slice())
                    + size_of_val(capture.nested.as_slice())
                    + bindings().map(|bound| bound.wire_id.len()).sum::<usize>()
                    + (3 + bindings().count()) * size_of::<AllocationCharge>()
            );
            assert!(pool.peak_reserved_bytes() > pool.reserved_bytes());
            // One byte less than the peak refuses one of the later layouts instead.
            let peak = pool.peak_reserved_bytes();
            drop(captured);
            assert_eq!(pool.reserved_bytes(), 0);
            pool.set_limit_bytes(peak - 1);
            assert!(matches!(
                capture_native(selection, definitions, &terminal, 50, &pool),
                Err(Error::Graph(_))
            ));
            assert_eq!(pool.reserved_bytes(), 0);
        }
    }

    #[test]
    fn native_amx_closure_check_refuses_locally_and_then_matches_the_ordinary_answer() {
        let catalog = crate::runtime::release_catalog().unwrap();
        let (selection, definitions) = (&catalog.baseline, &catalog.definitions);
        let capture = captured(selection, definitions, &wires(Kind::GlobalDecision)).unwrap();
        let mut disabled = selection.clone();
        disabled.restrictions.push(RestrictionEntryV1 {
            definition: capture.terminal[0].implementation,
            restriction: RestrictionV1::Disabled(50),
        });
        disabled.restrictions.sort_by_key(|entry| entry.definition);
        let pool = AllocationBudget::new(0);
        for (successor, broken) in [(selection, false), (&disabled, true)] {
            let check = || funding::broken_by(&capture, selection, successor, definitions, &pool);
            pool.set_limit_bytes(0);
            let error = check().unwrap_err();
            assert!(is_oversized(&error), "{error:?}");
            assert!(matches!(
                error.protocol_failure(),
                Err(crate::state::StateStorageAdmissionError::NativeAmx(_))
            ));
            assert_eq!(pool.reserved_bytes(), 0);
            pool.set_limit_bytes(64 << 20);
            let reason = check().unwrap();
            assert_eq!(reason.is_some(), broken);
            assert_eq!(
                reason,
                capture
                    .broken_by(selection, successor, definitions)
                    .unwrap()
            );
            assert_eq!(pool.reserved_bytes(), 0);
        }
    }

    #[test]
    fn native_amx_borrowed_opening_matches_the_full_canonical_tuple() {
        use iroha_model_base::topology::DataSpaceId;
        let network = iroha_data_model::NetworkId::from_genesis_hash(
            iroha_crypto::HashOf::from_untyped_unchecked(Hash::new(b"AMX opening")),
        );
        let mut rows = Participants(arrayvec::ArrayVec::new());
        for index in 0..iroha_data_model::sumeragi_amx::MAX_AMX_PARTICIPANTS {
            rows.0.push((
                DataSpaceId::new(u64::try_from(index).unwrap() + 1),
                [u8::try_from(index).unwrap(); 32],
                network,
                iroha_data_model::sumeragi_finality::CertifiedResultScope::NonGlobal,
            ));
        }
        let entry = AmxGlobalEntryV1 {
            begin: iroha_data_model::sumeragi_amx::AmxBeginV1 {
                tx: [45; 32],
                participants: rows.0.iter().map(|row| row.0).collect(),
                deadline: 50,
                expires_at_ms: 104_000,
            },
            begun_at: 2,
            begun_time_ms: 1_000,
            original_cadence_ms: 2_000,
            yes: Vec::new(),
            decided: None,
        };
        let owned: OpeningFields = (
            entry.begin.clone(),
            entry.begun_at,
            entry.begun_time_ms,
            entry.original_cadence_ms,
            rows.0.to_vec(),
        );
        let borrowed = Opening(&entry, rows);
        assert_eq!(
            norito::encode_canonical(&borrowed).unwrap(),
            norito::encode_canonical(&owned).unwrap()
        );
        assert_eq!(digest(&borrowed).unwrap(), digest(&owned).unwrap());
    }

    #[test]
    fn native_amx_context_and_operation_charge_every_layout_and_retry_in_the_same_pool() {
        use crate::sumeragi::amx::{AmxWriteError, NativeAmxAdmissionError};
        use iroha_allocation::{AllocationCharge, AllocationRefusal};
        use std::mem::{size_of, size_of_val};
        let catalog = crate::runtime::release_catalog().unwrap();
        let selection = &catalog.baseline;
        let definitions = &catalog.definitions;
        let capture = captured(selection, definitions, &wires(Kind::GlobalDecision)).unwrap();
        let canonical = capture.execution_selection(selection, definitions).unwrap();
        let pool = AllocationBudget::new(64 << 20);
        let admitted = funding::context(selection, definitions, &capture, &pool).unwrap();
        assert_eq!(admitted.selection, canonical);
        assert_eq!(
            iroha_data_model::runtime::lifecycle::checked_selection_id_v1(&admitted.selection)
                .unwrap(),
            canonical.id().unwrap()
        );
        let selected_bytes = size_of_val(canonical.active.as_slice())
            + size_of_val(canonical.installed_storage.as_slice())
            + size_of_val(canonical.bindings.as_slice())
            + size_of_val(canonical.restrictions.as_slice())
            + canonical
                .bindings
                .iter()
                .map(|entry| entry.wire_id.len())
                .sum::<usize>()
            + (4 + canonical.bindings.len()) * size_of::<AllocationCharge>();
        assert_eq!(pool.reserved_bytes(), selected_bytes);
        let selection_peak = pool.peak_reserved_bytes();
        assert!(selection_peak > selected_bytes);
        let operation = funding::operation(&capture, &pool).unwrap();
        assert_eq!(operation.0, capture);
        let operation_bytes = size_of_val(capture.host_profiles.as_slice())
            + size_of_val(capture.terminal.as_slice())
            + size_of_val(capture.nested.as_slice())
            + capture
                .terminal
                .iter()
                .chain(&capture.nested)
                .map(|entry| entry.wire_id.len())
                .sum::<usize>()
            + (3 + capture.terminal.len() + capture.nested.len()) * size_of::<AllocationCharge>();
        assert_eq!(pool.reserved_bytes(), selected_bytes + operation_bytes);
        drop(operation);
        pool.set_limit_bytes(selected_bytes + operation_bytes - 1);
        let error = funding::operation(&capture, &pool).unwrap_err();
        assert!(matches!(
            error,
            Error::Graph(NativeAmxAdmissionError::Admission(
                AllocationRefusal::Capacity { .. }
            ))
        ));
        assert_eq!(pool.reserved_bytes(), selected_bytes);
        drop(admitted);
        assert_eq!(pool.reserved_bytes(), 0);

        pool.set_limit_bytes(selection_peak);
        let blocker = pool.try_reserve_bytes(1).unwrap();
        let error = funding::context(selection, definitions, &capture, &pool).unwrap_err();
        let AmxWriteError::Graph(NativeAmxAdmissionError::Admission(AllocationRefusal::Capacity {
            release,
            ..
        })) = AmxWriteError::from(error)
        else {
            panic!("automatic deadline must preserve the local admission refusal")
        };
        assert!(pool.is_source_of(&release));
        assert_eq!(pool.reserved_bytes(), 1);
        drop(blocker);
        let retry = funding::context(selection, definitions, &capture, &pool).unwrap();
        assert_eq!(retry.selection, canonical);
        drop(retry);
        assert_eq!(pool.reserved_bytes(), 0);
    }

    #[test]
    fn native_amx_dependency_walk_preserves_the_original_pool_on_scratch_refusal() {
        use crate::sumeragi::amx::NativeAmxAdmissionError;
        use iroha_allocation::AllocationRefusal;
        let catalog = crate::runtime::release_catalog().unwrap();
        let selection = &catalog.baseline;
        let definitions = &catalog.definitions;
        let capture = captured(selection, definitions, &wires(Kind::GlobalDecision)).unwrap();
        let initial = 4 * std::mem::size_of::<DefinitionId>();
        // Fail first on the stack, then on the visited set's first growth. The old
        // backing must still be held while requesting its larger replacement.
        for (limit, requested, live) in [
            (2 * initial - 1, initial, initial),
            (2 * initial, 2 * initial, 2 * initial),
        ] {
            let pool = AllocationBudget::new(limit);
            let error = funding::context(selection, definitions, &capture, &pool).unwrap_err();
            let Error::Graph(NativeAmxAdmissionError::Admission(AllocationRefusal::Capacity {
                requested_bytes,
                reserved_bytes,
                release,
                ..
            })) = error
            else {
                panic!("the walk must preserve the pool refusal")
            };
            assert_eq!((requested_bytes, reserved_bytes), (requested, live));
            assert!(pool.is_source_of(&release));
            assert_eq!(pool.reserved_bytes(), 0);
            pool.set_limit_bytes(64 << 20);
            let retry = funding::context(selection, definitions, &capture, &pool).unwrap();
            assert_eq!(
                retry.selection,
                capture.execution_selection(selection, definitions).unwrap()
            );
            drop(retry);
            assert_eq!(pool.reserved_bytes(), 0);
        }
    }

    #[test]
    fn native_amx_context_refusal_is_sticky_and_a_codec_failure_keeps_its_original_owner() {
        use crate::sumeragi::amx::{AmxWriteError, NativeAmxAdmissionError};
        let state = crate::state::State::new_for_testing(
            crate::state::World::default(),
            crate::kura::Kura::blank_kura_for_testing(),
            crate::query::store::LiveQueryStore::start_test(),
        );
        let header =
            iroha_data_model::block::BlockHeader::new(std::num::NonZeroU64::MIN, None, None, 1, 0);
        let mut block = state.block(header);
        let mut tx = block.transaction();
        let cause = NativeAmxAdmissionError::Allocator { bytes: 113 };
        let _ = Error::Graph(cause.clone()).into_instruction(&mut tx);
        assert_eq!(
            tx.require_storage_admission(),
            Err(crate::state::StateStorageAdmissionError::NativeAmx(cause))
        );

        let original = norito::core::classify_decode_attempt(|| {
            Err::<(), _>(norito::Error::AllocationFailed { bytes: 37 })
        })
        .unwrap_err();
        let owner = original.local_refusal().unwrap();
        let AmxWriteError::Record(iroha_data_model::sumeragi_amx::AmxError::Resource(error)) =
            AmxWriteError::from(codec_error(original))
        else {
            panic!("the canonical writer's original refusal was lost")
        };
        assert_eq!(error.local_refusal(), Some(owner.clone()));
        let outcome = Error::Amx(iroha_data_model::sumeragi_amx::AmxError::Resource(error))
            .protocol_failure()
            .unwrap_err();
        assert_eq!(
            outcome,
            crate::state::StateStorageAdmissionError::AmxDecode(owner)
        );
    }

    #[test]
    fn native_amx_capture_excludes_host_roots_and_preserves_native_closure_and_restrictions() {
        let catalog = crate::runtime::release_catalog().unwrap();
        let network = iroha_data_model::NetworkId::from_genesis_hash(
            iroha_crypto::HashOf::from_untyped_unchecked(Hash::new(b"AMX capture test")),
        );
        let mut selection = catalog
            .activation(
                crate::runtime::catalog::additions::NATIVE_AMX_CAPTURE.module,
                &catalog.baseline,
                &catalog.definitions,
                network,
                50,
                [1; 32],
            )
            .unwrap()
            .apply(&catalog.baseline, &catalog.definitions)
            .unwrap()
            .selection;
        let mut definitions = catalog.definitions.clone();
        let profile = DefinitionDescriptorV1::HostProfile(HostProfileDescriptorV1 {
            abi_version: 1,
            abi_hash: [49; 32],
            metering: [18; 32],
        });
        let profile_id = profile.id().unwrap();
        definitions.insert(profile_id, profile);
        selection.active.push(profile_id);
        selection.active.sort();
        selection.restrictions.push(RestrictionEntryV1 {
            definition: profile_id,
            restriction: RestrictionV1::Disabled(50),
        });
        selection.restrictions.sort_by_key(|entry| entry.definition);
        for terminal in [
            wires(Kind::GlobalDecision),
            wires(Kind::ParticipantSettlement(
                iroha_model_base::topology::DataSpaceId::new(7),
            )),
            [wire_id_of::<PrepareAmxV1>().unwrap()]
                .into_iter()
                .collect(),
        ] {
            let capture = captured(&selection, &definitions, &terminal).unwrap();
            assert!(capture.host_profiles.is_empty());
            let owned: Vec<_> = terminal.iter().map(|wire| (*wire).to_owned()).collect();
            let mut expected =
                CompletionCaptureV1::capture(&selection, &definitions, &owned, 50).unwrap();
            assert!(expected.host_profiles.contains(&profile_id));
            expected.host_profiles.clear();
            assert_eq!(capture, expected);
            assert!(capture.default_implementation.is_some());
            assert_eq!(
                capture.terminal_effects().collect::<Vec<_>>(),
                terminal.as_slice()
            );
            // An unrelated restricted host cannot grant an exemption to a native terminal.
            let mut restricted = selection.clone();
            restricted.restrictions.push(RestrictionEntryV1 {
                definition: capture.terminal[0].implementation,
                restriction: RestrictionV1::Disabled(50),
            });
            restricted
                .restrictions
                .sort_by_key(|entry| entry.definition);
            assert!(matches!(
                captured(&restricted, &definitions, &terminal),
                Err(Error::Rejected(_))
            ));
        }
    }
}

fn context(
    tx: &StateTransaction<'_, '_>,
    capture: &CompletionCaptureV1,
) -> Result<funding::Context, Error> {
    funding::context(
        tx.world.runtime_selection.canonical(),
        &PublishedDefinitions(&tx.world.runtime_definitions),
        capture,
        tx.pipeline_ivm_prepared_cache.execution_budget(),
    )
}

fn ensure_actual(
    tx: &StateTransaction<'_, '_>,
    capture: &CompletionCaptureV1,
) -> Result<funding::Context, Error> {
    let admitted = context(tx, capture)?;
    let expected = &admitted.selection;
    let actual = tx.world.runtime_selection.get();
    if (
        actual.kernel,
        actual.commitment_profile,
        actual.services_profile,
    ) != (
        expected.kernel,
        expected.commitment_profile,
        expected.services_profile,
    ) {
        return Err(refused(
            "actual root profiles differ from original AMX custody",
        ));
    }
    // Ordinary execution may also contain unrelated independent additions. Compare every
    // binding and retained definition of this exact capture; a sibling definition outside
    // its closure neither grants authority nor makes the original AMX operation unavailable.
    if expected != actual
        && let Some(reason) = funding::broken_by(
            capture,
            expected,
            actual,
            &PublishedDefinitions(&tx.world.runtime_definitions),
            tx.pipeline_ivm_prepared_cache.execution_budget(),
        )?
    {
        return Err(refused(reason));
    }
    Ok(admitted)
}

fn authoritative(world: &impl WorldReadOnly, kind: Kind, tx: [u8; 32]) -> Result<&Record, Error> {
    let opening = match kind {
        Kind::GlobalDecision => {
            let entry = world
                .sumeragi_amx()
                .transaction(&tx)
                .filter(|entry| entry.decided.is_none())
                .ok_or_else(|| refused("undecided Begin is absent"))?;
            global_opening(world, entry)?
        }
        Kind::ParticipantSettlement(dataspace) => {
            let source = world
                .sumeragi_amx_participant()
                .canonical()
                .filter(|source| source.participant.dataspace == dataspace)
                .ok_or_else(|| refused("native participant is absent"))?;
            participant_opening(source, &tx)?
        }
    };
    let record = world
        .runtime_amx_captures()
        .get(&identity(kind, tx)?)
        .ok_or_else(|| refused("live AMX capture is absent"))?;
    if record.kind != kind || record.tx != tx || record.opening != opening {
        return Err(refused(
            "retained capture differs from immutable AMX opening",
        ));
    }
    Ok(record)
}

fn participant_live(world: &impl WorldReadOnly) -> impl Iterator<Item = (Kind, [u8; 32])> + '_ {
    world
        .sumeragi_amx_participant()
        .canonical()
        .into_iter()
        .flat_map(|source| {
            source
                .participant
                .prepared
                .iter()
                .filter(|entry| entry.settled.is_none() && matches!(entry.vote, AmxVoteV1::Yes(_)))
                .map(move |entry| {
                    (
                        Kind::ParticipantSettlement(source.participant.dataspace),
                        entry.tx,
                    )
                })
        })
}

fn live(world: &impl WorldReadOnly) -> impl Iterator<Item = (Kind, [u8; 32])> + '_ {
    world
        .sumeragi_amx()
        .transactions
        .iter()
        .filter(|entry| entry.decided.is_none())
        .map(|entry| (Kind::GlobalDecision, entry.begin.tx))
        .chain(participant_live(world))
}

/// Opaque opening prepared before any certificate witness or monetary mutation. Its layouts
/// stay charged until it is published or dropped.
pub(crate) struct PreparedCapture(Option<(ObligationId, Record, funding::Charges)>);
impl PreparedCapture {
    /// Publish beside the already authenticated native owner, with no fallible work remaining.
    pub(crate) fn publish(self, world: &mut WorldTransaction<'_, '_>) {
        if let Some((id, record, charges)) = self.0 {
            world.runtime_amx_captures.insert(id, record);
            // TODO: keep these charges with the row until its removal. The table has no
            // allocation owner yet, so a published capture is not charged.
            drop(charges);
        }
    }
}

fn new_capture(
    tx: &StateTransaction<'_, '_>,
    kind: Kind,
    transaction: [u8; 32],
    opening: [u8; 32],
    cohort: impl IntoIterator<Item = (Kind, [u8; 32])>,
) -> Result<PreparedCapture, Error> {
    let id = identity(kind, transaction)?;
    if tx.world.runtime_amx_captures.get(&id).is_some() {
        return Err(refused("AMX opening already captured"));
    }
    let canonical = tx.world.runtime_selection.canonical();
    let captured = capture_native(
        canonical,
        &PublishedDefinitions(&tx.world.runtime_definitions),
        &wires(kind),
        tx.block_height(),
        tx.pipeline_ivm_prepared_cache.execution_budget(),
    )?;
    let expected = ensure_actual(tx, &captured.capture)?;
    for (kind, other) in cohort {
        let retained = authoritative(&*tx.world, kind, other)?;
        if retained.capture != captured.capture
            && context(tx, &retained.capture)?.selection != expected.selection
        {
            return Err(refused(
                "new AMX work disagrees with a live shared-tracker cohort",
            ));
        }
    }
    let funding::Captured { capture, charges } = captured;
    Ok(PreparedCapture(Some((
        id,
        Record {
            kind,
            tx: transaction,
            opening,
            capture,
        },
        charges,
    ))))
}

/// Check creator admission even when Prepare will vote No or close a held decision.
fn check_prepare_admission_checked(tx: &StateTransaction<'_, '_>) -> Result<(), Error> {
    if !enabled(tx.world.runtime_selection.canonical()).map_err(refused)? {
        return Ok(());
    }
    let captured = capture_native(
        tx.world.runtime_selection.canonical(),
        &PublishedDefinitions(&tx.world.runtime_definitions),
        &[wire_id_of::<PrepareAmxV1>().expect("AMX creator is registered")],
        tx.block_height(),
        tx.pipeline_ivm_prepared_cache.execution_budget(),
    )?;
    ensure_actual(tx, &captured.capture)?;
    // Even a No/held Prepare advances shared participant verification State.
    guard_participant_cohort_checked(tx)
}

/// Capture canonical global decision authority before the Begin write and witness.
fn prepare_begin_checked(
    tx: &StateTransaction<'_, '_>,
    entry: &AmxGlobalEntryV1,
) -> Result<PreparedCapture, Error> {
    if !enabled(tx.world.runtime_selection.canonical()).map_err(refused)? {
        return Ok(PreparedCapture(None));
    }
    let begin = &entry.begin;
    if tx.world.sumeragi_amx().transaction(&begin.tx).is_some() {
        return Err(refused("Begin already exists"));
    }
    // Traverse the original immutable cohort directly, without an id vector per Begin.
    let cohort = tx
        .world
        .sumeragi_amx()
        .transactions
        .iter()
        .filter(|other| {
            other.decided.is_none()
                && other
                    .begin
                    .participants
                    .iter()
                    .any(|participant| begin.has_participant(*participant))
        })
        .map(|other| (Kind::GlobalDecision, other.begin.tx));
    let opening = global_opening(&*tx.world, entry)?;
    new_capture(tx, Kind::GlobalDecision, begin.tx, opening, cohort)
}

/// Capture only a verified new Yes candidate, before its witness and debit.
fn prepare_yes_checked(
    tx: &StateTransaction<'_, '_>,
    candidate: &NativeAmxParticipantStateV1,
    transaction: [u8; 32],
) -> Result<PreparedCapture, Error> {
    if !enabled(tx.world.runtime_selection.canonical()).map_err(refused)? {
        return Ok(PreparedCapture(None));
    }
    let kind = Kind::ParticipantSettlement(candidate.participant.dataspace);
    let opening = participant_opening(candidate, &transaction)?;
    new_capture(tx, kind, transaction, opening, participant_live(&*tx.world))
}

/// Check one original native completion before a direct caller can change custody or witnesses.
fn guard_checked(
    tx: &StateTransaction<'_, '_>,
    kind: Kind,
    transaction: [u8; 32],
) -> Result<(), Error> {
    if !enabled(tx.world.runtime_selection.canonical()).map_err(refused)? {
        return Ok(());
    }
    ensure_actual(tx, &authoritative(&*tx.world, kind, transaction)?.capture).map(drop)
}

/// Exact release identity checked before any decision witness or monetary movement.
pub(crate) struct PreparedCompletion(Option<ObligationId>);
impl PreparedCompletion {
    /// Release only after the corresponding authoritative native mutation succeeds.
    pub(crate) fn publish(self, world: &mut WorldTransaction<'_, '_>) {
        if let Some(id) = self.0 {
            world.runtime_amx_captures.remove(id);
        }
    }
}

/// Check a completion and retain its exact side-table key before native effects.
fn prepare_completion_checked(
    tx: &StateTransaction<'_, '_>,
    kind: Kind,
    transaction: [u8; 32],
) -> Result<PreparedCompletion, Error> {
    if !enabled(tx.world.runtime_selection.canonical()).map_err(refused)? {
        return Ok(PreparedCompletion(None));
    }
    guard_checked(tx, kind, transaction)?;
    Ok(PreparedCompletion(Some(identity(kind, transaction)?)))
}

/// Check the current operation directly against its borrowed cohort. Even a handoff
/// covering every outstanding obligation needs no second list of transaction ids.
fn visit_operation_members(
    world: &impl WorldReadOnly,
    instruction: &InstructionBox,
    mut visit: impl FnMut(Kind, [u8; 32]) -> Result<(), Error>,
) -> Result<(), Error> {
    let raw = instruction.as_any();
    let decision = if let Some(relay) = raw.downcast_ref::<RelayAmxPreparedV1>()
        && let AmxRecordV1::Prepared(prepared) = &relay.proof.record
    {
        Some(prepared.tx)
    } else {
        raw.downcast_ref::<ExpireAmxV1>().map(|expire| expire.tx)
    };
    if let Some(tx) = decision {
        if world
            .sumeragi_amx()
            .transaction(&tx)
            .is_some_and(|entry| entry.decided.is_none())
        {
            visit(Kind::GlobalDecision, tx)?;
        }
    } else if let Some(handoff) = raw.downcast_ref::<RelayAmxHandoffV1>() {
        for entry in &world.sumeragi_amx().transactions {
            if entry.decided.is_none() && entry.begin.has_participant(handoff.dataspace) {
                visit(Kind::GlobalDecision, entry.begin.tx)?;
            }
        }
    } else if let Some(settle) = raw.downcast_ref::<SettleAmxV1>()
        && let AmxRecordV1::Decision(decision) = &settle.decision.record
    {
        for (kind, tx) in participant_live(world) {
            if kind == Kind::ParticipantSettlement(settle.dataspace) && tx == decision.tx {
                visit(kind, tx)?;
            }
        }
    } else if let Some(handoff) = raw.downcast_ref::<RelayGlobalAmxHandoffV1>() {
        for (kind, tx) in participant_live(world) {
            if kind == Kind::ParticipantSettlement(handoff.dataspace) {
                visit(kind, tx)?;
            }
        }
    }
    Ok(())
}

/// Whether the instruction changes native AMX coordinator or participant State.
fn is_amx_instruction(instruction: &InstructionBox) -> bool {
    let raw = instruction.as_any();
    raw.is::<BeginAmxV1>()
        || raw.is::<PrepareAmxV1>()
        || raw.is::<RegisterAmxDataspaceV1>()
        || raw.is::<RegisterAmxParticipantV1>()
        || raw.is::<ExpireAmxV1>()
        || raw.is::<RelayAmxPreparedV1>()
        || raw.is::<RelayAmxHandoffV1>()
        || raw.is::<SettleAmxV1>()
        || raw.is::<RelayGlobalAmxHandoffV1>()
}

/// Neither an enclosing native operation nor a user registration can authorize new AMX work.
fn ordinary_instruction(
    tx: &StateTransaction<'_, '_>,
    instruction: &InstructionBox,
) -> Result<(), Error> {
    let canonical = tx.world.runtime_selection.canonical();
    super::resolve(instruction, canonical, tx.block_height(), || None).map_err(Error::Rejected)?;
    let wire = iroha_data_model::isi::instruction_wire_id(instruction)
        .ok_or_else(|| refused("AMX operation has no registered wire identity"))?;
    let captured = capture_native(
        canonical,
        &PublishedDefinitions(&tx.world.runtime_definitions),
        &[wire],
        tx.block_height(),
        tx.pipeline_ivm_prepared_cache.execution_budget(),
    )?;
    ensure_actual(tx, &captured.capture).map(drop)
}

/// The already checked execution inputs and their original allocation owners.
#[derive(Debug)]
pub(crate) struct PreparedExecution {
    /// The single agreed execution scope.
    pub(crate) native: NativeExecution,
    /// Selection and backing charges chosen together.
    pub(crate) context: funding::Context,
    /// Retain the operation arrays until the caller has exited the native scope.
    pub(crate) operation_charges: funding::Charges,
}

/// Select a single context only after checking every authoritative member of a shared operation.
fn prepare_execution_checked(
    tx: &StateTransaction<'_, '_>,
    instruction: &InstructionBox,
) -> Result<Option<PreparedExecution>, Error> {
    if !enabled(tx.world.runtime_selection.canonical()).map_err(refused)? {
        return Ok(None);
    }
    let mut agreed: Option<(funding::Context, &CompletionCaptureV1)> = None;
    visit_operation_members(&*tx.world, instruction, |kind, transaction| {
        let record = authoritative(&*tx.world, kind, transaction)?;
        if let Some((expected, capture)) = &agreed {
            if *capture != &record.capture
                && expected.selection != context(tx, &record.capture)?.selection
            {
                return Err(refused(
                    "shared AMX operation has differing original contexts",
                ));
            }
        } else {
            agreed = Some((context(tx, &record.capture)?, &record.capture));
        }
        Ok(())
    })?;
    let Some((context, original)) = agreed else {
        if is_amx_instruction(instruction) {
            ordinary_instruction(tx, instruction)?;
        }
        return Ok(None);
    };
    let (capture, operation_charges) =
        funding::operation(original, tx.pipeline_ivm_prepared_cache.execution_budget())?;
    Ok(Some(PreparedExecution {
        native: NativeExecution {
            capture,
            step: Step::Complete,
        },
        context,
        operation_charges,
    }))
}

/// Every participant mutation verifies all live Yes owners, even a nonterminal held proof.
fn guard_participant_cohort_checked(tx: &StateTransaction<'_, '_>) -> Result<(), Error> {
    if !enabled(tx.world.runtime_selection.canonical()).map_err(refused)? {
        return Ok(());
    }
    for (kind, transaction) in participant_live(&*tx.world) {
        guard_checked(tx, kind, transaction)?;
    }
    Ok(())
}

/// A foreign handoff updates the exact shared tracker of all decisions naming its data space.
fn guard_global_handoff_checked(
    tx: &StateTransaction<'_, '_>,
    dataspace: iroha_model_base::topology::DataSpaceId,
) -> Result<(), Error> {
    if !enabled(tx.world.runtime_selection.canonical()).map_err(refused)? {
        return Ok(());
    }
    for entry in tx
        .world
        .sumeragi_amx()
        .transactions
        .iter()
        .filter(|entry| entry.decided.is_none() && entry.begin.has_participant(dataspace))
    {
        guard_checked(tx, Kind::GlobalDecision, entry.begin.tx)?;
    }
    Ok(())
}

/// Checked due identities retained across the service-owned automatic expiry step.
pub(crate) struct PreparedDeadline(Option<iroha_allocation::ChargedBuffer<ObligationId>>);
impl PreparedDeadline {
    /// Remove due captures only after every original decision witness was accepted.
    pub(crate) fn publish(self, block: &mut StateBlock<'_>) {
        if let Some(mut due) = self.0 {
            for id in due.drain_all() {
                block.world.runtime_amx_captures.remove(id);
            }
        }
    }
}

/// The immutable service owns automatic expiry; each due context is checked independently.
pub(crate) fn prepare_deadline(
    block: &StateBlock<'_>,
    height: u64,
    time_ms: u64,
) -> Result<PreparedDeadline, crate::sumeragi::amx::AmxWriteError> {
    let world = block.world();
    if !enabled(world.runtime_selection()).map_err(refused)? {
        return Ok(PreparedDeadline(None));
    }
    let entries = world
        .sumeragi_amx()
        .transactions
        .iter()
        .filter(|entry| entry.decided.is_none() && entry.begin.is_due(height, time_ms));
    let mut due = iroha_allocation::ChargedBuffer::new(
        entries.clone().count(),
        block.pipeline_ivm_prepared_cache.execution_budget(),
    )
    .map_err(crate::sumeragi::amx::NativeAmxAdmissionError::from)?;
    for entry in entries {
        let capture = authoritative(world, Kind::GlobalDecision, entry.begin.tx)?;
        // No arbitrary member lends its scope to the batch: disabled/unretained definitions
        // refuse before the first witness, while the pinned service owns the fixed finalizer.
        let retained = funding::context(
            world.runtime_selection(),
            &PublishedDefinitions(world.runtime_definitions()),
            &capture.capture,
            block.pipeline_ivm_prepared_cache.execution_budget(),
        )?;
        if retained.selection.restrictions.iter().any(|entry| {
            matches!(entry.restriction,
            iroha_data_model::runtime::definition::RestrictionV1::Disabled(from) if from <= height)
        }) {
            return Err(
                refused("automatic AMX expiry depends on a disabled original definition").into(),
            );
        }
        due.push_reserved(identity(Kind::GlobalDecision, entry.begin.tx)?);
    }
    Ok(PreparedDeadline(Some(due)))
}

/// No selected AMX owner may be restored without exactly its original live capture.
/// Every context the check resolves is charged to `budget` and released before it returns.
pub(crate) fn validate_persistence(
    world: &impl WorldReadOnly,
    budget: &AllocationBudget,
) -> Result<(), Error> {
    if !enabled(world.runtime_selection()).map_err(refused)? {
        return Ok(());
    }
    let published = PublishedDefinitions(world.runtime_definitions());
    validate_owners(world, |capture| {
        let selected = funding::context(world.runtime_selection(), &published, capture, budget)?;
        iroha_data_model::runtime::lifecycle::checked_selection_id_v1(&selected.selection)
            .map_err(codec_error)
    })
}

/// Check restored captures in the pool that funds the restored World. Only a completed check
/// can reject the snapshot. A local refusal stops this restore and leaves the snapshot valid.
pub(crate) fn restore(
    world: &impl WorldReadOnly,
    budget: &AllocationBudget,
) -> Result<(), crate::state::deserialize::StateRestoreError> {
    use crate::state::{
        StateAdmissionError, StateStorageAdmissionError, deserialize::StateRestoreError,
    };
    let Err(error) = validate_persistence(world, budget) else {
        return Ok(());
    };
    Err(match error.protocol_failure() {
        Ok(invalid) => norito::json::Error::Message(invalid.to_string()).into(),
        Err(StateStorageAdmissionError::NativeAmx(original)) => {
            StateRestoreError::NativeAmx(original)
        }
        Err(local) => StateRestoreError::Admission(StateAdmissionError::Storage(local)),
    })
}

/// The sorted definitions live native AMX work needs. They stay charged to the execution pool
/// until this owner drops, and iteration consumes them. Without a buffer there are none.
#[derive(Default)]
pub(crate) struct RetirementPins(Option<ChargedBuffer<DefinitionId>>);

impl RetirementPins {
    /// The definitions this owner still holds, sorted.
    pub(crate) fn as_slice(&self) -> &[DefinitionId] {
        self.0.as_ref().map_or(&[], ChargedBuffer::as_slice)
    }

    /// Whether live native AMX work needs `definition`.
    pub(crate) fn contains(&self, definition: &DefinitionId) -> bool {
        self.as_slice().binary_search(definition).is_ok()
    }
}

impl core::fmt::Debug for RetirementPins {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_tuple("RetirementPins")
            .field(&self.as_slice())
            .finish()
    }
}

impl Iterator for RetirementPins {
    type Item = DefinitionId;

    fn next(&mut self) -> Option<DefinitionId> {
        self.0.as_mut()?.pop()
    }
}

/// Retirement needs the union of original definitions, never an owned copy of every capture.
/// A malformed inventory keeps the conservative predecessor pins. An unavailable allocation
/// or codec budget must instead stop the attempt so that it cannot change last-use history.
pub(super) fn retirement_pins(
    world: &WorldTransaction<'_, '_>,
) -> Result<Option<RetirementPins>, crate::state::StateStorageAdmissionError> {
    if enabled(world.runtime_selection.canonical()).ok() != Some(true) {
        return Ok(None);
    }
    let budget = world.sccp_committee_generations.allocation_budget();
    let published = PublishedDefinitions(&world.runtime_definitions);
    // No live capture needs no backing, so an idle root never waits for the pool here.
    let mut pins = ChargedBuffer::new(0, budget)
        .map_err(|error| crate::state::StateStorageAdmissionError::NativeAmx(error.into()))?;
    let checked = validate_owners(world, |capture| {
        let selected = funding::context(
            world.runtime_selection.canonical(),
            &published,
            capture,
            budget,
        )?;
        let id = iroha_data_model::runtime::lifecycle::checked_selection_id_v1(&selected.selection)
            .map_err(codec_error)?;
        funding::pin(&mut pins, capture, &published, budget)?;
        Ok(id)
    });
    match checked {
        Ok(()) => Ok(Some(RetirementPins(Some(pins)))),
        Err(error) => {
            let _malformed = error.protocol_failure()?;
            Ok(None)
        }
    }
}

fn validate_owners(
    world: &impl WorldReadOnly,
    mut resolve: impl FnMut(&CompletionCaptureV1) -> Result<SelectionId, Error>,
) -> Result<(), Error> {
    if live(world).count() != world.runtime_amx_captures().iter().count() {
        return Err(refused("AMX capture count differs from live owners"));
    }
    // The validated registry is sorted and capped. Index the one context per
    // shared tracker on the stack, without duplicating all owners or allocating
    // a second selection for every participant. The local root has one tracker.
    let mut global_cohorts = [None; iroha_data_model::sumeragi_amx::MAX_AMX_DATASPACES];
    let mut participant_cohort = None;
    let mut previous = None;
    for (kind, tx) in live(world) {
        let record = authoritative(world, kind, tx)?;
        // Authority is checked for every owner. Identical captures resolved against this
        // immutable World share the same closure and canonical selection identity.
        let context_id = match previous {
            Some((prior, id)) if prior == &record.capture => id,
            _ => {
                let id = resolve(&record.capture)?;
                previous = Some((&record.capture, id));
                id
            }
        };
        match kind {
            Kind::GlobalDecision => {
                let global = world.sumeragi_amx();
                let begin = &global.transaction(&tx).expect("checked Begin").begin;
                for participant in &begin.participants {
                    let index = global
                        .dataspaces
                        .binary_search_by_key(participant, |row| row.dataspace)
                        .map_err(|_| refused("restored AMX participant is absent"))?;
                    let slot = global_cohorts
                        .get_mut(index)
                        .ok_or_else(|| refused("restored AMX tracker exceeds registry bound"))?;
                    if slot
                        .replace(context_id)
                        .is_some_and(|prior| prior != context_id)
                    {
                        return Err(refused("restored global AMX cohort contexts disagree"));
                    }
                }
            }
            Kind::ParticipantSettlement(dataspace) => {
                let current = (dataspace, context_id);
                if participant_cohort
                    .replace(current)
                    .is_some_and(|prior| prior != current)
                {
                    return Err(refused("restored participant AMX cohort contexts disagree"));
                }
            }
        }
    }
    // Every unresolved native escrow must still have its corresponding Yes owner.
    if let Some(participant) = world.sumeragi_amx_participant().canonical() {
        for escrow in participant
            .escrows
            .iter()
            .filter(|row| row.settled.is_none())
        {
            authoritative(
                world,
                Kind::ParticipantSettlement(participant.participant.dataspace),
                escrow.tx,
            )?;
        }
    }
    for (id, record) in world.runtime_amx_captures().iter() {
        let live_owner = match record.kind {
            Kind::GlobalDecision => world
                .sumeragi_amx()
                .transaction(&record.tx)
                .is_some_and(|entry| entry.decided.is_none()),
            Kind::ParticipantSettlement(dataspace) => world
                .sumeragi_amx_participant()
                .canonical()
                .filter(|source| source.participant.dataspace == dataspace)
                .and_then(|source| source.participant.entry(&record.tx))
                .is_some_and(|entry| {
                    entry.settled.is_none() && matches!(entry.vote, AmxVoteV1::Yes(_))
                }),
        };
        if *id != identity(record.kind, record.tx)? || !live_owner {
            return Err(refused("orphaned AMX capture"));
        }
    }
    Ok(())
}

/// Check each live original graph before a governed change can lapse or publish.
/// Cache only equal captures in this immutable view. A shared tracker never substitutes
/// one owner's opening for another. No cloned capture inventory crosses activations.
pub(super) fn activation_lapse(
    world: &WorldTransaction<'_, '_>,
    before: &RootSelectionV1,
    after: &RootSelectionV1,
) -> Result<Option<String>, crate::state::StateStorageAdmissionError> {
    match enabled(before) {
        Ok(false) => return Ok(None),
        Err(reason) => return Ok(Some(reason)),
        Ok(true) => {}
    }
    let budget = world.sccp_committee_generations.allocation_budget();
    let published = PublishedDefinitions(&world.runtime_definitions);
    let checked = validate_owners(world, |capture| {
        let id = {
            let previous = funding::context(before, &published, capture, budget)?;
            iroha_data_model::runtime::lifecycle::checked_selection_id_v1(&previous.selection)
                .map_err(codec_error)?
        };
        let next = funding::context(after, &published, capture, budget)?;
        if let Some(reason) =
            funding::broken_by(capture, before, &next.selection, &published, budget)?
        {
            return Err(refused(reason));
        }
        Ok(id)
    });
    match checked {
        Ok(()) => Ok(None),
        Err(error) => Ok(Some(error.protocol_failure()?.to_string())),
    }
}

/// Check service/table pairing and drain after the typed live-owner check above.
/// No second codec attempt here can turn a local refusal into a lapse.
pub(crate) fn check_transition(
    world: &impl WorldReadOnly,
    before: &RootSelectionV1,
    after: &RootSelectionV1,
) -> Result<(), String> {
    let was = enabled(before)?;
    let next = enabled(after)?;
    let catalog = super::release_catalog().map_err(|error| error.to_string())?;
    let storage = catalog
        .additions
        .iter()
        .find(|addition| addition.module == super::catalog::additions::NATIVE_AMX_CAPTURE.module)
        .and_then(|addition| addition.storage.get("world.runtime_amx_captures"));
    if let Some(storage) = storage {
        if next != after.installed_storage.binary_search(storage).is_ok() {
            return Err("native AMX service and capture table must be selected together".into());
        }
    } else if was || next {
        return Err("native AMX service has no compiled capture table".into());
    }
    if was != next
        && (live(world).next().is_some()
            || world.runtime_amx_captures().iter().next().is_some()
            || world
                .sumeragi_amx_participant()
                .canonical()
                .is_some_and(|source| source.escrows.iter().any(|row| row.settled.is_none())))
    {
        return Err(
            "native AMX service transition requires prior decisions and Yes custody to drain"
                .into(),
        );
    }
    Ok(())
}

/// Group live original captures for ordinary activation and definition retirement checks.
pub(crate) fn live_captures(world: &WorldTransaction<'_, '_>) -> Vec<(CompletionCaptureV1, usize)> {
    if enabled(world.runtime_selection.canonical()).ok() != Some(true) {
        return Vec::new();
    }
    let mut captures = std::collections::BTreeMap::new();
    // The caller just established the live-owner/table bijection in this immutable
    // view. Re-encoding every opening here could lose a local refusal and drop a pin.
    for (_, record) in world.runtime_amx_captures.iter() {
        *captures.entry(&record.capture).or_default() += 1;
    }
    captures
        .into_iter()
        .map(|(capture, count)| (capture.clone(), count))
        .collect()
}

/// Retain each original AMX graph while ordinary instruction bindings may move.
pub(crate) fn closure_gap(
    predecessor: &RootSelectionV1,
    successor: &RootSelectionV1,
    published: &impl iroha_data_model::runtime::definition::DefinitionLookup,
    captures: &[(CompletionCaptureV1, usize)],
) -> Option<String> {
    captures.iter().find_map(|(capture, count)| {
        let context = match capture.execution_selection(successor, published) {
            Ok(context) => context,
            Err(error) => return Some(format!("{count} live native AMX obligations: {error}")),
        };
        let reason = match capture.broken_by(predecessor, &context, published) {
            Ok(reason) => reason,
            Err(error) => Some(error.to_string()),
        }?;
        Some(format!("{count} live native AMX obligations: {reason}"))
    })
}

/// Prepare original canonical Begin custody before mutation or witness output.
pub(crate) fn prepare_begin(
    tx: &mut StateTransaction<'_, '_>,
    entry: &AmxGlobalEntryV1,
) -> Result<PreparedCapture, InstructionError> {
    prepare_begin_checked(tx, entry).map_err(|error| error.into_instruction(tx))
}
/// Refuse newly admitted participant work before shared tracker or monetary effects.
pub(crate) fn check_prepare_admission(
    tx: &mut StateTransaction<'_, '_>,
) -> Result<(), InstructionError> {
    check_prepare_admission_checked(tx).map_err(|error| error.into_instruction(tx))
}
/// Capture only the candidate's authenticated, funded Yes before its witness or debit.
pub(crate) fn prepare_yes(
    tx: &mut StateTransaction<'_, '_>,
    candidate: &NativeAmxParticipantStateV1,
    transaction: [u8; 32],
) -> Result<PreparedCapture, InstructionError> {
    prepare_yes_checked(tx, candidate, transaction).map_err(|error| error.into_instruction(tx))
}
/// Check the original identity and execution context before a native monetary effect.
pub(crate) fn guard(
    tx: &mut StateTransaction<'_, '_>,
    kind: Kind,
    transaction: [u8; 32],
) -> Result<(), InstructionError> {
    guard_checked(tx, kind, transaction).map_err(|error| error.into_instruction(tx))
}
/// Prepare the infallible capture removal before terminal output or monetary effects.
pub(crate) fn prepare_completion(
    tx: &mut StateTransaction<'_, '_>,
    kind: Kind,
    transaction: [u8; 32],
) -> Result<PreparedCompletion, InstructionError> {
    prepare_completion_checked(tx, kind, transaction).map_err(|error| error.into_instruction(tx))
}
/// Select a context only after every authoritative member agrees; keep local refusals outside protocol verdicts.
pub(crate) fn prepare_execution(
    tx: &mut StateTransaction<'_, '_>,
    instruction: &InstructionBox,
) -> Result<Option<PreparedExecution>, InstructionError> {
    prepare_execution_checked(tx, instruction).map_err(|error| error.into_instruction(tx))
}
/// Guard every unresolved Yes before any update of the shared global tracker.
pub(crate) fn guard_participant_cohort(
    tx: &mut StateTransaction<'_, '_>,
) -> Result<(), InstructionError> {
    guard_participant_cohort_checked(tx).map_err(|error| error.into_instruction(tx))
}
/// Guard all unresolved global decisions using the named participant's shared tracker.
pub(crate) fn guard_global_handoff(
    tx: &mut StateTransaction<'_, '_>,
    dataspace: iroha_model_base::topology::DataSpaceId,
) -> Result<(), InstructionError> {
    guard_global_handoff_checked(tx, dataspace).map_err(|error| error.into_instruction(tx))
}
