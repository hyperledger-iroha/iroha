//! Canonical subscription HTTP records shared by Torii and client SDKs.
//! Preparation responses carry unsigned drafts; they never establish submission or finality.

use iroha_model_base::name::Name;
use norito::derive::{JsonDeserialize, JsonSerialize, NoritoDeserialize, NoritoSerialize};

/// First-release subscription mutation draft layout version.
pub const SUBSCRIPTION_MUTATION_DRAFT_VERSION_V1: u16 = 1;

// Pin the complete first-release programs for clients without an IVM dependency.
// Torii checks both against its ABI encoder in subscription_trigger_programs_match_sdk.
/// Canonical IVM header, billing syscall and halt instruction.
pub const SUBSCRIPTION_BILLING_PROGRAM: &[u8; 56] = &[
    0x49, 0x56, 0x4d, 0x00, 0x01, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01,
    0x53, 0x70, 0x4f, 0x53, 0xd8, 0xca, 0x5e, 0xef, 0x21, 0x07, 0x7f, 0x3f, 0x67, 0x8b, 0x89, 0xdc,
    0xd3, 0xd2, 0x48, 0xa7, 0xad, 0x25, 0xeb, 0x5e, 0x33, 0x51, 0x47, 0x43, 0xdc, 0xd7, 0x2c, 0xa5,
    0xa5, 0x00, 0x00, 0x60, 0x00, 0x00, 0x00, 0x49,
];

/// Canonical IVM header, usage reporting syscall and halt instruction.
pub const SUBSCRIPTION_USAGE_PROGRAM: &[u8; 56] = &[
    0x49, 0x56, 0x4d, 0x00, 0x01, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01,
    0x53, 0x70, 0x4f, 0x53, 0xd8, 0xca, 0x5e, 0xef, 0x21, 0x07, 0x7f, 0x3f, 0x67, 0x8b, 0x89, 0xdc,
    0xd3, 0xd2, 0x48, 0xa7, 0xad, 0x25, 0xeb, 0x5e, 0x33, 0x51, 0x47, 0x43, 0xdc, 0xd7, 0x2c, 0xa5,
    0xa6, 0x00, 0x00, 0x60, 0x00, 0x00, 0x00, 0x49,
];

/// The billing trigger carries this key with value `true` for its subscription.
/// Its removal fails if another NFT has since claimed the same trigger ID.
#[must_use]
pub fn subscription_billing_binding_key(id: &iroha_data_model::nft::NftId) -> Name {
    let digest = iroha_crypto::Hash::new(id.to_string().as_bytes());
    format!("subscription_binding_{digest}")
        .parse()
        .expect("the fixed prefix and hexadecimal NFT digest form a valid name")
}

/// A subscription owner action consumes one NFT key and advances the revision.
/// The paused and live keys differ so a resume can only spend an actual pause.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SubscriptionRevision {
    /// Number of owner changes since creation. Automatic billing does not change it.
    pub number: u64,
    /// Whether the owner has paused the mandate.
    pub paused: bool,
}

impl SubscriptionRevision {
    /// Each new subscription begins with a live revision.
    pub const INITIAL: Self = Self {
        number: 0,
        paused: false,
    };
    const LIVE: &'static str = "subscription_live_";
    const PAUSE: &'static str = "subscription_pause_";

    /// Exact NFT key for a signed owner action.
    #[must_use]
    pub fn key(self) -> Name {
        let prefix = if self.paused { Self::PAUSE } else { Self::LIVE };
        format!("{prefix}{}", self.number)
            .parse()
            .expect("the fixed prefix and decimal revision form a valid name")
    }

    /// Return whether this key belongs to the reserved revision namespace.
    #[must_use]
    pub fn reserved(key: &Name) -> bool {
        let text: &str = key.as_ref();
        text.starts_with(Self::LIVE) || text.starts_with(Self::PAUSE)
    }

