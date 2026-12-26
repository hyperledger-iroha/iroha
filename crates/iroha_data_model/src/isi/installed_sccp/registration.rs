//! Installed registration payloads including the original network selector in nested triggers.
use super::*;
use crate::{
    events::{data::prelude::*, execute_trigger, pipeline, time, trigger_completed},
    isi::RegisterPeerWithPop,
    prelude::{Account, AssetDefinition, Domain, Nft, Role},
    smart_contract::{
        ContractArtifactId,
        entrypoint::{EntrypointArgumentSchemaV1, EntrypointValueTypeV1},
        manifest::*,
    },
    transaction::Executable,
    trigger::{
        TriggerId,
        action::{Repeats, TimeTriggerRetryPolicy},
    },
};
use iroha_crypto::Hash;
use iroha_model_base::metadata::Metadata;

/// Installed DataEventFilter with the original five-network domain.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode, IntoSchema, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::events::data::filters::model::DataEventFilter")]
pub enum DataEventFilter {
    /// Matches any data events (`DataEvent`)
    #[codec(index = 0)]
    Any,
    /// Matches `PeerEvent`s
    #[codec(index = 1)]
    Peer(PeerEventFilter),
    /// Matches `DomainEvent`s
    #[codec(index = 2)]
    Domain(DomainEventFilter),
    /// Matches `AccountEvent`s
    #[codec(index = 3)]
    Account(AccountEventFilter),
    /// Matches `AssetEvent`s
    #[codec(index = 4)]
    Asset(AssetEventFilter),
    /// Matches `AssetDefinitionEvent`s
    #[codec(index = 5)]
    AssetDefinition(AssetDefinitionEventFilter),
    /// Matches `NftEvent`s
    #[codec(index = 6)]
    Nft(NftEventFilter),
    /// Matches `RwaEvent`s
    #[codec(index = 7)]
    Rwa(RwaEventFilter),
    /// Matches `TriggerEvent`s
    #[codec(index = 8)]
    Trigger(TriggerEventFilter),
    /// Matches `RoleEvent`s
    #[codec(index = 9)]
    Role(RoleEventFilter),
    /// Matches `ConfigurationEvent`s
    #[codec(index = 10)]
    Configuration(ConfigurationEventFilter),
    /// Matches `ExecutorEvent`s
    #[codec(index = 11)]
    Executor(ExecutorEventFilter),
    /// Matches proof verification events
    #[codec(index = 12)]
    Proof(ProofEventFilter),
    /// Matches verifying key registry lifecycle events
    #[codec(index = 13)]
    VerifyingKey(VerifyingKeyEventFilter),
    /// Matches runtime upgrade lifecycle events
    #[codec(index = 14)]
    RuntimeUpgrade(RuntimeUpgradeEventFilter),
    /// Matches resolver directory governance events
    #[codec(index = 15)]
    Soradns(SoradnsDirectoryEventFilter),
    /// Matches `SoraFS` gateway compliance events
    #[codec(index = 16)]
    Sorafs(SorafsGatewayEventFilter),
    /// Matches Musubi package-registry and archive lifecycle events
    #[codec(index = 17)]
    Musubi(MusubiEventFilter),
    /// Matches Space Directory manifest lifecycle events
    #[codec(index = 18)]
    SpaceDirectory(SpaceDirectoryEventFilter),
    /// Matches native asset escrow lifecycle events
    #[codec(index = 19)]
    Escrow(EscrowEventFilter),
    /// Matches oracle feed lifecycle events
    #[codec(index = 20)]
    Oracle(OracleEventFilter),
    /// Matches viral incentive lifecycle events
    #[codec(index = 21)]
    Social(SocialEventFilter),
    /// Matches `BridgeEvent`s
    #[codec(index = 22)]
    Bridge(BridgeEventFilter),
    /// Matches governance lifecycle events

    #[codec(index = 23)]
    Governance(GovernanceEventFilter),
    /// Native race events, optionally restricted to one race identifier.
    #[codec(index = 24)]
    GameSession(Option<iroha_crypto::Hash>),
    /// Matches SCCP v1 cross-chain events.
    #[codec(index = 25)]
    Sccp(SccpEventFilter),
    /// Ordinary Load execution events, optionally matching one receipt digest.
    #[codec(index = 26)]
    KagemushaLoadCommitted(Option<[u8; 32]>),
    /// Native bond-servicing kernel events, optionally restricted to one bond.
    #[codec(index = 27)]
    Bond(Option<crate::bond::BondId>),
}

