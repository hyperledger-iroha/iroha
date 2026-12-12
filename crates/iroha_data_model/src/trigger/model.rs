//! Structures traits and impls related to `Trigger`s.
// If editing this file, consider updating `iroha_core/src/smartcontracts/isi/triggers/specialized.rs`
// It mirrors structures from this file.
pub use self::model::*;
use crate::{Identifiable, Registered, transaction::Executable};
use iroha_model_base::metadata::Metadata;
use iroha_model_base::name::Name;

use base64::Engine as _;

use base64::engine::general_purpose::STANDARD;
use derive_more::{Constructor, Display, FromStr};
use getset::Getters;
use iroha_data_model_derive::{IdEqOrdHash, model};
use iroha_schema::IntoSchema;
use norito::codec::{Decode, Encode};

use norito::json::{self, JsonDeserialize, JsonSerialize};
use std::{
    cmp, format,
    num::{NonZeroU32, NonZeroU64},
    string::String,
};
#[model]
mod model {
    use super::*;
    /// Identification of a `Trigger`.
    #[derive(
        Debug,
        Display,
        FromStr,
        Clone,
        PartialEq,
        Eq,
        PartialOrd,
        Ord,
        Hash,
        Constructor,
        Getters,
        Decode,
        Encode,
        IntoSchema,
    )]
    #[display("{name}")]
    #[getset(get = "pub")]
    #[repr(transparent)]
    #[derive(norito::NoritoSchema)]
    #[norito_schema(name = "iroha_data_model::trigger::model::model::TriggerId")]
    pub struct TriggerId {
        /// Name given to trigger by its creator.
        pub name: Name,
    }
    /// Represents a trigger, binding an identifier to its action.
    #[derive(Debug, Display, Clone, IdEqOrdHash, IntoSchema)]
    #[display("{id}")]
    #[derive(norito::NoritoSchema)]
    #[norito_schema(name = "iroha_data_model::trigger::model::model::Trigger")]
    pub struct Trigger {
        /// Unique identifier of this trigger.
        pub id: TriggerId,
        /// Defines when, who initiates what execution and includes persistent storage.
        pub action: action::Action,
    }
}
string_id!(TriggerId);
impl Trigger {
    // we can derive this with `derive_more::Constructor`, but RustRover freaks out and thinks it's signature is (TriggerId, TriggerId, Action, Action), giving bogus errors
    /// Construct a trigger given `id` and `action`.
    pub fn new(id: TriggerId, action: action::Action) -> Trigger {
        Trigger { id, action }
    }
    /// Unique identifier of the [`Trigger`].
    pub fn id(&self) -> &TriggerId {
        &self.id
    }
    /// Action to be performed when the trigger matches.
    pub fn action(&self) -> &action::Action {
        &self.action
    }
}
impl Registered for Trigger {
    type With = Self;
}
impl crate::HasMetadata for Trigger {
    fn metadata(&self) -> &iroha_model_base::metadata::Metadata {
        crate::HasMetadata::metadata(self.action())
    }
}
mod candidate {
    use super::*;
    #[derive(Encode, Decode)]
    pub(super) struct TriggerCandidate {
        pub id: TriggerId,
        pub action: action::Action,
    }
    struct BorrowedValue<'a, T>(&'a T);

    impl<T: norito::core::SerializePayload> norito::core::SerializePayload for BorrowedValue<'_, T> {
        fn serialize(
            &self,
            writer: &mut norito::core::Encoder<'_>,
        ) -> Result<(), norito::core::Error> {
            self.0.serialize(writer)
        }
        fn encoded_len_hint(&self) -> Option<usize> {
            self.0.encoded_len_hint()
        }
        fn encoded_len_exact(&self) -> Option<usize> {
            self.0.encoded_len_exact()
        }
    }
    #[derive(norito::derive::SerializePayload)]
    struct TriggerCandidateRef<'a> {
        id: BorrowedValue<'a, TriggerId>,
        action: BorrowedValue<'a, action::Action>,
    }
    impl<'a> From<&'a Trigger> for TriggerCandidateRef<'a> {
        fn from(trigger: &'a Trigger) -> Self {
            Self {
                id: BorrowedValue(&trigger.id),
                action: BorrowedValue(&trigger.action),
            }
        }
    }
    impl TriggerCandidate {
        fn into_trigger(self) -> Trigger {
            Trigger {
                id: self.id,
                action: self.action,
            }
        }
    }

    impl<'de> norito::core::DeserializePayload<'de> for Trigger {
        fn deserialize(archived: &'de norito::core::Archived<Trigger>) -> Self {
            Self::try_deserialize(archived).expect("invalid Trigger")
        }
        fn try_deserialize(
            archived: &'de norito::core::Archived<Trigger>,
        ) -> Result<Self, norito::core::Error> {
            let candidate =
                <TriggerCandidate as norito::core::DeserializePayload>::try_deserialize(
                    archived.cast(),
                )?;
            Ok(candidate.into_trigger())
        }
    }

    impl norito::core::SerializePayload for Trigger {
        fn serialize(
            &self,
            writer: &mut norito::core::Encoder<'_>,
        ) -> Result<(), norito::core::Error> {
            norito::core::SerializePayload::serialize(&TriggerCandidateRef::from(self), writer)
        }
        fn encoded_len_hint(&self) -> Option<usize> {
            norito::core::SerializePayload::encoded_len_hint(&TriggerCandidateRef::from(self))
        }
        fn encoded_len_exact(&self) -> Option<usize> {
            norito::core::SerializePayload::encoded_len_exact(&TriggerCandidateRef::from(self))
        }
    }
    #[cfg(test)]
    mod tests {
        use super::*;
        use crate::{
            account::AccountId,
            events::time::{ExecutionTime, Schedule, TimeEventFilter},
            transaction::IvmBytecode,
            trigger::action::Repeats,
        };
        use iroha_crypto::{Algorithm, KeyPair};
        fn trigger_fixture() -> Trigger {
            let key_pair = KeyPair::try_from_seed(vec![7; 32], Algorithm::Ed25519)
                .expect("fixed trigger key seed is valid");
            let authority = AccountId::new(key_pair.public_key().clone());
            let action = action::Action::new(
                Executable::Ivm(IvmBytecode::from_compiled(Vec::new())),
                Repeats::Exactly(1),
                authority,
                TimeEventFilter::new(ExecutionTime::Schedule(Schedule::starting_at(
                    std::time::Duration::from_millis(1),
                ))),
            )
            .expect("trigger fixture is valid");
            Trigger::new("bounded_trigger".parse().expect("valid trigger id"), action)
        }
        #[test]
        fn borrowed_candidate_preserves_owned_candidate_payload() {
            let trigger = trigger_fixture();
            let owned = TriggerCandidate {
                id: trigger.id.clone(),
                action: trigger.action.clone(),
            };
            let borrowed = TriggerCandidateRef::from(&trigger);
            let mut owned_bytes = Vec::new();
            let mut borrowed_bytes = Vec::new();
            norito::core::serialize_to_buffer(&owned, &mut owned_bytes)
                .expect("serialize owned trigger candidate");
            norito::core::serialize_to_buffer(&borrowed, &mut borrowed_bytes)
                .expect("serialize borrowed trigger candidate");
            assert_eq!(borrowed_bytes, owned_bytes);
            assert_eq!(
                norito::core::SerializePayload::encoded_len_exact(&borrowed),
                Some(owned_bytes.len())
            );
        }

        #[test]
        fn trigger_fallible_decode_preserves_allocation_refusal() {
            let trigger = trigger_fixture();
            let bytes = norito::to_bytes(&trigger).unwrap();
            let limits = norito::DecodeLimits::new(4096, bytes.len(), 4096, 0, 64);
            let error =
                norito::decode_from_bytes_with_limits::<Trigger>(&bytes, limits).unwrap_err();
            assert!(error.is_decode_resource_limit(), "{error:?}");
            assert!(!matches!(error, norito::Error::DecodePanic { .. }));
            assert_eq!(
                norito::decode_from_bytes::<Trigger>(&bytes).unwrap(),
                trigger
            );
        }
        #[test]
        fn manual_trigger_json_families_have_closed_bounds() {
            fn assert_bounded<T: json::JsonSerialize>(value: &T) {
                let expected = json::to_json(value).expect("serialize ordinary JSON");
                assert_eq!(
                    json::to_json_bounded(value, expected.len()).expect("exact JSON bound"),
                    expected
                );
                assert_eq!(
                    json::to_json_bounded(value, expected.len() - 1),
                    Err(json::BoundedJsonError::BodyTooLarge)
                );
            }
            let trigger = trigger_fixture();
            assert_bounded(&trigger);
            assert_bounded(trigger.action());
            assert_bounded(&Repeats::Indefinitely);
            assert_bounded(&Repeats::Exactly(3));
            assert_bounded(&crate::trigger::action::TimeTriggerRetryPolicy {
                max_retries: NonZeroU32::new(2).expect("nonzero retries"),
                retry_after_ms: NonZeroU64::new(5).expect("nonzero retry delay"),
            });
        }
    }
}

