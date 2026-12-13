//! Same-State provider admission heads, immutable history and authenticated current lookup.

mod originals;
pub use originals::{
    GenesisProviderOriginalsReadErrorV1, classify_genesis_provider_admission_originals_v1,
    with_genesis_provider_admission_originals_v1,
};

use crate::{
    execution_attempt::{ExecutionAttemptError, canonical_decode_attempt_error},
    query::signer_finality::certified_block_v1,
    state::{StateReadOnly, WorldReadOnly},
    sumeragi::certified_chain::{CertifiedBlock, CertifiedChain, CommittedBlock, committed_block},
};
use iroha_data_model::sorafs::{
    capacity::ProviderId,
    provider_admission::{
        ProviderAdmissionCouncilPolicyV1, ProviderAdmissionCouncilPolicyValidationErrorV1,
        governance::{PROVIDER_ADMISSION_MAX_REVISIONS_V1, decode_frame_detailed},
    },
};
use iroha_data_model::transaction::signed::{EncodeRefusal, SignedTransaction};
use mv::storage::StorageReadOnly;
use sorafs_manifest::{
    AdmissionRecord, ProviderAdmissionCouncilPolicy, ProviderAdmissionEnvelopeV1,
    provider_admission::{ProviderAdmissionEnvelopeError, ProviderAdmissionValidationError},
};

/// The result of an unsuccessful native provider lookup. Neither case grants authority.
/// The shared history helpers also feed instruction errors, whose text stays unchanged.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ProviderAdmissionErrorV1 {
    /// The record, policy, signature, request or binding failed a completed check.
    #[error("native provider admission unavailable")]
    Rejected,
    /// This node could not finish reading or checking the original authority.
    #[error("native provider admission unavailable")]
    Deferred,
}
pub(crate) type Error = ProviderAdmissionErrorV1;

impl<E> From<ExecutionAttemptError<E>> for ProviderAdmissionErrorV1 {
    fn from(error: ExecutionAttemptError<E>) -> Self {
        match error {
            ExecutionAttemptError::Rejected(_) => Self::Rejected,
            ExecutionAttemptError::Deferred(_) => Self::Deferred,
        }
    }
}

fn encoding_error(error: norito::Error) -> Error {
    if EncodeRefusal::classify(&error).is_local() {
        Error::Deferred
    } else {
        Error::Rejected
    }
}

fn policy_error(error: ProviderAdmissionCouncilPolicyValidationErrorV1) -> Error {
    // The validated policy consists entirely of bounded vectors and fixed-width fields.
    match error {
        ProviderAdmissionCouncilPolicyValidationErrorV1::CanonicalEncoding => Error::Deferred,
        _ => Error::Rejected,
    }
}

fn envelope_error(error: ProviderAdmissionEnvelopeError) -> Error {
    match error {
        ProviderAdmissionEnvelopeError::Serialization { source, .. }
        | ProviderAdmissionEnvelopeError::Validation(
            ProviderAdmissionValidationError::SerializationError { source, .. },
        ) => encoding_error(source),
        _ => Error::Rejected,
    }
}

// Observe before installing the frame's own limits. Equal numerical ceilings alone
// do not identify the refusing scope.
pub(super) fn decode_admission<T>(
    decode: impl FnOnce() -> Result<T, norito::Error>,
) -> Result<T, Error> {
    norito::core::classify_decode_attempt(decode)
        .map_err(|error| canonical_decode_attempt_error(error, |_| ()))
        .map_err(Error::from)
}

fn decode_frame<T>(bytes: &[u8]) -> Result<T, Error>
where
    T: norito::core::NoritoSerialize + for<'de> norito::core::NoritoDeserialize<'de>,
{
    decode_admission(|| decode_frame_detailed(bytes))
}

// Both the executed head and the original transport intent require the exact
// initializer's signature. Only a completed signature failure is evidence against it.
fn verify_genesis_signature(transaction: &SignedTransaction) -> Result<(), Error> {
    transaction.verify_signature().map_err(|error| {
        if crate::tx::signature_deferral(&error).is_some() {
            Error::Deferred
        } else {
            Error::Rejected
        }
    })
}