    /// Decode only canonical decimal revisions in the two reserved key families.
    #[must_use]
    pub fn parse(key: &Name) -> Option<Self> {
        let text: &str = key.as_ref();
        let (digits, paused) = match text.strip_prefix(Self::LIVE) {
            Some(digits) => (digits, false),
            None => (text.strip_prefix(Self::PAUSE)?, true),
        };
        let revision = Self {
            number: digits.parse().ok()?,
            paused,
        };
        (revision.key() == *key).then_some(revision)
    }

    /// Produce the next revision without ever reissuing a consumed key.
    #[must_use]
    pub fn next(self, paused: bool) -> Option<Self> {
        Some(Self {
            number: self.number.checked_add(1)?,
            paused,
        })
    }
}

#[derive(Clone, Debug, JsonDeserialize, JsonSerialize, NoritoDeserialize, NoritoSerialize)]
#[norito(deny_unknown_fields)]
/// One canonical framed instruction returned for local transaction signing.

#[derive(norito::NoritoSchema)]
#[norito_schema(
    name = "iroha_torii_shared::subscriptions::SubscriptionInstructionDraft",
    frame = "iroha_torii::routing::SubscriptionInstructionDraftDto"
)]
pub struct SubscriptionInstructionDraft {
    /// Registered instruction wire identifier.
    pub wire_id: String,
    /// Lowercase hexadecimal canonical framed instruction bytes.
    pub payload_hex: String,
}
#[derive(Clone, Debug, JsonDeserialize, JsonSerialize, NoritoDeserialize, NoritoSerialize)]
/// Request payload for creating a subscription plan.
#[norito(deny_unknown_fields)]
#[derive(norito::NoritoSchema)]
#[norito_schema(
    name = "iroha_torii_shared::subscriptions::SubscriptionPlanCreateRequest",
    frame = "iroha_torii::routing::SubscriptionPlanCreateDto"
)]
pub struct SubscriptionPlanCreateRequest {
    /// Account authorizing the transaction (plan provider).
    pub authority: iroha_data_model::account::AccountId,
    /// Asset definition id used to store the plan metadata.
    pub plan_id: iroha_data_model::asset::AssetDefinitionId,
    /// Subscription plan payload stored on the asset definition.
    pub plan: iroha_data_model::subscription::SubscriptionPlan,
}
#[derive(Clone, Debug, JsonDeserialize, JsonSerialize, NoritoDeserialize, NoritoSerialize)]
/// Canonical unsigned transaction draft for registering a subscription plan.

#[derive(norito::NoritoSchema)]
#[norito_schema(
    name = "iroha_torii_shared::subscriptions::SubscriptionPlanCreateResponse",
    frame = "iroha_torii::routing::SubscriptionPlanCreateResponseDto"
)]
pub struct SubscriptionPlanCreateResponse {
    /// Always `false`; Torii has not submitted this transaction.
    pub submitted: bool,
    /// Plan asset definition id.
    pub plan_id: iroha_data_model::asset::AssetDefinitionId,
    /// Canonical Norito `TransactionPayload` bytes encoded as padded base64.
    pub transaction_payload_b64: String,
    /// Signature message (`HashOf<TransactionPayload>`) encoded as padded base64.
    pub signing_message_b64: String,
}
#[derive(Clone, Debug, JsonDeserialize, JsonSerialize, NoritoDeserialize, NoritoSerialize)]
#[norito(deny_unknown_fields)]
/// Request payload for creating a subscription.

