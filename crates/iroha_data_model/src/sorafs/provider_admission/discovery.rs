//! Bounded current provider authority and advert evidence at one certified World cut.
//!
//! A historical admission write cannot prove that no later revocation occurred.
//! This projection therefore authenticates the complete current World snapshot,
//! then the exact heads, council lineage and owner preimages. The recipient selects the
//! network, native schema and fresh certified decision independently. The response
//! carries no checkpoint and cannot choose its own trust root or freshness policy.

use super::{
    ProviderAdmissionCouncilPolicyV1,
    governance::{PROVIDER_ADMISSION_MAX_REVISIONS_V1, decode_frame},
    history::{AdmissionHistoryPathV1, AdmissionHistoryRecordV1, admission_history_path},
};
use crate::{
    account::AccountId,
    id::NetworkId,
    sorafs::capacity::ProviderId,
    sumeragi_finality::{
        FinalityError, VerifiedSumeragiBlock, VerifiedWorldStateSnapshotV1, WorldStateSnapshotV1,
    },
};
use iroha_crypto::Hash;
/// Exact current signer authority for the explicitly admitted account-read capability.
pub mod account_read;
/// Authenticated current signer control, including states awaiting enrollment.
pub mod stream_token_control;
use crate::sorafs::stream_token_custody::proof::{
    StreamTokenCustodyRecordProofRefV1, StreamTokenCustodyRecordProofV1, borrowed,
};
use sorafs_manifest::{
    AdmissionRecord, ProviderAdmissionCouncilPolicy, ProviderAdmissionEnvelopeV1,
    provider_admission::{
        ProviderAdmissionGenesisMaterialV1, compute_envelope_digest, verify_advert_against_record,
    },
    provider_advert::{ProviderAdvertV1, decode_provider_advert_v1},
};

/// Aggregate canonical response limit, independent of consensus validity.
pub const MAX_PROVIDER_DISCOVERY_BYTES_V1: usize = 32 * 1024 * 1024;
/// Maximum original signed advert frame retained by this portable projection.
pub const MAX_PROVIDER_DISCOVERY_ADVERT_BYTES_V1: usize = 256 * 1024;
/// Finite allowance for decoding discovery and checking its original material.
/// Norito counts each retained frame's bytes toward the cumulative element
/// budget. A pause history can span many individually small revision frames.
pub const PROVIDER_DISCOVERY_DECODE_LIMITS_V1: norito::DecodeLimits = norito::DecodeLimits::new(
    131_072,
    MAX_PROVIDER_DISCOVERY_BYTES_V1,
    MAX_PROVIDER_DISCOVERY_BYTES_V1,
    128 * 1024 * 1024,
    64,
);

// The head and its immediate predecessor already have their own proof fields.
const MAX_COUNCIL_HISTORY_FRAMES: usize = PROVIDER_ADMISSION_MAX_REVISIONS_V1 as usize - 2;

/// Exact current head and its immediate immutable predecessor, if one exists.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    norito::Encode,
    norito::Decode,
    iroha_schema::IntoSchema,
    norito::derive::JsonSerialize,
    norito::derive::JsonDeserialize,
    norito::NoritoSchema,
)]
#[norito(deny_unknown_fields, no_fast_from_json)]
#[norito_schema(
    name = "iroha_data_model::sorafs::provider_admission::discovery::ProviderAdmissionHeadProofV1"
)]
pub struct ProviderAdmissionHeadProofV1 {
    /// Original complete canonical `AdmissionHistoryRecordV1` bytes.
    pub head: Vec<u8>,
    /// Original preceding record bytes, absent only for revision one.
    #[norito(required)]
    pub predecessor: Option<Vec<u8>>,
}

/// Data-only provider discovery response; decoded values grant no authority.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    norito::Encode,
    norito::Decode,
    iroha_schema::IntoSchema,
    norito::derive::JsonSerialize,
    norito::derive::JsonDeserialize,
    norito::NoritoSchema,
)]
#[norito(deny_unknown_fields, no_fast_from_json)]
#[norito_schema(
    name = "iroha_data_model::sorafs::provider_admission::discovery::ProviderDiscoveryProofV1"
)]
pub struct ProviderDiscoveryProofV1 {
    /// Complete canonical hash preimages of the same certified native World.
    pub world: WorldStateSnapshotV1,
    /// Current native council policy head and immediate predecessor.
    pub council: ProviderAdmissionHeadProofV1,
    /// Older council revision frames from two before the head down to the
    /// admitted envelope's claimed revision, newest first.
    pub council_history: Vec<Vec<u8>>,
    /// Current native provider admission head and immediate predecessor.
    pub provider: ProviderAdmissionHeadProofV1,
    /// Exact native `world.provider_owners` row preimage.
    pub owner: AccountId,
    /// Complete canonical provider-signed advert, never an unauthenticated origin hint.
    pub advert: Vec<u8>,
    /// Current public native token custody; absence never authorizes account downloads.
    #[norito(required)]
    pub stream_token: Option<StreamTokenCustodyRecordProofV1>,
}