/// Installed SccpEventFilter with the original five-network domain.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Encode, Decode, IntoSchema, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::events::data::filters::model::SccpEventFilter")]
pub struct SccpEventFilter {
    /// If specified, matches only events that name this external network.
    pub network_matcher: Option<SccpNetworkV1>,
    /// Matches only events from this set.
    pub event_set: crate::sccp::events::SccpEventSet,
}

/// Installed EventFilterBox with the original five-network domain.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode, IntoSchema, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::events::model::EventFilterBox")]
pub enum EventFilterBox {
    /// Listen to pipeline events with filter.
    Pipeline(pipeline::PipelineEventFilterBox),
    /// Listen to data events with filter.
    Data(DataEventFilter),
    /// Listen to time events with filter.
    Time(time::TimeEventFilter),
    /// Listen to trigger execution event with filter.
    ExecuteTrigger(execute_trigger::ExecuteTriggerEventFilter),
    /// Listen to trigger completion event with filter.
    TriggerCompleted(trigger_completed::TriggerCompletedEventFilter),
}

/// Installed Trigger with the original five-network domain.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode, IntoSchema, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::trigger::model::model::Trigger")]
pub struct Trigger {
    /// Unique identifier of this trigger.
    pub id: TriggerId,
    /// Defines when, who initiates what execution and includes persistent storage.
    pub action: Action,
}

/// Installed Action with the original five-network domain.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode, IntoSchema, norito::NoritoSchema)]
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

/// Installed ContractManifest with the original five-network domain.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode, IntoSchema, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::smart_contract::manifest::ContractManifest")]
pub struct ContractManifest {
    /// Canonical source-level seiyaku name embedded by the compiler.
    pub seiyaku_name: Option<String>,
    /// Content-addressed hash of the compiled `.to` bytecode.
    /// Required in V1 and compared with the complete submitted artifact.
    pub code_hash: Option<Hash>,
    /// ABI hash computed by the node for the `abi_version` policy. Required in V1 and must
    /// match the artifact's authenticated CNTR binding and the node's canonical ABI descriptor.
    pub abi_hash: Option<Hash>,
    /// Optional compiler fingerprint (e.g., rustc/LLVM versions).
    pub compiler_fingerprint: Option<String>,
    /// Compiler-derived, hash-covered execution capability bitmap.
    ///
    /// V1 mirrors the artifact's ZK execution-mode bit, its only capability bit. This is not
    /// source-selectable metadata and never describes host SIMD, Metal, or CUDA availability.
    pub features_bitmap: Option<u64>,
    /// Optional advisory access-set hints for scheduler.
    ///
    /// When present, the scheduler may use these read/write keys for conflict detection without
    /// requiring a dynamic VM prepass. Keys are canonical strings of the form `account:…`,
    /// `domain:…`, `asset_def:…`, `asset:…`, `nft:…`, or their `*.detail:…` variants, matching
    /// the internal pipeline access-key format.
    pub access_set_hints: Option<AccessSetHints>,
    /// Sorted, unique permission declarations authenticated by the artifact.
    pub permissions: Vec<ContractPermissionDescriptorV1>,
    /// Sorted, unique source event declarations authenticated by the artifact.
    pub events: Vec<ContractEventDescriptorV1>,
    /// Optional entrypoint descriptors advertised by the compiler.
    pub entrypoints: Option<Vec<EntrypointDescriptor>>,
    /// Optional durable state schema advertised by the compiler.
    pub states: Option<Vec<StateDescriptor>>,
    /// Exact nominal error type identities and variant schemas advertised by the compiler.
    pub error_types: Option<Vec<ContractErrorTypeDescriptor>>,
    /// Complete ordinary enum declaration inventory, sorted by nominal identity.
    pub enum_types: Vec<ContractEnumTypeDescriptorV1>,
    /// Authenticated presentation text, separate from nominal error schemas.
    pub error_messages: Option<Vec<ContractErrorMessage>>,
    /// Optional localization tables extracted from `kotoba { ... }` blocks.
    pub kotoba: Option<Vec<KotobaTranslationEntry>>,
    /// Provenance metadata for the manifest, including signer and signature.
    pub provenance: Option<ManifestProvenance>,
}