#[derive(norito::NoritoSchema)]
#[norito_schema(
    name = "iroha_torii_shared::subscriptions::SubscriptionCreateRequest",
    frame = "iroha_torii::routing::SubscriptionCreateDto"
)]
pub struct SubscriptionCreateRequest {
    /// Account authorizing the transaction (subscriber).
    pub authority: iroha_data_model::account::AccountId,
    /// Subscription NFT id to register.
    pub subscription_id: iroha_data_model::nft::NftId,
    /// Asset definition id for the subscription plan.
    pub plan_id: iroha_data_model::asset::AssetDefinitionId,
    /// Optional billing trigger id; derived when omitted.
    #[norito(default)]
    pub billing_trigger_id: Option<iroha_data_model::trigger::TriggerId>,
    /// Optional usage trigger id for usage plans; derived when omitted.
    #[norito(default)]
    pub usage_trigger_id: Option<iroha_data_model::trigger::TriggerId>,
    /// Optional first charge timestamp in UTC milliseconds.
    #[norito(default)]
    pub first_charge_ms: Option<u64>,
    /// Grant `CanExecuteTrigger` to the plan provider for usage recording.
    #[norito(default)]
    pub grant_usage_to_provider: Option<bool>,
}
#[derive(Clone, Debug, JsonDeserialize, JsonSerialize, NoritoDeserialize, NoritoSerialize)]
/// Exact unsigned subscription creation draft.

#[derive(norito::NoritoSchema)]
#[norito_schema(
    name = "iroha_torii_shared::subscriptions::SubscriptionCreateResponse",
    frame = "iroha_torii::routing::SubscriptionCreateResponseDto"
)]
pub struct SubscriptionCreateResponse {
    /// Response layout version.
    pub version: u16,
    /// Account that must be used as the transaction authority.
    pub authority: iroha_data_model::account::AccountId,
    /// Exact mutation action (`create`).
    pub action: String,
    /// Subscription NFT id.
    pub subscription_id: iroha_data_model::nft::NftId,
    /// Plan asset definition bound to the subscription.
    pub plan_id: iroha_data_model::asset::AssetDefinitionId,
    /// Billing trigger id assigned to the subscription.
    pub billing_trigger_id: iroha_data_model::trigger::TriggerId,
    /// Usage trigger id (present for usage plans).
    #[norito(default)]
    pub usage_trigger_id: Option<iroha_data_model::trigger::TriggerId>,
    /// First charge time in UTC milliseconds.
    pub first_charge_ms: u64,
    /// Whether the draft includes a provider `CanExecuteTrigger` grant.
    pub provider_usage_grant_included: bool,
    /// Exact subscription state produced when the draft instructions commit.
    pub resulting_subscription: iroha_data_model::subscription::SubscriptionState,
    /// Canonical instructions the authority must sign and submit.
    pub tx_instructions: Vec<SubscriptionInstructionDraft>,
}
#[derive(Clone, Debug, JsonDeserialize, JsonSerialize, NoritoDeserialize, NoritoSerialize)]
/// Response payload for fetching a subscription.

#[derive(norito::NoritoSchema)]
#[norito_schema(
    name = "iroha_torii_shared::subscriptions::SubscriptionGetResponse",
    frame = "iroha_torii::routing::SubscriptionGetResponseDto"
)]
pub struct SubscriptionGetResponse {
    /// Subscription NFT id.
    pub subscription_id: iroha_data_model::nft::NftId,
    /// Subscription state metadata.
    pub subscription: iroha_data_model::subscription::SubscriptionState,
    /// Optional latest invoice metadata.
    #[norito(default)]
    pub invoice: Option<iroha_data_model::subscription::SubscriptionInvoice>,
    /// Optional plan metadata payload.
    #[norito(default)]
    pub plan: Option<iroha_data_model::subscription::SubscriptionPlan>,
}
#[derive(Clone, Debug, JsonDeserialize, JsonSerialize, NoritoDeserialize, NoritoSerialize)]
#[norito(deny_unknown_fields)]
/// Request payload for subscription status updates.

#[derive(norito::NoritoSchema)]
#[norito_schema(
    name = "iroha_torii_shared::subscriptions::SubscriptionActionRequest",
    frame = "iroha_torii::routing::SubscriptionActionDto"
)]
pub struct SubscriptionActionRequest {
    /// Account authorizing the transaction (subscriber).
    pub authority: iroha_data_model::account::AccountId,
    /// Optional charge time override in UTC milliseconds.
    #[norito(default)]
    pub charge_at_ms: Option<u64>,
    /// Optional cancel mode (`immediate` or `period_end`).
    #[norito(default)]
    pub cancel_mode: Option<SubscriptionCancelMode>,
}
#[derive(
    Clone,
    Debug,
    JsonDeserialize,
    JsonSerialize,
    NoritoDeserialize,
    NoritoSerialize,
    Copy,
    PartialEq,
    Eq,
)]
#[norito(
    tag = "mode",
    content = "value",
    rename_all = "snake_case",
    deny_unknown_fields
)]
/// Cancelation mode for subscription cancel requests.