#[derive(norito::derive::NoritoSerialize, norito::derive::JsonSerialize)]
struct HeadRef<'a> {
    head: borrowed::Vec<'a, u8>,
    predecessor: Option<borrowed::Vec<'a, u8>>,
}
impl norito::NoritoSchema for HeadRef<'_> {
    fn nominal_name() -> String {
        <ProviderAdmissionHeadProofV1 as norito::NoritoSchema>::nominal_name()
    }
    fn frame_name() -> String {
        <ProviderAdmissionHeadProofV1 as norito::NoritoSchema>::frame_name()
    }
}

// The packed Norito derive classifies Vec fields by their last path segment.
// Stream each original byte vector with the same outer framing as Vec<Vec<u8>>.
mod borrowed_history {
    use norito::{
        core::{self, Encoder, SerializePayload},
        json::{self, BoundedJsonError, FastJsonWrite, JsonSerialize, JsonWriteSink},
    };

    pub(super) struct Vec<'a>(pub(super) &'a [&'a std::vec::Vec<u8>]);

    impl SerializePayload for Vec<'_> {
        fn serialize(&self, out: &mut Encoder<'_>) -> Result<(), norito::Error> {
            core::write_element_sequence::<std::vec::Vec<u8>, _>(out, self.0.iter().copied())
        }

        fn encoded_len_hint(&self) -> Option<usize> {
            core::sequence_encoded_len_hint(self.0.iter().copied())
        }

        fn encoded_len_exact(&self) -> Option<usize> {
            core::sequence_encoded_len_exact(self.0.iter().copied())
        }
    }

    impl FastJsonWrite for Vec<'_> {
        fn write_json(&self, out: &mut String) {
            json::write_json_unbounded(self, out);
        }

        fn write_json_to(&self, out: &mut dyn JsonWriteSink) -> Result<(), BoundedJsonError> {
            json::write_json_container(out, '[', ']', |out| {
                for (index, frame) in self.0.iter().enumerate() {
                    if index != 0 {
                        out.push(',')?;
                    }
                    frame.json_serialize_to(out)?;
                }
                Ok(())
            })
        }
    }
}

/// Borrowed encoder for the sole discovery response layout, without cloning World graphs.
#[derive(norito::derive::NoritoSerialize, norito::derive::JsonSerialize)]
pub struct ProviderDiscoveryProofRefV1<'a> {
    world: borrowed::Value<'a, WorldStateSnapshotV1>,
    council: HeadRef<'a>,
    council_history: borrowed_history::Vec<'a>,
    provider: HeadRef<'a>,
    owner: borrowed::Value<'a, AccountId>,
    advert: borrowed::Vec<'a, u8>,
    stream_token: Option<StreamTokenCustodyRecordProofRefV1<'a>>,
}
impl norito::NoritoSchema for ProviderDiscoveryProofRefV1<'_> {
    fn nominal_name() -> String {
        <ProviderDiscoveryProofV1 as norito::NoritoSchema>::nominal_name()
    }
    fn frame_name() -> String {
        <ProviderDiscoveryProofV1 as norito::NoritoSchema>::frame_name()
    }
}
impl<'a> ProviderDiscoveryProofRefV1<'a> {
    /// Borrow exact originals under the publisher's retained allocation budget.
    /// Construction grants no admission or finality authority.
    #[must_use]
    pub fn new(
        world: &'a WorldStateSnapshotV1,
        council: (&'a Vec<u8>, Option<&'a Vec<u8>>),
        council_history: &'a [&'a Vec<u8>],
        provider: (&'a Vec<u8>, Option<&'a Vec<u8>>),
        owner: &'a AccountId,
        advert: &'a Vec<u8>,
        stream_token: Option<(&'a Vec<u8>, &'a Vec<u8>)>,
    ) -> Self {
        Self {
            world: borrowed::Value(world),
            council: HeadRef {
                head: borrowed::Vec(council.0),
                predecessor: council.1.map(borrowed::Vec),
            },
            council_history: borrowed_history::Vec(council_history),
            provider: HeadRef {
                head: borrowed::Vec(provider.0),
                predecessor: provider.1.map(borrowed::Vec),
            },
            owner: borrowed::Value(owner),
            advert: borrowed::Vec(advert),
            stream_token: stream_token.map(|(head, record)| StreamTokenCustodyRecordProofRefV1 {
                head: borrowed::Vec(head),
                record: borrowed::Vec(record),
            }),
        }
    }
}

