//! Bounded ordinary operational reads and exact institutional checker payloads.
//!
//! These reads authenticate the caller at Torii; their JSON is not a finality proof.
//! Structural review binds the signing intent to an exact retained occurrence. Native
//! execution independently enforces the current ledger state, and monetary completion
//! requires the separate certified institutional accounting evidence.
use std::{num::NonZeroU32, time::Duration};

use base64::Engine as _;
use iroha_crypto::{Hash, HashOf};
use iroha_data_model::{
    NetworkId,
    account::AccountId,
    institutional_fee::{InstitutionalFeeProposalStatusV1, InstitutionalFeeProposalV1},
    isi::{
        InstructionBox,
        institutional_fee::{ApproveInstitutionalPaymentV1, CancelInstitutionalPaymentV1},
    },
    transaction::{FeePaymentIntent, TransactionBuilder},
};
use iroha_executor_data_model::isi::multisig::{
    MultisigApprove, MultisigProposalId, MultisigProposalNonce, MultisigProposalValue,
    MultisigPropose, MultisigSpec,
};
use norito::derive::{JsonDeserialize, JsonSerialize};

use crate::{
    institutional_payment_admission::{
        INSTITUTIONAL_PROPOSAL_PAYLOAD_MAX_BYTES, INSTITUTIONAL_PROPOSAL_SIGNATURE_LIFETIME_MS,
    },
    institutional_payment_commitments::InstitutionalCommitmentPreimagesV1,
    institutional_payment_quote::registered_spec,
};

/// Maximum returned originals per ordinary page.
pub const INSTITUTIONAL_OPERATION_PAGE_LIMIT: usize = 32;
/// Maximum inspected rows in one payer's ordered table range.
pub const INSTITUTIONAL_OPERATION_SCAN_LIMIT: usize = 128;
/// Complete operational JSON response bound.
pub const INSTITUTIONAL_OPERATION_RESPONSE_MAX_BYTES: usize = 256 * 1024;
/// Maximum exact retained original frame accepted by this operational corridor.
pub const INSTITUTIONAL_OPERATION_ORIGINAL_MAX_BYTES: usize = 64 * 1024;