#[derive(norito::NoritoSchema)]
#[norito_schema(
    name = "iroha_torii_shared::subscriptions::SubscriptionCancelMode",
    frame = "iroha_torii::routing::SubscriptionCancelMode"
)]
pub enum SubscriptionCancelMode {
    /// Cancel immediately.
    Immediate,
    /// Cancel at the end of the current billing period.
    PeriodEnd,
}
#[derive(Clone, Debug, JsonDeserialize, JsonSerialize, NoritoDeserialize, NoritoSerialize)]
/// Request payload for recording subscription usage.
#[norito(deny_unknown_fields)]
#[derive(norito::NoritoSchema)]
#[norito_schema(
    name = "iroha_torii_shared::subscriptions::SubscriptionUsageRequest",
    frame = "iroha_torii::routing::SubscriptionUsageRequestDto"
)]
pub struct SubscriptionUsageRequest {
    /// Account authorizing the transaction (usage reporter).
    pub authority: iroha_data_model::account::AccountId,
    /// Usage counter key to update.
    pub unit_key: iroha_model_base::name::Name,
    /// Non-negative usage increment.
    pub delta: iroha_primitives::numeric::Quantity,
    /// Optional usage trigger id; derived when omitted.
    #[norito(default)]
    pub usage_trigger_id: Option<iroha_data_model::trigger::TriggerId>,
}
#[derive(Clone, Debug, JsonDeserialize, JsonSerialize, NoritoDeserialize, NoritoSerialize)]
/// Exact details projected by a subscription action draft.

#[derive(norito::NoritoSchema)]
#[norito_schema(
    name = "iroha_torii_shared::subscriptions::SubscriptionActionDraftDetails",
    frame = "iroha_torii::routing::SubscriptionActionDraftDetailsDto"
)]
pub struct SubscriptionActionDraftDetails {
    /// Billing trigger affected by the action.
    pub billing_trigger_id: iroha_data_model::trigger::TriggerId,
    /// Exact trigger operation (`none`, `register`, `unregister`, or `replace`).
    pub billing_trigger_operation: String,
    /// Resolved charge time for resume and charge-now actions.
    #[norito(default)]
    pub effective_charge_ms: Option<u64>,
    /// Explicit cancellation mode for cancel actions.
    #[norito(default)]
    pub cancel_mode: Option<SubscriptionCancelMode>,
    /// Exact subscription state produced when the draft instructions commit.
    pub resulting_subscription: iroha_data_model::subscription::SubscriptionState,
}
#[derive(Clone, Debug, JsonDeserialize, JsonSerialize, NoritoDeserialize, NoritoSerialize)]
/// Exact unsigned subscription action draft.

#[derive(norito::NoritoSchema)]
#[norito_schema(
    name = "iroha_torii_shared::subscriptions::SubscriptionActionResponse",
    frame = "iroha_torii::routing::SubscriptionActionResponseDto"
)]
pub struct SubscriptionActionResponse {
    /// Response layout version.
    pub version: u16,
    /// Account that must be used as the transaction authority.
    pub authority: iroha_data_model::account::AccountId,
    /// Exact route action (`pause`, `resume`, `cancel`, `keep`, or `charge_now`).
    pub action: String,
    /// Subscription NFT id.
    pub subscription_id: iroha_data_model::nft::NftId,
    /// Exact projected action details.
    pub details: SubscriptionActionDraftDetails,
    /// Canonical instructions the authority must sign and submit.
    pub tx_instructions: Vec<SubscriptionInstructionDraft>,
}
#[derive(Clone, Debug, JsonDeserialize, JsonSerialize, NoritoDeserialize, NoritoSerialize)]
/// Canonical unsigned transaction draft for recording subscription usage.