/// Current provider admission and signed advert authenticated at a caller-selected cut.
/// This does not grant stream-token issuance or authorize account spending.
#[derive(Debug, Clone)]
pub struct VerifiedProviderDiscoveryV1 {
    network_id: NetworkId,
    height: u64,
    context_id: Hash,
    owner: AccountId,
    admission: AdmissionRecord,
    advert: ProviderAdvertV1,
}

fn invalid(reason: &str) -> FinalityError {
    FinalityError(reason.into())
}
fn map_invalid(_: impl std::fmt::Display) -> FinalityError {
    invalid("Provider discovery material is invalid")
}

fn verify_predecessor(
    world: &VerifiedWorldStateSnapshotV1,
    subject: Option<ProviderId>,
    later: &AdmissionHistoryRecordV1,
    bytes: &Vec<u8>,
) -> Result<AdmissionHistoryRecordV1, FinalityError> {
    let previous = AdmissionHistoryRecordV1::decode_frame(bytes).map_err(map_invalid)?;
    world.verify_table_value(
        "world.smart_contract_state",
        &admission_history_path(
            subject,
            AdmissionHistoryPathV1::Revision(later.revision - 1),
        ),
        bytes,
    )?;
    if Some(previous.canonical_digest().map_err(map_invalid)?) != later.predecessor
        || previous.revision.checked_add(1) != Some(later.revision)
        || (previous.revision == 1) != previous.predecessor.is_none()
        || previous.network_id != later.network_id
        || previous.height == 0
        || previous.height > later.height
        || previous.recorded_at_unix_ms == 0
        || previous.recorded_at_unix_ms > later.recorded_at_unix_ms
        || previous.revoked
        || (previous.genesis_origin.is_some() && (previous.height != 1 || previous.revision != 1))
    {
        return Err(invalid(
            "Provider discovery predecessor differs from its successor",
        ));
    }
    Ok(previous)
}

impl ProviderAdmissionHeadProofV1 {
    fn verify(
        &self,
        world: &VerifiedWorldStateSnapshotV1,
        network: NetworkId,
        subject: Option<ProviderId>,
    ) -> Result<(AdmissionHistoryRecordV1, Option<AdmissionHistoryRecordV1>), FinalityError> {
        let head = AdmissionHistoryRecordV1::decode_frame(&self.head).map_err(map_invalid)?;
        if head.network_id != *network.as_bytes()
            || head.height == 0
            || head.height > world.height()
            || head.recorded_at_unix_ms == 0
            || head.recorded_at_unix_ms > world.block_time_ms()
            || head.revision == 0
            || head.revision > PROVIDER_ADMISSION_MAX_REVISIONS_V1
            || (head.revision == 1) != head.predecessor.is_none()
            || (head.revision == 1) != self.predecessor.is_none()
            || (head.genesis_origin.is_some() && (head.height != 1 || head.revision != 1))
        {
            return Err(invalid(
                "Provider discovery head is inconsistent with its certified cut",
            ));
        }
        world.verify_table_value(
            "world.smart_contract_state",
            &admission_history_path(subject, AdmissionHistoryPathV1::Head),
            &self.head,
        )?;
        world.verify_table_value(
            "world.smart_contract_state",
            &admission_history_path(subject, AdmissionHistoryPathV1::Revision(head.revision)),
            &self.head,
        )?;
        world.verify_smart_contract_state_absent(&admission_history_path(
            subject,
            AdmissionHistoryPathV1::Revision(head.revision + 1),
        ))?;
        let previous = self
            .predecessor
            .as_ref()
            .map(|bytes| verify_predecessor(world, subject, &head, bytes))
            .transpose()?;
        Ok((head, previous))
    }
}

fn council_policy(
    record: &AdmissionHistoryRecordV1,
) -> Result<ProviderAdmissionCouncilPolicyV1, FinalityError> {
    let policy: ProviderAdmissionCouncilPolicyV1 =
        decode_frame(&record.material).map_err(map_invalid)?;
    policy.validate().map_err(map_invalid)?;
    if record.revoked
        || record.owner.is_some()
        || policy.revision != record.revision
        || policy.network_id != record.network_id
        || (record.genesis_origin.is_some() && policy.paused)
    {
        return Err(invalid(
            "Provider discovery council policy differs from its native revision",
        ));
    }
    Ok(policy)
}