/// One concrete payer and exact ordered lifecycle filter; no alias or issuer widening.
#[derive(Debug, Clone, PartialEq, Eq, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
pub struct InstitutionalProposalsQueryV1 {
    /// Exact layout, one.
    pub schema_version: u16,
    /// Canonical native payer.
    pub account_id: AccountId,
    /// Nonempty strictly native-ordered lifecycle set.
    pub statuses: Vec<InstitutionalFeeProposalStatusV1>,
    /// Canonical cursor from the same payer and filter, or explicit null.
    #[norito(required)]
    pub cursor: Option<String>,
    /// Positive count no greater than 32.
    pub limit: u32,
}
/// One exact original lookup; absence is explicit and never a terminal outcome.
#[derive(Debug, Clone, PartialEq, Eq, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
pub struct InstitutionalProposalResolveV1 {
    /// Exact layout, one.
    pub schema_version: u16,
    /// Canonical native payer.
    pub account_id: AccountId,
    /// Exact marked native occurrence in canonical lower hexadecimal.
    pub proposal_id: String,
    /// Exact optional generic cancellation occurrence; explicit null omits the point lookup.
    #[norito(required)]
    pub cancellation_proposal_id: Option<MultisigProposalId>,
}
/// Exact current registration observation, separate from each original retained spec.
#[derive(Debug, Clone, PartialEq, Eq, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
pub struct InstitutionalOperationalObservationV1 {
    /// Exact layout, one.
    pub schema_version: u16,
    /// Native network reported by this operational endpoint; not a trust anchor.
    pub network_id: NetworkId,
    /// Concrete payer used by the range or point lookup.
    pub account_id: AccountId,
    /// Observed committed height as canonical decimal text; not certified here.
    pub observed_height: String,
    /// Observed ledger time as canonical decimal text; not certified here.
    pub observed_at_ms: String,
    /// Exact current native MultisigSpec frame; explicit null if not registered.
    #[norito(required)]
    pub current_multisig_spec_base64: Option<String>,
}
/// Ordinary page. An empty page with a cursor means a bounded scan, not absence.
#[derive(Debug, Clone, PartialEq, Eq, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
pub struct InstitutionalProposalsPageV1 {
    /// Current operational coordinates and registration.
    pub observation: InstitutionalOperationalObservationV1,
    /// Exact original native rows in occurrence-key order, including original spec custody.
    pub proposals: Vec<InstitutionalFeeProposalV1>,
    /// Last scanned key, or explicit null at the end of this payer range.
    #[norito(required)]
    pub next_cursor: Option<String>,
}
/// One ordinary original, with absence explicitly distinguished from a lifecycle result.
#[derive(Debug, Clone, PartialEq, Eq, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
pub struct InstitutionalProposalResolvedV1 {
    /// Current operational coordinates and registration.
    pub observation: InstitutionalOperationalObservationV1,
    /// Exact retained original or explicit null. No synthetic expired/canceled row.
    #[norito(required)]
    pub proposal: Option<InstitutionalFeeProposalV1>,
    /// Exact requested pending wrapper, or explicit null for no request/absent native row.
    #[norito(required)]
    pub cancellation: Option<InstitutionalCancellationOriginalV1>,
}
/// Exact existing native cancellation frame carried by JSON, not a new binary frame.
#[derive(Debug, Clone, PartialEq, Eq, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
pub struct InstitutionalCancellationOriginalV1 {
    /// Original network/payer/nonce occurrence; not the instruction fingerprint.
    pub proposal_id: MultisigProposalId,
    /// Exact marked native instruction fingerprint in lowercase hexadecimal.
    pub instructions_hash_hex: String,
    /// Canonical padded base64 of the existing MultisigProposalValue frame, at most 64 KiB.
    pub native_base64: String,
}
impl InstitutionalCancellationOriginalV1 {
    /// Decode the retained native wrapper and bind it to the exact institutional target.
    /// This proves structural intent only, neither finality nor current signing permission.
    /// # Errors
    /// Noncanonical/oversized frame, wrong occurrence, target, fingerprint or native interval.
    pub fn decode_for(
        &self,
        original: &InstitutionalFeeProposalV1,
    ) -> Result<MultisigProposalValue, String> {
        let maximum = INSTITUTIONAL_OPERATION_ORIGINAL_MAX_BYTES;
        if self.native_base64.is_empty() || self.native_base64.len() > maximum.div_ceil(3) * 4 {
            return Err("cancellation native frame text exceeds operational bound".into());
        }
        let frame = base64::engine::general_purpose::STANDARD
            .decode(&self.native_base64)
            .map_err(|e| e.to_string())?;
        if frame.len() > maximum
            || base64::engine::general_purpose::STANDARD.encode(&frame) != self.native_base64
        {
            return Err("cancellation native frame is not bounded canonical base64".into());
        }
        let wrapper: MultisigProposalValue =
            norito::decode_from_bytes(&frame).map_err(|e| e.to_string())?;
        if norito::encode_canonical(&wrapper).map_err(|e| e.to_string())? != frame {
            return Err("cancellation original is not canonical native framing".into());
        }
        let sole: InstructionBox = CancelInstitutionalPaymentV1 {
            account_id: original.terms.account_id.clone(),
            proposal_id: original.proposal_id,
            terms_hash: original.terms_hash,
        }
        .into();
        if wrapper.network_id != original.terms.network_id
            || wrapper.proposal_id != self.proposal_id
            || wrapper.proposal_id
                != MultisigProposalId::derive(
                    &original.terms.network_id,
                    &original.terms.account_id,
                    &wrapper.proposal_nonce,
                )
            || wrapper.instructions != vec![sole]
            || wrapper.expires_at_ms <= wrapper.proposed_at_ms
            || wrapper.transaction_ttl_ms.is_some_and(|ttl| {
                wrapper.proposed_at_ms.checked_add(ttl.get()) != Some(wrapper.expires_at_ms)
            })
            || wrapper.approvals.is_empty()
            || institutional_operation_hash(&self.instructions_hash_hex)?
                != Hash::from(HashOf::new(&wrapper.instructions))
        {
            return Err("cancellation native original differs from its exact occurrence/target/fingerprint/interval".into());
        }
        Ok(wrapper)
    }
}
#[derive(Debug, Clone, PartialEq, Eq, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct Cursor {
    account_id: AccountId,
    statuses: Vec<InstitutionalFeeProposalStatusV1>,
    after_proposal_id: String,
}
/// Parse a canonical marked native proposal identity without normalizing aliases.
/// # Errors
/// Wrong size, casing, encoding or native hash marker.
pub fn institutional_operation_hash(value: &str) -> Result<Hash, String> {
    if value.len() != 64
        || !value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err("institutional occurrence must be canonical lowercase native hash".into());
    }
    let bytes: [u8; 32] = hex::decode(value)
        .map_err(|e| e.to_string())?
        .try_into()
        .map_err(|_| "wrong hash length")?;
    Hash::from_marked_bytes(bytes)
        .ok_or_else(|| "institutional occurrence lacks native hash marker".into())
}
fn decimal(value: &str) -> Result<u64, String> {
    if value.is_empty()
        || value.len() > 20
        || (value.len() > 1 && value.starts_with('0'))
        || !value.bytes().all(|b| b.is_ascii_digit())
    {
        return Err("observation coordinate must be canonical unsigned decimal".into());
    }
    value
        .parse()
        .map_err(|_| "observation coordinate exceeds uint64".into())
}
impl InstitutionalProposalsQueryV1 {
    /// Validate the closed filter and canonical same-request cursor.
    /// # Errors
    /// Invalid limit, payer, filter, cursor identity or cursor encoding.
    pub fn validate(&self) -> Result<Option<[u8; 32]>, String> {
        if self.schema_version != 1
            || self.account_id.multisig_policy().is_none()
            || !(1..=INSTITUTIONAL_OPERATION_PAGE_LIMIT as u32).contains(&self.limit)
            || self.statuses.is_empty()
            || self.statuses.len() > 4
            || self.statuses.windows(2).any(|pair| pair[0] >= pair[1])
        {
            return Err("invalid institutional payer/filter/page bound".into());
        }
        let Some(encoded) = &self.cursor else {
            return Ok(None);
        };
        if encoded.len() > 4096
            || encoded.len() % 2 != 0
            || !encoded
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err("invalid institutional cursor encoding".into());
        }
        let bytes = hex::decode(encoded).map_err(|e| e.to_string())?;
        let cursor: Cursor = norito::json::from_slice(&bytes).map_err(|e| e.to_string())?;
        if cursor.account_id != self.account_id
            || cursor.statuses != self.statuses
            || norito::json::to_vec(&cursor).map_err(|e| e.to_string())? != bytes
        {
            return Err("institutional cursor belongs to another payer or filter".into());
        }
        Ok(Some(
            *institutional_operation_hash(&cursor.after_proposal_id)?.as_ref(),
        ))
    }
    /// Encode the exact last scanned native key, retaining payer and filter identity.
    /// # Errors
    /// Request is invalid or canonical JSON encoding fails.
    pub fn cursor_after(&self, after: Hash) -> Result<String, String> {
        self.validate()?;
        let bytes = norito::json::to_vec(&Cursor {
            account_id: self.account_id.clone(),
            statuses: self.statuses.clone(),
            after_proposal_id: hex::encode(after.as_ref()),
        })
        .map_err(|e| e.to_string())?;
        Ok(hex::encode(bytes))
    }
}
impl InstitutionalProposalResolveV1 {
    /// Validate the exact point lookup.
    /// # Errors
    /// Unsupported schema, nonmultisig payer or invalid native occurrence.
    pub fn validate(&self) -> Result<Hash, String> {
        if self.schema_version != 1 || self.account_id.multisig_policy().is_none() {
            return Err("invalid institutional resolve payer/schema".into());
        }
        institutional_operation_hash(&self.proposal_id)
    }
}
impl InstitutionalOperationalObservationV1 {
    /// Check structural coordinates and decode the exact current registered controller.
    /// This establishes no finality or server freshness authority.
    /// # Errors
    /// Invalid structure, wrong expected network/payer, or noncanonical native spec.
    pub fn validate(
        &self,
        network: NetworkId,
        payer: &AccountId,
    ) -> Result<Option<MultisigSpec>, String> {
        if self.schema_version != 1
            || self.network_id != network
            || &self.account_id != payer
            || decimal(&self.observed_height)? == 0
        {
            return Err("operational observation identity mismatch".into());
        }
        decimal(&self.observed_at_ms)?;
        self.current_multisig_spec_base64
            .as_deref()
            .map(|encoded| {
                if encoded.len() > 12 * 1024 {
                    return Err("current spec text exceeds native bound".into());
                }
                let frame = base64::engine::general_purpose::STANDARD
                    .decode(encoded)
                    .map_err(|e| e.to_string())?;
                if base64::engine::general_purpose::STANDARD.encode(&frame) != encoded {
                    return Err("current spec is not canonical padded base64".into());
                }
                exact_spec(payer, &frame)
            })
            .transpose()
    }
}
impl InstitutionalProposalsPageV1 {
    /// Validate exact request identity, native ordering, filter and cursor progress.
    /// This is structural operational review, not proof verification.
    /// # Errors
    /// Mismatched or oversized page, repeated/altered originals or nonadvancing cursor.
    pub fn validate_for(
        &self,
        request: &InstitutionalProposalsQueryV1,
        network: NetworkId,
    ) -> Result<(), String> {
        let after = request.validate()?;
        self.observation.validate(network, &request.account_id)?;
        if self.proposals.len() > request.limit as usize {
            return Err("operational page exceeds requested count".into());
        }
        let mut previous = after;
        for original in &self.proposals {
            validate_institutional_operational_original(original, network, &request.account_id)?;
            let key = *original.proposal_id.as_ref();
            if previous.is_some_and(|previous| previous >= key)
                || request.statuses.binary_search(&original.status).is_err()
            {
                return Err("operational page is unordered, repeated or outside its filter".into());
            }
            previous = Some(key);
        }
        if let Some(cursor) = &self.next_cursor {
            let mut continuation = request.clone();
            continuation.cursor = Some(cursor.clone());
            let last = continuation.validate()?.ok_or("missing continuation key")?;
            if after.is_some_and(|after| after >= last)
                || previous.is_some_and(|previous| previous > last)
            {
                return Err("operational cursor does not advance beyond this page".into());
            }
        }
        norito::json::to_json_bounded(self, INSTITUTIONAL_OPERATION_RESPONSE_MAX_BYTES)
            .map_err(|e| e.to_string())?;
        Ok(())
    }
}
/// Assemble a bounded page from a caller-owned exact payer key range.
/// The Torii owner authenticates the reader and creates that native range before calling.
/// At most 128 rows are inspected, plus one iterator lookahead; no total count is computed.
/// # Errors
/// Wrong range/original identity, invalid cursor, inability to advance or output bounds.
pub fn collect_institutional_operational_page<'a>(
    request: &InstitutionalProposalsQueryV1,
    observation: InstitutionalOperationalObservationV1,
    rows: impl Iterator<Item = ([u8; 32], &'a InstitutionalFeeProposalV1)>,
) -> Result<InstitutionalProposalsPageV1, String> {
    let after = request.validate()?;
    observation.validate(observation.network_id, &request.account_id)?;
    let network = observation.network_id;
    let mut rows = rows.take(INSTITUTIONAL_OPERATION_SCAN_LIMIT + 1).peekable();
    let mut response = InstitutionalProposalsPageV1 {
        observation,
        proposals: Vec::new(),
        next_cursor: None,
    };
    let mut last = after;
    let mut scanned = 0;
    while scanned < INSTITUTIONAL_OPERATION_SCAN_LIMIT
        && response.proposals.len() < request.limit as usize
    {
        let Some((key, original)) = rows.peek().copied() else {
            break;
        };
        if key != *original.proposal_id.as_ref() || last.is_some_and(|previous| previous >= key) {
            return Err("retained institutional key order differs from original".into());
        }
        validate_institutional_operational_original(original, network, &request.account_id)?;
        if request.statuses.binary_search(&original.status).is_ok() {
            response.proposals.push(original.clone());
            response.next_cursor = Some(request.cursor_after(original.proposal_id)?);
            match norito::json::to_json_bounded(
                &response,
                INSTITUTIONAL_OPERATION_RESPONSE_MAX_BYTES,
            ) {
                Ok(_) => (),
                Err(norito::json::BoundedJsonError::BodyTooLarge)
                    if response.proposals.len() > 1 =>
                {
                    response.proposals.pop();
                    break;
                }
                Err(error) => return Err(error.to_string()),
            }
        }
        last = Some(key);
        scanned += 1;
        rows.next();
    }
    response.next_cursor = if rows.peek().is_some() {
        Some(
            request.cursor_after(
                Hash::from_marked_bytes(last.ok_or("bounded page could not advance")?)
                    .ok_or("retained key lacks native hash marker")?,
            )?,
        )
    } else {
        None
    };
    response.validate_for(request, network)?;
    Ok(response)
}

