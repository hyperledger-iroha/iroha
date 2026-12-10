//! Contains trigger-related types that are specialized for core-specific needs.
use crate::smartcontracts::triggers::set::ExecutableRef;
use iroha_crypto::HashOf;
use iroha_data_model::{
    account::AccountId,
    events::{EventFilter, EventFilterBox},
    prelude::*,
    trigger::action::EnsureTriggerAuthority,
};
use iroha_logger::trace;
use iroha_model_base::metadata::Metadata;
#[cfg(feature = "json")]
use norito::json::native::Number as JsonNumber;
#[cfg(feature = "json")]
use norito::json::{self, JsonSerialize as JsonSerializeTrait, Value as JsonValue};
/// Same as [`iroha_data_model::trigger::action::Action`] but generic over the filter type
///
/// This is used to split different action types to different collections
#[derive(Debug, Clone)]
pub struct SpecializedAction<F> {
    /// The executable linked to this action
    pub executable: Executable,
    /// The repeating scheme of the action. It's kept as part of the action and not inside the
    /// [`iroha_data_model::trigger::Trigger`] type, so that further sanity checking can be done.
    pub repeats: Repeats,
    /// Account executing this action
    pub authority: AccountId,
    /// Defines events which trigger the `Action`
    pub filter: F,
    /// Optional retry policy for scheduled time triggers.
    pub retry_policy: Option<TimeTriggerRetryPolicy>,
    /// Metadata used as persistent storage for trigger data.
    pub metadata: Metadata,
}
impl<F> SpecializedAction<F> {
    /// Construct a specialized action given `executable`, `repeats`, `authority` and `filter`.
    ///
    /// # Errors
    ///
    /// Returns an error when the filter authority conflicts with the action authority.
    pub fn new(
        executable: impl Into<Executable>,
        repeats: impl Into<Repeats>,
        authority: AccountId,
        filter: F,
    ) -> Result<Self, ActionValidationError>
    where
        F: EnsureTriggerAuthority,
    {
        let executable = executable.into();
        let repeats = repeats.into();
        let filter = filter.ensure_trigger_authority(&authority)?;
        Ok(Self {
            executable,
            repeats,
            authority,
            filter,
            retry_policy: None,
            metadata: Metadata::default(),
        })
    }
}
#[cfg(feature = "json")]
fn parse_repeats(value: JsonValue) -> Result<Repeats, json::Error> {
    match value {
        JsonValue::Object(map) => {
            if map.len() != 1 {
                return Err(json::Error::InvalidField {
                    field: "repeats".to_owned(),
                    message: "expected exactly one variant field".to_owned(),
                });
            }
            let (key, inner) = map.into_iter().next().expect("checked map length");
            match key.as_str() {
                "Indefinitely" => match inner {
                    JsonValue::Null => Ok(Repeats::Indefinitely),
                    other => Err(json::Error::InvalidField {
                        field: "repeats".to_owned(),
                        message: format!(
                            "expected null payload for `Indefinitely`, found {other:?}"
                        ),
                    }),
                },
                "Exactly" => match inner {
                    JsonValue::Number(number) => {
                        let value = match number {
                            JsonNumber::I64(v) => {
                                u32::try_from(v).map_err(|_| json::Error::InvalidField {
                                    field: "repeats".to_owned(),
                                    message: "Exactly variant requires non-negative u32".to_owned(),
                                })?
                            }
                            JsonNumber::U64(v) => {
                                u32::try_from(v).map_err(|_| json::Error::InvalidField {
                                    field: "repeats".to_owned(),
                                    message: "Exactly variant requires value within u32 range"
                                        .to_owned(),
                                })?
                            }
                            JsonNumber::U128(v) => {
                                u32::try_from(v).map_err(|_| json::Error::InvalidField {
                                    field: "repeats".to_owned(),
                                    message: "Exactly variant requires value within u32 range"
                                        .to_owned(),
                                })?
                            }
                            JsonNumber::F64(_) => {
                                return Err(json::Error::InvalidField {
                                    field: "repeats".to_owned(),
                                    message: "Exactly variant expects integer payload".to_owned(),
                                });
                            }
                        };
                        Ok(Repeats::Exactly(value))
                    }
                    other => Err(json::Error::InvalidField {
                        field: "repeats".to_owned(),
                        message: format!("expected numeric payload for `Exactly`, found {other:?}"),
                    }),
                },
                other => Err(json::Error::unknown_field(other)),
            }
        }
        other => Err(json::Error::InvalidField {
            field: "repeats".to_owned(),
            message: format!("expected JSON object, found {other:?}"),
        }),
    }
}
#[cfg(feature = "json")]
impl<F> json::FastJsonWrite for SpecializedAction<F>
where
    F: json::JsonSerialize,
{
    fn write_json(&self, out: &mut String) {
        out.push('{');
        let mut first = true;
        let mut write = |name: &str, serialize: &dyn Fn(&mut String)| {
            if first {
                first = false;
            } else {
                out.push(',');
            }
            json::write_json_string(name, out);
            out.push(':');
            serialize(out);
        };
        write("executable", &|out| {
            JsonSerializeTrait::json_serialize(&self.executable, out);
        });
        write("repeats", &|out| {
            JsonSerializeTrait::json_serialize(&self.repeats, out);
        });
        write("authority", &|out| {
            JsonSerializeTrait::json_serialize(&self.authority, out);
        });
        write("filter", &|out| {
            JsonSerializeTrait::json_serialize(&self.filter, out);
        });
        write("retry_policy", &|out| {
            JsonSerializeTrait::json_serialize(&self.retry_policy, out);
        });
        write("metadata", &|out| {
            JsonSerializeTrait::json_serialize(&self.metadata, out);
        });
        out.push('}');
    }
}
#[cfg(feature = "json")]
impl<F> json::JsonDeserialize for SpecializedAction<F>
where
    F: json::JsonDeserialize + EnsureTriggerAuthority + Clone + Into<EventFilterBox>,
{
    fn json_deserialize(parser: &mut json::Parser<'_>) -> Result<Self, json::Error> {
        let mut visitor = json::MapVisitor::new(parser)?;
        let mut executable: Option<Executable> = None;
        let mut repeats: Option<Repeats> = None;
        let mut authority: Option<AccountId> = None;
        let mut filter: Option<F> = None;
        let mut retry_policy: Option<Option<TimeTriggerRetryPolicy>> = None;
        let mut metadata: Option<Metadata> = None;
        while let Some(key) = visitor.next_key()? {
            match key.as_str() {
                "executable" => {
                    if executable.is_some() {
                        return Err(json::MapVisitor::duplicate_field("executable"));
                    }
                    executable = Some(visitor.parse_value()?);
                }
                "repeats" => {
                    if repeats.is_some() {
                        return Err(json::MapVisitor::duplicate_field("repeats"));
                    }
                    repeats = Some(visitor.parse_value()?);
                }
                "authority" => {
                    if authority.is_some() {
                        return Err(json::MapVisitor::duplicate_field("authority"));
                    }
                    authority = Some(visitor.parse_value()?);
                }
                "filter" => {
                    if filter.is_some() {
                        return Err(json::MapVisitor::duplicate_field("filter"));
                    }
                    filter = Some(visitor.parse_value()?);
                }
                "retry_policy" => {
                    if retry_policy.is_some() {
                        return Err(json::MapVisitor::duplicate_field("retry_policy"));
                    }
                    retry_policy = Some(visitor.parse_value()?);
                }
                "metadata" => {
                    if metadata.is_some() {
                        return Err(json::MapVisitor::duplicate_field("metadata"));
                    }
                    metadata = Some(visitor.parse_value()?);
                }
                other => {
                    visitor.skip_value()?;
                    trace!(%other, "ignoring unknown trigger action field");
                }
            }
        }
        visitor.finish()?;
        let executable = executable.ok_or_else(|| json::MapVisitor::missing_field("executable"))?;
        let repeats = repeats.ok_or_else(|| json::MapVisitor::missing_field("repeats"))?;
        let authority = authority.ok_or_else(|| json::MapVisitor::missing_field("authority"))?;
        let filter = filter.ok_or_else(|| json::MapVisitor::missing_field("filter"))?;
        let retry_policy = retry_policy.unwrap_or(None);
        let metadata = metadata.ok_or_else(|| json::MapVisitor::missing_field("metadata"))?;
        let mut action = Self::new(executable, repeats, authority, filter)
            .map_err(|error| json::Error::Message(error.to_string()))?;
        action.retry_policy = retry_policy;
        action.metadata = metadata;
        Action::try_from(action.clone())
            .map_err(|error| json::Error::Message(error.to_string()))?;
        Ok(action)
    }
}
impl<F> TryFrom<SpecializedAction<F>> for Action
where
    F: Into<EventFilterBox>,
{
    type Error = ActionValidationError;
    fn try_from(value: SpecializedAction<F>) -> Result<Self, Self::Error> {
        let SpecializedAction {
            executable,
            repeats,
            authority,
            filter,
            retry_policy,
            metadata,
        } = value;
        let mut action =
            Action::new(executable, repeats, authority, filter)?.with_metadata(metadata);
        if let Some(retry_policy) = retry_policy {
            action = action.with_retry_policy(retry_policy)?;
        }
        Ok(action)
    }
}
/// Same as [`iroha_data_model::trigger::Trigger`] but generic over the filter type
pub struct SpecializedTrigger<F> {
    /// Unique identifier of the [`Trigger`].
    pub id: TriggerId,
    /// Action to be performed when the trigger matches.
    pub action: SpecializedAction<F>,
}
impl<F> SpecializedTrigger<F> {
    /// Construct a trigger from its identifier and specialized action.
    #[inline]
    pub const fn new(id: TriggerId, action: SpecializedAction<F>) -> Self {
        Self { id, action }
    }
}
macro_rules! impl_try_from_box {
    ($($variant:ident => $filter_type:ty),+ $(,)?) => {
        $(
            impl TryFrom<Trigger> for SpecializedTrigger<$filter_type> {
                type Error = &'static str;
                fn try_from(boxed: Trigger) -> Result<Self, Self::Error> {
                    if let EventFilterBox::$variant(concrete_filter) = boxed.action().filter().clone() {
                        let iroha_data_model::trigger::action::Action {
                            executable,
                            repeats,
                            authority,
                            retry_policy,
                            metadata,
                            ..
                        } = boxed.action().clone();
                        let action = SpecializedAction {
                            executable,
                            repeats,
                            authority,
                            filter: concrete_filter,
                            retry_policy,
                            metadata,
                        };
                        Ok(Self {
                            id: boxed.id().clone(),
                            action,
                        })
                    } else {
                        Err(concat!("Expected `EventFilterBox::", stringify!($variant),"`, but another variant found"))
                    }
                }
            }
        )+
    };
}
impl_try_from_box! {
    Data => DataEventFilter,
    Pipeline => PipelineEventFilterBox,
    Time => TimeEventFilter,
    ExecuteTrigger => ExecuteTriggerEventFilter,
}
/// Same as [`iroha_data_model::trigger::action::Action`] but with
/// a reference to a pre-loaded executable.
#[derive(Clone, Debug)]
pub struct LoadedAction<F> {
    /// Derived immutable executable binding, excluded from all persistent projections.
    pub(super) lifecycle_executable_digest: Option<iroha_crypto::Hash>,
    /// Reference to the pre-loaded executable.
    pub(super) executable: ExecutableRef,
    /// How many times this trigger may fire.
    pub repeats: Repeats,
    /// Account invoking the executable.
    pub authority: AccountId,
    /// Condition defining which events invoke the executable.
    pub filter: F,
    /// Optional retry policy for scheduled time triggers.
    pub retry_policy: Option<TimeTriggerRetryPolicy>,
    /// Internal retry runtime state for time triggers.
    pub retry_state: Option<TimeTriggerRetryState>,
    /// Arbitrary metadata stored for this trigger.
    pub metadata: Metadata,
}
impl<F> LoadedAction<F> {
    #[cfg(test)]
    pub(super) fn replace_executable_for_testing(&mut self, executable: ExecutableRef) {
        self.lifecycle_executable_digest =
            super::set::invocation_identity::inline_executable_digest(&executable);
        self.executable = executable;
    }