impl JsonSerialize for Trigger {
    fn json_serialize(&self, out: &mut String) {
        json::write_canonical_base64_json(self, out);
    }
    fn json_serialize_to(
        &self,
        out: &mut dyn json::JsonWriteSink,
    ) -> Result<(), json::BoundedJsonError> {
        json::write_canonical_base64_json_to(self, out)
    }
}

impl JsonDeserialize for Trigger {
    fn json_deserialize(parser: &mut json::Parser<'_>) -> Result<Self, json::Error> {
        let encoded = parser.parse_string()?;
        let bytes = STANDARD
            .decode(encoded.as_str())
            .map_err(|err| json::Error::Message(err.to_string()))?;
        // A resource refusal stays typed, so a caller can tell a local refusal (it retries)
        // from bytes that are not a trigger; a refusal by the frame's own limits is a verdict.
        // Other errors stay messages.
        norito::core::decode_nested_attempt(|| norito::decode_canonical::<Trigger>(&bytes))
            .map_err(json::Error::from_decode_resource)
    }
}
pub mod action {
    //! Contains trigger action and common trait for all actions
    pub use self::model::*;
    use super::*;
    use crate::{
        account::AccountId,
        events::{
            EventFilterBox, data::DataEventFilter, execute_trigger::ExecuteTriggerEventFilter,
            pipeline::PipelineEventFilterBox, time::TimeEventFilter,
        },
    };
    use iroha_data_model_derive::model;
    /// Failure to construct or decode a trigger action that violates its invariants.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
    pub enum ActionValidationError {
        /// Trigger-completed events are notifications and cannot recursively trigger actions.
        #[error("TriggerCompleted cannot be used as filter for triggering actions")]
        TriggerCompletedFilter,
        /// An execute-trigger filter names a different authority than the action.
        #[error("ExecuteTrigger filter authority must match trigger owner")]
        ExecuteTriggerAuthorityMismatch,
        /// Retry policies are only meaningful for scheduled time triggers.
        #[error("retry policy is only supported for scheduled time-trigger actions")]
        RetryPolicyRequiresScheduledTimeTrigger,
    }
    /// Ensures that trigger filters enforce the declared action authority when applicable.
    pub trait EnsureTriggerAuthority: Sized {
        /// Returns a filter bound to the provided authority, or an error if the filter already
        /// carries a different authority.
        ///
        /// # Errors
        ///
        /// Returns an error when the filter already specifies an incompatible authority.
        fn ensure_trigger_authority(
            self,
            authority: &AccountId,
        ) -> Result<Self, ActionValidationError>;
    }
    impl EnsureTriggerAuthority for EventFilterBox {
        fn ensure_trigger_authority(
            self,
            authority: &AccountId,
        ) -> Result<Self, ActionValidationError> {
            match self {
                EventFilterBox::ExecuteTrigger(filter) => filter
                    .ensure_authority(authority)
                    .map_err(|_| ActionValidationError::ExecuteTriggerAuthorityMismatch)
                    .map(EventFilterBox::ExecuteTrigger),
                other => Ok(other),
            }
        }
    }
    impl EnsureTriggerAuthority for ExecuteTriggerEventFilter {
        fn ensure_trigger_authority(
            self,
            authority: &AccountId,
        ) -> Result<Self, ActionValidationError> {
            self.ensure_authority(authority)
                .map_err(|_| ActionValidationError::ExecuteTriggerAuthorityMismatch)
        }
    }
    impl EnsureTriggerAuthority for DataEventFilter {
        fn ensure_trigger_authority(
            self,
            _authority: &AccountId,
        ) -> Result<Self, ActionValidationError> {
            Ok(self)
        }
    }
    impl EnsureTriggerAuthority for PipelineEventFilterBox {
        fn ensure_trigger_authority(
            self,
            _authority: &AccountId,
        ) -> Result<Self, ActionValidationError> {
            Ok(self)
        }
    }
    impl EnsureTriggerAuthority for TimeEventFilter {
        fn ensure_trigger_authority(
            self,
            _authority: &AccountId,
        ) -> Result<Self, ActionValidationError> {
            Ok(self)
        }
    }
    #[model]
    mod model {
        use super::*;
        /// Core definition of a trigger action, including the executable, firing policy, and persistent storage.
        #[derive(Debug, Clone, PartialEq, Eq, IntoSchema, norito::NoritoSchema)]
        #[norito_schema(name = "iroha_data_model::trigger::model::action::model::Action")]
        pub struct Action {
            /// The executable linked to this trigger.
            pub executable: Executable,
            /// How many times this trigger may fire.
            pub repeats: Repeats,
            /// Account invoking the executable.
            pub authority: AccountId,
            /// Condition defining which events invoke the executable.
            pub filter: EventFilterBox,
            /// Optional retry policy for scheduled time triggers.
            ///
            /// Retries are opt-in, use a fixed delay based on committed block
            /// timestamps, and allow only one outstanding retry stream per
            /// trigger. Exhausting the retry budget unregisters the trigger.
            pub retry_policy: Option<TimeTriggerRetryPolicy>,
            /// Arbitrary metadata stored for this trigger.
            pub metadata: Metadata,
        }
        /// Retry policy for scheduled time triggers.
        ///
        /// The initial scheduled firing does not count toward
        /// [`max_retries`](Self::max_retries). Each failed retry attempt is
        /// delayed by [`retry_after_ms`](Self::retry_after_ms), and when the
        /// budget is exhausted the trigger is unregistered.
        #[derive(
            Debug,
            Copy,
            Clone,
            PartialEq,
            Eq,
            PartialOrd,
            Ord,
            Decode,
            Encode,
            IntoSchema,
            norito::NoritoSchema,
        )]
        #[norito_schema(
            name = "iroha_data_model::trigger::model::action::model::TimeTriggerRetryPolicy"
        )]
        pub struct TimeTriggerRetryPolicy {
            /// Maximum number of automatic retries after the initial failed firing.
            pub max_retries: NonZeroU32,
            /// Delay in milliseconds before the next retry becomes eligible.
            pub retry_after_ms: NonZeroU64,
        }
        /// Repetition policy for a trigger action.
        #[derive(
            Debug, Copy, Clone, PartialEq, Eq, Decode, Encode, IntoSchema, norito::NoritoSchema,
        )]
        #[norito_schema(name = "iroha_data_model::trigger::model::action::model::Repeats")]
        pub enum Repeats {
            /// Repeat the trigger indefinitely until it is unregistered.
            Indefinitely,
            /// Repeat the trigger a fixed number of times.
            Exactly(u32),
        }
    }
    impl crate::HasMetadata for Action {
        fn metadata(&self) -> &iroha_model_base::metadata::Metadata {
            &self.metadata
        }
    }
    impl Action {
        /// The executable linked to this action
        pub fn executable(&self) -> &Executable {
            &self.executable
        }
        /// The repeating scheme of the action. It's kept as part of the action and not inside the
        /// [`Trigger`] type, so that further sanity checking can be done.
        pub fn repeats(&self) -> Repeats {
            self.repeats
        }
        /// Account executing this action
        pub fn authority(&self) -> &AccountId {
            &self.authority
        }
        /// Defines events which trigger the `Action`
        pub fn filter(&self) -> &EventFilterBox {
            &self.filter
        }
        /// Optional retry policy for this action.
        pub fn retry_policy(&self) -> Option<TimeTriggerRetryPolicy> {
            self.retry_policy
        }
    }
    impl Action {
        /// Construct an action given `executable`, `repeats`, `authority` and `filter`.
        ///
        /// # Errors
        ///
        /// Returns an error if the filter is not valid for triggers, if the filter-bound authority
        /// conflicts with the trigger authority, or if retry policy constraints are violated.
        pub fn new(
            executable: impl Into<Executable>,
            repeats: impl Into<Repeats>,
            authority: AccountId,
            filter: impl Into<EventFilterBox>,
        ) -> Result<Self, ActionValidationError> {
            let filter = filter.into().ensure_trigger_authority(&authority)?;
            candidate::ActionCandidate {
                executable: executable.into(),
                repeats: repeats.into(),
                authority,
                filter,
                retry_policy: None,
                metadata: Metadata::default(),
            }
            .validate()
        }
        /// Add [`Metadata`] to the trigger replacing previously defined
        #[must_use]
        pub fn with_metadata(mut self, metadata: Metadata) -> Self {
            self.metadata = metadata;
            self
        }
        /// Attach a retry policy for scheduled time-trigger execution.
        ///
        /// Only scheduled time triggers accept retry policies. Runtime retry state is tracked
        /// internally; query surfaces continue exposing only the configured policy.
        ///
        /// # Errors
        ///
        /// Returns an error when this is not a scheduled time-trigger action.
        pub fn with_retry_policy(
            self,
            retry_policy: TimeTriggerRetryPolicy,
        ) -> Result<Self, ActionValidationError> {
            candidate::ActionCandidate {
                executable: self.executable,
                repeats: self.repeats,
                authority: self.authority,
                filter: self.filter,
                retry_policy: Some(retry_policy),
                metadata: self.metadata,
            }
            .validate()
        }
    }
    #[cfg(test)]
    mod tests {
        use super::*;
        use crate::{
            account::AccountId,
            events::time::{ExecutionTime, Schedule, TimeEventFilter},
            events::{
                execute_trigger::ExecuteTriggerEventFilter,
                trigger_completed::TriggerCompletedEventFilter,
            },
            transaction::{Executable, IvmBytecode},
            trigger::TriggerId,
        };
        use iroha_crypto::KeyPair;
        fn sample_executable() -> Executable {
            Executable::Ivm(IvmBytecode::from_compiled(Vec::new()))
        }
        fn checked_random_keypair() -> KeyPair {
            KeyPair::try_random().expect("generate checked trigger fixture keypair")
        }
        fn account_in(_domain: &str) -> AccountId {
            let kp = checked_random_keypair();
            AccountId::new(kp.public_key().clone())
        }
        /// Parse `value`'s JSON form under every enclosing allocation ceiling until it
        /// completes. Each refusal on the way must stay a typed resource error: read as a
        /// message, a node's local refusal looks like bytes that are not the value. Returns
        /// how many ceilings refused.
        fn typed_refusals_until_complete<T>(value: &T) -> usize
        where
            T: json::JsonSerialize + json::JsonDeserialize + PartialEq + core::fmt::Debug,
        {
            let literal = json::to_json(value).expect("fixture JSON");
            let mut refused = 0;
            let mut ceiling = 0_usize;
            loop {
                let limits = norito::core::DecodeLimits::new(
                    usize::MAX,
                    usize::MAX,
                    usize::MAX,
                    ceiling,
                    usize::MAX,
                );
                match norito::core::with_decode_limits_scope(limits, || {
                    json::from_str::<T>(&literal)
                }) {
                    Ok(decoded) => {
                        assert_eq!(&decoded, value);
                        return refused;
                    }
                    Err(json::Error::DecodeResource(_) | json::Error::ScopedDecodeResource(_)) => {
                        refused += 1;
                    }
                    Err(error) => panic!("the refusal at ceiling {ceiling} was erased: {error:?}"),
                }
                ceiling += if ceiling < 4096 { 1 } else { ceiling / 256 };
                assert!(ceiling < 1 << 24, "the fixture never completed");
            }
        }
        // B8: the base64 JSON forms keep the inner decode's resource refusal typed.
        #[test]
        fn base64_json_forms_keep_an_inner_decode_refusal_typed() {
            let authority = account_in("wonderland");
            let trigger_id: TriggerId = "typed_refusal".parse().unwrap();
            let filter = ExecuteTriggerEventFilter::new().for_trigger(trigger_id.clone());
            let action = Action::new(
                Executable::Ivm(IvmBytecode::from_compiled(vec![7; 256])),
                Repeats::Exactly(1),
                authority,
                filter.clone(),
            )
            .expect("execute-trigger fixture has a matching authority");
            assert!(typed_refusals_until_complete(&action) > 0);
            assert!(typed_refusals_until_complete(&Trigger::new(trigger_id, action)) > 0);
            // The event macro and the retry policy follow the same rule.
            typed_refusals_until_complete(&filter);
            typed_refusals_until_complete(&TimeTriggerRetryPolicy {
                max_retries: core::num::NonZeroU32::new(3).unwrap(),
                retry_after_ms: core::num::NonZeroU64::new(1_000).unwrap(),
            });
        }
        /// Forge one byte of `value`'s canonical frame so that the frame breaks a limit set
        /// from its own length. Returns the base64 JSON literal and that limit.
        fn self_limited_literal<T>(value: &T) -> (String, norito::core::DecodeResourceError)
        where
            T: norito::NoritoSerialize + for<'de> norito::NoritoDeserialize<'de>,
        {
            use base64::Engine as _;
            use norito::core::DecodeResourceError as Resource;
            let frame = norito::encode_canonical(value).expect("canonical frame");
            // Header: magic 4, major 1, minor 1, schema 16, compression 1, length 8,
            // checksum 8, flags 1.
            let length = u64::from_le_bytes(frame[23..31].try_into().unwrap());
            let start = frame.len() - usize::try_from(length).unwrap();
            for position in start..frame.len() {
                for byte in [0xff_u8, 0x7f] {
                    if frame[position] == byte {
                        continue;
                    }
                    let mut forged = frame.clone();
                    forged[position] = byte;
                    let checksum = norito::core::hardware_crc64(&forged[start..]);
                    forged[31..39].copy_from_slice(&checksum.to_le_bytes());
                    let Err(error) = norito::decode_canonical::<T>(&forged) else {
                        continue;
                    };
                    let own = norito::canonical_decode_limits(forged.len());
                    let ceiling = |limit: usize| u64::try_from(limit).unwrap_or(u64::MAX);
                    let frame_derived = match error.decode_resource_error() {
                        Some(Resource::SequenceLengthExceeded { limit, .. }) => {
                            limit == ceiling(own.max_sequence_elements())
                        }
                        Some(Resource::FieldLengthExceeded { limit, .. }) => {
                            limit == ceiling(own.max_field_bytes())
                        }
                        Some(Resource::TotalElementsExceeded { limit, .. }) => {
                            limit == ceiling(own.max_total_elements())
                        }
                        Some(Resource::TotalAllocationExceeded { limit, .. }) => {
                            limit == ceiling(own.max_total_allocated_bytes())
                        }
                        _ => false,
                    };
                    if frame_derived {
                        let literal = format!(
                            "\"{}\"",
                            base64::engine::general_purpose::STANDARD.encode(&forged)
                        );
                        return (literal, error.decode_resource_error().unwrap());
                    }
                }
            }
            panic!("no single forged byte breaks the frame's own decode limits");
        }
        /// Parse the forged literal and check that no caller ceiling equal to the nested
        /// limit can adopt the refusal as a local one.
        fn assert_frame_limit_is_a_verdict<T>(value: &T)
        where
            T: norito::NoritoSerialize
                + for<'de> norito::NoritoDeserialize<'de>
                + json::JsonDeserialize
                + core::fmt::Debug,
        {
            use norito::core::DecodeResourceError as Resource;
            let (literal, resource) = self_limited_literal(value);
            let error = json::from_str::<T>(&literal).unwrap_err();
            // Before B13 this was the plain `DecodeResource`, which any live layer with the
            // same ceiling claims as its own refusal.
            assert!(
                matches!(&error, json::Error::ScopedDecodeResource(_)),
                "{}: {error:?}",
                core::any::type_name::<T>()
            );
            let error = error.into_core_error();
            assert_eq!(error.decode_resource_error(), Some(resource));
            let at = |limit: u64| usize::try_from(limit).unwrap();
            let max = usize::MAX;
            let coincident = match resource {
                Resource::SequenceLengthExceeded { limit, .. } => {
                    norito::core::DecodeLimits::new(at(limit), max, max, max, 64)
                }
                Resource::FieldLengthExceeded { limit, .. } => {
                    norito::core::DecodeLimits::new(max, at(limit), max, max, 64)
                }
                Resource::TotalElementsExceeded { limit, .. } => {
                    norito::core::DecodeLimits::new(max, max, at(limit), max, 64)
                }
                Resource::TotalAllocationExceeded { limit, .. } => {
                    norito::core::DecodeLimits::new(max, max, max, at(limit), 64)
                }
                other => panic!("not a frame-derived limit: {other:?}"),
            };
            norito::core::with_decode_limits_scope(coincident, || {
                assert!(
                    !norito::core::decode_error_matches_active_limits(&error),
                    "{}: a coincident caller ceiling adopted {error:?}",
                    core::any::type_name::<T>()
                );
            });
        }
        // B13: a base64 form whose nested frame breaks its own limits is the same verdict on
        // every node, whatever ceilings the caller has live.
        #[test]
        fn base64_json_forms_return_a_frame_limit_as_a_verdict() {
            use crate::isi::{InstructionBox, Log};
            let key = KeyPair::try_from_seed(vec![0xB1; 32], iroha_crypto::Algorithm::Ed25519)
                .expect("seeded fixture keypair");
            let authority = AccountId::new(key.public_key().clone());
            let trigger_id: TriggerId = "frame_limit".parse().unwrap();
            let filter = ExecuteTriggerEventFilter::new().for_trigger(trigger_id.clone());
            let action = Action::new(
                Executable::Ivm(IvmBytecode::from_compiled(vec![7; 256])),
                Repeats::Exactly(1),
                authority,
                filter.clone(),
            )
            .expect("execute-trigger fixture has a matching authority");
            assert_frame_limit_is_a_verdict(&InstructionBox::from(Log::new(
                crate::Level::INFO,
                "a".repeat(48),
            )));
            assert_frame_limit_is_a_verdict(&action);
            assert_frame_limit_is_a_verdict(&Trigger::new(trigger_id, action));
            assert_frame_limit_is_a_verdict(&crate::events::EventFilterBox::ExecuteTrigger(filter));
            // `TimeTriggerRetryPolicy` has no length its frame could break.
        }
        #[test]
        fn bind_execute_trigger_filter_authority() {
            let authority = account_in("wonderland");
            let trigger_id: TriggerId = "test_trigger".parse().unwrap();
            let filter = ExecuteTriggerEventFilter::new().for_trigger(trigger_id);
            let action = Action::new(
                sample_executable(),
                Repeats::Exactly(1),
                authority.clone(),
                filter,
            )
            .expect("execute-trigger fixture has a matching authority");
            let EventFilterBox::ExecuteTrigger(bound) = action.filter().clone() else {
                panic!("expected execute trigger filter");
            };
            assert_eq!(bound.authority(), Some(&authority));
        }
        #[test]
        fn new_rejects_mismatched_execute_trigger_authority() {
            let authority = account_in("wonderland");
            let other = account_in("wonderland");
            let err = Action::new(
                sample_executable(),
                Repeats::Exactly(1),
                authority,
                ExecuteTriggerEventFilter::new().under_authority(other),
            )
            .expect_err("mismatched authority must be rejected");
            assert_eq!(err, ActionValidationError::ExecuteTriggerAuthorityMismatch);
        }
        #[test]
        fn new_rejects_trigger_completed_filter() {
            let authority = account_in("wonderland");
            let err = Action::new(
                sample_executable(),
                Repeats::Exactly(1),
                authority,
                TriggerCompletedEventFilter::new(),
            )
            .expect_err("trigger-completed filters must be rejected");
            assert_eq!(err, ActionValidationError::TriggerCompletedFilter);
        }
        #[test]
        fn retry_policy_accepts_scheduled_time_trigger() {
            let authority = account_in("wonderland");
            let retry_policy = TimeTriggerRetryPolicy {
                max_retries: NonZeroU32::new(2).expect("nonzero"),
                retry_after_ms: NonZeroU64::new(500).expect("nonzero"),
            };
            let action = Action::new(
                sample_executable(),
                Repeats::Exactly(1),
                authority,
                TimeEventFilter::new(ExecutionTime::Schedule(Schedule::starting_at(
                    std::time::Duration::from_millis(5),
                ))),
            )
            .expect("scheduled time-trigger fixture is valid")
            .with_retry_policy(retry_policy)
            .expect("scheduled time triggers accept retry policies");
            assert_eq!(action.retry_policy(), Some(retry_policy));
        }
        #[test]
        fn retry_policy_rejects_non_scheduled_trigger() {
            let authority = account_in("wonderland");
            let retry_policy = TimeTriggerRetryPolicy {
                max_retries: NonZeroU32::new(1).expect("nonzero"),
                retry_after_ms: NonZeroU64::new(10).expect("nonzero"),
            };
            let trigger_id: TriggerId = "test_trigger".parse().unwrap();
            let action = Action::new(
                sample_executable(),
                Repeats::Exactly(1),
                authority,
                ExecuteTriggerEventFilter::new().for_trigger(trigger_id),
            )
            .expect("by-call trigger fixture is valid without a retry policy");
            let error = action
                .with_retry_policy(retry_policy)
                .expect_err("retry policy on a by-call trigger must be rejected");
            assert_eq!(
                error,
                ActionValidationError::RetryPolicyRequiresScheduledTimeTrigger
            );
        }
        #[test]
        fn action_with_retry_policy_norito_roundtrip() {
            let authority = account_in("wonderland");
            let retry_policy = TimeTriggerRetryPolicy {
                max_retries: NonZeroU32::new(3).expect("nonzero"),
                retry_after_ms: NonZeroU64::new(1_000).expect("nonzero"),
            };
            let action = Action::new(
                sample_executable(),
                Repeats::Exactly(2),
                authority,
                TimeEventFilter::new(ExecutionTime::Schedule(
                    Schedule::starting_at(std::time::Duration::from_secs(1))
                        .with_period(std::time::Duration::from_secs(5)),
                )),
            )
            .expect("scheduled time-trigger fixture is valid")
            .with_retry_policy(retry_policy)
            .expect("scheduled time triggers accept retry policies");
            let bytes = norito::to_bytes(&action).expect("serialize action");
            let decoded = norito::from_bytes::<Action>(&bytes).expect("decode action bytes");
            let restored = decoded.try_deserialize().expect("deserialize action");
            assert_eq!(restored, action);
        }
        #[test]
        fn action_try_deserialize_rejects_invalid_filter_without_panicking() {
            let authority = account_in("wonderland");
            let invalid_action = Action {
                executable: sample_executable(),
                repeats: Repeats::Exactly(1),
                authority,
                filter: TriggerCompletedEventFilter::new().into(),
                retry_policy: None,
                metadata: Metadata::default(),
            };
            let bytes = norito::to_bytes(&invalid_action).expect("serialize invalid action wire");
            let archived = norito::from_bytes::<Action>(&bytes).expect("decode action bytes");
            let err = archived
                .try_deserialize()
                .expect_err("invalid action must be rejected");
            assert!(
                err.to_string()
                    .contains("TriggerCompleted cannot be used as filter"),
                "unexpected error: {err}"
            );
        }
        #[test]
        fn action_try_deserialize_rejects_mismatched_execute_authority_without_panicking() {
            let authority = account_in("wonderland");
            let other = account_in("wonderland");
            let invalid_action = Action {
                executable: sample_executable(),
                repeats: Repeats::Exactly(1),
                authority,
                filter: ExecuteTriggerEventFilter::new()
                    .under_authority(other)
                    .into(),
                retry_policy: None,
                metadata: Metadata::default(),
            };
            let bytes = norito::to_bytes(&invalid_action).expect("serialize invalid action wire");
            let archived = norito::from_bytes::<Action>(&bytes).expect("decode action bytes");
            let err = archived
                .try_deserialize()
                .expect_err("mismatched action authority must be rejected");
            assert!(
                err.to_string()
                    .contains("ExecuteTrigger filter authority must match trigger owner"),
                "unexpected error: {err}"
            );
        }
        #[test]
        fn action_try_deserialize_rejects_non_scheduled_retry_policy_without_panicking() {
            let authority = account_in("wonderland");
            let trigger_id: TriggerId = "test_trigger".parse().unwrap();
            let invalid_action = Action {
                executable: sample_executable(),
                repeats: Repeats::Exactly(1),
                authority: authority.clone(),
                filter: ExecuteTriggerEventFilter::new()
                    .for_trigger(trigger_id)
                    .under_authority(authority)
                    .into(),
                retry_policy: Some(TimeTriggerRetryPolicy {
                    max_retries: NonZeroU32::new(1).expect("nonzero"),
                    retry_after_ms: NonZeroU64::new(10).expect("nonzero"),
                }),
                metadata: Metadata::default(),
            };
            let bytes = norito::to_bytes(&invalid_action).expect("serialize invalid action wire");
            let archived = norito::from_bytes::<Action>(&bytes).expect("decode action bytes");
            let err = archived
                .try_deserialize()
                .expect_err("retry policy on non-scheduled action must be rejected");
            assert!(
                err.to_string()
                    .contains("retry policy is only supported for scheduled time-trigger actions"),
                "unexpected error: {err}"
            );
        }

        #[test]
        fn action_with_retry_policy_json_roundtrip() {
            let authority = account_in("wonderland");
            let retry_policy = TimeTriggerRetryPolicy {
                max_retries: NonZeroU32::new(2).expect("nonzero"),
                retry_after_ms: NonZeroU64::new(250).expect("nonzero"),
            };
            let action = Action::new(
                sample_executable(),
                Repeats::Exactly(1),
                authority,
                TimeEventFilter::new(ExecutionTime::Schedule(Schedule::starting_at(
                    std::time::Duration::from_millis(25),
                ))),
            )
            .expect("scheduled time-trigger fixture is valid")
            .with_retry_policy(retry_policy)
            .expect("scheduled time triggers accept retry policies");
            let json = norito::json::to_json(&action).expect("serialize action to json");
            let restored: Action = norito::json::from_json(&json).expect("deserialize action");
            assert_eq!(restored, action);
            let alternate_flags =
                norito::core::default_encode_flags() ^ norito::core::header_flags::COMPACT_LEN;
            {
                let _ambient = norito::core::DecodeFlagsGuard::enter(alternate_flags);
                assert_eq!(
                    norito::json::to_json(&action)
                        .expect("serialize action under alternate ambient layout"),
                    json
                );
            }
            let alternate_frame = {
                let _alternate = norito::core::DecodeFlagsGuard::enter(alternate_flags);
                norito::to_bytes(&action).expect("encode alternate-layout action")
            };
            let alternate_json = format!("\"{}\"", STANDARD.encode(alternate_frame));
            norito::json::from_json::<Action>(&alternate_json)
                .expect_err("alternate-layout action JSON must be rejected");
        }

        #[test]
        fn action_json_deserialize_rejects_invalid_filter_without_panicking() {
            let authority = account_in("wonderland");
            let invalid_action = Action {
                executable: sample_executable(),
                repeats: Repeats::Exactly(1),
                authority,
                filter: TriggerCompletedEventFilter::new().into(),
                retry_policy: None,
                metadata: Metadata::default(),
            };
            let json = norito::json::to_json(&invalid_action).expect("serialize action to json");
            let err = norito::json::from_json::<Action>(&json)
                .expect_err("invalid action json must be rejected");
            assert!(
                err.to_string()
                    .contains("TriggerCompleted cannot be used as filter"),
                "unexpected error: {err}"
            );
        }

        #[test]
        fn action_json_deserialize_rejects_non_base64_payload_without_panicking() {
            let err = norito::json::from_json::<Action>(r#""not valid base64!!!""#)
                .expect_err("non-base64 action payload must be rejected");
            assert!(
                err.to_string().contains("Invalid symbol"),
                "unexpected error: {err}"
            );
        }

        #[test]
        fn action_json_deserialize_rejects_invalid_norito_payload_without_panicking() {
            let err = norito::json::from_json::<Action>(r#""AQIDBA==""#)
                .expect_err("base64 payload with invalid Norito bytes must be rejected");
            assert!(
                !err.to_string().is_empty(),
                "decode failure should produce a diagnostic"
            );
        }

        #[test]
        fn action_json_deserialize_rejects_non_string_payload_without_panicking() {
            let err = norito::json::from_json::<Action>(r#"{"not":"an action"}"#)
                .expect_err("Action JSON must be encoded as a base64 string");
            assert!(
                !err.to_string().is_empty(),
                "wrong JSON shape should produce a diagnostic"
            );
        }

        #[test]
        fn action_json_deserialize_rejects_mismatched_execute_authority_without_panicking() {
            let authority = account_in("wonderland");
            let other = account_in("wonderland");
            let invalid_action = Action {
                executable: sample_executable(),
                repeats: Repeats::Exactly(1),
                authority,
                filter: ExecuteTriggerEventFilter::new()
                    .under_authority(other)
                    .into(),
                retry_policy: None,
                metadata: Metadata::default(),
            };
            let json = norito::json::to_json(&invalid_action).expect("serialize action to json");
            let err = norito::json::from_json::<Action>(&json)
                .expect_err("mismatched action authority json must be rejected");
            assert!(
                err.to_string()
                    .contains("ExecuteTrigger filter authority must match trigger owner"),
                "unexpected error: {err}"
            );
        }

        #[test]
        fn action_json_deserialize_rejects_non_scheduled_retry_policy_without_panicking() {
            let authority = account_in("wonderland");
            let invalid_action = Action {
                executable: sample_executable(),
                repeats: Repeats::Exactly(1),
                authority,
                filter: TimeEventFilter::new(ExecutionTime::PreCommit).into(),
                retry_policy: Some(TimeTriggerRetryPolicy {
                    max_retries: NonZeroU32::new(1).expect("nonzero"),
                    retry_after_ms: NonZeroU64::new(10).expect("nonzero"),
                }),
                metadata: Metadata::default(),
            };
            let json = norito::json::to_json(&invalid_action).expect("serialize action to json");
            let err = norito::json::from_json::<Action>(&json)
                .expect_err("retry policy on pre-commit action json must be rejected");
            assert!(
                err.to_string()
                    .contains("retry policy is only supported for scheduled time-trigger actions"),
                "unexpected error: {err}"
            );
        }
    }
    impl PartialOrd for Action {
        fn partial_cmp(&self, other: &Self) -> Option<cmp::Ordering> {
            Some(self.cmp(other))
        }
    }
    impl Ord for Action {
        fn cmp(&self, other: &Self) -> cmp::Ordering {
            // Exclude the executable. When debugging and replacing
            // the trigger, its position in Hash and Tree maps should
            // not change depending on the content.
            match self.repeats.cmp(&other.repeats) {
                cmp::Ordering::Equal => {}
                ord => return ord,
            }
            self.authority.cmp(&other.authority)
        }
    }
    impl PartialOrd for Repeats {
        fn partial_cmp(&self, other: &Self) -> Option<cmp::Ordering> {
            Some(self.cmp(other))
        }
    }
    impl Ord for Repeats {
        fn cmp(&self, other: &Self) -> cmp::Ordering {
            match (self, other) {
                (Repeats::Indefinitely, Repeats::Indefinitely) => cmp::Ordering::Equal,
                (Repeats::Indefinitely, Repeats::Exactly(_)) => cmp::Ordering::Greater,
                (Repeats::Exactly(_), Repeats::Indefinitely) => cmp::Ordering::Less,
                (Repeats::Exactly(l), Repeats::Exactly(r)) => l.cmp(r),
            }
        }
    }
    impl From<u32> for Repeats {
        fn from(num: u32) -> Self {
            Repeats::Exactly(num)
        }
    }
    impl Repeats {
        /// Returns `true` if this repeat policy has no remaining executions.
        pub fn is_depleted(&self) -> bool {
            matches!(self, Repeats::Exactly(0))
        }
    }

    impl JsonSerialize for Repeats {
        fn json_serialize(&self, out: &mut String) {
            out.push('{');
            match self {
                Repeats::Indefinitely => {
                    json::write_json_string("Indefinitely", out);
                    out.push_str(":null");
                }
                Repeats::Exactly(count) => {
                    json::write_json_string("Exactly", out);
                    out.push(':');
                    json::JsonSerialize::json_serialize(count, out);
                }
            }
            out.push('}');
        }
        fn json_serialize_to(
            &self,
            out: &mut dyn json::JsonWriteSink,
        ) -> Result<(), json::BoundedJsonError> {
            out.begin_container()?;
            let result = (|| -> Result<(), norito::json::BoundedJsonError> {
                out.push('{')?;
                match self {
                    Repeats::Indefinitely => out.push_str("\"Indefinitely\":null")?,
                    Repeats::Exactly(count) => {
                        out.push_str("\"Exactly\":")?;
                        json::JsonSerialize::json_serialize_to(count, out)?;
                    }
                }
                out.push('}')?;
                Ok(())
            })();
            out.end_container();
            result?;
            Ok(())
        }
    }

    impl JsonDeserialize for Repeats {
        fn json_deserialize(parser: &mut json::Parser<'_>) -> Result<Self, json::Error> {
            parser.skip_ws();
            parser.consume_char(b'{')?;
            parser.skip_ws();
            let key = parser.parse_key()?;
            let result = match key.as_str() {
                "Indefinitely" => {
                    parser.parse_null()?;
                    Repeats::Indefinitely
                }
                "Exactly" => {
                    let value = u32::json_deserialize(parser)?;
                    Repeats::Exactly(value)
                }
                other => {
                    return Err(json::Error::unknown_field(other.to_owned()));
                }
            };
            parser.skip_ws();
            parser.consume_char(b'}')?;
            Ok(result)
        }
    }

    impl JsonSerialize for Action {
        fn json_serialize(&self, out: &mut String) {
            json::write_canonical_base64_json(self, out);
        }
        fn json_serialize_to(
            &self,
            out: &mut dyn json::JsonWriteSink,
        ) -> Result<(), json::BoundedJsonError> {
            json::write_canonical_base64_json_to(self, out)
        }
    }

    impl JsonDeserialize for Action {
        fn json_deserialize(parser: &mut json::Parser<'_>) -> Result<Self, json::Error> {
            let encoded = parser.parse_string()?;
            let bytes = STANDARD
                .decode(encoded.as_str())
                .map_err(|err| json::Error::Message(err.to_string()))?;
            norito::core::decode_nested_attempt(|| norito::decode_canonical::<Action>(&bytes))
                .map_err(json::Error::from_decode_resource)
        }
    }

    impl JsonSerialize for TimeTriggerRetryPolicy {
        fn json_serialize(&self, out: &mut String) {
            json::write_canonical_base64_json(self, out);
        }
        fn json_serialize_to(
            &self,
            out: &mut dyn json::JsonWriteSink,
        ) -> Result<(), json::BoundedJsonError> {
            json::write_canonical_base64_json_to(self, out)
        }
    }

    impl JsonDeserialize for TimeTriggerRetryPolicy {
        fn json_deserialize(parser: &mut json::Parser<'_>) -> Result<Self, json::Error> {
            let encoded = parser.parse_string()?;
            let bytes = STANDARD
                .decode(encoded.as_str())
                .map_err(|err| json::Error::Message(err.to_string()))?;
            norito::core::decode_nested_attempt(|| {
                norito::decode_canonical::<TimeTriggerRetryPolicy>(&bytes)
            })
            .map_err(json::Error::from_decode_resource)
        }
    }
    mod candidate {
        use super::{EnsureTriggerAuthority, *};
        #[derive(Encode, Decode)]
        pub(super) struct ActionCandidate {
            pub executable: Executable,
            pub repeats: Repeats,
            pub authority: AccountId,
            pub filter: EventFilterBox,
            pub retry_policy: Option<TimeTriggerRetryPolicy>,
            pub metadata: Metadata,
        }
        struct BorrowedValue<'a, T>(&'a T);

        impl<T: norito::core::SerializePayload> norito::core::SerializePayload for BorrowedValue<'_, T> {
            fn serialize(
                &self,
                writer: &mut norito::core::Encoder<'_>,
            ) -> Result<(), norito::core::Error> {
                self.0.serialize(writer)
            }
            fn encoded_len_hint(&self) -> Option<usize> {
                self.0.encoded_len_hint()
            }
            fn encoded_len_exact(&self) -> Option<usize> {
                self.0.encoded_len_exact()
            }
        }
        #[derive(norito::derive::SerializePayload)]
        struct ActionCandidateRef<'a> {
            executable: BorrowedValue<'a, Executable>,
            repeats: Repeats,
            authority: BorrowedValue<'a, AccountId>,
            filter: BorrowedValue<'a, EventFilterBox>,
            retry_policy: Option<TimeTriggerRetryPolicy>,
            metadata: BorrowedValue<'a, Metadata>,
        }
        impl ActionCandidate {
            pub(super) fn validate(self) -> Result<Action, ActionValidationError> {
                if matches!(self.filter, EventFilterBox::TriggerCompleted(_)) {
                    return Err(ActionValidationError::TriggerCompletedFilter);
                }
                if self.retry_policy.is_some()
                    && !matches!(
                        self.filter,
                        EventFilterBox::Time(crate::events::time::TimeEventFilter(
                            crate::events::time::ExecutionTime::Schedule(_)
                        ))
                    )
                {
                    return Err(ActionValidationError::RetryPolicyRequiresScheduledTimeTrigger);
                }
                let Self {
                    executable,
                    repeats,
                    authority,
                    filter,
                    retry_policy,
                    metadata,
                } = self;
                let filter = filter.ensure_trigger_authority(&authority)?;
                Ok(Action {
                    executable,
                    repeats,
                    authority,
                    filter,
                    retry_policy,
                    metadata,
                })
            }
        }

        impl<'de> norito::core::DeserializePayload<'de> for Action {
            fn deserialize(archived: &'de norito::core::Archived<Action>) -> Self {
                Self::try_deserialize(archived).expect("invalid Action")
            }
            fn try_deserialize(
                archived: &'de norito::core::Archived<Action>,
            ) -> Result<Self, norito::core::Error> {
                let candidate =
                    <ActionCandidate as norito::core::DeserializePayload>::try_deserialize(
                        archived.cast(),
                    )?;
                if crate::isi::lifecycle_instruction_validation_active() {
                    // Persistent canonical evidence cannot normalize a missing
                    // by-call authority by cloning a second controller graph.
                    if matches!(&candidate.filter, EventFilterBox::ExecuteTrigger(filter)
                        if filter.authority().is_none())
                    {
                        return Err(norito::core::Error::NonCanonicalEncoding);
                    }
                    return candidate
                        .validate()
                        .map_err(|_| norito::core::Error::InvalidValue {
                            context: "trigger Action constructor invariant",
                        });
                }
                candidate
                    .validate()
                    .map_err(|error| norito::core::Error::Message(error.to_string()))
            }
        }

        impl norito::core::SerializePayload for Action {
            fn serialize(
                &self,
                writer: &mut norito::core::Encoder<'_>,
            ) -> Result<(), norito::core::Error> {
                let candidate = ActionCandidateRef {
                    executable: BorrowedValue(&self.executable),
                    repeats: self.repeats,
                    authority: BorrowedValue(&self.authority),
                    filter: BorrowedValue(&self.filter),
                    retry_policy: self.retry_policy,
                    metadata: BorrowedValue(&self.metadata),
                };
                norito::core::SerializePayload::serialize(&candidate, writer)
            }
            fn encoded_len_hint(&self) -> Option<usize> {
                norito::core::SerializePayload::encoded_len_hint(&ActionCandidateRef {
                    executable: BorrowedValue(&self.executable),
                    repeats: self.repeats,
                    authority: BorrowedValue(&self.authority),
                    filter: BorrowedValue(&self.filter),
                    retry_policy: self.retry_policy,
                    metadata: BorrowedValue(&self.metadata),
                })
            }
            fn encoded_len_exact(&self) -> Option<usize> {
                norito::core::SerializePayload::encoded_len_exact(&ActionCandidateRef {
                    executable: BorrowedValue(&self.executable),
                    repeats: self.repeats,
                    authority: BorrowedValue(&self.authority),
                    filter: BorrowedValue(&self.filter),
                    retry_policy: self.retry_policy,
                    metadata: BorrowedValue(&self.metadata),
                })
            }
        }
        #[cfg(test)]
        mod tests {
            use super::*;
            use crate::{
                events::time::{ExecutionTime, Schedule, TimeEventFilter},
                transaction::IvmBytecode,
            };
            use iroha_crypto::{Algorithm, KeyPair};
            #[test]
            fn borrowed_candidate_preserves_owned_action_payload() {
                let key_pair = KeyPair::try_from_seed(vec![11; 32], Algorithm::Ed25519)
                    .expect("fixed action key seed is valid");
                let action = Action::new(
                    Executable::Ivm(IvmBytecode::from_compiled(Vec::new())),
                    Repeats::Exactly(2),
                    AccountId::new(key_pair.public_key().clone()),
                    TimeEventFilter::new(ExecutionTime::Schedule(Schedule::starting_at(
                        std::time::Duration::from_millis(1),
                    ))),
                )
                .expect("action fixture is valid");
                let owned = ActionCandidate {
                    executable: action.executable.clone(),
                    repeats: action.repeats,
                    authority: action.authority.clone(),
                    filter: action.filter.clone(),
                    retry_policy: action.retry_policy,
                    metadata: action.metadata.clone(),
                };
                let borrowed = ActionCandidateRef {
                    executable: BorrowedValue(&action.executable),
                    repeats: action.repeats,
                    authority: BorrowedValue(&action.authority),
                    filter: BorrowedValue(&action.filter),
                    retry_policy: action.retry_policy,
                    metadata: BorrowedValue(&action.metadata),
                };
                let mut owned_bytes = Vec::new();
                let mut borrowed_bytes = Vec::new();
                norito::core::serialize_to_buffer(&owned, &mut owned_bytes)
                    .expect("serialize owned action candidate");
                norito::core::serialize_to_buffer(&borrowed, &mut borrowed_bytes)
                    .expect("serialize borrowed action candidate");
                assert_eq!(borrowed_bytes, owned_bytes);
                assert_eq!(
                    norito::core::SerializePayload::encoded_len_exact(&borrowed),
                    Some(owned_bytes.len())
                );
            }
        }
    }
    pub mod prelude {
        //! Re-exports of commonly used types.
        pub use super::{Action, ActionValidationError, Repeats, TimeTriggerRetryPolicy};
    }
}
pub mod prelude {
    //! Re-exports of commonly used types.
    pub use super::{Trigger, TriggerId, action::prelude::*};
}
#[cfg(test)]
mod tests {
    use crate::prelude::Repeats;
    #[test]
    fn repeats_is_depleted() {
        assert!(!Repeats::Indefinitely.is_depleted());
        assert!(!Repeats::Exactly(1).is_depleted());
        assert!(Repeats::Exactly(0).is_depleted());
    }