pub(crate) use iroha_data_model::sorafs::provider_admission::history::{
    AdmissionHistoryPathV1, AdmissionHistoryRecordV1, GenesisAdmissionOriginV1,
    admission_history_path as path,
};

pub(crate) fn encode<T: norito::core::NoritoSerialize>(value: &T) -> Result<Vec<u8>, Error> {
    iroha_data_model::sorafs::provider_admission::history::encode_history_value(value)
        .map_err(encoding_error)
}
pub(crate) fn digest(record: &AdmissionHistoryRecordV1) -> Result<[u8; 32], Error> {
    record.canonical_digest().map_err(encoding_error)
}
fn decode_record(bytes: &[u8]) -> Result<AdmissionHistoryRecordV1, Error> {
    decode_admission(|| AdmissionHistoryRecordV1::decode_frame(bytes))
}
pub(crate) fn read_head(
    world: &impl WorldReadOnly,
    subject: Option<ProviderId>,
) -> Result<Option<AdmissionHistoryRecordV1>, Error> {
    let Some(bytes) = world
        .smart_contract_state()
        .get(&path(subject, AdmissionHistoryPathV1::Head))
    else {
        return Ok(None);
    };
    let head = decode_record(bytes)?;
    if head.revision == 0
        || head.revision > PROVIDER_ADMISSION_MAX_REVISIONS_V1
        || head.height == 0
        || head.recorded_at_unix_ms == 0
        || head.network_id == [0; 32]
        || (head.genesis_origin.is_some() && (head.height != 1 || head.revision != 1))
        || (head.revision == 1) != head.predecessor.is_none()
    {
        return Err(Error::Rejected);
    }
    let retained = world
        .smart_contract_state()
        .get(&path(
            subject,
            AdmissionHistoryPathV1::Revision(head.revision),
        ))
        .ok_or(Error::Rejected)?;
    if retained != bytes
        || world
            .smart_contract_state()
            .get(&path(
                subject,
                AdmissionHistoryPathV1::Revision(head.revision + 1),
            ))
            .is_some()
    {
        return Err(Error::Rejected);
    }
    if let Some(expected) = head.predecessor {
        let previous = world
            .smart_contract_state()
            .get(&path(
                subject,
                AdmissionHistoryPathV1::Revision(head.revision - 1),
            ))
            .ok_or(Error::Rejected)?;
        let previous = decode_record(previous)?;
        if digest(&previous)? != expected
            || previous.revision + 1 != head.revision
            || previous.network_id != head.network_id
            || previous.height > head.height
            || previous.recorded_at_unix_ms > head.recorded_at_unix_ms
            || previous.revoked
        {
            return Err(Error::Rejected);
        }
    }
    Ok(Some(head))
}
pub(crate) fn read_policy(
    world: &impl WorldReadOnly,
) -> Result<Option<ProviderAdmissionCouncilPolicyV1>, Error> {
    read_head(world, None)?
        .map(|head| {
            let policy: ProviderAdmissionCouncilPolicyV1 = decode_frame(&head.material)?;
            policy.validate().map_err(|_| Error::Rejected)?;
            if policy.revision != head.revision
                || policy.network_id != head.network_id
                || head.revoked
                || head.owner.is_some()
            {
                return Err(Error::Rejected);
            }
            Ok(policy)
        })
        .transpose()
}
pub(crate) fn council(
    policy: &ProviderAdmissionCouncilPolicyV1,
) -> Result<ProviderAdmissionCouncilPolicy, Error> {
    ProviderAdmissionCouncilPolicy::new(
        policy.trusted_signers.iter().copied(),
        usize::from(policy.signature_threshold),
    )
    .map_err(|_| Error::Rejected)
}
/// The council policy an admitted envelope claimed, if the current `policy` still honours it.
///
/// Pausing or resuming admission is a council revision that changes only `paused`, and `paused`
/// gates admission transitions, not admitted providers: an envelope that claims an earlier
/// revision stays current while every later revision up to `policy` changed nothing else. Any
/// other council change still requires the provider to renew under the new policy. The walk
/// reads at most [`PROVIDER_ADMISSION_MAX_REVISIONS_V1`] retained council revisions, each bound
/// to its successor by the successor's predecessor digest.
fn honoured_policy(
    genesis: &mut GenesisRead<'_, impl StateReadOnly>,
    policy: &ProviderAdmissionCouncilPolicyV1,
    claimed_revision: u64,
) -> Result<ProviderAdmissionCouncilPolicyV1, Error> {
    if claimed_revision == 0 || claimed_revision > policy.revision {
        return Err(Error::Rejected);
    }
    let view = genesis.view;
    let world = view.world();
    let mut later = policy.clone();
    while later.revision > claimed_revision {
        let bytes = world
            .smart_contract_state()
            .get(&path(
                None,
                AdmissionHistoryPathV1::Revision(later.revision - 1),
            ))
            .ok_or(Error::Rejected)?;
        let record = decode_record(bytes)?;
        if record.revoked || record.owner.is_some() || record.network_id != later.network_id {
            return Err(Error::Rejected);
        }
        if record.genesis_origin.is_some() {
            genesis.authenticate(None, &record)?;
        }
        let earlier: ProviderAdmissionCouncilPolicyV1 = decode_frame(&record.material)?;
        later
            .validate_admission_preserving_successor(&earlier)
            .map_err(policy_error)?;
        later = earlier;
    }
    Ok(later)
}