    pub(super) fn extract_blob_hash(&self) -> Option<HashOf<IvmBytecode>> {
        match self.executable {
            ExecutableRef::Ivm(blob_hash) => Some(blob_hash),
            ExecutableRef::ContractCall(_)
            | ExecutableRef::Instructions(_)
            | ExecutableRef::Batch(_) => None,
        }
    }
}
/// Internal retry runtime state for scheduled time triggers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Decode, Encode, norito::NoritoSchema)]
#[norito_schema(
    name = "iroha_core::smartcontracts::isi::triggers::specialized::TimeTriggerRetryState"
)]
#[derive(iroha_schema::IntoSchema)]
pub struct TimeTriggerRetryState {
    /// Number of automatic retries already consumed.
    pub retries_used: u32,
    /// Millisecond timestamp when the next retry becomes eligible.
    pub next_retry_at_ms: u64,
}
#[cfg(feature = "json")]
impl json::JsonSerialize for TimeTriggerRetryState {
    fn json_serialize(&self, out: &mut String) {
        use base64::Engine as _;
        let bytes = norito::to_bytes(self)
            .expect("TimeTriggerRetryState Norito serialization must succeed");
        let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
        json::JsonSerialize::json_serialize(&encoded, out);
    }
    fn json_serialize_to(
        &self,
        out: &mut dyn json::JsonWriteSink,
    ) -> Result<(), json::BoundedJsonError> {
        json::write_frame_base64_json_to(self, out)
    }
}
#[cfg(feature = "json")]
impl json::JsonDeserialize for TimeTriggerRetryState {
    fn json_deserialize(parser: &mut json::Parser<'_>) -> Result<Self, json::Error> {
        use base64::Engine as _;
        let encoded = parser.parse_string()?;
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(encoded.as_str())
            .map_err(|err| json::Error::Message(err.to_string()))?;
        let archived = norito::from_bytes::<TimeTriggerRetryState>(&bytes)
            .map_err(|err| json::Error::Message(err.to_string()))?;
        archived
            .try_deserialize()
            .map_err(|err| json::Error::Message(err.to_string()))
    }
}
#[cfg(feature = "json")]
impl<F> json::FastJsonWrite for LoadedAction<F>
where
    F: json::JsonSerialize,
{
    fn write_json_to(
        &self,
        out: &mut dyn json::JsonWriteSink,
    ) -> Result<(), json::BoundedJsonError> {
        out.push('{')?;
        let mut first = true;
        macro_rules! field { ($($name:ident),*) => {$(
            if !first { out.push(',')?; }
            first = false;
            out.push_str(concat!("\"", stringify!($name), "\":"))?;
            JsonSerializeTrait::json_serialize_to(&self.$name, out)?;
        )*}; }
        field!(
            executable,
            repeats,
            authority,
            filter,
            retry_policy,
            retry_state,
            metadata
        );
        let _ = first;
        out.push('}')
    }
    fn write_json(&self, out: &mut String) {
        out.push('{');
        let mut first = true;
        let mut write = |name: &str, serialize: &dyn Fn(&mut String)| {
            if first {
                first = false;
            } else {
                out.push(',');
            }
            json::write_json_string(name, out);
            out.push(':');
            serialize(out);
        };
        write("executable", &|out| {
            JsonSerializeTrait::json_serialize(&self.executable, out);
        });
        write("repeats", &|out| {
            JsonSerializeTrait::json_serialize(&self.repeats, out);
        });
        write("authority", &|out| {
            JsonSerializeTrait::json_serialize(&self.authority, out);
        });
        write("filter", &|out| {
            JsonSerializeTrait::json_serialize(&self.filter, out);
        });
        write("retry_policy", &|out| {
            JsonSerializeTrait::json_serialize(&self.retry_policy, out);
        });
        write("retry_state", &|out| {
            JsonSerializeTrait::json_serialize(&self.retry_state, out);
        });
        write("metadata", &|out| {
            JsonSerializeTrait::json_serialize(&self.metadata, out);
        });
        out.push('}');
    }
}
#[cfg(feature = "json")]
impl<F> json::JsonDeserialize for LoadedAction<F>
where
    F: json::JsonDeserialize,
{
    fn json_deserialize(parser: &mut json::Parser<'_>) -> Result<Self, json::Error> {
        let value = JsonValue::json_deserialize(parser)?;
        let mut map = match value {
            JsonValue::Object(map) => map,
            other => {
                return Err(json::Error::InvalidField {
                    field: "LoadedAction".to_owned(),
                    message: format!(
                        "expected JSON object, found {other:?}. This is a bug in trigger serialization."
                    ),
                });
            }
        };
        let retry_policy = map
            .remove("retry_policy")
            .map(json::from_value)
            .transpose()?
            .unwrap_or(None);
        let retry_state = map
            .remove("retry_state")
            .map(json::from_value)
            .transpose()?
            .unwrap_or(None);
        let mut take_field = |name: &str| -> Result<JsonValue, json::Error> {
            map.remove(name)
                .ok_or_else(|| json::Error::missing_field(name))
        };
        let executable = json::from_value(take_field("executable")?)?;
        let repeats = parse_repeats(take_field("repeats")?)?;
        let authority = json::from_value(take_field("authority")?)?;
        let filter = json::from_value(take_field("filter")?)?;
        let metadata = json::from_value(take_field("metadata")?)?;
        for (key, _) in map {
            trace!(%key, "ignoring unknown loaded trigger action field");
        }
        Ok(Self {
            lifecycle_executable_digest: super::set::invocation_identity::inline_executable_digest(
                &executable,
            ),
            executable,
            repeats,
            authority,
            filter,
            retry_policy,
            retry_state,
            metadata,
        })
    }
}
/// Trait common for all `LoadedAction`s
pub trait LoadedActionTrait {
    /// Get action executable
    fn executable(&self) -> &ExecutableRef;
    /// Get action repeats enum
    fn repeats(&self) -> &Repeats;
    /// Set action repeats
    fn set_repeats(&mut self, repeats: Repeats);
    /// Get action technical account
    fn authority(&self) -> &AccountId;
    /// Get action metadata
    fn metadata(&self) -> &Metadata;
    /// Get action metadata
    fn metadata_mut(&mut self) -> &mut Metadata;
    /// Check if action is mintable.
    fn mintable(&self) -> bool;
    /// Convert action to a boxed representation
    fn into_boxed(self) -> LoadedAction<EventFilterBox>;
}
impl<F: EventFilter + Into<EventFilterBox> + Clone> LoadedActionTrait for LoadedAction<F> {
    fn executable(&self) -> &ExecutableRef {
        &self.executable
    }
    fn repeats(&self) -> &iroha_data_model::trigger::action::Repeats {
        &self.repeats
    }
    fn set_repeats(&mut self, repeats: iroha_data_model::trigger::action::Repeats) {
        self.repeats = repeats;
    }
    fn authority(&self) -> &AccountId {
        &self.authority
    }
    fn metadata(&self) -> &Metadata {
        &self.metadata
    }
    fn metadata_mut(&mut self) -> &mut Metadata {
        &mut self.metadata
    }
    fn mintable(&self) -> bool {
        self.filter.mintable()
    }
    fn into_boxed(self) -> LoadedAction<EventFilterBox> {
        let Self {
            lifecycle_executable_digest,
            executable,
            repeats,
            authority,
            filter,
            retry_policy,
            retry_state,
            metadata,
        } = self;
        LoadedAction {
            lifecycle_executable_digest,
            executable,
            repeats,
            authority,
            filter: filter.into(),
            retry_policy,
            retry_state,
            metadata,
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn trigger_constructor_is_const_and_moves_an_unconstrained_filter() {
        const fn construct<F>(
            id: TriggerId,
            action: SpecializedAction<F>,
        ) -> SpecializedTrigger<F> {
            SpecializedTrigger::new(id, action)
        }

        // This filter intentionally implements neither Clone nor EventFilter.
        struct Filter(Box<str>);
        let filter = Filter("owned filter".into());
        let original_filter = filter.0.as_ptr();
        let id: TriggerId = "constructor_trigger".parse().expect("valid trigger");
        let action = SpecializedAction {
            executable: Vec::<InstructionBox>::new().into(),
            repeats: Repeats::Exactly(0),
            authority: iroha_test_samples::ALICE_ID.clone(),
            filter,
            retry_policy: None,
            metadata: Metadata::default(),
        };
        let trigger = construct(id.clone(), action);
        assert_eq!(trigger.id, id);
        assert_eq!(trigger.action.filter.0.as_ptr(), original_filter);
        assert_eq!(&*trigger.action.filter.0, "owned filter");
        assert_eq!(trigger.action.repeats, Repeats::Exactly(0));
        assert_eq!(trigger.action.authority, *iroha_test_samples::ALICE_ID);
        assert_eq!(trigger.action.retry_policy, None);
        assert_eq!(trigger.action.metadata, Metadata::default());
        assert_eq!(
            trigger.action.executable,
            Vec::<InstructionBox>::new().into()
        );
    }
    #[cfg(feature = "json")]
    use iroha_crypto::{Algorithm, KeyPair};
    #[cfg(feature = "json")]
    use iroha_data_model::prelude::{
        AccountId, DataEventFilter, InstructionBox, Level, Log, Repeats,
    };
    #[cfg(feature = "json")]
    use iroha_model_base::metadata::Metadata;
    #[cfg(feature = "json")]
    use iroha_primitives::const_vec::ConstVec;
    #[cfg(feature = "json")]
    use std::num::{NonZeroU32, NonZeroU64};
    /// A random Ed25519 key pair. The test genesis policy admits Ed25519 and Secp256k1 but
    /// not the default ML-DSA, which would refuse every account these fixtures register.
    #[cfg(feature = "json")]
    fn checked_keypair() -> KeyPair {
        KeyPair::try_random_with_algorithm(Algorithm::Ed25519)
            .expect("specialized trigger fixture key generation should succeed")
    }
    #[cfg(feature = "json")]
    #[test]
    fn checked_keypair_helper_uses_an_admitted_algorithm() {
        assert_eq!(checked_keypair().algorithm(), Algorithm::Ed25519);
    }
    #[cfg(feature = "json")]
    #[test]
    fn retry_state_json_preserves_one_complete_owned_frame() {
        use base64::Engine as _;
        let state = TimeTriggerRetryState {
            retries_used: 2,
            next_retry_at_ms: 42_000,
        };
        crate::private_settlement::global_state::tests::assert_private_settlement_frame_v1(
            &state,
            "iroha_core::smartcontracts::isi::triggers::specialized::TimeTriggerRetryState",
        );
        let json = norito::json::to_json(&state).expect("retry state JSON");
        assert_eq!(
            norito::json::to_json_bounded(&state, json.len()).unwrap(),
            json
        );
        assert_eq!(
            norito::json::to_json_bounded(&state, json.len() - 1),
            Err(norito::json::BoundedJsonError::BodyTooLarge)
        );
        let encoded: String = norito::json::from_json(&json).expect("base64 JSON field");
        let frame = base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .expect("decode retry frame base64");
        assert_eq!(frame, norito::to_bytes(&state).expect("retry owner frame"));
        assert_eq!(
            norito::json::from_json::<TimeTriggerRetryState>(&json)
                .expect("persisted retry roundtrip"),
            state,
        );
        let mut wrong_owner = frame.clone();
        wrong_owner[6..22]
            .copy_from_slice(&norito::schema::identity::frame_hash::<iroha_crypto::Hash>());
        let mut trailing = frame.clone();
        trailing.push(0);
        for malformed in [wrong_owner, frame[..frame.len() - 1].to_vec(), trailing] {
            let encoded = base64::engine::general_purpose::STANDARD.encode(malformed);
            let json = norito::json::to_json(&encoded).expect("base64 JSON control");
            assert!(norito::json::from_json::<TimeTriggerRetryState>(&json).is_err());
        }
    }
    #[cfg(feature = "json")]
    #[test]
    fn repeats_json_checks_u128_against_u32_domain() {
        let mut exactly = norito::json::Map::new();
        exactly.insert(
            "Exactly".to_owned(),
            JsonValue::Number(JsonNumber::U128(u128::from(u32::MAX))),
        );
        assert_eq!(
            parse_repeats(JsonValue::Object(exactly)).expect("u32 maximum must be accepted"),
            Repeats::Exactly(u32::MAX)
        );

        let mut exactly = norito::json::Map::new();
        exactly.insert(
            "Exactly".to_owned(),
            JsonValue::Number(JsonNumber::U128(u128::from(u32::MAX) + 1)),
        );
        let error = parse_repeats(JsonValue::Object(exactly))
            .expect_err("values above the repeat-count domain must be rejected");
        assert!(error.to_string().contains("within u32 range"));
    }
    #[cfg(feature = "json")]
    fn test_executable() -> Executable {
        vec![InstructionBox::from(Log::new(
            Level::INFO,
            "trigger validation".to_owned(),
        ))]
        .into()
    }
    #[cfg(feature = "json")]
    #[test]
    fn specialized_action_json_rejects_mismatched_authority() {
        let authority = AccountId::new(checked_keypair().public_key().clone());
        let other = AccountId::new(checked_keypair().public_key().clone());
        let invalid = SpecializedAction {
            executable: test_executable(),
            repeats: Repeats::Exactly(1),
            authority,
            filter: EventFilterBox::ExecuteTrigger(
                ExecuteTriggerEventFilter::new().under_authority(other),
            ),
            retry_policy: None,
            metadata: Metadata::default(),
        };
        let encoded = norito::json::to_json(&invalid).expect("serialize invalid action fixture");
        let error = norito::json::from_json::<SpecializedAction<EventFilterBox>>(&encoded)
            .expect_err("mismatched specialized action authority must be rejected");
        assert!(
            error
                .to_string()
                .contains("ExecuteTrigger filter authority must match trigger owner"),
            "unexpected error: {error}"
        );
    }
    #[cfg(feature = "json")]
    #[test]
    fn specialized_action_json_rejects_retry_on_non_scheduled_filter() {
        let authority = AccountId::new(checked_keypair().public_key().clone());
        let invalid = SpecializedAction {
            executable: test_executable(),
            repeats: Repeats::Exactly(1),
            authority,
            filter: TimeEventFilter(ExecutionTime::PreCommit),
            retry_policy: Some(TimeTriggerRetryPolicy {
                max_retries: NonZeroU32::new(1).expect("non-zero retry count"),
                retry_after_ms: NonZeroU64::new(10).expect("non-zero retry delay"),
            }),
            metadata: Metadata::default(),
        };
        let encoded = norito::json::to_json(&invalid).expect("serialize invalid retry fixture");
        let error = norito::json::from_json::<SpecializedAction<TimeEventFilter>>(&encoded)
            .expect_err("retry policy on a pre-commit action must be rejected");
        assert!(
            error
                .to_string()
                .contains("retry policy is only supported for scheduled time-trigger actions"),
            "unexpected error: {error}"
        );
    }
    #[test]
    fn trigger_with_filterbox_can_be_unboxed() {
        /// Should fail to compile if a new variant will be added to `EventFilterBox`
        #[allow(dead_code)]
        fn compile_time_check(boxed: Trigger) {
            match boxed.action().filter().clone() {
                EventFilterBox::Data(_) => SpecializedTrigger::<DataEventFilter>::try_from(boxed)
                    .map(|_| ())
                    .unwrap(),
                EventFilterBox::Pipeline(_) => {
                    SpecializedTrigger::<PipelineEventFilterBox>::try_from(boxed)
                        .map(|_| ())
                        .unwrap()
                }
                EventFilterBox::Time(_) => SpecializedTrigger::<TimeEventFilter>::try_from(boxed)
                    .map(|_| ())
                    .unwrap(),
                EventFilterBox::ExecuteTrigger(_) => {
                    SpecializedTrigger::<ExecuteTriggerEventFilter>::try_from(boxed)
                        .map(|_| ())
                        .unwrap()
                }
                EventFilterBox::TriggerCompleted(_) => {
                    unreachable!("Disallowed during deserialization")
                }
            }
        }
    }
    #[cfg(feature = "json")]
    #[test]
    fn loaded_action_json_roundtrip() {
        let instruction = InstructionBox::from(Log::new(Level::INFO, "ping".to_owned()));
        let instructions = ConstVec::from(vec![instruction]);
        let executable = ExecutableRef::Instructions(instructions.clone());
        let action = LoadedAction {
            lifecycle_executable_digest:
                super::super::set::invocation_identity::inline_executable_digest(&executable),
            executable,
            repeats: Repeats::Exactly(3),
            authority: AccountId::new(checked_keypair().public_key().clone()),
            filter: DataEventFilter::Any,
            retry_policy: None,
            retry_state: None,
            metadata: Metadata::default(),
        };
        let json = norito::json::to_json(&action).expect("serialize LoadedAction");
        let reparsed: LoadedAction<DataEventFilter> =
            norito::json::from_json(&json).expect("deserialize LoadedAction");
        assert_eq!(
            reparsed.lifecycle_executable_digest,
            action.lifecycle_executable_digest
        );
        assert!(reparsed.lifecycle_executable_digest.is_some());
        assert!(!json.contains("lifecycle_executable_digest"));
        assert_eq!(reparsed.repeats, action.repeats);
        assert_eq!(
            reparsed.authority.subject_id(),
            action.authority.subject_id()
        );
        assert_eq!(reparsed.filter, action.filter);
        assert_eq!(reparsed.retry_policy, action.retry_policy);
        assert_eq!(reparsed.retry_state, action.retry_state);
        assert_eq!(reparsed.metadata, action.metadata);
        match reparsed.executable {
            ExecutableRef::Instructions(restored) => assert_eq!(restored, instructions),
            ExecutableRef::ContractCall(_) | ExecutableRef::Batch(_) | ExecutableRef::Ivm(_) => {
                panic!("expected instruction executable")
            }
        }
    }
}