impl ProviderDiscoveryProofV1 {
    fn honoured_policy(
        &self,
        world: &VerifiedWorldStateSnapshotV1,
        head: &AdmissionHistoryRecordV1,
        previous: Option<AdmissionHistoryRecordV1>,
        provider: &AdmissionHistoryRecordV1,
        claimed_revision: u64,
    ) -> Result<ProviderAdmissionCouncilPolicyV1, FinalityError> {
        if claimed_revision == 0
            || claimed_revision > head.revision
            || u64::try_from(self.council_history.len()).ok()
                != Some((head.revision - claimed_revision).saturating_sub(1))
        {
            return Err(invalid(
                "Provider discovery does not carry the exact claimed council history",
            ));
        }
        // The genesis initializer writes the council and all of its provider
        // projections in the same instruction. A later signed admission has
        // no such origin, even if it still relies on the genesis council.
        let claimed = |policy, record: &AdmissionHistoryRecordV1| {
            if provider.genesis_origin.is_some()
                && (provider.genesis_origin != record.genesis_origin
                    || provider.recorded_at_unix_ms != record.recorded_at_unix_ms)
            {
                return Err(invalid("Provider discovery genesis origins differ"));
            }
            Ok(policy)
        };
        let policy = council_policy(head)?;
        let Some(mut record) = previous else {
            return claimed(policy, head);
        };
        let mut earlier = council_policy(&record)?;
        if claimed_revision == head.revision {
            policy.validate_successor(&earlier).map_err(map_invalid)?;
            return claimed(policy, head);
        }
        policy
            .validate_admission_preserving_successor(&earlier)
            .map_err(map_invalid)?;
        for bytes in &self.council_history {
            record = verify_predecessor(world, None, &record, bytes)?;
            let previous_policy = council_policy(&record)?;
            earlier
                .validate_admission_preserving_successor(&previous_policy)
                .map_err(map_invalid)?;
            earlier = previous_policy;
        }
        claimed(earlier, &record)
    }

    /// Decode the sole canonical response under fixed byte and allocation limits.
    /// # Errors
    /// Oversized, malformed, noncanonical or resource-exhausting input.
    pub fn decode_frame(bytes: &[u8]) -> Result<Self, norito::core::Error> {
        if bytes.len() > MAX_PROVIDER_DISCOVERY_BYTES_V1 {
            return Err(norito::core::Error::Message(
                "provider discovery exceeds its bound".into(),
            ));
        }
        let proof: Self =
            norito::decode_canonical_with_limits(bytes, PROVIDER_DISCOVERY_DECODE_LIMITS_V1)?;
        if proof.council_history.len() > MAX_COUNCIL_HISTORY_FRAMES {
            return Err(norito::core::Error::Message(
                "provider discovery council history exceeds its revision bound".into(),
            ));
        }
        Ok(proof)
    }