fn active_record(
    genesis: &mut GenesisRead<'_, impl StateReadOnly>,
    provider: ProviderId,
    policy: &ProviderAdmissionCouncilPolicyV1,
    now_secs: u64,
    expiry_time_secs: u64,
) -> Result<Option<AdmissionRecord>, Error> {
    let view = genesis.view;
    let world = view.world();
    let Some(head) = read_head(world, Some(provider))? else {
        return Ok(None);
    };
    if head.revoked {
        return Ok(None);
    }
    if head.network_id != policy.network_id
        || head.owner.is_none()
        || head.owner.as_ref() != world.provider_owners().get(&provider)
    {
        return Err(Error::Rejected);
    }
    let envelope: ProviderAdmissionEnvelopeV1 = decode_frame(&head.material)?;
    if envelope.proposal.provider_id != *provider.as_bytes()
        || envelope.admission_revision != head.revision
        // Preserve the local not-before check while a lagging local clock cannot undo
        // expiry already established by the authenticated current committed block.
        || now_secs < envelope.issued_at
        || expiry_time_secs >= envelope.retention_epoch
    {
        return Err(Error::Rejected);
    }
    if head.revision > 1 {
        let previous = world
            .smart_contract_state()
            .get(&path(
                Some(provider),
                AdmissionHistoryPathV1::Revision(head.revision - 1),
            ))
            .ok_or(Error::Rejected)?;
        let previous = decode_record(previous)?;
        let previous_envelope: ProviderAdmissionEnvelopeV1 = decode_frame(&previous.material)?;
        let previous_digest =
            sorafs_manifest::provider_admission::compute_envelope_digest(&previous_envelope)
                .map_err(encoding_error)?;
        if envelope.expected_current_event_digest != Some(previous_digest) {
            return Err(Error::Rejected);
        }
    }
    let policy = &honoured_policy(genesis, policy, envelope.policy_revision)?;
    if head.genesis_origin.is_some() {
        let material = genesis
            .authenticate(Some(provider), &head)?
            .ok_or(Error::Rejected)?;
        let policy_digest = policy.canonical_digest().map_err(policy_error)?;
        if (envelope.policy_id, envelope.policy_revision) != (policy.policy_id, policy.revision)
            || envelope.policy_digest != policy_digest
        {
            return Err(Error::Rejected);
        }
        return AdmissionRecord::from_genesis_material(
            &material,
            policy.network_id,
            policy.policy_id,
            policy_digest,
        )
        .map(Some)
        .map_err(envelope_error);
    }
    // Authenticate once under this exact policy. The record constructor verifies
    // the envelope and preserves any canonical writer refusal for the reader.
    let council = policy
        .envelope_council(&envelope, now_secs)
        .map_err(policy_error)?;
    let envelope_digest = sorafs_manifest::provider_admission::compute_envelope_digest(&envelope)
        .map_err(encoding_error)?;
    AdmissionRecord::from_retained_envelope(envelope, &council, envelope_digest)
        .map(Some)
        .map_err(envelope_error)
}