/// Installed EntrypointDescriptor with the original five-network domain.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode, IntoSchema, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::smart_contract::manifest::EntrypointDescriptor")]
pub struct EntrypointDescriptor {
    /// Symbol name as declared in the Kotodama source file.
    pub name: String,
    /// Logical kind: `kotoage`/`言挙げ`, view, `hajimari`/`始まり`, or
    /// `kaizen`/`改善`. Trigger declarations attach to one of these
    /// descriptors through `EntrypointDescriptor::triggers`.
    pub kind: EntryPointKind,
    /// Ordered public parameters advertised by the compiler.
    pub params: Vec<EntrypointParamDescriptor>,
    /// Exact recursive schema for the complete public argument record.
    /// Zero-parameter entrypoints have no argument schema.
    pub argument_schema: Option<EntrypointArgumentSchemaV1>,
    /// Exact return type, including `()` when the source omits its return annotation.
    /// Public entrypoint admission rejects an absent value.
    pub return_type: Option<String>,
    /// Exact recursive schema for every public return value, including one zero scalar Unit.
    /// Public entrypoint admission rejects an absent schema.
    pub return_schema: Option<EntrypointValueTypeV1>,
    /// Explicit dispatcher authorization authenticated by the artifact.
    pub authorization: EntrypointAuthorizationV1,
    /// Advisory read keys for this entrypoint (flattened `state:...` strings).
    pub read_keys: Vec<String>,
    /// Advisory write keys for this entrypoint.
    pub write_keys: Vec<String>,
    /// Whether access-set hints are complete or explicitly provided.
    pub access_hints_complete: Option<bool>,
    /// Reasons access hints were skipped for this entrypoint.
    pub access_hints_skipped: Vec<String>,
    /// Trigger declarations that call this entrypoint.
    pub triggers: Vec<TriggerDescriptor>,
}

/// Installed TriggerDescriptor with the original five-network domain.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode, IntoSchema, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::smart_contract::manifest::TriggerDescriptor")]
pub struct TriggerDescriptor {
    /// Trigger identifier.
    pub id: TriggerId,
    /// Repeat policy for the trigger action.
    pub repeats: Repeats,
    /// Event filter that drives execution.
    pub filter: EventFilterBox,
    /// Optional explicit authority override.
    pub authority: Option<AccountId>,
    /// Trigger metadata payload (JSON map).
    pub metadata: Metadata,
    /// Callback target for this trigger.
    pub callback: TriggerCallback,
}

/// Installed RegisterSmartContractCode with the original five-network domain.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode, IntoSchema, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::isi::smart_contract_code::RegisterSmartContractCode")]
pub struct RegisterSmartContractCode {
    /// Exact artifact dataspace and hash; the manifest must carry the same hash.
    pub artifact_id: ContractArtifactId,
    /// Manifest containing `code_hash` (required) and `abi_hash`.
    pub manifest: ContractManifest,
}
instruction!(RegisterSmartContractCode);

/// Registration of the installed trigger type.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode, IntoSchema, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::isi::register::Register")]
pub struct Register<T> {
    /// Trigger being registered.
    pub object: T,
}

/// Installed registration envelope. Only the trigger branch reaches a network selector.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode, IntoSchema, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::isi::register::RegisterBox")]
pub enum RegisterBox {
    /// Peer carrying its proof of possession.
    Peer(RegisterPeerWithPop),
    /// Domain registration.
    Domain(crate::isi::Register<Domain>),
    /// Account registration.
    Account(crate::isi::Register<Account>),
    /// Asset definition registration.
    AssetDefinition(crate::isi::Register<AssetDefinition>),
    /// NFT registration.
    Nft(crate::isi::Register<Nft>),
    /// Role registration.
    Role(crate::isi::Register<Role>),
    /// Trigger registration.
    Trigger(Register<Trigger>),
}
instruction!(RegisterBox);