impl InstitutionalProposalResolvedV1 {
    /// Validate a strict point response without treating it as finality authority.
    /// # Errors
    /// Wrong native network/payer/occurrence, invalid original, or response bound.
    pub fn validate_for(
        &self,
        request: &InstitutionalProposalResolveV1,
        network: NetworkId,
    ) -> Result<(), String> {
        let id = request.validate()?;
        self.observation.validate(network, &request.account_id)?;
        if let Some(original) = &self.proposal {
            validate_institutional_operational_original(original, network, &request.account_id)?;
            if original.proposal_id != id {
                return Err("point response substituted an institutional occurrence".into());
            }
        }
        if let Some(cancellation) = &self.cancellation {
            if request.cancellation_proposal_id != Some(cancellation.proposal_id) {
                return Err("point response substituted or added a cancellation occurrence".into());
            }
            cancellation.decode_for(
                self.proposal
                    .as_ref()
                    .ok_or("cancellation has no institutional target")?,
            )?;
        }
        norito::json::to_json_bounded(self, INSTITUTIONAL_OPERATION_RESPONSE_MAX_BYTES)
            .map_err(|e| e.to_string())?;
        Ok(())
    }
}
fn exact_spec(payer: &AccountId, frame: &[u8]) -> Result<MultisigSpec, String> {
    if frame.len()
        > iroha_data_model::institutional_fee_projection::MAX_INSTITUTIONAL_MULTISIG_SPEC_BYTES_V1
    {
        return Err("operational spec exceeds native admission bound".into());
    }
    let spec = registered_spec(payer, frame)?;
    if norito::encode_canonical(&spec).map_err(|e| e.to_string())? != frame {
        return Err("noncanonical registered native spec".into());
    }
    Ok(spec)
}
/// Validate the exact retained native occurrence/spec/approval structure. This is not a proof.
/// # Errors
/// Substituted terms, occurrence, original spec, TTL, approvals or impossible lifecycle.
pub fn validate_institutional_operational_original(
    proposal: &InstitutionalFeeProposalV1,
    network: NetworkId,
    payer: &AccountId,
) -> Result<MultisigSpec, String> {
    if norito::core::encoded_frame_len(proposal).map_err(|e| e.to_string())?
        > INSTITUTIONAL_OPERATION_ORIGINAL_MAX_BYTES
        || proposal.terms.network_id != network
        || &proposal.terms.account_id != payer
    {
        return Err("operational original exceeds bound or has wrong native identity".into());
    }
    proposal.validate()?;
    let spec = exact_spec(payer, &proposal.original_multisig_spec)?;
    if proposal
        .proposed_at_ms
        .checked_add(spec.transaction_ttl_ms.get())
        != Some(proposal.proposal_expires_at_ms)
    {
        return Err("original proposal TTL differs from retained spec".into());
    }
    let maker = spec
        .signatories
        .get(&proposal.proposer)
        .ok_or("original maker is absent from retained spec")?;
    if u16::from(*maker) >= spec.quorum.get() {
        return Err("original maker lacks independent checker requirement".into());
    }
    let weight = proposal.approvals.iter().try_fold(0u32, |total, actor| {
        total
            .checked_add(u32::from(
                *spec
                    .signatories
                    .get(actor)
                    .ok_or("unknown original approval")?,
            ))
            .ok_or("approval weight overflow")
    })?;
    if (proposal.status == InstitutionalFeeProposalStatusV1::Pending
        && weight >= u32::from(spec.quorum.get()))
        || (proposal.status == InstitutionalFeeProposalStatusV1::Executed
            && (proposal.approvals.len() < 2 || weight < u32::from(spec.quorum.get())))
    {
        return Err("original lifecycle conflicts with retained quorum".into());
    }
    Ok(spec)
}