/// Read one provider against the exact current State head and its certified Kura frame.
/// Absence/revocation returns `None`; stale, corrupt or unavailable authority fails closed.
/// Local time must satisfy issuance; expiry uses the later of local and finalized block time.
///
/// # Errors
/// Returns a provider-admission error if current State/Kura finality cannot be
/// authenticated, retained policy/history is malformed or stale, network or
/// policy bindings differ, or issuance/expiry/signature checks fail.
pub fn read_finalized_provider_admission_v1(
    view: &impl StateReadOnly,
    provider: ProviderId,
    now_secs: u64,
) -> Result<Option<AdmissionRecord>, Error> {
    certify_current_block(view)?;
    read_current_provider_admission(GenesisRead::new(view), provider, now_secs)
}

/// Return the admission together with the exact certified block used to authenticate it.
///
/// # Errors
/// Rejects the same finality, native history, policy and expiry failures as the record-only lookup.
pub fn read_finalized_provider_admission_with_block_v1(
    view: &impl StateReadOnly,
    provider: ProviderId,
    now_secs: u64,
) -> Result<Option<(AdmissionRecord, CertifiedBlock)>, Error> {
    let certified = certify_current_block(view)?;
    // An off-chain lookup can resume the original execution walk from a locally
    // verified identity. The target is physically reread from this view's Kura.
    let genesis = GenesisRead::at_start(view, AdmissionHistoryStart::offchain());
    Ok(
        read_current_provider_admission(genesis, provider, now_secs)?
            .map(|record| (record, certified)),
    )
}

fn read_current_provider_admission<V: StateReadOnly>(
    mut genesis: GenesisRead<'_, V>,
    provider: ProviderId,
    now_secs: u64,
) -> Result<Option<AdmissionRecord>, Error> {
    // The council and provider attest to different heads of this one original State view.
    let view = genesis.view;
    authenticate_current_head(&mut genesis)?;
    let finalized_secs = view
        .authenticated_query_ledger_time_ms()
        .ok_or(Error::Deferred)?
        / 1_000;
    let Some(policy) = read_policy(view.world())? else {
        return Ok(None);
    };
    // `paused` suspends admission transitions only; admitted providers stay current.
    if policy.network_id != *view.network_id().as_bytes() {
        return Err(Error::Rejected);
    }
    if let Some(head) = read_head(view.world(), Some(provider))?
        && head.height > view.block_hashes().len() as u64
    {
        return Err(Error::Rejected);
    }
    active_record(
        &mut genesis,
        provider,
        &policy,
        now_secs,
        now_secs.max(finalized_secs),
    )
}
/// Read the current admission through an already-authenticated native receipt from this exact view.
/// A same-height receipt from another view, or an older receipt from this view, is not current.
/// The caller retains the original cumulative native reader/decoder allowance around this call.
pub(crate) fn read_provider_admission_at_native_current_v1(
    view: &crate::state::StateView<'_>,
    current: &super::signer_check::SignerCertifiedBlockV1<'_, '_>,
    provider: ProviderId,
    now_secs: u64,
) -> Result<Option<AdmissionRecord>, Error> {
    read_at_native_current(
        view,
        current,
        provider,
        now_secs,
        AdmissionHistoryStart::Tip,
    )
}

/// Select the execution walk for genesis material. An inherited decoder owns its full tip walk.
#[derive(Clone, Copy)]
pub(super) enum AdmissionHistoryStart {
    Tip,
    VerifiedCheckpoint,
}

impl AdmissionHistoryStart {
    /// Capture the calling decoder before installing the native transport read allowance.
    pub(super) fn offchain() -> Self {
        if norito::core::decode_limits_active() {
            Self::Tip
        } else {
            Self::VerifiedCheckpoint
        }
    }
}

pub(super) fn read_at_native_current(
    view: &crate::state::StateView<'_>,
    current: &super::signer_check::SignerCertifiedBlockV1<'_, '_>,
    provider: ProviderId,
    now_secs: u64,
    start: AdmissionHistoryStart,
) -> Result<Option<AdmissionRecord>, Error> {
    let block = current.in_view(view).map_err(|_| Error::Rejected)?;
    if block.height() != view.height() as u64
        || Some(block.block_hash()) != view.block_hashes().last().copied()
    {
        return Err(Error::Rejected);
    }
    read_current_provider_admission(GenesisRead::at_start(view, start), provider, now_secs)
}

