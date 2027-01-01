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
use iroha_data_model::isi::sorafs::InitializeSorafsProviderAdmissionV1;
use iroha_data_model::sorafs::{
    capacity::ProviderId,
    provider_admission::{
        ProviderAdmissionCouncilPolicyV1, ProviderAdmissionCouncilPolicyValidationErrorV1,
        governance::{PROVIDER_ADMISSION_MAX_REVISIONS_V1, decode_frame_detailed},
    },
};
use iroha_data_model::transaction::{
    Executable, TransactionEntrypoint,
    signed::{EncodeRefusal, SignedTransaction},
};
use mv::storage::StorageReadOnly;
use sorafs_manifest::{
    AdmissionRecord, ProviderAdmissionCouncilPolicy, ProviderAdmissionEnvelopeV1,
    provider_admission::{
        ProviderAdmissionEnvelopeError, ProviderAdmissionGenesisMaterialV1,
        ProviderAdmissionValidationError,
    },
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
    if head.predecessor.is_some() {
        previous_record(world, subject, &head)?;
    }
    Ok(Some(head))
}

fn previous_record(
    world: &impl WorldReadOnly,
    subject: Option<ProviderId>,
    head: &AdmissionHistoryRecordV1,
) -> Result<AdmissionHistoryRecordV1, Error> {
    let invalid = Error::Rejected;
    let revision = head.revision.checked_sub(1).ok_or(invalid)?;
    let previous = world
        .smart_contract_state()
        .get(&path(subject, AdmissionHistoryPathV1::Revision(revision)))
        .ok_or(invalid)?;
    let previous = decode_record(previous)?;
    if Some(digest(&previous)?) != head.predecessor
        || previous.revision != revision
        || previous.network_id != head.network_id
        || previous.height > head.height
        || previous.recorded_at_unix_ms > head.recorded_at_unix_ms
        || previous.revoked
    {
        return Err(invalid);
    }
    Ok(previous)
}

fn decode_policy(
    head: &AdmissionHistoryRecordV1,
) -> Result<ProviderAdmissionCouncilPolicyV1, Error> {
    let policy: ProviderAdmissionCouncilPolicyV1 = decode_frame(&head.material)?;
    policy.validate().map_err(policy_error)?;
    if policy.revision != head.revision
        || policy.network_id != head.network_id
        || head.revoked
        || head.owner.is_some()
    {
        return Err(Error::Rejected);
    }
    Ok(policy)
}

pub(crate) fn read_policy(
    world: &impl WorldReadOnly,
) -> Result<Option<ProviderAdmissionCouncilPolicyV1>, Error> {
    read_head(world, None)?
        .as_ref()
        .map(decode_policy)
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
// A scan can encounter providers that have not renewed after a council rotation.
// Walk both predecessor chains lazily, once per certified view. Each retained
// policy has at most 32 signers and the head bounds the walk to 1,024 revisions.
#[derive(Default)]
struct CouncilHistory(Vec<CouncilRevision>);

struct CouncilRevision {
    head: AdmissionHistoryRecordV1,
    policy: ProviderAdmissionCouncilPolicyV1,
    // Every transition from this revision to the head preserved admission authority.
    honoured: bool,
}

impl CouncilHistory {
    fn earlier(
        &mut self,
        genesis: &mut GenesisRead<'_, impl StateReadOnly>,
        current: &ProviderAdmissionCouncilPolicyV1,
        provider: &AdmissionHistoryRecordV1,
        revision: u64,
    ) -> Result<&CouncilRevision, Error> {
        let invalid = Error::Rejected;
        if revision == 0 || revision >= current.revision {
            return Err(invalid);
        }
        let index = usize::try_from(current.revision - revision).map_err(|_| invalid)?;
        if self.0.is_empty() {
            let head = read_head(genesis.view.world(), None)?.ok_or(invalid)?;
            self.0.push(CouncilRevision {
                head,
                policy: current.clone(),
                honoured: true,
            });
        }
        while self.0.len() <= index {
            let later = self.0.last().ok_or(invalid)?;
            let prior = previous_record(genesis.view.world(), None, &later.head)?;
            if prior.height == 0
                || prior.recorded_at_unix_ms == 0
                || (prior.revision == 1) != prior.predecessor.is_none()
            {
                return Err(invalid);
            }
            if prior.genesis_origin.is_some() {
                genesis.authenticate(None, &prior)?;
            }
            let previous = decode_policy(&prior)?;
            let honoured = match later
                .policy
                .validate_admission_preserving_successor(&previous)
            {
                Ok(()) => later.honoured,
                Err(ProviderAdmissionCouncilPolicyValidationErrorV1::AdmissionAuthorityChanged) => {
                    false
                }
                Err(error) => return Err(policy_error(error)),
            };
            self.0.push(CouncilRevision {
                head: prior,
                policy: previous,
                honoured,
            });
        }
        let entry = &self.0[index];
        let original = &entry.head;
        let successor = &self.0[index - 1].head;
        if entry.policy.paused
            || !(original.height..=successor.height).contains(&provider.height)
            || !(original.recorded_at_unix_ms..=successor.recorded_at_unix_ms)
                .contains(&provider.recorded_at_unix_ms)
        {
            return Err(invalid);
        }
        Ok(entry)
    }
}

/// Current provider admission as the executing ledger sees it.
///
/// Block execution can reach neither Kura nor the finality evidence that the lookups below
/// authenticate. It does not need them: an executed transition checked every head in this
/// World before storing it. What can still change afterwards is a revocation, the admission's
/// own lifetime, the provider's owner, and a council rotation that does not preserve earlier
/// admissions. A reader outside block execution must use an authenticated lookup instead.
///
/// One value serves all candidates of one decision and walks the council history at most once.
pub(crate) struct ExecutedAdmissionsV1<'world, W> {
    world: &'world W,
    now_secs: u64,
    council: Option<ExecutedCouncil>,
}