/// Exact operation encoded into the prepared native payload and external receipt discriminator.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstitutionalCheckerActionV1 {
    /// Approve the exact original institutional payment.
    Approve,
    /// Propose one exact cancellation through genuine payer multisig quorum.
    CancelPropose,
    /// Approve that exact native multisig cancellation occurrence.
    CancelApprove,
}
/// Exact native originals. This type provides neither actor authentication nor durable custody.
#[derive(Debug)]
pub struct PreparedInstitutionalCheckerActionV1 {
    operation: InstitutionalCheckerActionV1,
    payload: Vec<u8>,
    signing_message: [u8; 32],
    pipeline_hash: Hash,
    proposal_id: Hash,
    terms_hash: Hash,
    expires_at_ms: u64,
    cancellation: Option<(MultisigProposalId, HashOf<Vec<InstructionBox>>)>,
    commitment_preimages: InstitutionalCommitmentPreimagesV1,
}
impl PreparedInstitutionalCheckerActionV1 {
    /// Native commitment frames retained with this exact prepared checker action.
    pub fn commitment_preimages(&self) -> &InstitutionalCommitmentPreimagesV1 {
        &self.commitment_preimages
    }
    /// Exact action discriminator; never reinterpret a proposal-admission receipt.
    pub fn operation(&self) -> InstitutionalCheckerActionV1 {
        self.operation
    }
    /// Exact native payload for independently authorized external signing.
    pub fn payload(&self) -> &[u8] {
        &self.payload
    }
    /// Exact native typed transaction prehash.
    pub fn signing_message(&self) -> &[u8; 32] {
        &self.signing_message
    }
    /// Exact native pipeline identity.
    pub fn pipeline_hash(&self) -> Hash {
        self.pipeline_hash
    }
    /// Exact target institutional occurrence.
    pub fn proposal_id(&self) -> Hash {
        self.proposal_id
    }
    /// Exact original immutable financial terms.
    pub fn terms_hash(&self) -> Hash {
        self.terms_hash
    }
    /// Short signature deadline, independent of target financial expiry for cancellation.
    pub fn expires_at_ms(&self) -> u64 {
        self.expires_at_ms
    }
    /// Original generic multisig cancellation occurrence and exact instruction fingerprint.
    pub fn cancellation(&self) -> Option<(MultisigProposalId, HashOf<Vec<InstructionBox>>)> {
        self.cancellation
    }
}
/// Structurally reviewed ordinary original. No deserializer or finality claim is provided.
#[derive(Debug)]
pub struct ReviewedInstitutionalOriginalV1 {
    original: InstitutionalFeeProposalV1,
    original_spec: MultisigSpec,
    current_spec: MultisigSpec,
    cancellation: Option<MultisigProposalValue>,
    observed_at_ms: u64,
}
impl ReviewedInstitutionalOriginalV1 {
    /// Join a signed-read response to the user's exact selected occurrence and terms.
    /// The caller owns signed HTTP provenance, live actor authorization and server custody.
    /// # Errors
    /// Missing/substituted original or current registration, invalid native structure.
    pub fn from_operational_read(
        response: &InstitutionalProposalResolvedV1,
        network: NetworkId,
        payer: &AccountId,
        proposal_id: Hash,
        terms_hash: Hash,
    ) -> Result<Self, String> {
        let current_spec = response
            .observation
            .validate(network, payer)?
            .ok_or("payer is not currently registered")?;
        let original = response
            .proposal
            .as_ref()
            .ok_or("exact institutional original is absent")?;
        let original_spec = validate_institutional_operational_original(original, network, payer)?;
        if original.proposal_id != proposal_id || original.terms_hash != terms_hash {
            return Err("operational original differs from selected occurrence/terms".into());
        }
        let cancellation = response
            .cancellation
            .as_ref()
            .map(|value| value.decode_for(original))
            .transpose()?;
        Ok(Self {
            original: original.clone(),
            original_spec,
            current_spec,
            cancellation,
            observed_at_ms: decimal(&response.observation.observed_at_ms)?,
        })
    }
    fn actor(&self, actor: &AccountId, now: u64) -> Result<(), String> {
        if self.original.status != InstitutionalFeeProposalStatusV1::Pending
            || now < self.observed_at_ms
            || actor.controller().single_signatory().is_none()
            || !self.current_spec.signatories.contains_key(actor)
        {
            return Err("current direct signer or pending original is unavailable".into());
        }
        Ok(())
    }
    fn build(
        &self,
        operation: InstitutionalCheckerActionV1,
        actor: AccountId,
        now: u64,
        nonce: NonZeroU32,
        fee: FeePaymentIntent,
        instruction: InstructionBox,
        deadline: u64,
        cancellation: Option<(
            MultisigProposalId,
            HashOf<Vec<InstructionBox>>,
            MultisigProposalNonce,
        )>,
    ) -> Result<PreparedInstitutionalCheckerActionV1, String> {
        self.actor(&actor, now)?;
        let expires = now
            .checked_add(INSTITUTIONAL_PROPOSAL_SIGNATURE_LIFETIME_MS)
            .ok_or("signature deadline overflow")?
            .min(deadline);
        if expires <= now {
            return Err("original action signing deadline has elapsed".into());
        }
        let mut builder = TransactionBuilder::new(self.original.terms.network_id, actor, fee)
            .with_instructions([instruction]);
        builder.set_creation_time(Duration::from_millis(now));
        builder.set_nonce(nonce);
        builder.set_ttl(Duration::from_millis(expires - now));
        let builder =
            TransactionBuilder::from_payload(builder.into_payload().map_err(|e| e.to_string())?)
                .map_err(|e| e.to_string())?;
        let payload = builder.encode_payload();
        if payload.len() > INSTITUTIONAL_PROPOSAL_PAYLOAD_MAX_BYTES {
            return Err("checker payload exceeds native external-signing bound".into());
        }
        let mut commitment_preimages = InstitutionalCommitmentPreimagesV1::for_institutional(
            &self.original.terms.network_id,
            &self.original.terms.account_id,
            &self.original.proposal_nonce,
            self.original.proposal_id,
        )?;
        if let Some((id, hash, wrapper_nonce)) = cancellation {
            commitment_preimages = commitment_preimages.with_cancellation(
                &self.original.terms.network_id,
                &self.original.terms.account_id,
                &wrapper_nonce,
                &vec![self.cancel_instruction()],
                id,
                hash,
            )?;
        }
        Ok(PreparedInstitutionalCheckerActionV1 {
            operation,
            payload,
            signing_message: builder.payload_hash_bytes(),
            pipeline_hash: builder.hash_as_entrypoint().into(),
            proposal_id: self.original.proposal_id,
            terms_hash: self.original.terms_hash,
            expires_at_ms: expires,
            cancellation: cancellation.map(|(id, hash, _)| (id, hash)),
            commitment_preimages,
        })
    }
    /// Prepare only the exact original approve instruction, with no replacement quote.
    /// # Errors
    /// Changed current spec, duplicate/nonindependent signer, expired original or invalid payload.
    pub fn prepare_approve(
        &self,
        actor: AccountId,
        now: u64,
        nonce: NonZeroU32,
        fee: FeePaymentIntent,
    ) -> Result<PreparedInstitutionalCheckerActionV1, String> {
        if self.current_spec != self.original_spec
            || self.original.approvals.contains(&actor)
            || actor == self.original.proposer
            || now < self.original.proposed_at_ms
        {
            return Err(
                "approval requires an unrecorded independent signer and exact original spec".into(),
            );
        }
        self.build(
            InstitutionalCheckerActionV1::Approve,
            actor,
            now,
            nonce,
            fee,
            ApproveInstitutionalPaymentV1 {
                account_id: self.original.terms.account_id.clone(),
                proposal_id: self.original.proposal_id,
                terms_hash: self.original.terms_hash,
            }
            .into(),
            self.original
                .terms
                .expires_at_ms
                .min(self.original.proposal_expires_at_ms),
            None,
        )
    }
    fn cancel_instruction(&self) -> InstructionBox {
        CancelInstitutionalPaymentV1 {
            account_id: self.original.terms.account_id.clone(),
            proposal_id: self.original.proposal_id,
            terms_hash: self.original.terms_hash,
        }
        .into()
    }
    /// Prepare a genuine payer multisig proposal containing exactly one cancellation.
    /// Target financial expiry does not prevent cancellation; no monetary instruction is added.
    /// # Errors
    /// Invalid current signer, nonce, original or exact payload.
    pub fn prepare_cancel_propose(
        &self,
        actor: AccountId,
        now: u64,
        nonce: NonZeroU32,
        wrapper_nonce: MultisigProposalNonce,
        fee: FeePaymentIntent,
    ) -> Result<PreparedInstitutionalCheckerActionV1, String> {
        now.checked_add(self.current_spec.transaction_ttl_ms.get())
            .ok_or("cancellation proposal expiry overflow")?;
        let instructions = vec![self.cancel_instruction()];
        let id = MultisigProposalId::derive(
            &self.original.terms.network_id,
            &self.original.terms.account_id,
            &wrapper_nonce,
        );
        let hash = HashOf::new(&instructions);
        let instruction = MultisigPropose::new(
            self.original.terms.account_id.clone(),
            wrapper_nonce,
            instructions,
            Some(self.current_spec.transaction_ttl_ms),
        )
        .into();
        self.build(
            InstitutionalCheckerActionV1::CancelPropose,
            actor,
            now,
            nonce,
            fee,
            instruction,
            u64::MAX,
            Some((id, hash, wrapper_nonce)),
        )
    }
    /// Prepare approval of one retained generic cancellation wrapper, never a fresh wrapper.
    /// The wrapper comes from the exact native frame in the institutional signed resolve response.
    /// # Errors
    /// Wrong occurrence, changed instructions/network/payer, invalid approvals or elapsed wrapper.
    pub fn prepare_cancel_approve(
        &self,
        wrapper: &MultisigProposalValue,
        actor: AccountId,
        now: u64,
        nonce: NonZeroU32,
        fee: FeePaymentIntent,
    ) -> Result<PreparedInstitutionalCheckerActionV1, String> {
        if self.cancellation.as_ref() != Some(wrapper) {
            return Err("cancellation approval requires the exact native original from this operational response".into());
        }
        if norito::core::encoded_frame_len(wrapper).map_err(|e| e.to_string())?
            > INSTITUTIONAL_OPERATION_ORIGINAL_MAX_BYTES
        {
            return Err("cancellation original exceeds native bound".into());
        }
        let id = MultisigProposalId::derive(
            &self.original.terms.network_id,
            &self.original.terms.account_id,
            &wrapper.proposal_nonce,
        );
        let instructions = vec![self.cancel_instruction()];
        if wrapper.network_id != self.original.terms.network_id
            || wrapper.proposal_id != id
            || wrapper.instructions != instructions
            || wrapper.proposed_at_ms > now
            || wrapper.expires_at_ms <= now
            || wrapper.expires_at_ms <= wrapper.proposed_at_ms
            || wrapper.transaction_ttl_ms.is_some_and(|ttl| {
                wrapper.proposed_at_ms.checked_add(ttl.get()) != Some(wrapper.expires_at_ms)
            })
            || wrapper.approvals.is_empty()
            || wrapper.approvals.contains(&actor)
        {
            return Err(
                "cancellation wrapper does not match the retained exact target/lifetime".into(),
            );
        }
        let weight = wrapper.approvals.iter().try_fold(0u32, |sum, signer| {
            sum.checked_add(u32::from(
                *self
                    .current_spec
                    .signatories
                    .get(signer)
                    .ok_or("unknown cancellation signer")?,
            ))
            .ok_or("cancellation approval overflow")
        })?;
        if weight >= u32::from(self.current_spec.quorum.get()) {
            return Err("cancellation wrapper already carries terminal quorum".into());
        }
        let hash = HashOf::new(&instructions);
        self.build(
            InstitutionalCheckerActionV1::CancelApprove,
            actor,
            now,
            nonce,
            fee,
            MultisigApprove::new(self.original.terms.account_id.clone(), id, hash).into(),
            wrapper.expires_at_ms,
            Some((id, hash, wrapper.proposal_nonce)),
        )
    }
}

#[cfg(test)]
#[path = "institutional_payment_operations_tests.rs"]
mod tests;
