//! Same-State provider admission heads, immutable history and authenticated current lookup.

mod originals;
pub use originals::{
    GenesisProviderOriginalsReadErrorV1, classify_genesis_provider_admission_originals_v1,
    with_genesis_provider_admission_originals_v1,
};

use crate::{
    query::signer_finality::certified_block_v1,
    state::{StateReadOnly, WorldReadOnly},
    sumeragi::certified_chain::{CertifiedBlock, CertifiedChain, CommittedBlock, committed_block},
};
use iroha_data_model::sorafs::{
    capacity::ProviderId,
    provider_admission::{
        ProviderAdmissionCouncilPolicyV1,
        governance::{PROVIDER_ADMISSION_MAX_REVISIONS_V1, decode_frame},
    },
};
use mv::storage::StorageReadOnly;
use sorafs_manifest::{
    AdmissionRecord, ProviderAdmissionCouncilPolicy, ProviderAdmissionEnvelopeV1,
};

/// Native admission is unavailable, malformed, stale or not finalized at this exact State cut.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("native provider admission unavailable")]
pub struct ProviderAdmissionErrorV1;
pub(crate) type Error = ProviderAdmissionErrorV1;

pub(crate) use iroha_data_model::sorafs::provider_admission::history::{
    AdmissionHistoryPathV1, AdmissionHistoryRecordV1, GenesisAdmissionOriginV1,
    admission_history_path as path,
};