#[derive(norito::NoritoSchema)]
#[norito_schema(
    name = "iroha_torii_shared::subscriptions::SubscriptionUsageResponse",
    frame = "iroha_torii::routing::SubscriptionUsageResponseDto"
)]
pub struct SubscriptionUsageResponse {
    /// Always `false`; Torii has not submitted this transaction.
    pub submitted: bool,
    /// Subscription NFT id.
    pub subscription_id: iroha_data_model::nft::NftId,
    /// Canonical Norito `TransactionPayload` bytes encoded as padded base64.
    pub transaction_payload_b64: String,
    /// Signature message (`HashOf<TransactionPayload>`) encoded as padded base64.
    pub signing_message_b64: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moved_records_keep_their_exact_nominal_schema_names() {
        fn identity<T: norito::NoritoSerialize + for<'de> norito::NoritoDeserialize<'de>>(
            name: &str,
        ) {
            let expected = norito::core::schema_hash_for_name(name);
            assert_eq!(norito::schema::identity::frame_hash::<T>(), expected);
            assert_eq!(norito::schema::identity::frame_hash::<T>(), expected);
        }
        identity::<SubscriptionInstructionDraft>(
            "iroha_torii::routing::SubscriptionInstructionDraftDto",
        );
        identity::<SubscriptionPlanCreateRequest>(
            "iroha_torii::routing::SubscriptionPlanCreateDto",
        );
        identity::<SubscriptionPlanCreateResponse>(
            "iroha_torii::routing::SubscriptionPlanCreateResponseDto",
        );
        identity::<SubscriptionCreateRequest>("iroha_torii::routing::SubscriptionCreateDto");
        identity::<SubscriptionCreateResponse>(
            "iroha_torii::routing::SubscriptionCreateResponseDto",
        );
        identity::<SubscriptionGetResponse>("iroha_torii::routing::SubscriptionGetResponseDto");
        identity::<SubscriptionActionRequest>("iroha_torii::routing::SubscriptionActionDto");
        identity::<SubscriptionCancelMode>("iroha_torii::routing::SubscriptionCancelMode");
        identity::<SubscriptionUsageRequest>("iroha_torii::routing::SubscriptionUsageRequestDto");
        identity::<SubscriptionActionDraftDetails>(
            "iroha_torii::routing::SubscriptionActionDraftDetailsDto",
        );
        identity::<SubscriptionActionResponse>(
            "iroha_torii::routing::SubscriptionActionResponseDto",
        );
        identity::<SubscriptionUsageResponse>("iroha_torii::routing::SubscriptionUsageResponseDto");
    }

    #[test]
    fn subscription_billing_binding_identifies_the_entire_nft() {
        let key = |id: &str| subscription_billing_binding_key(&id.parse().unwrap());
        let binding = key("sub$subscriptions.universal");
        assert_eq!(binding, key("sub$subscriptions.universal"));
        assert_ne!(binding, key("sub$other.universal"));
        assert_ne!(binding, key("another$subscriptions.universal"));
        assert!(!SubscriptionRevision::reserved(&binding));
    }

    #[test]
    fn subscription_revision_keys_are_single_use_and_canonical() {
        let live = SubscriptionRevision::INITIAL;
        let paused = live.next(true).unwrap();
        let resumed = paused.next(false).unwrap();
        assert_eq!(live.key().as_ref(), "subscription_live_0");
        assert_eq!(paused.key().as_ref(), "subscription_pause_1");
        assert_eq!(resumed.key().as_ref(), "subscription_live_2");
        assert_ne!(live.key(), resumed.key());
        let last = SubscriptionRevision {
            number: u64::MAX,
            paused: false,
        };
        assert_eq!(last.next(false), None);
        for revision in [live, paused, resumed, last] {
            assert!(SubscriptionRevision::reserved(&revision.key()));
            assert_eq!(SubscriptionRevision::parse(&revision.key()), Some(revision));
        }
        for invalid in [
            "subscription",
            "subscription_pause_",
            "subscription_live_01",
            "subscription_pause_18446744073709551616",
        ] {
            let key = invalid.parse().unwrap();
            assert_eq!(
                SubscriptionRevision::reserved(&key),
                invalid != "subscription"
            );
            assert_eq!(SubscriptionRevision::parse(&key), None);
        }
    }