    /// Authenticate current authority and the exact signed advert at an independently selected cut.
    ///
    /// `expected_schema` must come from the installed qualified native registry,
    /// never from this response. The caller must first enforce its own finality
    /// freshness policy; an old certified block remains historical evidence.
    /// # Errors
    /// Wrong network, provider, schema or state; revoked, superseded or expired admission;
    /// malformed lineage; altered advert, key, signature or resource bounds.
    pub fn verify(
        &self,
        expected_network: NetworkId,
        expected_provider: ProviderId,
        expected_schema: Hash,
        block: &VerifiedSumeragiBlock,
        now_unix_seconds: u64,
    ) -> Result<VerifiedProviderDiscoveryV1, FinalityError> {
        if block.commitment().schedule.current.network_id != expected_network
            || self.world.schema_hash != expected_schema
            || self.advert.is_empty()
            || self.advert.len() > MAX_PROVIDER_DISCOVERY_ADVERT_BYTES_V1
            || self.council_history.len() > MAX_COUNCIL_HISTORY_FRAMES
            || norito::canonical_frame_len(self).map_err(map_invalid)?
                > MAX_PROVIDER_DISCOVERY_BYTES_V1
        {
            return Err(invalid(
                "Provider discovery network, schema or resource bound differs",
            ));
        }
        let world = self.world.authenticate(block)?;
        let (council, council_previous) = self.council.verify(&world, expected_network, None)?;
        let (provider, provider_previous) =
            self.provider
                .verify(&world, expected_network, Some(expected_provider))?;
        if provider.revoked || provider.owner.as_ref() != Some(&self.owner) {
            return Err(invalid(
                "Provider discovery admission is revoked or its owner differs",
            ));
        }
        world.verify_table_value("world.provider_owners", &expected_provider, &self.owner)?;
        let envelope: ProviderAdmissionEnvelopeV1 =
            decode_frame(&provider.material).map_err(map_invalid)?;
        if envelope.proposal.provider_id != *expected_provider.as_bytes()
            || envelope.admission_revision != provider.revision
            || now_unix_seconds < envelope.issued_at
            || now_unix_seconds.max(world.block_time_ms() / 1000) >= envelope.retention_epoch
        {
            return Err(invalid(
                "Provider discovery admission identity or validity differs",
            ));
        }
        if let Some(previous) = provider_previous {
            let previous: ProviderAdmissionEnvelopeV1 =
                decode_frame(&previous.material).map_err(map_invalid)?;
            if envelope.expected_current_event_digest
                != Some(compute_envelope_digest(&previous).map_err(map_invalid)?)
            {
                return Err(invalid(
                    "Provider discovery renewal does not bind its predecessor",
                ));
            }
        }
        let policy = self.honoured_policy(
            &world,
            &council,
            council_previous,
            &provider,
            envelope.policy_revision,
        )?;
        let admission = if provider.genesis_origin.is_some() {
            // The exact native head was authenticated above under the qualified
            // schema and original genesis-bound certified execution. Reconstruct
            // only its canonical genesis material; never claim council signatures.
            let material = ProviderAdmissionGenesisMaterialV1 {
                proposal: envelope.proposal.clone(),
                advert_body: envelope.advert_body.clone(),
                issued_at: envelope.issued_at,
                retention_epoch: envelope.retention_epoch,
            };
            let record = AdmissionRecord::from_genesis_material(
                &material,
                policy.network_id,
                policy.policy_id,
                policy.canonical_digest().map_err(map_invalid)?,
            )
            .map_err(map_invalid)?;
            if record.envelope() != &envelope || policy.revision != 1 || policy.paused {
                return Err(invalid(
                    "Provider discovery genesis material differs from its native head",
                ));
            }
            record
        } else {
            policy
                .verify_envelope_policy_claim(&envelope, now_unix_seconds)
                .map_err(map_invalid)?;
            let council = ProviderAdmissionCouncilPolicy::new(
                policy.trusted_signers.iter().copied(),
                usize::from(policy.signature_threshold),
            )
            .map_err(map_invalid)?;
            let digest = compute_envelope_digest(&envelope).map_err(map_invalid)?;
            AdmissionRecord::from_retained_envelope(envelope, &council, digest)
                .map_err(map_invalid)?
        };
        let advert = decode_provider_advert_v1(&self.advert).map_err(map_invalid)?;
        if !advert.signature_strict {
            return Err(invalid("Provider discovery requires a signed advert"));
        }
        advert
            .validate_with_body(now_unix_seconds.max(world.block_time_ms() / 1000))
            .map_err(map_invalid)?;
        advert.verify_signature().map_err(map_invalid)?;
        verify_advert_against_record(&advert, &admission).map_err(map_invalid)?;
        Ok(VerifiedProviderDiscoveryV1 {
            network_id: expected_network,
            height: block.height(),
            context_id: block.context_id(),
            owner: self.owner.clone(),
            admission,
            advert,
        })
    }
}

impl VerifiedProviderDiscoveryV1 {
    /// Independently selected genesis-bound network.
    #[must_use]
    pub fn network_id(&self) -> NetworkId {
        self.network_id
    }
    /// Height of the exact authenticated current-state projection.
    #[must_use]
    pub fn height(&self) -> u64 {
        self.height
    }
    /// Native certified decision identity at that height.
    #[must_use]
    pub fn context_id(&self) -> Hash {
        self.context_id
    }
    /// Exact current native provider owner.
    #[must_use]
    pub fn owner(&self) -> &AccountId {
        &self.owner
    }
    /// Exact current admission envelope, including its authorized advert key/body.
    #[must_use]
    pub fn admission(&self) -> &AdmissionRecord {
        &self.admission
    }
    /// Provider-signed advert bound to the same authenticated admission.
    #[must_use]
    pub fn advert(&self) -> &ProviderAdvertV1 {
        &self.advert
    }
}

#[cfg(test)]
mod tests;