    #[test]
    fn repeats_canonical_frame_preserves_variant_count_and_layout() {
        let variants = [
            Repeats::Indefinitely,
            Repeats::Exactly(0),
            Repeats::Exactly(1),
            Repeats::Exactly(u32::MAX),
        ];
        let mut frames = std::collections::BTreeSet::new();
        for value in variants {
            let bytes = norito::encode_canonical(&value).unwrap();
            assert_eq!(norito::decode_canonical::<Repeats>(&bytes).unwrap(), value);
            assert!(
                frames.insert(bytes.clone()),
                "variant and repeat count must remain distinct"
            );
            let alternative =
                norito::core::default_encode_flags() ^ norito::core::header_flags::COMPACT_LEN;
            let _guard = norito::core::DecodeFlagsGuard::enter(alternative);
            assert_eq!(norito::encode_canonical(&value).unwrap(), bytes);
        }
        assert_eq!(
            <Repeats as norito::NoritoSchema>::nominal_name(),
            "iroha_data_model::trigger::model::action::model::Repeats"
        );
    }

    #[test]
    fn repeats_json_roundtrip() {
        let exact = Repeats::Exactly(3);
        let json = norito::json::to_json(&exact).expect("serialize exactly");
        let decoded: Repeats = norito::json::from_str(&json).expect("deserialize exactly");
        assert_eq!(exact, decoded);
        let indefinite = Repeats::Indefinitely;
        let json = norito::json::to_json(&indefinite).expect("serialize indefinitely");
        let decoded: Repeats = norito::json::from_str(&json).expect("deserialize indefinitely");
        assert_eq!(indefinite, decoded);
    }
}

#[cfg(test)]
mod frame_owner_identity_tests {
    //! Frame roots observed in the original codec before the identity cutover.

    #[test]
    fn captured_frame_owner_identities() {
        crate::frame_owner_identity_tests::assert_bidirectional::<
            super::action::TimeTriggerRetryPolicy,
        >("iroha_data_model::trigger::model::action::model::TimeTriggerRetryPolicy");
    }
}

#[cfg(test)]
mod checked_container_cleanup_tests {
    //! Original owning writer refusal and nested-depth controls.
    use super::*;
    use crate::checked_container_refusal_controls::audit;

    #[test]
    fn original_trigger_repeats_checked_container_retains_every_variant_and_depth() {
        audit(&action::Repeats::Indefinitely);
        audit(&action::Repeats::Exactly(17));
    }
}