fn authenticate_current(view: &impl StateReadOnly) -> Result<(), Error> {
    certify_current_block(view)?;
    authenticate_current_head(&mut GenesisRead::new(view))
}

fn certify_current_block(view: &impl StateReadOnly) -> Result<CertifiedBlock, Error> {
    let height = u64::try_from(view.block_hashes().len()).map_err(|_| Error::Rejected)?;
    let hash = view
        .block_hashes()
        .last()
        .map(|hash| *hash.as_ref())
        .ok_or(Error::Deferred)?;
    // These coordinates come entirely from our own State. A missing or unreadable
    // local certificate is not evidence that a particular provider was revoked.
    let chain = CertifiedChain::new(view).map_err(|_| Error::Deferred)?;
    certified_block_v1(&chain, height, hash).map_err(|_| Error::Deferred)
}

fn authenticate_current_head(
    genesis: &mut GenesisRead<'_, impl StateReadOnly>,
) -> Result<(), Error> {
    let view = genesis.view;
    let height = u64::try_from(view.block_hashes().len()).map_err(|_| Error::Rejected)?;
    if let Some(head) = read_head(view.world(), None)? {
        if head.height > height {
            return Err(Error::Rejected);
        }
        if head.genesis_origin.is_some() {
            genesis.authenticate(None, &head)?;
        }
    }
    Ok(())
}
/// Count permanent provider identities, including revocation tombstones, at a finalized cut.
///
/// # Errors
/// Returns a provider-admission error if current finality or its retained head
/// cannot be authenticated, the count cannot be decoded, or it exceeds the
/// protocol provider bound.
pub fn retained_provider_count_v1(view: &impl StateReadOnly) -> Result<u64, Error> {
    authenticate_current(view)?;
    let count: u64 = view
        .world()
        .smart_contract_state()
        .get(&path(None, AdmissionHistoryPathV1::ProviderCount))
        .map(|bytes| decode_frame(bytes))
        .transpose()?
        .unwrap_or(0);
    if count > iroha_data_model::sorafs::provider_admission::governance::PROVIDER_ADMISSION_MAX_PROVIDERS_V1 {
        return Err(Error::Rejected);
    }
    Ok(count)
}
/// Preserve advert replay floors for admitted and permanently revoked native identities.
///
/// # Errors
/// Returns a provider-admission error if current finality cannot be authenticated
/// or the retained provider history head cannot be decoded and validated.
pub fn retains_provider_identity_v1(
    view: &impl StateReadOnly,
    provider: ProviderId,
) -> Result<bool, Error> {
    authenticate_current(view)?;
    Ok(read_head(view.world(), Some(provider))?.is_some())
}
/// Read the current finalized council for dependent governance-signature validation.
///
/// # Errors
/// Returns a provider-admission error if current finality or policy cannot be
/// authenticated, the policy belongs to another network, or its council cannot be
/// constructed. A paused policy still names its council: `paused` suspends admission
/// transitions only.
pub fn read_finalized_admission_council_v1(
    view: &impl StateReadOnly,
) -> Result<Option<ProviderAdmissionCouncilPolicy>, Error> {
    authenticate_current(view)?;
    read_policy(view.world())?
        .map(|policy| {
            if policy.network_id != *view.network_id().as_bytes() {
                return Err(Error::Rejected);
            }
            council(&policy)
        })
        .transpose()
}

/// Authenticate the actual successful direct initializer in this State's exact signed genesis.
/// A single synchronous admission lookup may use the same H1 execution receipt for
/// both signed heads. Neither the source view nor the receipt leaves this lookup.
struct GenesisRead<'a, V> {
    view: &'a V,
    block: Option<CommittedBlock>,
    read: fn(&V) -> Result<CommittedBlock, Error>,
}