struct ExecutedCouncil {
    current_revision: u64,
    /// The earliest policy known to share the current council's admission authority.
    earliest: (AdmissionHistoryRecordV1, ProviderAdmissionCouncilPolicyV1),
    /// An older policy exists, and the transition away from it changed that authority.
    superseded_earlier: bool,
}

impl<'world, W: WorldReadOnly> ExecutedAdmissionsV1<'world, W> {
    /// Read admissions at `now_secs`, the deterministic time of the executing block.
    pub(crate) fn new(world: &'world W, now_secs: u64) -> Self {
        Self {
            world,
            now_secs,
            council: None,
        }
    }

    /// Whether `provider` holds an admission it may use now.
    ///
    /// # Errors
    /// The retained records are malformed or contradict each other, or this node could not
    /// finish decoding them ([`ProviderAdmissionErrorV1::Deferred`]).
    pub(crate) fn admits(&mut self, provider: ProviderId) -> Result<bool, Error> {
        let Some(head) = read_head(self.world, Some(provider))? else {
            return Ok(false);
        };
        let owner = head.owner.as_ref().ok_or(Error::Rejected)?;
        if head.revoked || self.world.provider_owners().get(&provider) != Some(owner) {
            return Ok(false);
        }
        let envelope: ProviderAdmissionEnvelopeV1 = decode_frame(&head.material)?;
        if envelope.proposal.provider_id != *provider.as_bytes()
            || envelope.admission_revision != head.revision
        {
            return Err(Error::Rejected);
        }
        if !(envelope.issued_at..envelope.retention_epoch).contains(&self.now_secs) {
            return Ok(false);
        }
        self.council_honours(head.network_id, envelope.policy_revision)
    }

    /// Whether every council change since `revision` preserved the admissions made under it.
    fn council_honours(&mut self, network_id: [u8; 32], revision: u64) -> Result<bool, Error> {
        let world = self.world;
        let council = match &mut self.council {
            Some(council) => council,
            empty => {
                let Some(head) = read_head(world, None)? else {
                    return Ok(false);
                };
                let policy = decode_policy(&head)?;
                empty.insert(ExecutedCouncil {
                    current_revision: policy.revision,
                    earliest: (head, policy),
                    superseded_earlier: false,
                })
            }
        };
        if council.earliest.0.network_id != network_id
            || revision == 0
            || revision > council.current_revision
        {
            return Err(Error::Rejected);
        }
        while !council.superseded_earlier && council.earliest.1.revision > revision {
            let (head, policy) = &council.earliest;
            let earlier = previous_record(world, None, head)?;
            let earlier_policy = decode_policy(&earlier)?;
            match policy.validate_admission_preserving_successor(&earlier_policy) {
                Ok(()) => council.earliest = (earlier, earlier_policy),
                Err(ProviderAdmissionCouncilPolicyValidationErrorV1::AdmissionAuthorityChanged) => {
                    council.superseded_earlier = true;
                }
                Err(error) => return Err(policy_error(error)),
            }
        }
        Ok(council.earliest.1.revision <= revision)
    }
}