    #[test]
    fn cancellation_has_one_exact_json_and_binary_shape() {
        for (mode, text) in [
            (SubscriptionCancelMode::Immediate, "immediate"),
            (SubscriptionCancelMode::PeriodEnd, "period_end"),
        ] {
            let expected = format!("{{\"mode\":\"{text}\",\"value\":null}}");
            assert_eq!(norito::json::to_json(&mode).unwrap(), expected);
            assert_eq!(
                norito::json::from_json::<SubscriptionCancelMode>(&expected).unwrap(),
                mode
            );
            let bytes = norito::to_bytes(&mode).unwrap();
            assert_eq!(
                norito::decode_from_bytes::<SubscriptionCancelMode>(&bytes).unwrap(),
                mode
            );
        }
        for invalid in [
            "\"immediate\"",
            "{\"mode\":\"period-end\"}",
            "{\"mode\":\"immediate\",\"unknown\":1}",
        ] {
            assert!(norito::json::from_json::<SubscriptionCancelMode>(invalid).is_err());
        }
    }
}

#[cfg(test)]
mod captured_frame_identity_tests {
    #[test]
    fn observed_declared_identities() {
        crate::captured_identity_tests::assert_bidirectional::<super::SubscriptionActionDraftDetails>(
            "iroha_torii_shared::subscriptions::SubscriptionActionDraftDetails",
        );
        crate::captured_identity_tests::assert_bidirectional::<super::SubscriptionActionRequest>(
            "iroha_torii_shared::subscriptions::SubscriptionActionRequest",
        );
        crate::captured_identity_tests::assert_bidirectional::<super::SubscriptionActionResponse>(
            "iroha_torii_shared::subscriptions::SubscriptionActionResponse",
        );
        crate::captured_identity_tests::assert_bidirectional::<super::SubscriptionCancelMode>(
            "iroha_torii_shared::subscriptions::SubscriptionCancelMode",
        );
        crate::captured_identity_tests::assert_bidirectional::<super::SubscriptionCreateRequest>(
            "iroha_torii_shared::subscriptions::SubscriptionCreateRequest",
        );
        crate::captured_identity_tests::assert_bidirectional::<super::SubscriptionCreateResponse>(
            "iroha_torii_shared::subscriptions::SubscriptionCreateResponse",
        );
        crate::captured_identity_tests::assert_bidirectional::<super::SubscriptionGetResponse>(
            "iroha_torii_shared::subscriptions::SubscriptionGetResponse",
        );
        crate::captured_identity_tests::assert_bidirectional::<super::SubscriptionInstructionDraft>(
            "iroha_torii_shared::subscriptions::SubscriptionInstructionDraft",
        );
        crate::captured_identity_tests::assert_bidirectional::<super::SubscriptionPlanCreateRequest>(
            "iroha_torii_shared::subscriptions::SubscriptionPlanCreateRequest",
        );
        crate::captured_identity_tests::assert_bidirectional::<super::SubscriptionPlanCreateResponse>(
            "iroha_torii_shared::subscriptions::SubscriptionPlanCreateResponse",
        );
        crate::captured_identity_tests::assert_bidirectional::<super::SubscriptionUsageRequest>(
            "iroha_torii_shared::subscriptions::SubscriptionUsageRequest",
        );
        crate::captured_identity_tests::assert_bidirectional::<super::SubscriptionUsageResponse>(
            "iroha_torii_shared::subscriptions::SubscriptionUsageResponse",
        );
    }
}