#[cfg(test)]
std::thread_local! {
    pub(crate) static ORIGINAL_GENESIS_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

impl<'a, V: StateReadOnly> GenesisRead<'a, V> {
    fn new(view: &'a V) -> Self {
        Self {
            view,
            block: None,
            read: |view| committed_block(view, 1).map_err(|_| Error::Deferred),
        }
    }

    fn at_start(view: &'a V, start: AdmissionHistoryStart) -> Self {
        let mut genesis = Self::new(view);
        if let AdmissionHistoryStart::VerifiedCheckpoint = start {
            // Each target read still opens the original H1 frame in this captured Kura.
            genesis.read = |view| {
                view.canonical_history()
                    .executed_receipt_from_checkpoints(std::num::NonZeroUsize::MIN)
                    .map_err(|_| Error::Deferred)
            };
        }
        genesis
    }

    fn authenticate(
        &mut self,
        subject: Option<ProviderId>,
        head: &AdmissionHistoryRecordV1,
    ) -> Result<
        Option<sorafs_manifest::provider_admission::ProviderAdmissionGenesisMaterialV1>,
        Error,
    > {
        let invalid = Error::Rejected;
        let origin = head.genesis_origin.as_ref().ok_or(invalid)?;
        if head.height != 1 || head.revision != 1 || head.predecessor.is_some() || head.revoked {
            return Err(invalid);
        }
        // An outer decoder owns cumulative physical source work. Perform both original
        // walks on its thread and retain neither result across the two head checks.
        let read = || {
            #[cfg(test)]
            ORIGINAL_GENESIS_READS.with(|count| count.set(count.get() + 1));
            (self.read)(self.view)
        };
        let fresh;
        let committed = if norito::core::decode_limits_active() {
            fresh = read()?;
            &fresh
        } else {
            match &mut self.block {
                Some(block) => block,
                missing => missing.insert(read()?),
            }
        };
        authenticate_genesis_record(self.view, committed, subject, head, origin)
    }
}

fn authenticate_genesis_record(
    view: &impl StateReadOnly,
    committed: &CommittedBlock,
    subject: Option<ProviderId>,
    head: &AdmissionHistoryRecordV1,
    origin: &GenesisAdmissionOriginV1,
) -> Result<Option<sorafs_manifest::provider_admission::ProviderAdmissionGenesisMaterialV1>, Error>
{
    use iroha_data_model::{
        isi::sorafs::InitializeSorafsProviderAdmissionV1,
        transaction::{Executable, TransactionEntrypoint},
    };
    let invalid = Error::Rejected;
    let genesis = committed.block();
    let hash = genesis.header().try_hash().map_err(encoding_error)?;
    if hash.as_ref() != view.network_id().as_bytes()
        || head.network_id != *view.network_id().as_bytes()
        || !genesis.header().is_genesis()
        || genesis.header().creation_time().as_millis() != u128::from(head.recorded_at_unix_ms)
    {
        return Err(invalid);
    }
    let entry = genesis
        .network_entrypoint_at(origin.entrypoint_index as usize)
        .ok_or(invalid)?;
    let TransactionEntrypoint::External(signed) = entry else {
        return Err(invalid);
    };
    if signed.network_id().is_some() {
        return Err(invalid);
    }
    verify_genesis_signature(signed)?;
    let hash = signed.try_hash_as_entrypoint().map_err(encoding_error)?;
    let anchor = committed.entry_anchor(&hash).map_err(|_| invalid)?;
    if anchor.entry_index() != origin.entrypoint_index
        || !genesis
            .network_execution_proof(&hash)
            .ok_or(invalid)?
            .verify(&anchor)
        || !genesis
            .network_execution_output_at(origin.entrypoint_index)
            .ok_or(invalid)?
            .1
            .result()
            .is_ok()
    {
        return Err(invalid);
    }
    let Executable::Instructions(instructions) = signed.instructions() else {
        return Err(invalid);
    };
    let mut matched = None;
    for instruction in instructions {
        let Some(initializer) = instruction
            .as_any()
            .downcast_ref::<InitializeSorafsProviderAdmissionV1>()
        else {
            continue;
        };
        if *iroha_crypto::Hash::new(norito::encode_canonical(initializer).map_err(encoding_error)?)
            .as_ref()
            == origin.instruction_digest
        {
            if matched.is_some() {
                return Err(invalid);
            }
            matched = Some(initializer);
        }
    }
    let initializer = matched.ok_or(invalid)?;
    let policy = initializer
        .council
        .bind(*view.network_id().as_bytes())
        .map_err(|_| invalid)?;
    let Some(provider) = subject else {
        if head.owner.is_some() || head.material != encode(&policy)? {
            return Err(invalid);
        }
        return Ok(None);
    };
    let mut selected = None;
    for entry in &initializer.providers {
        let material: sorafs_manifest::provider_admission::ProviderAdmissionGenesisMaterialV1 =
            decode_frame(&entry.material)?;
        if material.proposal.provider_id != *provider.as_bytes() {
            continue;
        }
        if selected.is_some() || head.owner.as_ref() != Some(&entry.owner) {
            return Err(invalid);
        }
        let projection = material
            .project(
                policy.network_id,
                policy.policy_id,
                policy.canonical_digest().map_err(policy_error)?,
            )
            .map_err(envelope_error)?;
        if head.material != encode(&projection)? {
            return Err(invalid);
        }
        selected = Some(material);
    }
    selected.map(Some).ok_or(invalid)
}

#[cfg(test)]
mod paused_council_tests {
    //! `paused` suspends admission transitions; admitted providers stay current through a pause.
    use super::*;
    use crate::smartcontracts::isi::sorafs_provider_admission::test_fixture::{
        NOW, ProviderAdmissionTestFixtureV1 as Fixture, enact_for_test, key, raw,
    };
    use iroha_data_model::sorafs::provider_admission::{
        ProviderAdmissionCouncilPolicyValidationErrorV1,
        governance::ProviderAdmissionGovernanceActionV1 as Action,
    };

    fn successor(
        policy: &ProviderAdmissionCouncilPolicyV1,
        edit: impl FnOnce(&mut ProviderAdmissionCouncilPolicyV1),
    ) -> ProviderAdmissionCouncilPolicyV1 {
        let mut next = policy.clone();
        next.revision += 1;
        next.predecessor_policy_digest = Some(policy.canonical_digest().expect("valid policy"));
        edit(&mut next);
        next
    }

    fn configure(fixture: &mut Fixture, policy: &ProviderAdmissionCouncilPolicyV1) {
        let action = Action::ConfigureCouncil(norito::encode_canonical(policy).expect("policy"));
        fixture.commit(|tx| enact_for_test(&action, tx), true);
    }

    #[test]
    fn a_paused_council_keeps_admitted_providers_current_and_refuses_transitions() {
        let mut fixture = Fixture::new();
        fixture.commit(|_| {}, true);
        fixture.admit();
        let provider = fixture.provider();
        let admitted = |fixture: &Fixture, now| {
            read_finalized_provider_admission_v1(&fixture.state.view(), provider, now)
        };
        assert!(admitted(&fixture, NOW + 2).expect("current").is_some());

        let paused = successor(&fixture.policy, |policy| policy.paused = true);
        configure(&mut fixture, &paused);
        let record = admitted(&fixture, NOW + 3)
            .expect("an admitted provider stays readable under a pause")
            .expect("and stays admitted");
        assert_eq!(record.envelope(), fixture.envelope());
        assert!(
            read_finalized_admission_council_v1(&fixture.state.view())
                .expect("a paused council is still readable")
                .is_some()
        );
        // Admit and Renew verify their envelope against the current policy, which refuses.
        assert!(matches!(
            paused.verify_envelope_policy_claim(fixture.envelope(), NOW + 3),
            Err(ProviderAdmissionCouncilPolicyValidationErrorV1::Paused)
        ));

        let resumed = successor(&paused, |policy| policy.paused = false);
        configure(&mut fixture, &resumed);
        assert!(
            admitted(&fixture, NOW + 4)
                .expect("current after resuming")
                .is_some()
        );

        let rotated = successor(&resumed, |policy| {
            policy.trusted_signers = vec![raw(&key(32))];
        });
        configure(&mut fixture, &rotated);
        assert!(
            admitted(&fixture, NOW + 5).is_err(),
            "a signer rotation still requires the provider to renew"
        );
    }
}