enum AdmissionLookup<'a> {
    Direct,
    Candidate(&'a mut CouncilHistory),
}

fn active_record(
    genesis: &mut GenesisRead<'_, impl StateReadOnly>,
    provider: ProviderId,
    policy: &ProviderAdmissionCouncilPolicyV1,
    now_secs: u64,
    expiry_time_secs: u64,
    lookup: AdmissionLookup<'_>,
) -> Result<Option<AdmissionRecord>, Error> {
    let view = genesis.view;
    let world = view.world();
    let Some(head) = read_head(world, Some(provider))? else {
        return Ok(None);
    };
    if head.height > view.block_hashes().len() as u64
        || head.network_id != policy.network_id
        || head.owner.is_none()
    {
        return Err(Error::Rejected);
    }
    if head.revoked {
        return Ok(None);
    }
    // Governance can remove or rebind a provider while retaining its admission
    // evidence. Only its recorded owner may use it. Verify inactive candidates
    // against that original evidence before omitting them from a batch.
    let owner_matches = head.owner.as_ref() == world.provider_owners().get(&provider);
    if !owner_matches && matches!(lookup, AdmissionLookup::Direct) {
        return Err(Error::Rejected);
    }
    let envelope: ProviderAdmissionEnvelopeV1 = decode_frame(&head.material)?;
    if envelope.proposal.provider_id != *provider.as_bytes()
        || envelope.admission_revision != head.revision
    {
        return Err(Error::Rejected);
    }
    // A fast ledger cannot activate a future local credential and a slow
    // local clock cannot extend one past its certified expiry.
    let direct = matches!(lookup, AdmissionLookup::Direct);
    let mut local = CouncilHistory::default();
    let (policy, honoured) = if envelope.policy_revision == policy.revision {
        (policy, true)
    } else {
        let history = match lookup {
            AdmissionLookup::Direct => &mut local,
            AdmissionLookup::Candidate(history) => history,
        };
        let earlier = history.earlier(genesis, policy, &head, envelope.policy_revision)?;
        (&earlier.policy, earlier.honoured)
    };
    let current = owner_matches
        && honoured
        && now_secs >= envelope.issued_at
        && expiry_time_secs < envelope.retention_epoch;
    // Scans authenticate inactive evidence before omitting it. Direct lookups
    // reject stale evidence. A pause alone does not invalidate a prior admission.
    if direct && !current {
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
        .map(|record| current.then_some(record))
        .map_err(envelope_error);
    }
    let verification_time = if current {
        now_secs
    } else {
        head.recorded_at_unix_ms / 1_000
    };
    // Authenticate once under this exact policy. The record constructor verifies
    // the envelope and preserves any canonical writer refusal for the reader.
    let council = policy
        .envelope_council(&envelope, verification_time)
        .map_err(policy_error)?;
    let envelope_digest = sorafs_manifest::provider_admission::compute_envelope_digest(&envelope)
        .map_err(encoding_error)?;
    AdmissionRecord::from_retained_envelope(envelope, &council, envelope_digest)
        .map(|record| current.then_some(record))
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

/// Check a set of candidate peers under one current receipt and one cumulative
/// native read allowance. The callback receives the certified block time in
/// milliseconds and a lookup function. Missing, revoked, out-of-window and
/// verifiably superseded admissions return `None`, as do authenticated admissions
/// whose provider no longer has the same owner. The caller supplies local Unix
/// seconds for issuance. Expiry uses the later of local and certified time.
///
/// # Errors
/// Refuses an uncertified view or unavailable policy. A failure to authenticate
/// any requested record invalidates the entire lookup, even if the callback
/// discarded the error. Never retain admission across a change of view.
pub fn with_finalized_provider_admission_records<T>(
    view: &crate::state::StateView<'_>,
    admission_time_secs: u64,
    inspect: impl FnOnce(
        u64,
        &mut dyn FnMut(ProviderId) -> Result<Option<AdmissionRecord>, ProviderAdmissionErrorV1>,
    ) -> T,
) -> Result<T, ProviderAdmissionErrorV1> {
    use super::signer_check::{SignerCertifiedWalkV1, with_native_check_read_limits};

    let invalid = Error::Rejected;
    let start = AdmissionHistoryStart::offchain();
    with_native_check_read_limits(|| {
        let height = u64::try_from(view.height()).map_err(|_| invalid)?;
        let reader = SignerCertifiedWalkV1::new(view).map_err(Error::from)?;
        let current = reader
            .walk(height, height)
            .next()
            .ok_or(Error::Deferred)?
            .map_err(Error::from)?;
        let block = current.in_view(view).map_err(|_| invalid)?;
        let ledger_ms = block.block_time_ms();
        if admission_time_secs == 0
            || block.height() != height
            || Some(block.block_hash()) != view.latest_block_hash()
            || Some(ledger_ms) != view.authenticated_query_ledger_time_ms()
        {
            return Err(invalid);
        }
        let expiry_time_secs = admission_time_secs.max(ledger_ms / 1_000);
        let mut genesis = GenesisRead::at_start(view, start);
        // This scan owns the only active allowance, so one authenticated genesis
        // serves the council and every candidate.
        genesis.reuse_when_metered = matches!(start, AdmissionHistoryStart::VerifiedCheckpoint);
        authenticate_current_head(&mut genesis)?;
        let policy = read_policy(view.world())?.ok_or(invalid)?;
        if policy.network_id != *view.network_id().as_bytes() {
            return Err(invalid);
        }
        let mut councils = CouncilHistory::default();
        let mut failure = None;
        let result = inspect(ledger_ms, &mut |provider| {
            if let Some(error) = failure {
                return Err(error);
            }
            let admission = active_record(
                &mut genesis,
                provider,
                &policy,
                admission_time_secs,
                expiry_time_secs,
                AdmissionLookup::Candidate(&mut councils),
            );
            failure = admission.as_ref().err().copied();
            admission
        });
        failure.map_or(Ok(result), Err)
    })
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
    active_record(
        &mut genesis,
        provider,
        &policy,
        now_secs,
        now_secs.max(finalized_secs),
        AdmissionLookup::Direct,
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
/// A single synchronous admission lookup or candidate scan may use the same H1 execution
/// receipt for all signed heads. Neither the source view nor the receipt leaves it.
struct GenesisRead<'a, V> {
    view: &'a V,
    signed: Option<SignedGenesis>,
    read: fn(&V) -> Result<CommittedBlock, Error>,
    /// Keep the receipt although a decode allowance is active. Only the reader that
    /// installed that allowance may set this.
    reuse_when_metered: bool,
}

/// One H1 execution receipt and the initializer last authenticated from it.
struct SignedGenesis {
    committed: CommittedBlock,
    initializer: Option<AuthenticatedInitializer>,
}

struct AuthenticatedInitializer {
    origin: GenesisAdmissionOriginV1,
    /// Position among the instructions of the original transaction.
    instruction: usize,
    policy: ProviderAdmissionCouncilPolicyV1,
    /// Provider materials decoded so far, in their original order.
    materials: Vec<ProviderAdmissionGenesisMaterialV1>,
}

impl SignedGenesis {
    fn new(committed: CommittedBlock) -> Self {
        Self {
            committed,
            initializer: None,
        }
    }
}

#[cfg(test)]
std::thread_local! {
    pub(crate) static ORIGINAL_GENESIS_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(crate) static GENESIS_MATERIAL_DECODES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

impl<'a, V: StateReadOnly> GenesisRead<'a, V> {
    fn new(view: &'a V) -> Self {
        Self {
            view,
            signed: None,
            read: |view| committed_block(view, 1).map_err(|_| Error::Deferred),
            reuse_when_metered: false,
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
    ) -> Result<Option<ProviderAdmissionGenesisMaterialV1>, Error> {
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
            (self.read)(self.view).map(SignedGenesis::new)
        };
        let mut fresh;
        let signed = if norito::core::decode_limits_active() && !self.reuse_when_metered {
            fresh = read()?;
            &mut fresh
        } else {
            match &mut self.signed {
                Some(signed) => signed,
                missing => missing.insert(read()?),
            }
        };
        authenticate_genesis_record(self.view, signed, subject, head, origin)
    }
}

fn authenticate_genesis_record(
    view: &impl StateReadOnly,
    signed: &mut SignedGenesis,
    subject: Option<ProviderId>,
    head: &AdmissionHistoryRecordV1,
    origin: &GenesisAdmissionOriginV1,
) -> Result<Option<ProviderAdmissionGenesisMaterialV1>, Error> {
    let invalid = Error::Rejected;
    let genesis = signed.committed.block();
    let hash = genesis.header().try_hash().map_err(encoding_error)?;
    if hash.as_ref() != view.network_id().as_bytes()
        || head.network_id != *view.network_id().as_bytes()
        || !genesis.header().is_genesis()
        || genesis.header().creation_time().as_millis() != u128::from(head.recorded_at_unix_ms)
    {
        return Err(invalid);
    }
    if signed
        .initializer
        .as_ref()
        .is_none_or(|known| known.origin != *origin)
    {
        let authenticated = authenticate_genesis_initializer(view, &signed.committed, origin)?;
        signed.initializer = Some(authenticated);
    }
    let known = signed.initializer.as_mut().ok_or(invalid)?;
    let Some(provider) = subject else {
        if head.owner.is_some() || head.material != encode(&known.policy)? {
            return Err(invalid);
        }
        return Ok(None);
    };
    let initializer = genesis
        .network_entrypoint_at(origin.entrypoint_index as usize)
        .and_then(|entry| initializer_at(entry, known.instruction))
        .ok_or(invalid)?;
    let mut selected = None;
    for (index, entry) in initializer.providers.iter().enumerate() {
        // Decode in the original order, so the first refusal does not depend on reuse.
        if index == known.materials.len() {
            #[cfg(test)]
            GENESIS_MATERIAL_DECODES.with(|count| count.set(count.get() + 1));
            known.materials.push(decode_frame(&entry.material)?);
        }
        let material = &known.materials[index];
        if material.proposal.provider_id != *provider.as_bytes() {
            continue;
        }
        if selected.is_some() || head.owner.as_ref() != Some(&entry.owner) {
            return Err(invalid);
        }
        let projection = material
            .project(
                known.policy.network_id,
                known.policy.policy_id,
                known.policy.canonical_digest().map_err(policy_error)?,
            )
            .map_err(envelope_error)?;
        if head.material != encode(&projection)? {
            return Err(invalid);
        }
        selected = Some(index);
    }
    let selected = selected.ok_or(invalid)?;
    Ok(Some(known.materials[selected].clone()))
}

fn initializer_at(
    entry: &TransactionEntrypoint,
    instruction: usize,
) -> Option<&InitializeSorafsProviderAdmissionV1> {
    let TransactionEntrypoint::External(signed) = entry else {
        return None;
    };
    let Executable::Instructions(instructions) = signed.instructions() else {
        return None;
    };
    instructions.get(instruction)?.as_any().downcast_ref()
}

/// Authenticate the original transaction, its successful execution and its one
/// initializer. The result depends only on the network, the receipt and `origin`.
fn authenticate_genesis_initializer(
    view: &impl StateReadOnly,
    committed: &CommittedBlock,
    origin: &GenesisAdmissionOriginV1,
) -> Result<AuthenticatedInitializer, Error> {
    let invalid = Error::Rejected;
    let genesis = committed.block();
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
    for (index, instruction) in instructions.iter().enumerate() {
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
            matched = Some((index, initializer));
        }
    }
    let (instruction, initializer) = matched.ok_or(invalid)?;
    let policy = initializer
        .council
        .bind(*view.network_id().as_bytes())
        .map_err(|_| invalid)?;
    Ok(AuthenticatedInitializer {
        origin: *origin,
        instruction,
        policy,
        materials: Vec::new(),
    })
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

        let scan = |fixture: &Fixture, now| {
            with_finalized_provider_admission_records(&fixture.state.view(), now, |_, lookup| {
                [lookup(provider), lookup(provider)]
            })
            .unwrap()
            .map(|record| record.unwrap().is_some())
        };
        let paused = successor(&fixture.policy, |policy| policy.paused = true);
        configure(&mut fixture, &paused);
        assert_eq!(scan(&fixture, NOW + 3), [true; 2]);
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
        assert_eq!(scan(&fixture, NOW + 4), [true; 2]);
        assert!(
            admitted(&fixture, NOW + 4)
                .expect("current after resuming")
                .is_some()
        );

        let rotated = successor(&resumed, |policy| {
            policy.trusted_signers = vec![raw(&key(32))];
        });
        configure(&mut fixture, &rotated);
        assert_eq!(scan(&fixture, NOW + 5), [false; 2]);
        assert!(
            admitted(&fixture, NOW + 5).is_err(),
            "a signer rotation still requires the provider to renew"
        );
    }
}