pub(crate) fn encode<T: norito::core::NoritoSerialize>(value: &T) -> Result<Vec<u8>, Error> {
    iroha_data_model::sorafs::provider_admission::history::encode_history_value(value)
        .map_err(|_| ProviderAdmissionErrorV1)
}
pub(crate) fn digest(record: &AdmissionHistoryRecordV1) -> Result<[u8; 32], Error> {
    record
        .canonical_digest()
        .map_err(|_| ProviderAdmissionErrorV1)
}
fn decode_record(bytes: &[u8]) -> Result<AdmissionHistoryRecordV1, Error> {
    AdmissionHistoryRecordV1::decode_frame(bytes).map_err(|_| ProviderAdmissionErrorV1)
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
        return Err(ProviderAdmissionErrorV1);
    }
    let retained = world
        .smart_contract_state()
        .get(&path(
            subject,
            AdmissionHistoryPathV1::Revision(head.revision),
        ))
        .ok_or(ProviderAdmissionErrorV1)?;
    if retained != bytes
        || world
            .smart_contract_state()
            .get(&path(
                subject,
                AdmissionHistoryPathV1::Revision(head.revision + 1),
            ))
            .is_some()
    {
        return Err(ProviderAdmissionErrorV1);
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
    let invalid = ProviderAdmissionErrorV1;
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
    let policy: ProviderAdmissionCouncilPolicyV1 =
        decode_frame(&head.material).map_err(|_| ProviderAdmissionErrorV1)?;
    policy.validate().map_err(|_| ProviderAdmissionErrorV1)?;
    if policy.revision != head.revision
        || policy.network_id != head.network_id
        || head.revoked
        || head.owner.is_some()
    {
        return Err(ProviderAdmissionErrorV1);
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
    .map_err(|_| ProviderAdmissionErrorV1)
}
// A scan can encounter providers that have not renewed after a council rotation.
// Walk both predecessor chains lazily, once per certified view. Each retained
// policy has at most 32 signers and the head bounds the walk to 1,024 revisions.
#[derive(Default)]
struct CouncilHistory(Vec<(AdmissionHistoryRecordV1, ProviderAdmissionCouncilPolicyV1)>);

impl CouncilHistory {
    fn superseded(
        &mut self,
        genesis: &mut GenesisRead<'_, impl StateReadOnly>,
        current: &ProviderAdmissionCouncilPolicyV1,
        provider: &AdmissionHistoryRecordV1,
        revision: u64,
    ) -> Result<&ProviderAdmissionCouncilPolicyV1, Error> {
        let invalid = ProviderAdmissionErrorV1;
        if revision == 0 || revision >= current.revision {
            return Err(invalid);
        }
        let index = usize::try_from(current.revision - revision).map_err(|_| invalid)?;
        if self.0.is_empty() {
            let head = read_head(genesis.view.world(), None)?.ok_or(invalid)?;
            self.0.push((head, current.clone()));
        }
        while self.0.len() <= index {
            let (head, policy) = self.0.last().ok_or(invalid)?;
            let prior = previous_record(genesis.view.world(), None, head)?;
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
            policy.validate_successor(&previous).map_err(|_| invalid)?;
            self.0.push((prior, previous));
        }
        let (original, policy) = &self.0[index];
        let successor = &self.0[index - 1].0;
        if policy.paused
            || !(original.height..=successor.height).contains(&provider.height)
            || !(original.recorded_at_unix_ms..=successor.recorded_at_unix_ms)
                .contains(&provider.recorded_at_unix_ms)
        {
            return Err(invalid);
        }
        Ok(policy)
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
        return Err(ProviderAdmissionErrorV1);
    }
    if head.revoked {
        return Ok(None);
    }
    // Governance can remove or rebind a provider while retaining its admission
    // evidence. Only its recorded owner may use it. Verify inactive candidates
    // against that original evidence before omitting them from a batch.
    let owner_matches = head.owner.as_ref() == world.provider_owners().get(&provider);
    if !owner_matches && matches!(lookup, AdmissionLookup::Direct) {
        return Err(ProviderAdmissionErrorV1);
    }
    let envelope: ProviderAdmissionEnvelopeV1 =
        decode_frame(&head.material).map_err(|_| ProviderAdmissionErrorV1)?;
    if envelope.proposal.provider_id != *provider.as_bytes()
        || envelope.admission_revision != head.revision
    {
        return Err(ProviderAdmissionErrorV1);
    }
    // A fast ledger cannot activate a future local credential and a slow
    // local clock cannot extend one past its certified expiry.
    let superseded = envelope.policy_revision < policy.revision;
    let current = owner_matches
        && !superseded
        && now_secs >= envelope.issued_at
        && expiry_time_secs < envelope.retention_epoch;
    // An old policy can authenticate an inactive row but can never grant access.
    // Direct reads still reject stale evidence. Scans also reject any gap or
    // substitution in the retained policy or provider history.
    let policy = match lookup {
        AdmissionLookup::Direct if !current => return Err(ProviderAdmissionErrorV1),
        AdmissionLookup::Candidate(history) if superseded => {
            history.superseded(genesis, policy, &head, envelope.policy_revision)?
        }
        _ => policy,
    };
    if head.revision > 1 {
        let previous = world
            .smart_contract_state()
            .get(&path(
                Some(provider),
                AdmissionHistoryPathV1::Revision(head.revision - 1),
            ))
            .ok_or(ProviderAdmissionErrorV1)?;
        let previous = decode_record(previous)?;
        let previous_envelope: ProviderAdmissionEnvelopeV1 =
            decode_frame(&previous.material).map_err(|_| ProviderAdmissionErrorV1)?;
        let previous_digest =
            sorafs_manifest::provider_admission::compute_envelope_digest(&previous_envelope)
                .map_err(|_| ProviderAdmissionErrorV1)?;
        if envelope.expected_current_event_digest != Some(previous_digest) {
            return Err(ProviderAdmissionErrorV1);
        }
    }
    if head.genesis_origin.is_some() {
        let material = genesis
            .authenticate(Some(provider), &head)?
            .ok_or(ProviderAdmissionErrorV1)?;
        if (envelope.policy_id, envelope.policy_revision) != (policy.policy_id, policy.revision)
            || envelope.policy_digest
                != policy
                    .canonical_digest()
                    .map_err(|_| ProviderAdmissionErrorV1)?
        {
            return Err(ProviderAdmissionErrorV1);
        }
        return AdmissionRecord::from_genesis_material(
            &material,
            policy.network_id,
            policy.policy_id,
            policy
                .canonical_digest()
                .map_err(|_| ProviderAdmissionErrorV1)?,
        )
        .map(|record| current.then_some(record))
        .map_err(|_| ProviderAdmissionErrorV1);
    }
    let verification_time = if current {
        now_secs
    } else {
        head.recorded_at_unix_ms / 1_000
    };
    policy
        .verify_envelope_policy_claim(&envelope, verification_time)
        .map_err(|_| ProviderAdmissionErrorV1)?;
    let envelope_digest = sorafs_manifest::provider_admission::compute_envelope_digest(&envelope)
        .map_err(|_| ProviderAdmissionErrorV1)?;
    AdmissionRecord::from_retained_envelope(envelope, &council(policy)?, envelope_digest)
        .map(|record| current.then_some(record))
        .map_err(|_| ProviderAdmissionErrorV1)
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

    let invalid = ProviderAdmissionErrorV1;
    let start = AdmissionHistoryStart::offchain();
    with_native_check_read_limits(|| {
        let height = u64::try_from(view.height()).map_err(|_| invalid)?;
        let reader = SignerCertifiedWalkV1::new(view).map_err(|_| invalid)?;
        let current = reader
            .walk(height, height)
            .next()
            .ok_or(invalid)?
            .map_err(|_| invalid)?;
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
        authenticate_current_head(&mut genesis)?;
        let policy = read_policy(view.world())?.ok_or(invalid)?;
        if policy.network_id != *view.network_id().as_bytes() || policy.paused {
            return Err(invalid);
        }
        let mut councils = CouncilHistory::default();
        let mut failed = false;
        let result = inspect(ledger_ms, &mut |provider| {
            if failed {
                return Err(invalid);
            }
            let admission = active_record(
                &mut genesis,
                provider,
                &policy,
                admission_time_secs,
                expiry_time_secs,
                AdmissionLookup::Candidate(&mut councils),
            );
            failed = admission.is_err();
            admission
        });
        if failed { Err(invalid) } else { Ok(result) }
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
        .ok_or(ProviderAdmissionErrorV1)?
        / 1_000;
    let Some(policy) = read_policy(view.world())? else {
        return Ok(None);
    };
    if policy.network_id != *view.network_id().as_bytes() || policy.paused {
        return Err(ProviderAdmissionErrorV1);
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
    let block = current
        .in_view(view)
        .map_err(|_| ProviderAdmissionErrorV1)?;
    if block.height() != view.height() as u64
        || Some(block.block_hash()) != view.block_hashes().last().copied()
    {
        return Err(ProviderAdmissionErrorV1);
    }
    read_current_provider_admission(GenesisRead::at_start(view, start), provider, now_secs)
}

fn authenticate_current(view: &impl StateReadOnly) -> Result<(), Error> {
    certify_current_block(view)?;
    authenticate_current_head(&mut GenesisRead::new(view))
}

fn certify_current_block(view: &impl StateReadOnly) -> Result<CertifiedBlock, Error> {
    let height = u64::try_from(view.block_hashes().len()).map_err(|_| ProviderAdmissionErrorV1)?;
    let hash = view
        .block_hashes()
        .last()
        .map(|hash| *hash.as_ref())
        .ok_or(ProviderAdmissionErrorV1)?;
    let chain = CertifiedChain::new(view).map_err(|_| ProviderAdmissionErrorV1)?;
    certified_block_v1(&chain, height, hash).map_err(|_| ProviderAdmissionErrorV1)
}

fn authenticate_current_head(
    genesis: &mut GenesisRead<'_, impl StateReadOnly>,
) -> Result<(), Error> {
    let view = genesis.view;
    let height = u64::try_from(view.block_hashes().len()).map_err(|_| ProviderAdmissionErrorV1)?;
    if let Some(head) = read_head(view.world(), None)? {
        if head.height > height {
            return Err(ProviderAdmissionErrorV1);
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
        .transpose()
        .map_err(|_| ProviderAdmissionErrorV1)?
        .unwrap_or(0);
    if count > iroha_data_model::sorafs::provider_admission::governance::PROVIDER_ADMISSION_MAX_PROVIDERS_V1 {
        return Err(ProviderAdmissionErrorV1);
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
/// authenticated, the policy belongs to another network or is paused, or its
/// council cannot be constructed.
pub fn read_finalized_admission_council_v1(
    view: &impl StateReadOnly,
) -> Result<Option<ProviderAdmissionCouncilPolicy>, Error> {
    authenticate_current(view)?;
    read_policy(view.world())?
        .map(|policy| {
            if policy.network_id != *view.network_id().as_bytes() || policy.paused {
                return Err(ProviderAdmissionErrorV1);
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
            read: |view| committed_block(view, 1).map_err(|_| ProviderAdmissionErrorV1),
        }
    }

    fn at_start(view: &'a V, start: AdmissionHistoryStart) -> Self {
        let mut genesis = Self::new(view);
        if let AdmissionHistoryStart::VerifiedCheckpoint = start {
            // Each target read still opens the original H1 frame in this captured Kura.
            genesis.read = |view| {
                view.canonical_history()
                    .executed_receipt_from_checkpoints(std::num::NonZeroUsize::MIN)
                    .map_err(|_| ProviderAdmissionErrorV1)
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
        let invalid = ProviderAdmissionErrorV1;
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
    let invalid = ProviderAdmissionErrorV1;
    let genesis = committed.block();
    let hash = genesis.hash();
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
    signed.verify_signature().map_err(|_| invalid)?;
    let anchor = committed.entry_anchor(&entry.hash()).map_err(|_| invalid)?;
    if anchor.entry_index() != origin.entrypoint_index
        || !genesis
            .network_execution_proof(&entry.hash())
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
        if *iroha_crypto::Hash::new(norito::encode_canonical(initializer).map_err(|_| invalid)?)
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
            decode_frame(&entry.material).map_err(|_| invalid)?;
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
                policy.canonical_digest().map_err(|_| invalid)?,
            )
            .map_err(|_| invalid)?;
        if head.material != encode(&projection)? {
            return Err(invalid);
        }
        selected = Some(material);
    }
    selected.map(Some).ok_or(invalid)
}
