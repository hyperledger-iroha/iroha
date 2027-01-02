//! This module contains enumeration of all possible Iroha Special Instructions, generic instruction
//! types and related implementations.
pub mod account;
mod account_admission;
/// Off-chain signing key install, rotation and revocation.
pub mod account_signing_key;
pub mod asset;
pub mod asset_escrow_scope;
pub mod asset_fi;
pub mod asset_fi_context;
/// Aggregate UID holding and activity policy handlers.
pub mod asset_uid;
pub mod asset_uid_enrollment;
pub mod asset_uid_reader;
pub mod block;
/// Native bond-servicing kernel handlers.
pub mod bond;
/// Public referenda that citizens create and vote in.
pub mod citizen_referendum;
/// Content lane instruction handlers.
pub mod content;
/// DeFi-native instruction handlers.
pub mod defi;
pub mod domain;
/// Native asset escrow instruction handlers.
pub mod escrow;
/// Generic game custody and proof settlement transitions.
pub mod game;
/// Native bounded independent-root game-unit transport.
pub mod game_partition;
/// Authorization, signature and error-mapping helpers shared by ISI modules.
pub(crate) mod helpers;
pub mod identifier;
/// KAGEMUSHA wallet ledger execution.
pub mod kagemusha_wallet;
use kagemusha_wallet::dispatch_spartan;
pub mod kaigi;
/// Ministry agenda submission handlers.
pub mod ministry;
pub mod multisig;
/// Musubi package registry instruction handlers.
pub mod musubi;
pub mod nft;
/// Shared protected NFT reservation and exact-price sale support.
pub mod nft_custody;
/// Generic native exact-price NFT marketplace.
pub mod nft_market;
/// Oracle feed admission and aggregation instruction handlers.
pub mod oracle;
/// Credential registration of the anonymous Parliament family.
pub mod parliament_anonymous;
/// Canonical first-release privacy governance and proof admission.
pub mod privacy;
/// Atomic private cross-dataspace settlement carrier execution.
pub mod private_settlement;
/// Swap-pool administration and priced private-settlement carrier execution.
pub mod private_swap;
/// Governed producer financing, civic and servicing operations.
pub mod producer_finance;
pub mod query;
pub mod ram_lfe;
pub mod repo;
pub mod retail_daily_limit;
pub mod runtime_boundary;
pub mod runtime_deferred;
pub mod runtime_obligation;
pub mod rwa;
/// SCCP v1 cross-chain core: state access, hooks, admission and instructions.
pub mod sccp;
pub mod settlement;
/// SNS-backed ownership query handlers.
pub mod sns;
/// Viral social incentive instruction handlers.
pub mod social;
/// Soracloud lifecycle and runtime-state instruction handlers.
pub mod soracloud;
pub mod soradns;
/// `SoraFS` pin registry instruction handlers.
pub mod sorafs;
pub(crate) mod sorafs_authority;
/// One-time validator-quorum `SoraFS` bootstrap of a chain whose genesis predates `SoraFS`.
pub mod sorafs_bootstrap;
pub mod sorafs_final_promotion_account_custody;
/// Governed deployment custody and durable final-promotion signer-operation authority.
pub mod sorafs_final_promotion_authority;
/// Authoritative `SoraFS` moderation commit/reveal ledger handlers.
pub mod sorafs_moderation;
/// Authoritative `SoraFS` orderbook instruction handlers.
pub mod sorafs_orderbook;
/// Authoritative `SoraFS` proof-of-personhood issuer and registry handlers.
pub mod sorafs_pop_registry;
/// Finalized chain-authoritative `SoraFS` PDP and PoTR outcome handlers.
pub mod sorafs_proof_outcome;
/// Certified Parliament provider-admission effects.
pub mod sorafs_provider_admission;
/// Closed role-13 release-manifest instruction and distinct deployment permissions.
pub mod sorafs_release_manifest_authority;
/// Authoritative native `SoraFS` reputation recorder policy and source journal.
pub mod sorafs_reputation;
/// Authoritative `SoraFS` reserve/rent instruction handlers.
pub mod sorafs_reserve;
/// Provider-scoped stream-token operation journal; challenged Check remains closed.
pub mod sorafs_stream_token_authority;
/// Native stream-token custody policy and hardware enrollment transitions.
pub mod sorafs_stream_token_custody;
/// Governed native gateway quotas, leases and ordered callback history.
pub(crate) mod sorafs_stream_token_gateway;
/// Closed role-16 topology authority instruction; no native mutation or signer capability yet.
pub mod sorafs_topology_authority;
pub mod space_directory;
/// Public lane staking instruction handlers.
pub mod staking;
pub mod triggers;
pub mod tx;
/// Native SoraNet VPN lease escrow instruction handlers.
pub mod vpn;
pub mod world;
use super::Execute;
use crate::{
    smartcontracts::triggers::set::SetReadOnly,
    state::{StateReadOnly, StateTransaction, WorldReadOnly},
};
use eyre::Result;
pub use iroha_data_model::Registrable;
use iroha_data_model::{
    isi::{error::InstructionExecutionError as Error, *},
    prelude::*,
};
use iroha_logger::prelude::*;
use mv::storage::StorageReadOnly;
type InstructionHandler =
    fn(&InstructionBox, &AccountId, &mut StateTransaction<'_, '_>) -> Option<Result<(), Error>>;
fn dispatch_instruction<T: Execute + Clone + 'static>(
    instruction: &InstructionBox,
    authority: &AccountId,
    state_transaction: &mut StateTransaction<'_, '_>,
) -> Option<Result<(), Error>> {
    instruction
        .as_any()
        .downcast_ref::<T>()
        .map(|isi| isi.clone().execute(authority, state_transaction))
}

/// The carrier staging boundary borrows its original bounded artifact instead of cloning it.
trait ExecuteOriginalCarrierArtifact {
    fn execute_original(
        &self,
        authority: &AccountId,
        state: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error>;
}
impl ExecuteOriginalCarrierArtifact
    for iroha_data_model::isi::runtime_carrier::StageRuntimeCarrierArtifactV1
{
    fn execute_original(
        &self,
        authority: &AccountId,
        state: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        crate::runtime::generic_carriers::artifact_staging::execute_original(self, authority, state)
    }
}
fn dispatch_original_carrier_artifact<T: ExecuteOriginalCarrierArtifact + 'static>(
    instruction: &InstructionBox,
    authority: &AccountId,
    state: &mut StateTransaction<'_, '_>,
) -> Option<Result<(), Error>> {
    instruction
        .as_any()
        .downcast_ref::<T>()
        .map(|instruction| instruction.execute_original(authority, state))
}
/// The three retained AMX instructions share their exact registered fields with execution.
/// Their owned Execute implementations delegate to the same body for ordinary owned callers.
trait ExecuteOriginalAmx {
    fn execute_original(
        &self,
        authority: &AccountId,
        state: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error>;
}
macro_rules! original_amx_execution {
    ($instruction:ty, $body:path) => {
        impl ExecuteOriginalAmx for $instruction {
            fn execute_original(
                &self,
                authority: &AccountId,
                state: &mut StateTransaction<'_, '_>,
            ) -> Result<(), Error> {
                $body(self, authority, state)
            }
        }
    };
}
original_amx_execution!(
    iroha_data_model::isi::sumeragi_amx::RelayAmxPreparedV1,
    crate::sumeragi::amx::execute_relay_prepared_original
);
original_amx_execution!(
    iroha_data_model::isi::sumeragi_amx::PrepareAmxV1,
    crate::sumeragi::amx::execute_prepare_original
);
original_amx_execution!(
    iroha_data_model::isi::sumeragi_amx::SettleAmxV1,
    crate::sumeragi::amx::execute_settle_original
);
fn dispatch_original_amx<T: ExecuteOriginalAmx + 'static>(
    instruction: &InstructionBox,
    authority: &AccountId,
    state: &mut StateTransaction<'_, '_>,
) -> Option<Result<(), Error>> {
    instruction
        .as_any()
        .downcast_ref::<T>()
        .map(|instruction| instruction.execute_original(authority, state))
}
/// Fixed rejection for explicitly unavailable native operations, including at genesis.
pub(crate) const INITIAL_NATIVE_INSTRUCTION_CLOSED_REASON: &str =
    "native instruction is explicitly closed; Core execution is unavailable";
/// Explicit Initial-executor disposition reviewed alongside a native handler.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum InitialNativeInstructionAdmission {
    /// The native handler enforces the instruction's exact authority and state constraints.
    CoreAuthorized,
    /// The operation is registered for decoding but is not available for execution.
    Closed,
}
/// Test-owned static numeric-asset audit, independent of execution authority.
///
/// Actual user payments retain the common numeric mutation and signed assessment checks.
#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NativeInstructionAssetEffect {
    /// The handler changes no numeric asset balance or supply.
    NoNumericAssetEffect,
    /// The handler can cause numeric asset effects not exposed as signed transfer coordinates.
    MayAffectNumericAssets,
}
/// Native handler and reviewed Initial disposition of one concrete instruction type.
#[derive(Clone, Copy)]
struct NativeInstruction {
    handler: InstructionHandler,
    initial_admission: Option<InitialNativeInstructionAdmission>,
}
/// One `define_instruction_handlers!` entry, before indexing.
struct NativeRegistration {
    type_id: core::any::TypeId,
    handler: InstructionHandler,
    initial_admission: Option<InitialNativeInstructionAdmission>,
}
impl NativeRegistration {
    fn of<T: 'static>(
        handler: InstructionHandler,
        initial_admission: Option<InitialNativeInstructionAdmission>,
    ) -> Self {
        Self {
            type_id: core::any::TypeId::of::<T>(),
            handler,
            initial_admission,
        }
    }
}
/// Registered native instructions sorted by concrete type for one binary search per lookup.
struct NativeInstructionTable(Vec<(core::any::TypeId, NativeInstruction)>);
impl NativeInstructionTable {
    /// Index registrations in declaration order.
    ///
    /// The first registration of a type supplies its handler and the first annotated
    /// registration its Initial disposition, exactly as an ordered scan would find them.
    fn new(registrations: impl IntoIterator<Item = NativeRegistration>) -> Self {
        let mut registrations: Vec<_> = registrations.into_iter().collect();
        // Stable: repeated registrations of one type keep their declaration order.
        registrations.sort_by_key(|registration| registration.type_id);
        let mut entries: Vec<(core::any::TypeId, NativeInstruction)> =
            Vec::with_capacity(registrations.len());
        for registration in registrations {
            match entries.last_mut() {
                Some((known, native)) if *known == registration.type_id => {
                    native.initial_admission =
                        native.initial_admission.or(registration.initial_admission);
                }
                _ => entries.push((
                    registration.type_id,
                    NativeInstruction {
                        handler: registration.handler,
                        initial_admission: registration.initial_admission,
                    },
                )),
            }
        }
        Self(entries)
    }
    fn get(&self, instruction: &InstructionBox) -> Option<&NativeInstruction> {
        self.get_type(core::any::Any::type_id(instruction.as_any()))
    }
    fn get_type(&self, type_id: core::any::TypeId) -> Option<&NativeInstruction> {
        self.0
            .binary_search_by_key(&type_id, |(known, _)| *known)
            .ok()
            .map(|index| &self.0[index].1)
    }
}
macro_rules! optional_initial_admission {
    () => {
        None
    };
    ($admission:ident) => {
        Some(InitialNativeInstructionAdmission::$admission)
    };
}
macro_rules! define_instruction_handlers {
    ($($handler:ident::<$instruction:ty $(,)?> $(=> $admission:ident)? $([asset_effect = $asset_effect:ident])?),* $(,)?) => {
        static NATIVE_INSTRUCTIONS: std::sync::LazyLock<NativeInstructionTable> =
            std::sync::LazyLock::new(|| {
                NativeInstructionTable::new([
                    $(NativeRegistration::of::<$instruction>(
                        $handler::<$instruction>,
                        optional_initial_admission!($($admission)?),
                    )),*
                ])
            });
        #[cfg(test)]
        trait NativeInstructionRegistered {}
        $(
            #[cfg(test)]
            impl NativeInstructionRegistered for $instruction {}
        )*
        #[cfg(test)]
        fn registered_native_instruction_type_names() -> Vec<&'static str> {
            vec![$(core::any::type_name::<$instruction>()),*]
        }
        #[cfg(test)]
        fn registered_native_instruction_registrations()
            -> Vec<(core::any::TypeId, Option<InitialNativeInstructionAdmission>)>
        {
            vec![$((
                core::any::TypeId::of::<$instruction>(),
                optional_initial_admission!($($admission)?),
            )),*]
        }
        #[cfg(test)]
        fn registered_native_instruction_asset_effects()
            -> Vec<(&'static str, NativeInstructionAssetEffect)>
        {
            vec![$($( (
                core::any::type_name::<$instruction>(),
                NativeInstructionAssetEffect::$asset_effect,
            ), )?)*]
        }
        /// Match only concrete instruction types whose Initial disposition was reviewed here.
        ///
        /// Unannotated handlers do not acquire admission by being registered. They remain subject
        /// to the Initial executor's other explicit native parity gates.
        pub(crate) fn registered_native_instruction_initial_admission(
            instruction: &InstructionBox,
        ) -> Option<InitialNativeInstructionAdmission> {
            NATIVE_INSTRUCTIONS
                .get(instruction)
                .and_then(|native| native.initial_admission)
        }
        #[cfg(test)]
        fn registered_native_instruction_initial_dispositions()
            -> Vec<(&'static str, InitialNativeInstructionAdmission)>
        {
            vec![$($( (
                core::any::type_name::<$instruction>(),
                InitialNativeInstructionAdmission::$admission,
            ), )?)*]
        }
    };
}
define_instruction_handlers! {
    dispatch_instruction::<iroha_data_model::isi::sorafs_authority::ProposeSorafsAuthorityGovernanceV1> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<iroha_data_model::isi::sorafs_authority::CreateSorafsAuthorityParliamentAttemptV1> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<iroha_data_model::isi::kagemusha_wallet::KagemushaWalletLedgerV1> => CoreAuthorized [asset_effect = MayAffectNumericAssets],
    dispatch_spartan::<iroha_data_model::isi::kagemusha_wallet::spartan::InstallKagemushaSpartanProgramsV1> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_spartan::<iroha_data_model::isi::kagemusha_wallet::spartan::ActivateKagemushaSpartanV1> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_spartan::<iroha_data_model::isi::kagemusha_wallet::spartan::UnloadKagemushaSpartanV1> => CoreAuthorized [asset_effect = MayAffectNumericAssets],
    dispatch_instruction::<iroha_data_model::isi::nft_market::OfferNftV1>,
    dispatch_instruction::<iroha_data_model::isi::nft_market::BuyNftV1>,
    dispatch_instruction::<iroha_data_model::isi::nft_market::CancelNftOfferV1>,
    dispatch_instruction::<iroha_data_model::isi::game::RegisterExecutionProofProfileV1>,
    dispatch_instruction::<iroha_data_model::isi::game::VerifyExecutionProofV1>,
    dispatch_instruction::<iroha_data_model::isi::game::SettleGameSessionV1>,
    dispatch_instruction::<iroha_data_model::isi::game::SettleStockSessionV1>,
    dispatch_instruction::<iroha_data_model::isi::game::OpenGameSessionV1>,
    dispatch_instruction::<iroha_data_model::isi::game::JoinGameSessionV1>,
    dispatch_instruction::<iroha_data_model::isi::game::StartGameSessionV1>,
    dispatch_instruction::<iroha_data_model::isi::game::CommitGameCheckpointV1>,
    dispatch_instruction::<iroha_data_model::isi::game::CommitStockCheckpointV1>,
    dispatch_instruction::<iroha_data_model::isi::game::ChallengeGameSessionV1>,
    dispatch_instruction::<iroha_data_model::isi::game::CommitGameInputsV1>,
    dispatch_instruction::<iroha_data_model::isi::game::RevealGameInputsV1>,
    dispatch_instruction::<iroha_data_model::isi::game::AdvanceGameDeadlineV1>,
    dispatch_instruction::<iroha_data_model::isi::game::ExpireGameSessionV1>,
    dispatch_instruction::<iroha_data_model::isi::game::ClaimGamePayoutV1>,
    dispatch_instruction::<iroha_data_model::isi::game::StakeGameItemV1>,

    dispatch_instruction::<iroha_data_model::isi::register::RegisterCommitteePeerWithPop>,
    dispatch_instruction::<RegisterPeerWithPop>,
    dispatch_instruction::<RegisterBox>,
    dispatch_instruction::<UnregisterBox>,
    dispatch_instruction::<MintBox>,
    dispatch_instruction::<BurnBox>,
    dispatch_instruction::<TransferBox>,
    dispatch_instruction::<SetKeyValueBox>,
    dispatch_instruction::<RemoveKeyValueBox>,
    dispatch_instruction::<SetAssetKeyValue>,
    dispatch_instruction::<RemoveAssetKeyValue>,
    dispatch_instruction::<AddSignatory>,
    dispatch_instruction::<RemoveSignatory>,
    dispatch_instruction::<SetAccountQuorum>,
    dispatch_instruction::<GrantBox>,
    dispatch_instruction::<RevokeBox>,
    dispatch_instruction::<ExecuteTrigger>,
    dispatch_instruction::<SetParameter>,
    dispatch_instruction::<Upgrade>,
    dispatch_instruction::<Log>,
    dispatch_instruction::<iroha_data_model::isi::alias_setup::EnsureAlias>,
    dispatch_instruction::<iroha_data_model::isi::alias_setup::RenewAliasLease>,
    dispatch_instruction::<iroha_data_model::isi::alias_setup::ConfigureAliasAutoRenew>,
    dispatch_instruction::<iroha_data_model::isi::alias_setup::RebindAccountAlias>,
    dispatch_instruction::<iroha_data_model::isi::alias_setup::CompareAndSetPrimaryAccountAlias>,
    dispatch_instruction::<iroha_data_model::isi::InvalidInstruction>,
    dispatch_instruction::<iroha_data_model::isi::kaigi::CreateKaigi>,
    dispatch_instruction::<iroha_data_model::isi::kaigi::JoinKaigi>,
    dispatch_instruction::<iroha_data_model::isi::kaigi::LeaveKaigi>,
    dispatch_instruction::<iroha_data_model::isi::kaigi::EndKaigi>,
    dispatch_instruction::<iroha_data_model::isi::kaigi::RecordKaigiUsage>,
    dispatch_instruction::<iroha_data_model::isi::kaigi::SetKaigiRelayManifest>,
    dispatch_instruction::<iroha_data_model::isi::kaigi::RegisterKaigiRelay>,
    dispatch_instruction::<iroha_data_model::isi::kaigi::UnregisterKaigiRelay>,
    dispatch_instruction::<iroha_data_model::isi::kaigi::ReportKaigiRelayHealth>,
    dispatch_instruction::<runtime_upgrade::AttestRuntimeSupportV1>,
    dispatch_instruction::<runtime_upgrade::ContainRuntimeV1>,
    dispatch_instruction::<iroha_data_model::isi::sorafs_repair::ApplySorafsRepairV1> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<iroha_data_model::isi::taira_activation::ScheduleTairaTimeIronwoodV1> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<iroha_data_model::isi::taira_keyed_state::ScheduleTairaKeyedStateV1> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<iroha_data_model::isi::taira_read_scope::ScheduleTairaReadScopeV1> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<iroha_data_model::isi::parliament_candidate_activation::ScheduleParliamentCandidateActivationV1> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<iroha_data_model::isi::taira_parliament_bootstrap::ScheduleTairaParliamentBootstrapV1> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<iroha_data_model::isi::taira_parliament_bootstrap::ScheduleCompactTairaParliamentBootstrapV1> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<iroha_data_model::isi::child_runtime::AuthorizeChildRuntimeActionV1> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<iroha_data_model::isi::child_runtime::AttestChildRuntimeSupportV1> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_original_carrier_artifact::<iroha_data_model::isi::runtime_carrier::StageRuntimeCarrierArtifactV1> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<Mint<Quantity, Asset>>,
    dispatch_instruction::<Burn<Quantity, Asset>>,
    dispatch_instruction::<Transfer<Asset, Quantity, Account>>,
    dispatch_instruction::<TransferAssetBatch>,
    dispatch_instruction::<iroha_data_model::isi::SetAssetTransferAvailability>,
    dispatch_instruction::<iroha_data_model::isi::SetAssetTransferBlacklist>,
    dispatch_instruction::<iroha_data_model::isi::SetAssetTransferControl>,
    dispatch_instruction::<iroha_data_model::isi::SetAssetHoldingLimit>,
    dispatch_instruction::<iroha_data_model::isi::retail_daily_limit::ActivateRetailDailyLimitV1> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<iroha_data_model::isi::asset_uid::SetAssetUidPolicyV1> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<iroha_data_model::isi::asset_uid::SetAssetUidPolicyReaderV1> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<iroha_data_model::isi::asset_uid_enrollment::ActivateAssetUidEnrollmentV1> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<iroha_data_model::isi::asset_uid_enrollment::SetAssetUidSystemAccountV1> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<iroha_data_model::isi::asset_fi::SetAssetFiV1> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<iroha_data_model::isi::asset_escrow_scope::InitializeAssetEscrowReadScopeV1> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<iroha_data_model::isi::asset_fi::SetAssetFiLinkAttestationV1> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<iroha_data_model::isi::asset_fi::SetAssetFiLinkV1> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<iroha_data_model::isi::asset_fi::TransferToLinkedFiV1> => CoreAuthorized [asset_effect = MayAffectNumericAssets],
    dispatch_instruction::<iroha_data_model::isi::asset_fi_context::AssertAssetFiContextV1> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<iroha_data_model::isi::asset_fi_context::AssertAssetFiTransferReceiptV1> => CoreAuthorized [asset_effect = NoNumericAssetEffect],

    dispatch_instruction::<iroha_data_model::isi::retail_daily_limit::BindRetailIdentityV1> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<iroha_data_model::isi::retail_daily_limit::RetailMonetaryMovementV1> => CoreAuthorized [asset_effect = MayAffectNumericAssets],
    // Native AMX two-phase commit retains exact signed-root transitions and monetary custody.
    dispatch_instruction::<iroha_data_model::isi::game_partition::InstallGamePartitionV1> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<iroha_data_model::isi::game_partition::RegisterGamePartitionPeerV1> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<iroha_data_model::isi::game_partition::SeedGameUnitV1> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<iroha_data_model::isi::game_partition::AdvanceGameUnitV1> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<iroha_data_model::isi::game_partition::ExportGameUnitV1> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<iroha_data_model::isi::game_partition::ImportGameUnitV1> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<iroha_data_model::isi::game_partition::RequestGameUnitExportV1> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<iroha_data_model::ivm_c10::RegisterSmartContractCodeC10V1> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<iroha_data_model::ivm_c10::RegisterTriggerC10V1> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<iroha_data_model::isi::runtime_retirement::RetireRuntimeDefinitionV1> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<iroha_data_model::isi::game_partition::ReserveGameUnitImportV1> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<iroha_data_model::isi::game_partition::ExportReservedGameUnitV1> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<iroha_data_model::isi::game_partition::ImportReservedGameUnitV1> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<iroha_data_model::isi::game_partition::AcknowledgeGameUnitImportV1> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<iroha_data_model::isi::game_partition::CancelGameUnitExportRequestV1> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<iroha_data_model::isi::game_partition::CancelReservedGameUnitImportV1> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<iroha_data_model::isi::account_signing_key::SetAccountSigningKeyV1> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<iroha_data_model::isi::kaigi_session::SetKaigiMediaKeyV1> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<iroha_data_model::isi::kaigi_session::PruneKaigiV1> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<iroha_data_model::isi::kaigi_session::SetKaigiTariffV1> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<iroha_data_model::isi::kaigi_session::FundKaigiUsageV1> => CoreAuthorized [asset_effect = MayAffectNumericAssets],
    dispatch_instruction::<iroha_data_model::isi::kaigi_session::ClaimKaigiUsageV1> => CoreAuthorized [asset_effect = MayAffectNumericAssets],
    dispatch_instruction::<iroha_data_model::isi::kaigi_session::RefundKaigiUsageV1> => CoreAuthorized [asset_effect = MayAffectNumericAssets],
    dispatch_instruction::<iroha_data_model::isi::producer_finance::ExecuteEconomicOperationV1> => CoreAuthorized [asset_effect = MayAffectNumericAssets],
    dispatch_instruction::<iroha_data_model::isi::citizen_referendum::CreateCitizenReferendumV1> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    // The anonymous Parliament family records facts, intents and credentials; it moves no
    // asset. Core derives every authority its reducer needs (design §8.1).
    dispatch_instruction::<iroha_data_model::governance::anonymous_ballot::CreateAnonymousRuntimeUpgradeAttemptV1> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<iroha_data_model::governance::anonymous_ballot::CreateAnonymousParliamentAttemptV1> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<iroha_data_model::governance::anonymous_ballot::SubmitAnonymousParliamentTransitionV1> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<iroha_data_model::governance::anonymous_ballot::RegisterParliamentCredentialV1> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    // Registering or ending an obligation changes no balance: its terminal effects are ordinary
    // instructions the owner issues, each with its own asset checks.
    dispatch_instruction::<iroha_data_model::isi::runtime_obligation::RegisterContractRuntimeObligationV1> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<iroha_data_model::isi::runtime_obligation::RegisterRuntimeObligationV1> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<iroha_data_model::isi::runtime_obligation::CompleteRuntimeObligationV1> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<iroha_data_model::isi::runtime_deferred::RegisterCurrentBindingTriggerV1> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<iroha_data_model::isi::runtime_deferred::ProposeCurrentBindingMultisigV1> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    // A boundary of the root's history is a record every validator signed; it moves no asset.
    dispatch_instruction::<iroha_data_model::isi::runtime_boundary::RatifyRuntimeAdoptionAnchorV1> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<iroha_data_model::isi::runtime_boundary::RaiseRuntimeStartupFloorV1> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<iroha_data_model::isi::sumeragi_amx::RegisterAmxDataspaceV1> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<iroha_data_model::isi::private_dataspace::RegisterPrivateDataspace> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<iroha_data_model::isi::private_dataspace::AnchorPrivateDataspace> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<iroha_data_model::isi::sumeragi_amx::BeginAmxV1> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<iroha_data_model::isi::sumeragi_amx::ExpireAmxV1> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_original_amx::<iroha_data_model::isi::sumeragi_amx::RelayAmxPreparedV1> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<iroha_data_model::isi::sumeragi_amx::RelayAmxHandoffV1> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<iroha_data_model::isi::sumeragi_amx::RegisterAmxParticipantV1> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_original_amx::<iroha_data_model::isi::sumeragi_amx::PrepareAmxV1> => CoreAuthorized [asset_effect = MayAffectNumericAssets],
    dispatch_original_amx::<iroha_data_model::isi::sumeragi_amx::SettleAmxV1> => CoreAuthorized [asset_effect = MayAffectNumericAssets],
    dispatch_instruction::<iroha_data_model::isi::sumeragi_amx::RelayGlobalAmxHandoffV1> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<iroha_data_model::isi::repo::RepoInstructionBox>,
    dispatch_instruction::<iroha_data_model::isi::repo::RepoIsi>,
    dispatch_instruction::<iroha_data_model::isi::repo::ReverseRepoIsi>,
    dispatch_instruction::<iroha_data_model::isi::repo::RepoMarginCallIsi>,
    dispatch_instruction::<iroha_data_model::isi::bond::BondInstructionBox>,
    dispatch_instruction::<iroha_data_model::isi::bond::RegisterBond>,
    dispatch_instruction::<iroha_data_model::isi::bond::RecordBondCashflow>,
    dispatch_instruction::<iroha_data_model::isi::bond::FundBondCashflow>,
    dispatch_instruction::<iroha_data_model::isi::bond::ClaimBondCashflow>,
    dispatch_instruction::<iroha_data_model::isi::bond::CloseBondCashflow>,
    dispatch_instruction::<iroha_data_model::isi::bond::CallBond>,
    dispatch_instruction::<iroha_data_model::isi::bond::DeclareBondDefault>,
    dispatch_instruction::<iroha_data_model::isi::bond::ReplaceBondPayingAgent>,
    dispatch_instruction::<iroha_data_model::isi::bond::RetireBondTreasuryUnits>,
    dispatch_instruction::<iroha_data_model::isi::rwa::RwaInstructionBox>,
    dispatch_instruction::<iroha_data_model::isi::rwa::RegisterRwa>,
    dispatch_instruction::<iroha_data_model::isi::rwa::TransferRwa>,
    dispatch_instruction::<iroha_data_model::isi::rwa::MergeRwas>,
    dispatch_instruction::<iroha_data_model::isi::rwa::RedeemRwa>,
    dispatch_instruction::<iroha_data_model::isi::rwa::FreezeRwa>,
    dispatch_instruction::<iroha_data_model::isi::rwa::UnfreezeRwa>,
    dispatch_instruction::<iroha_data_model::isi::rwa::HoldRwa>,
    dispatch_instruction::<iroha_data_model::isi::rwa::ReleaseRwa>,
    dispatch_instruction::<iroha_data_model::isi::rwa::ForceTransferRwa>,
    dispatch_instruction::<iroha_data_model::isi::rwa::SetRwaControls>,
    dispatch_instruction::<iroha_data_model::isi::defi::DeFiInstructionBox>,
    dispatch_instruction::<iroha_data_model::isi::defi::SubmitDefiIntent>,
    dispatch_instruction::<iroha_data_model::isi::defi::SettleDefiIntent>,
    dispatch_instruction::<iroha_data_model::isi::defi::RegisterDefiVault>,
    dispatch_instruction::<iroha_data_model::isi::defi::RecordDefiVaultRequest>,
    dispatch_instruction::<iroha_data_model::isi::defi::RegisterDefiOperator>,
    dispatch_instruction::<iroha_data_model::isi::defi::RecordDefiOperatorHeartbeat>,
    dispatch_instruction::<iroha_data_model::isi::defi::ConfigureDefiAmmHook>,
    dispatch_instruction::<iroha_data_model::isi::defi::RecordDefiHookExecution>,
    dispatch_instruction::<iroha_data_model::isi::defi::RegisterDefiMarginMarket>,
    dispatch_instruction::<iroha_data_model::isi::defi::UpdateDefiMarginAccount>,
    dispatch_instruction::<iroha_data_model::isi::defi::RegisterDefiRwaMarket>,
    dispatch_instruction::<iroha_data_model::isi::defi::ReportDefiRwaNav>,
    dispatch_instruction::<iroha_data_model::isi::sorafs::RegisterPinManifest> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::sorafs::AssertSorafsPublicationV1> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::sorafs::InitializeSorafsProviderAdmissionV1> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::sorafs::ApprovePinManifest> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::sorafs::RetirePinManifest> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::sorafs::BindManifestAlias> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::sorafs::RegisterProviderOwner> => Closed,
    dispatch_instruction::<iroha_data_model::isi::sorafs::UnregisterProviderOwner> => Closed,
    dispatch_instruction::<iroha_data_model::isi::sorafs::RegisterCapacityDeclaration> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::sorafs::RecordCapacityTelemetry> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::sorafs::RegisterCapacityDispute> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::sorafs::ResolveSorafsCapacityDispute> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::sorafs::IssueReplicationOrder> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::sorafs::CompleteReplicationOrder> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::sorafs::ReviseReplicationOrderAssignments> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::sorafs::ExpireReplicationOrder> => CoreAuthorized,
    dispatch_instruction::<
        iroha_data_model::isi::sorafs::SetProviderIngestCompletionAuthority,
    > => CoreAuthorized,
    dispatch_instruction::<
        iroha_data_model::isi::sorafs::RevokeProviderIngestCompletionAuthority,
    > => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::sorafs::SetPricingSchedule> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::sorafs::UpsertProviderCredit> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::sorafs::SetSorafsOrderbookPolicy> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::sorafs::SubmitSorafsOrderbookOrder> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::sorafs::CancelSorafsOrderbookOrder> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::sorafs::MutateSorafsStreamTokenCustody> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::sorafs::MutateSorafsStreamTokenAuthority> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::sorafs::MutateSorafsStreamTokenGateway> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::sorafs::MutateSorafsFinalPromotionAuthority> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::sorafs::MutateSorafsFinalPromotionAccountCustody> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::sorafs::MutateSorafsReleaseManifestAuthority> => Closed,
    dispatch_instruction::<iroha_data_model::isi::sorafs::MutateSorafsTopologyAuthority> => Closed,
    dispatch_instruction::<iroha_data_model::isi::sorafs::MatchSorafsOrderbook> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::sorafs::MaintainSorafsOrderbook> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::sorafs::RecordSorafsOrderbookSettlementReceipt> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::sorafs::SetSorafsReservePolicy> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::sorafs::RegisterSorafsReserveAccount> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::sorafs::RequestSorafsReserveMovement> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::sorafs::DecideSorafsReserveMovement> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::sorafs::ChargeSorafsReserveRent> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::sorafs::AdvanceSorafsReserveLifecycle> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::sorafs::DrawSorafsReserveCredit> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::sorafs::RepaySorafsReserveCredit> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::sorafs::SubmitSorafsReserveAppeal> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::sorafs::DecideSorafsReserveAppeal> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::sorafs::SubmitSorafsRepairTask> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::sorafs::ApplySorafsRepairTaskAction> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::sorafs::SubmitSorafsRepairAppeal> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::sorafs::SetSorafsProofOutcomeSignerPolicy> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::sorafs::SubmitSorafsProofOutcome> => CoreAuthorized,
    dispatch_instruction::<
        iroha_data_model::isi::sorafs::SetSorafsReputationJournalAuthorityPolicy
    > => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::sorafs::AppendSorafsPorReputationJournalEntry> => CoreAuthorized,
    dispatch_instruction::<
        iroha_data_model::isi::sorafs::AppendSorafsStreamTokenReputationJournalEntry
    > => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::sorafs::SetSorafsPopIssuerPolicy> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::sorafs::CommitSorafsPopCredentialBatch> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::sorafs::PublishSorafsPopRevocationList> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::sorafs::SetSorafsModerationPolicy> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::sorafs::SubmitSorafsModerationAppeal> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::sorafs::RegisterSorafsModerationJurorEligibility> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::sorafs::FinalizeSorafsModerationSortition> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::sorafs::AcceptSorafsModerationJurorAssignment> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::sorafs::ActivateSorafsModerationCase> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::sorafs::SubmitSorafsModerationCommit> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::sorafs::RaiseSorafsModerationChallenge> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::sorafs::ResolveSorafsModerationChallenge> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::sorafs::ExpireSorafsModerationChallenge> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::sorafs::SubmitSorafsModerationReveal> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::sorafs::FinalizeSorafsModerationCase> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::content::PublishContentBundle>,
    dispatch_instruction::<iroha_data_model::isi::content::RetireContentBundle>,
    dispatch_instruction::<iroha_data_model::isi::soradns::SubmitDirectoryDraft>,
    dispatch_instruction::<iroha_data_model::isi::soradns::PublishDirectory>,
    dispatch_instruction::<iroha_data_model::isi::soradns::RevokeResolver>,
    dispatch_instruction::<iroha_data_model::isi::soradns::UnrevokeResolver>,
    dispatch_instruction::<iroha_data_model::isi::soradns::AddReleaseSigner>,
    dispatch_instruction::<iroha_data_model::isi::soradns::RemoveReleaseSigner>,
    dispatch_instruction::<iroha_data_model::isi::soradns::SetDirectoryRotationPolicy>,
    // Core requires a current catalog and exact dataspace, UAID or live-domain authority.
    dispatch_instruction::<iroha_data_model::isi::space_directory::PublishSpaceDirectoryManifest> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::space_directory::RevokeSpaceDirectoryManifest> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::space_directory::ExpireSpaceDirectoryManifest> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::account_recovery::ReplaceAccountController>,
    dispatch_instruction::<iroha_data_model::isi::account_recovery::SetAccountRecoveryPolicy>,
    dispatch_instruction::<iroha_data_model::isi::account_recovery::ClearAccountRecoveryPolicy>,
    dispatch_instruction::<iroha_data_model::isi::account_recovery::ProposeAccountRecovery>,
    dispatch_instruction::<iroha_data_model::isi::account_recovery::ApproveAccountRecovery>,
    dispatch_instruction::<iroha_data_model::isi::account_recovery::CancelAccountRecovery>,
    dispatch_instruction::<iroha_data_model::isi::account_recovery::FinalizeAccountRecovery>,
    dispatch_instruction::<iroha_data_model::isi::contract_alias::SetContractAlias>,
    // The native namespace owner/generation and exact static/SNS dataspace mapping authorize
    // registration and current-owner replay; no executor-level blanket grant is introduced.
    dispatch_instruction::<iroha_data_model::isi::musubi::RegisterMusubiNamespaceBindingV1> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::musubi::RegisterMusubiArchiveV1>,
    dispatch_instruction::<iroha_data_model::isi::musubi::AdvanceMusubiPinOutboxV1>,
    dispatch_instruction::<iroha_data_model::isi::musubi::CheckMusubiPinOutboxV1>,
    // The native archive manager, original completed provider evidence and current revision
    // checks own these publication operations; Initial only routes to those exact owners.
    dispatch_instruction::<
        iroha_data_model::isi::musubi::RegisterMusubiProviderBundleAttestationV1,
    > => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::musubi::AddMusubiArchiveLocationV1> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::musubi::RetireMusubiArchiveLocationV1>,
    dispatch_instruction::<iroha_data_model::isi::musubi::PublishMusubiReleaseV1> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::musubi::SetMusubiReleaseYankV1>,
    dispatch_instruction::<iroha_data_model::isi::musubi::SetMusubiPackageMetadataV1>,
    dispatch_instruction::<iroha_data_model::isi::musubi::InviteMusubiPackageMaintainerV1>,
    dispatch_instruction::<iroha_data_model::isi::musubi::AcceptMusubiPackageMaintainerV1>,
    dispatch_instruction::<
        iroha_data_model::isi::musubi::RevokeMusubiPackageMaintainerInvitationV1,
    >,
    dispatch_instruction::<iroha_data_model::isi::musubi::SetMusubiPackageMaintainerRoleV1>,
    dispatch_instruction::<iroha_data_model::isi::musubi::RemoveMusubiPackageMaintainerV1>,
    dispatch_instruction::<iroha_data_model::isi::musubi::RegisterMusubiAliasV1>,
    dispatch_instruction::<iroha_data_model::isi::musubi::RecoverMusubiPackageV1>,
    dispatch_instruction::<iroha_data_model::isi::musubi::RetargetMusubiAliasV1>,
    dispatch_instruction::<iroha_data_model::isi::musubi::SetMusubiArtifactTakedownV1>,
    dispatch_instruction::<iroha_data_model::isi::musubi::SetMusubiRegistryPolicyV1>,
    dispatch_instruction::<iroha_data_model::isi::musubi::AssertMusubiReleaseDigestV1>,
    dispatch_instruction::<iroha_data_model::isi::identifier::RegisterIdentifierPolicy>,
    dispatch_instruction::<iroha_data_model::isi::identifier::ActivateIdentifierPolicy>,
    dispatch_instruction::<iroha_data_model::isi::identifier::ClaimIdentifier>,
    dispatch_instruction::<iroha_data_model::isi::identifier::RevokeIdentifier>,
    dispatch_instruction::<iroha_data_model::isi::ram_lfe::RegisterRamLfeProgramPolicy>,
    dispatch_instruction::<iroha_data_model::isi::ram_lfe::ActivateRamLfeProgramPolicy>,
    dispatch_instruction::<iroha_data_model::isi::ram_lfe::DeactivateRamLfeProgramPolicy>,
    dispatch_instruction::<iroha_data_model::isi::RegisterDataspaceAssetDefinition>,
    dispatch_instruction::<iroha_data_model::isi::SetAssetDefinitionAlias>,
    dispatch_instruction::<iroha_data_model::isi::social::ClaimTwitterFollowReward>,
    dispatch_instruction::<iroha_data_model::isi::social::SendToTwitter>,
    dispatch_instruction::<iroha_data_model::isi::social::CancelTwitterEscrow>,
    dispatch_instruction::<iroha_data_model::isi::escrow::OpenAssetEscrow>,
    dispatch_instruction::<iroha_data_model::isi::escrow::AcceptAssetEscrow>,
    dispatch_instruction::<iroha_data_model::isi::escrow::MarkEscrowPaymentSent>,
    dispatch_instruction::<iroha_data_model::isi::escrow::ReleaseAssetEscrow>,
    dispatch_instruction::<iroha_data_model::isi::escrow::CancelAssetEscrow>,
    dispatch_instruction::<iroha_data_model::isi::escrow::OpenEscrowDispute>,
    dispatch_instruction::<iroha_data_model::isi::escrow::ResolveEscrowDispute>,
    dispatch_instruction::<iroha_data_model::isi::escrow::OpenAssetLock>,
    dispatch_instruction::<iroha_data_model::isi::escrow_control::OpenControlledAssetLockV1> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::escrow_control::DrawdownControlledAssetLockV1> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::escrow_control::CancelControlledAssetLockV1> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::escrow_control::ExpireControlledAssetLockV1> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::escrow::OpenConditionalEscrow>,
    dispatch_instruction::<iroha_data_model::isi::escrow::AttestEscrowCondition>,
    dispatch_instruction::<iroha_data_model::isi::escrow::ExpireConditionalEscrow>,
    dispatch_instruction::<iroha_data_model::isi::escrow::DrawdownAssetLock>,
    dispatch_instruction::<iroha_data_model::isi::escrow::CancelAssetLock>,
    dispatch_instruction::<iroha_data_model::isi::escrow::ExpireAssetLock>,
    dispatch_instruction::<iroha_data_model::isi::vpn::OpenVpnLeaseEscrow>,
    dispatch_instruction::<iroha_data_model::isi::vpn::SettleVpnLease>,
    dispatch_instruction::<iroha_data_model::isi::vpn::RefundExpiredVpnLease>,
    dispatch_instruction::<iroha_data_model::isi::soracloud::DeploySoracloudService> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::soracloud::UpgradeSoracloudService> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::soracloud::DeploySoracloudAppInfra> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::soracloud::UpgradeSoracloudAppInfra> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::soracloud::RollbackSoracloudService> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::soracloud::SetSoracloudServiceConfig> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::soracloud::DeleteSoracloudServiceConfig> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::soracloud::SetSoracloudServiceSecret> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::soracloud::DeleteSoracloudServiceSecret> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::soracloud::MutateSoracloudState> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::soracloud::RegisterSoracloudFhePolicy> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::soracloud::RotateSoracloudFhePolicy> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::soracloud::RevokeSoracloudFhePolicy> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::soracloud::RunSoracloudFheJob> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::soracloud::RecordSoracloudDecryptionRequest> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::soracloud::JoinSoracloudHfSharedLease> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::soracloud::LeaveSoracloudHfSharedLease> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::soracloud::RenewSoracloudHfSharedLease> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::soracloud::AdvertiseSoracloudInrouHost> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::soracloud::WithdrawSoracloudInrouHost> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::soracloud::ReconcileSoracloudInrouPlacements> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::soracloud::DeploySoracloudAgentApartment> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::soracloud::RenewSoracloudAgentLease> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::soracloud::RestartSoracloudAgentApartment> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::soracloud::RevokeSoracloudAgentPolicy> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::soracloud::RequestSoracloudAgentWalletSpend> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::soracloud::ApproveSoracloudAgentWalletSpend> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::soracloud::EnqueueSoracloudAgentMessage> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::soracloud::AcknowledgeSoracloudAgentMessage> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::soracloud::AllowSoracloudAgentAutonomyArtifact> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::soracloud::RunSoracloudAgentAutonomy> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::soracloud::RecordSoracloudAgentAutonomyExecution> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::soracloud::StartSoracloudTrainingJob> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::soracloud::CheckpointSoracloudTrainingJob> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::soracloud::RetrySoracloudTrainingJob> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::soracloud::RegisterSoracloudModelArtifact> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::soracloud::RegisterSoracloudModelWeight> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::soracloud::PromoteSoracloudModelWeight> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::soracloud::RollbackSoracloudModelWeight> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::soracloud::RegisterSoracloudUploadedModelBundle> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::soracloud::FinalizeSoracloudUploadedModelBundle> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::soracloud::AdvanceSoracloudRollout> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::soracloud::SetSoracloudRuntimeState> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::soracloud::SetSoracloudInrouReplicaRuntimeState> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::soracloud::ClearSoracloudInrouReplicaRuntimeState> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::soracloud::ReportSoracloudServiceLeaseUsage> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::soracloud::RecordSoracloudMailboxMessage> => Closed,
    dispatch_instruction::<iroha_data_model::isi::soracloud::RecordSoracloudRuntimeReceipt> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::soracloud::ApplySoracloudOrderedMailboxResult> => Closed,
    dispatch_instruction::<iroha_data_model::isi::oracle::RegisterOracleFeed>,
    dispatch_instruction::<iroha_data_model::isi::oracle::SubmitOracleObservation>,
    dispatch_instruction::<iroha_data_model::isi::oracle::AggregateOracleFeed>,
    dispatch_instruction::<iroha_data_model::isi::oracle::OpenOracleDispute>,
    dispatch_instruction::<iroha_data_model::isi::oracle::ResolveOracleDispute>,
    dispatch_instruction::<iroha_data_model::isi::oracle::ProposeOracleChange>,
    dispatch_instruction::<iroha_data_model::isi::oracle::VoteOracleChangeStage>,
    dispatch_instruction::<iroha_data_model::isi::oracle::RollbackOracleChange>,
    dispatch_instruction::<iroha_data_model::isi::oracle::SubmitDefiOracleAttestation>,
    dispatch_instruction::<iroha_data_model::isi::oracle::RecordTwitterBinding>,
    dispatch_instruction::<iroha_data_model::isi::oracle::RevokeTwitterBinding>,
    dispatch_instruction::<iroha_data_model::isi::staking::RebindPublicLaneValidatorPeer>,
    dispatch_instruction::<iroha_data_model::isi::staking::ActivatePublicLaneValidator>,
    dispatch_instruction::<iroha_data_model::isi::staking::ExitPublicLaneValidator>,
    dispatch_instruction::<
        iroha_data_model::isi::nexus::RegisterVerifiedFeeSponsorVaultAllocation
    >,
    dispatch_instruction::<iroha_data_model::isi::nexus::CreateFeeSponsorProgram>,
    dispatch_instruction::<iroha_data_model::isi::nexus::StageFeeSponsorProgramRevision>,
    dispatch_instruction::<iroha_data_model::isi::nexus::ActivateFeeSponsorProgramRevision>,
    dispatch_instruction::<iroha_data_model::isi::nexus::PauseFeeSponsorProgram>,
    dispatch_instruction::<iroha_data_model::isi::nexus::BeginCloseFeeSponsorProgram>,
    dispatch_instruction::<iroha_data_model::isi::nexus::CloseFeeSponsorProgram>,
    dispatch_instruction::<iroha_data_model::isi::nexus::EnrollFeeSponsorBeneficiary>,
    dispatch_instruction::<iroha_data_model::isi::nexus::UnenrollFeeSponsorBeneficiary>,
    dispatch_instruction::<iroha_data_model::isi::nexus::FundFeeSponsorProgram>,
    dispatch_instruction::<iroha_data_model::isi::nexus::WithdrawFeeSponsorProgram>,
    dispatch_instruction::<iroha_data_model::isi::staking::RegisterPublicLaneCandidate>,
    dispatch_instruction::<iroha_data_model::isi::staking::RegisterPublicLaneValidator>,
    dispatch_instruction::<iroha_data_model::isi::staking::BondPublicLaneStake>,
    dispatch_instruction::<iroha_data_model::isi::staking::SchedulePublicLaneUnbond>,
    dispatch_instruction::<iroha_data_model::isi::staking::FinalizePublicLaneUnbond>,
    dispatch_instruction::<iroha_data_model::isi::staking::SlashPublicLaneValidator>,
    dispatch_instruction::<iroha_data_model::isi::staking::ClaimPublicLaneRewards>,
    dispatch_instruction::<iroha_data_model::isi::settlement::SettlementInstructionBox>,
    dispatch_instruction::<iroha_data_model::isi::settlement::DvpIsi>,
    dispatch_instruction::<iroha_data_model::isi::settlement::SettleAtomic> => CoreAuthorized,
    dispatch_instruction::<iroha_data_model::isi::settlement::PvpIsi>,
    dispatch_instruction::<SetKeyValue<Trigger>>,
    dispatch_instruction::<iroha_data_model::isi::smart_contract_code::RegisterSmartContractCode>,
    dispatch_instruction::<iroha_data_model::isi::smart_contract_code::RegisterSmartContractBytes>,
    dispatch_instruction::<
        iroha_data_model::isi::smart_contract_code::UploadSmartContractCodeChunk
    >,
    dispatch_instruction::<
        iroha_data_model::isi::smart_contract_code::FinalizeSmartContractCodeUpload
    >,
    dispatch_instruction::<
        iroha_data_model::isi::smart_contract_code::CancelSmartContractCodeUpload
    >,
    dispatch_instruction::<iroha_data_model::isi::smart_contract_code::ActivateContractInstance>,
    dispatch_instruction::<
        iroha_data_model::isi::smart_contract_code::SetContractParliamentDelegation
    >,
    dispatch_instruction::<iroha_data_model::isi::smart_contract_code::OfferContractOwnership>,
    dispatch_instruction::<iroha_data_model::isi::smart_contract_code::AcceptContractOwnership>,
    dispatch_instruction::<
        iroha_data_model::isi::smart_contract_code::CancelContractOwnershipOffer
    >,
    dispatch_instruction::<iroha_data_model::isi::smart_contract_code::CommitContractDeployment>,
    dispatch_instruction::<iroha_data_model::isi::smart_contract_code::DeactivateContractInstance>,
    dispatch_instruction::<iroha_data_model::isi::smart_contract_code::RemoveSmartContractBytes>,
    dispatch_instruction::<verifying_keys::RegisterVerifyingKey>,
    dispatch_instruction::<verifying_keys::UpdateVerifyingKey>,
    dispatch_instruction::<zk::RegisterZkAsset>,
    dispatch_instruction::<zk::ScheduleConfidentialPolicyTransition>,
    dispatch_instruction::<zk::CancelConfidentialPolicyTransition>,
    dispatch_instruction::<zk::CreateElection>,
    dispatch_instruction::<zk::SubmitBallot>,
    dispatch_instruction::<zk::FinalizeElection>,
    // Generic verification records a bounded cryptographic result using an active registered
    // key. Core checks the exact backend, envelope, limits and duplicate identity; this does
    // not authorize spending, key administration or stronger execution-proof semantics.
    dispatch_instruction::<zk::VerifyProof> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    // Any signed account may apply retention. Core reads cap/grace/batch from the
    // committed policy; the caller can select only a backend, never a weaker policy.
    // Removing proof records and their indexes changes no numeric asset balances.
    dispatch_instruction::<zk::PruneProofs> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<iroha_data_model::isi::bridge::SubmitBridgeProof>,
    dispatch_instruction::<iroha_data_model::isi::bridge::RecordBridgeReceipt>,
    dispatch_instruction::<confidential::PublishPedersenParams>,
    dispatch_instruction::<confidential::SetPedersenParamsLifecycle>,
    dispatch_instruction::<confidential::PublishPoseidonParams>,
    dispatch_instruction::<confidential::SetPoseidonParamsLifecycle>,
    dispatch_instruction::<iroha_data_model::isi::consensus_keys::RegisterConsensusKey>,
    dispatch_instruction::<iroha_data_model::isi::consensus_keys::RotateConsensusKey>,
    dispatch_instruction::<iroha_data_model::isi::consensus_keys::DisableConsensusKey>,
    dispatch_instruction::<
        iroha_data_model::isi::consensus_keys::ApplyThresholdKeyLifecycleCertificateV1
    >,
    dispatch_instruction::<iroha_data_model::isi::endorsement::RegisterDomainCommittee>,
    dispatch_instruction::<iroha_data_model::isi::endorsement::SetDomainEndorsementPolicy>,
    dispatch_instruction::<iroha_data_model::isi::endorsement::SubmitDomainEndorsement>,
    dispatch_instruction::<iroha_data_model::isi::ministry::SubmitAgendaProposal>,
    dispatch_instruction::<iroha_data_model::isi::governance::ProposeDeployContract>,
    dispatch_instruction::<
        iroha_data_model::isi::governance::ProposeContractLifecycleGovernance
    >,
    dispatch_instruction::<iroha_data_model::isi::governance::ProposeContractEmergencyHold>,
    dispatch_instruction::<
        iroha_data_model::isi::governance::ProposeGlobalDataTriggerPermissionGovernance
    >,
    dispatch_instruction::<iroha_data_model::isi::governance::ProposeRuntimeUpgradeProposal>,
    dispatch_instruction::<iroha_data_model::isi::governance::ProposeEndorsedRuntimeUpgradeProposal>,
    dispatch_instruction::<iroha_data_model::isi::governance::ProposeSccpRouteGovernance>,
    dispatch_instruction::<iroha_data_model::isi::governance::ProposeSorafsProviderGovernance>,
    dispatch_instruction::<iroha_data_model::isi::governance::ProposeValidationFeePolicy>,
    dispatch_instruction::<
        iroha_data_model::isi::governance::ProposeValidationFeePayoutLifecycle
    >,
    dispatch_instruction::<iroha_data_model::isi::governance::CastZkBallot>,
    dispatch_instruction::<iroha_data_model::isi::governance::CastPlainBallot>,
    dispatch_instruction::<iroha_data_model::isi::governance::UpdatePlainConviction>,
    dispatch_instruction::<
        iroha_data_model::isi::governance::CreateParliamentGovernanceAttemptV1
    >,
    dispatch_instruction::<
        iroha_data_model::isi::governance::SubmitParliamentLifecycleTransitionV1
    >,
    dispatch_instruction::<iroha_data_model::isi::governance::RegisterCitizen>,
    dispatch_instruction::<iroha_data_model::isi::governance::UnregisterCitizen>,
    dispatch_instruction::<iroha_data_model::isi::governance::SlashGovernanceLock>,
    dispatch_instruction::<iroha_data_model::isi::governance::RestituteGovernanceLock>,
    // Privacy governance checks exact native permissions and committed policy. Proof
    // submissions and settlement carriers enforce their signed transaction bindings
    // and exhaustive verification in Core before committing persistent effects.
    // Asset-effect metadata is an independent audit: governance, roots, bootstraps and APS
    // carriers update typed privacy state, opaque commitments and rollback-safe budgets.
    // Their ordinary signed network fees remain payable. SubmitPrivacyProof can authorize
    // transparent transfers, whose user payment legs retain the common signed assessment checks.
    dispatch_instruction::<
        iroha_data_model::isi::privacy::SchedulePrivacyConsensusPolicyUpdateV1
    > => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<
        iroha_data_model::isi::privacy::SchedulePrivacyProtocolLimitsUpdateV1
    > => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<iroha_data_model::isi::privacy::SchedulePrivacyIronwoodLimitsUpdateV1> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<iroha_data_model::isi::privacy::PublishPrivacyRootV1> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<iroha_data_model::isi::privacy::BootstrapPrivacyOrchardPoolV1> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<iroha_data_model::isi::privacy::BootstrapPrivacyIronwoodPoolV1> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<iroha_data_model::isi::privacy::BootstrapPrivacyProofManagedPoolV1> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<iroha_data_model::isi::privacy::BootstrapPrivacyPgcAccountsV1> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<iroha_data_model::isi::privacy::BootstrapPrivacyZkAmsRegistryV1> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<iroha_data_model::isi::privacy::RegisterPrivacyZkAcePolicyV1> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<iroha_data_model::isi::privacy::RotatePrivacyZkAcePolicyV1> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<iroha_data_model::isi::privacy::RevokePrivacyZkAcePolicyV1> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<
        iroha_data_model::isi::privacy::RegisterPrivacyBootleLanternIssuerPolicyV1
    > => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<
        iroha_data_model::isi::privacy::RotatePrivacyBootleLanternIssuerPolicyV1
    > => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<
        iroha_data_model::isi::privacy::RevokePrivacyBootleLanternIssuerPolicyV1
    > => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<iroha_data_model::isi::privacy::RegisterPrivacyVegaIssuerV1> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<iroha_data_model::isi::privacy::RotatePrivacyVegaIssuerV1> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<iroha_data_model::isi::privacy::RevokePrivacyVegaIssuerV1> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<
        iroha_data_model::isi::privacy::RegisterPrivacyZkX509TrustAnchorV1
    > => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<
        iroha_data_model::isi::privacy::RotatePrivacyZkX509TrustAnchorV1
    > => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<
        iroha_data_model::isi::privacy::RevokePrivacyZkX509TrustAnchorV1
    > => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<
        iroha_data_model::isi::privacy::RegisterPrivacyZkX509CertificatePolicyV1
    > => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<
        iroha_data_model::isi::privacy::RotatePrivacyZkX509CertificatePolicyV1
    > => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<
        iroha_data_model::isi::privacy::RevokePrivacyZkX509CertificatePolicyV1
    > => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<iroha_data_model::isi::privacy::RegisterPrivacyZkX509CrlV1> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<iroha_data_model::isi::privacy::RotatePrivacyZkX509CrlV1> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<iroha_data_model::isi::privacy::RevokePrivacyZkX509CrlV1> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<iroha_data_model::isi::privacy::SubmitPrivacyZkX509CertificateV1> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<iroha_data_model::isi::privacy::SubmitPrivacyProofV1> => CoreAuthorized [asset_effect = MayAffectNumericAssets],
    dispatch_instruction::<iroha_data_model::isi::privacy::SubmitPrivacyIronwoodProofV1> => CoreAuthorized [asset_effect = MayAffectNumericAssets],
    dispatch_instruction::<
        iroha_data_model::isi::private_settlement::ActivatePrivateSettlementPoolV1
    > => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<
        iroha_data_model::isi::private_settlement::ActivatePaddedPrivateSettlementPoolV1
    > => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<
        iroha_data_model::isi::private_settlement::RotatePaddedPrivateSettlementPoolPolicyV1
    > => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<
        iroha_data_model::isi::private_settlement::RotatePrivateSettlementPoolPolicyV1
    > => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<
        iroha_data_model::isi::private_settlement::RegisterAtomicPrivateSettlementPrepareV1
    > => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<
        iroha_data_model::isi::private_settlement::AbortAtomicPrivateSettlementV1
    > => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<
        iroha_data_model::isi::private_settlement::FinalizeAtomicPrivateSettlementV1
    > => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    // The `iroha.private_swap.v1` addition. Core enforces every rule; a priced completion moves
    // shielded value between notes of the shared pools and no numeric asset balance.
    dispatch_instruction::<iroha_data_model::isi::private_swap::RegisterPrivateSwapPoolV1> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<iroha_data_model::isi::private_swap::UpdatePrivateSwapPoolV1> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<
        iroha_data_model::isi::private_swap::RegisterPricedSettlementPrepareV1
    > => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<
        iroha_data_model::isi::private_swap::RecordPricedSettlementCommitV1
    > => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<
        iroha_data_model::isi::private_swap::ReleaseExpiredPricedSettlementV1
    > => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    // Core enforces every SCCP v1 rule (`specs/sccp.md` §4.19); exact user payments and
    // protected custody retain the common numeric mutation and fee checks.
    dispatch_instruction::<iroha_data_model::isi::sccp::InitializeSccpV1> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<iroha_data_model::isi::sccp::AcceptSccpPausePanelSeatV1> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<iroha_data_model::isi::sccp::EndorseSccpFastPauseV1> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<iroha_data_model::isi::chain::Keepalive> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<iroha_data_model::isi::sccp::RecordSccpMessage> => CoreAuthorized [asset_effect = MayAffectNumericAssets],
    dispatch_instruction::<iroha_data_model::isi::sccp::SubmitSccpInboundMessageV1> => CoreAuthorized [asset_effect = MayAffectNumericAssets],
    dispatch_instruction::<iroha_data_model::isi::sccp::SettleSccpV1> => CoreAuthorized [asset_effect = MayAffectNumericAssets],
    dispatch_instruction::<iroha_data_model::isi::sccp::SubmitSccpOutboundVoidV1> => CoreAuthorized [asset_effect = MayAffectNumericAssets],
    dispatch_instruction::<iroha_data_model::isi::sccp::ProveSccpForgedMintV1> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<iroha_data_model::isi::sccp::FundSccpReconciliationV1> => CoreAuthorized [asset_effect = MayAffectNumericAssets],
    dispatch_instruction::<iroha_data_model::isi::sccp::RegisterSccpTokenV1> => CoreAuthorized [asset_effect = MayAffectNumericAssets],
    dispatch_instruction::<iroha_data_model::isi::sccp::ProveSccpRotationV1> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    // Evidence records a pending offence. The penalty pipeline owns any later slash.
    dispatch_instruction::<iroha_data_model::isi::sccp::SubmitSccpForgeryEvidenceV1> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<iroha_data_model::isi::sccp::AdvanceSccpLightClientV1> => CoreAuthorized [asset_effect = NoNumericAssetEffect],
    dispatch_instruction::<
        iroha_data_model::isi::sccp::ReportSccpLightClientEquivocationV1
    > => CoreAuthorized [asset_effect = NoNumericAssetEffect],
}
/// Enforce the selected owner policy before executing the unchanged native mutation.
fn dispatch_restricted_dataspace_read_successor(
    instruction: &InstructionBox,
    authority: &AccountId,
    state_transaction: &mut StateTransaction<'_, '_>,
) -> Option<Result<(), Error>> {
    if let Err(error) = crate::executor::validate_selected_restricted_read_mutation(
        state_transaction,
        authority,
        instruction,
    ) {
        return Some(Err(Error::from(
            state_transaction
                .attempt_error_to_validation_fail(error)
                .to_string(),
        )));
    }
    NATIVE_INSTRUCTIONS
        .get(instruction)
        .and_then(|native| (native.handler)(instruction, authority, state_transaction))
}

/// The successor shares the typed decoder with its predecessor. Each instruction's
/// owner checks the entire governed binding group before applying the new rules.
fn dispatch_sorafs_reliability(
    instruction: &InstructionBox,
    authority: &AccountId,
    state_transaction: &mut StateTransaction<'_, '_>,
) -> Option<Result<(), Error>> {
    NATIVE_INSTRUCTIONS
        .get(instruction)
        .and_then(|native| (native.handler)(instruction, authority, state_transaction))
}

/// Keep new Kaigi calls in the typed tables. The typed handlers take a call that is stored there,
/// and every new one; relay registration and calls in domain metadata stay with the first ones.
fn dispatch_kaigi_sessions(
    instruction: &InstructionBox,
    authority: &AccountId,
    state_transaction: &mut StateTransaction<'_, '_>,
) -> Option<Result<(), Error>> {
    kaigi::session::dispatch(instruction, authority, state_transaction).or_else(|| {
        NATIVE_INSTRUCTIONS
            .get(instruction)
            .and_then(|native| (native.handler)(instruction, authority, state_transaction))
    })
}

/// Let every citizen vote in a referendum of the citizen table. A ballot for any other selector
/// stays with the first handlers.
fn dispatch_citizen_referenda(
    instruction: &InstructionBox,
    authority: &AccountId,
    state_transaction: &mut StateTransaction<'_, '_>,
) -> Option<Result<(), Error>> {
    citizen_referendum::dispatch(instruction, authority, state_transaction).or_else(|| {
        NATIVE_INSTRUCTIONS
            .get(instruction)
            .and_then(|native| (native.handler)(instruction, authority, state_transaction))
    })
}

/// Resolve the five rebound SCCP entry points together. Check the complete selection,
/// including both storage owners, before dispatching any proof or monetary effect.
fn dispatch_sccp_risk(
    instruction: &InstructionBox,
    authority: &AccountId,
    state_transaction: &mut StateTransaction<'_, '_>,
) -> Option<Result<(), Error>> {
    if let Err(error) = sccp::risk::require_selected(&*state_transaction.world) {
        return Some(Err(error));
    }
    NATIVE_INSTRUCTIONS
        .get(instruction)
        .and_then(|native| (native.handler)(instruction, authority, state_transaction))
}

/// The instruction table has no handler for `iroha.custom`: the Initial executor executes the
/// multisig instructions that envelope carries and selects their registration rules there
/// ([`crate::runtime::multisig_registration`]). The successor keeps refusing the rest.
fn dispatch_multisig_registration_successor(
    _instruction: &InstructionBox,
    _authority: &AccountId,
    _state_transaction: &mut StateTransaction<'_, '_>,
) -> Option<Result<(), Error>> {
    None
}

/// Handlers of additions after the baseline that rebind an earlier wire ID to their own code
/// (`specs/live_runtime_upgrades.md` §4, "Fix behaviour within an interface's contract"), by
/// addition module and wire ID.
///
/// A release that declares such an addition (`crate::runtime::catalog::additions`) registers its
/// handlers here; `every_rebinding_addition_registers_its_handlers` requires one for every rebound
/// wire ID. While a selection binds the wire ID to the baseline bundle, the baseline handler keeps
/// executing it: the binding, not the release, decides which code runs.
static ADDITION_HANDLERS: std::sync::LazyLock<
    std::collections::BTreeMap<
        &'static str,
        std::collections::BTreeMap<&'static str, InstructionHandler>,
    >,
> = std::sync::LazyLock::new(|| {
    let transition: InstructionHandler = dispatch_instruction::<
        iroha_data_model::isi::governance::SubmitParliamentLifecycleTransitionV1,
    >;
    let restricted_read: InstructionHandler = dispatch_restricted_dataspace_read_successor;
    let indexed_ledger: InstructionHandler =
        dispatch_instruction::<iroha_data_model::isi::kagemusha_wallet::KagemushaWalletLedgerV1>;
    let spartan_ledger: InstructionHandler = kagemusha_wallet::dispatch_spartan_ledger;
    let multisig_registration: InstructionHandler = dispatch_multisig_registration_successor;
    let native_amx_begin: InstructionHandler =
        dispatch_instruction::<iroha_data_model::isi::sumeragi_amx::BeginAmxV1>;
    let native_amx_prepare: InstructionHandler =
        dispatch_original_amx::<iroha_data_model::isi::sumeragi_amx::PrepareAmxV1>;
    let native_escrow_open: InstructionHandler =
        dispatch_instruction::<iroha_data_model::isi::escrow::OpenAssetEscrow>;
    // Under the capture service the unreserved export and import execute their own native
    // handlers, which refuse them: a transfer then requires its certified reservation.
    let native_game_export: InstructionHandler =
        dispatch_instruction::<iroha_data_model::isi::game_partition::ExportGameUnitV1>;
    let reliability: InstructionHandler = dispatch_sorafs_reliability;
    let private_custody: InstructionHandler = refuse_private_fee_program;
    let private_sponsorship: InstructionHandler = dispatch_private_sponsorship;
    let sccp_risk: InstructionHandler = dispatch_sccp_risk;
    let kaigi_sessions: InstructionHandler = dispatch_kaigi_sessions;
    // Candidate admission, signature checks and escrow stay identical. The bound
    // implementation changes how the epoch boundary draws from the admitted pool.
    let candidate: InstructionHandler =
        dispatch_instruction::<iroha_data_model::isi::staking::RegisterPublicLaneCandidate>;
    // Both candidate and direct registration read this owner in their common admission path.
    let validator: InstructionHandler =
        dispatch_instruction::<iroha_data_model::isi::staking::RegisterPublicLaneValidator>;
    // The handler resolves the same binding during advert admission and placement reconciliation.
    let inrou_advert: InstructionHandler =
        dispatch_instruction::<iroha_data_model::isi::soracloud::AdvertiseSoracloudInrouHost>;
    // The account variant resolves this same owner before interpreting the enrollment key.
    let application_poll: InstructionHandler = dispatch_instruction::<SetKeyValueBox>;
    let citizen_referenda: InstructionHandler = dispatch_citizen_referenda;
    let unclassified_pool: InstructionHandler = private_settlement::refuse_unclassified_pool;
    let native_game_import: InstructionHandler =
        dispatch_instruction::<iroha_data_model::isi::game_partition::ImportGameUnitV1>;
    std::collections::BTreeMap::from([
        (
            crate::runtime::catalog::additions::PRIVATE_SETTLEMENT_PADDING.module,
            crate::runtime::catalog::additions::PRIVATE_SETTLEMENT_PADDING
                .rebinds
                .iter()
                .map(|wire| (*wire, unclassified_pool))
                .collect(),
        ),
        (
            crate::runtime::catalog::additions::SCCP_RISK.module,
            crate::runtime::catalog::additions::SCCP_RISK
                .rebinds
                .iter()
                .map(|wire| (*wire, sccp_risk))
                .collect(),
        ),
        (
            crate::runtime::catalog::additions::KAIGI_SESSIONS.module,
            crate::runtime::catalog::additions::KAIGI_SESSIONS
                .rebinds
                .iter()
                .map(|wire| (*wire, kaigi_sessions))
                .collect(),
        ),
        (
            crate::runtime::catalog::additions::CITIZEN_REFERENDA.module,
            crate::runtime::catalog::additions::CITIZEN_REFERENDA
                .rebinds
                .iter()
                .map(|wire| (*wire, citizen_referenda))
                .collect(),
        ),
        (
            crate::runtime::catalog::additions::CITIZEN_REFERENDA_KEYLESS.module,
            crate::runtime::catalog::additions::CITIZEN_REFERENDA_KEYLESS
                .rebinds
                .iter()
                .map(|wire| (*wire, citizen_referenda))
                .collect(),
        ),
        (
            crate::runtime::catalog::additions::SORAFS_RELIABILITY.module,
            crate::runtime::catalog::additions::SORAFS_RELIABILITY
                .rebinds
                .iter()
                .map(|wire| (*wire, reliability))
                .collect(),
        ),
        (
            crate::runtime::catalog::additions::NPOS_ELECTION.module,
            std::collections::BTreeMap::from([(
                crate::runtime::catalog::additions::NPOS_ELECTION.rebinds[0],
                candidate,
            )]),
        ),
        (
            crate::runtime::catalog::additions::STAKING_COMMISSION.module,
            std::collections::BTreeMap::from([(
                crate::runtime::catalog::additions::STAKING_COMMISSION.rebinds[0],
                validator,
            )]),
        ),
        (
            crate::runtime::catalog::additions::APPLICATION_POLLS.module,
            std::collections::BTreeMap::from([(SetKeyValueBox::WIRE_ID, application_poll)]),
        ),
        (
            crate::runtime::catalog::additions::MLDSA_APPLICATION_POLLS.module,
            std::collections::BTreeMap::from([(SetKeyValueBox::WIRE_ID, application_poll)]),
        ),
        (
            crate::runtime::catalog::additions::MLDSA_THRESHOLD_POLLS.module,
            std::collections::BTreeMap::from([(SetKeyValueBox::WIRE_ID, application_poll)]),
        ),
        (
            crate::runtime::catalog::additions::INROU_WATERMARKS.module,
            std::collections::BTreeMap::from([(
                crate::runtime::catalog::additions::INROU_WATERMARKS.rebinds[0],
                inrou_advert,
            )]),
        ),
        (
            crate::runtime::catalog::additions::MULTISIG_REGISTRATION.module,
            std::collections::BTreeMap::from([(CustomInstruction::WIRE_ID, multisig_registration)]),
        ),
        (
            crate::runtime::catalog::additions::KAGEMUSHA_REDEMPTION.module,
            std::collections::BTreeMap::from([(
                iroha_data_model::isi::kagemusha_wallet::KagemushaWalletLedgerV1::WIRE_ID,
                indexed_ledger,
            )]),
        ),
        (
            crate::runtime::catalog::additions::KAGEMUSHA_SPARTAN.module,
            std::collections::BTreeMap::from([(
                iroha_data_model::isi::kagemusha_wallet::KagemushaWalletLedgerV1::WIRE_ID,
                spartan_ledger,
            )]),
        ),
        (
            crate::runtime::catalog::additions::NATIVE_AMX_CAPTURE.module,
            std::collections::BTreeMap::from([
                ("iroha.sumeragi.amx.begin.v1", native_amx_begin),
                ("iroha.sumeragi.amx.prepare.v1", native_amx_prepare),
            ]),
        ),
        (
            crate::runtime::catalog::additions::NATIVE_ESCROW_CAPTURE.module,
            std::collections::BTreeMap::from([(
                "iroha.instruction.v1::escrow::OpenAssetEscrow",
                native_escrow_open,
            )]),
        ),
        (
            crate::runtime::catalog::additions::NATIVE_GAME_CAPTURE.module,
            std::collections::BTreeMap::from([
                (
                    iroha_data_model::isi::game_partition::ExportGameUnitV1::WIRE_ID,
                    native_game_export,
                ),
                (
                    iroha_data_model::isi::game_partition::ImportGameUnitV1::WIRE_ID,
                    native_game_import,
                ),
            ]),
        ),
        (
            crate::runtime::catalog::additions::SORAFS_AUTHORITY.module,
            std::collections::BTreeMap::from([(
                "iroha.governance.parliament.transition.submit.v1",
                transition,
            )]),
        ),
        (
            crate::runtime::catalog::additions::RESTRICTED_DATASPACE_READ.module,
            crate::runtime::catalog::additions::RESTRICTED_DATASPACE_READ
                .rebinds
                .iter()
                .map(|wire| (*wire, restricted_read))
                .collect(),
        ),
        (
            crate::runtime::catalog::additions::PRIVATE_FEE_CUSTODY.module,
            crate::runtime::catalog::additions::PRIVATE_FEE_CUSTODY
                .rebinds
                .iter()
                .map(|wire| (*wire, private_custody))
                .collect(),
        ),
        (
            crate::runtime::catalog::additions::PRIVATE_SPONSORSHIP.module,
            crate::runtime::catalog::additions::PRIVATE_SPONSORSHIP
                .rebinds
                .iter()
                .map(|wire| (*wire, private_sponsorship))
                .collect(),
        ),
    ])
});

/// The custody guard reserves the vault. An authorized drain uses ordinary transfer.
fn refuse_private_fee_program(
    _instruction: &InstructionBox,
    _authority: &AccountId,
    _state_transaction: &mut StateTransaction<'_, '_>,
) -> Option<Result<(), Error>> {
    Some(Err(Error::InvalidParameter(
        error::InvalidParameterError::SmartContract(
            "reserved private custody does not enable sponsor programs".into(),
        ),
    )))
}

/// A partial selection must never reach the global fee program rules. The typed handlers
/// enforce the signed root, authority and asset scope and refuse relay allocations.
fn dispatch_private_sponsorship(
    instruction: &InstructionBox,
    authority: &AccountId,
    state_transaction: &mut StateTransaction<'_, '_>,
) -> Option<Result<(), Error>> {
    if !crate::executor::root_fees::private_sponsorship_enabled(&*state_transaction.world) {
        return Some(Err(Error::InvalidParameter(
            error::InvalidParameterError::SmartContract(
                "private sponsorship is not selected".into(),
            ),
        )));
    }
    NATIVE_INSTRUCTIONS
        .get(instruction)
        .and_then(|native| (native.handler)(instruction, authority, state_transaction))
}

/// The handler that executes `instruction` for the `implementation` its root binds (§5.2).
///
/// An addition that rebinds the instruction's wire ID answers it with its own handler; every other
/// implementation of this release, the baseline bundle and the additions that add instructions,
/// executes the instruction type's native handler.
fn native_handler(
    implementation: Option<iroha_data_model::runtime::definition::DefinitionId>,
    instruction: &InstructionBox,
) -> Option<InstructionHandler> {
    if let Some(implementation) = implementation
        && let Ok(catalog) = crate::runtime::release_catalog()
        && let Some(module) = catalog.native_module(&implementation)
        && let Some(handlers) = ADDITION_HANDLERS.get(module)
        && let Some(wire_id) = iroha_data_model::isi::instruction_wire_id(instruction)
        && let Some(handler) = handlers.get(wire_id)
    {
        return Some(*handler);
    }
    NATIVE_INSTRUCTIONS
        .get(instruction)
        .map(|native| native.handler)
}

/// Execute one instruction under the selection its root executes at this height (§5.2).
///
/// Resolution comes first: every release stops at the same envelope with the same stable
/// rejection, before any check that depends on the instruction's type. An envelope this release
/// kept opaque never executes; once its wire ID resolves it fails with `malformed_payload`.
pub(crate) fn execute_borrowed_instruction(
    instruction: &InstructionBox,
    authority: &AccountId,
    state_transaction: &mut StateTransaction<'_, '_>,
) -> Result<(), Error> {
    let implementation =
        if crate::runtime::taira_activation::admitted_by_boundary(state_transaction, instruction)
            || crate::runtime::taira_keyed_state::admitted_by_boundary(
                state_transaction,
                instruction,
            )
        {
            None
        } else {
            crate::runtime::resolve_executing(state_transaction, instruction)?
        };
    crate::executor::root_scope::ensure_instruction_scope(
        instruction,
        authority,
        state_transaction,
    )
    .map_err(|error| Error::from(error.to_string()))?;
    // Only the first admitted native invocation can be the signed bootstrap.
    // Drop its scope before the handler can dispatch any additional work.
    state_transaction.private_sponsor_registration = None;
    iroha_logger::debug!(isi=%instruction, "Executing");
    if let Some(result) = native_handler(implementation, instruction)
        .and_then(|handler| handler(instruction, authority, state_transaction))
    {
        return result;
    }
    // Custom instructions are expected to be handled by a custom executor
    if instruction
        .as_any()
        .downcast_ref::<CustomInstruction>()
        .is_some()
    {
        return Err(Error::from(
            "Custom instructions require an executor upgrade",
        ));
    }
    // If we reach here, the instruction type is unknown or unregistered
    Err(Error::from("Unknown instruction type"))
}
#[cfg(test)]
mod registry_dispatch_tests {
    use super::*;
    use std::collections::BTreeSet;
    fn has_dispatch_handler(type_name: &str) -> bool {
        registered_native_instruction_type_names().contains(&type_name)
    }
    #[test]
    fn every_rebinding_addition_registers_its_handlers() {
        let catalog = crate::runtime::release_catalog().expect("release catalog");
        for addition in &catalog.additions {
            for wire_id in addition.rebinds.keys() {
                assert!(
                    ADDITION_HANDLERS
                        .get(addition.module)
                        .is_some_and(|handlers| handlers.contains_key(wire_id)),
                    "addition {} rebinds {wire_id} without its own handler",
                    addition.module
                );
            }
        }
        for (module, handlers) in ADDITION_HANDLERS.iter() {
            let addition = catalog
                .additions
                .iter()
                .find(|addition| addition.module == *module)
                .unwrap_or_else(|| panic!("handlers registered for unknown addition {module}"));
            assert!(
                handlers.keys().eq(addition.rebinds.keys()),
                "handlers for {module} must cover exactly its governed rebindings"
            );
        }
    }
    #[test]
    fn private_fee_sponsor_dispatch_requires_the_complete_program_owner() {
        use crate::runtime::catalog::additions::{PRIVATE_FEE_CUSTODY, PRIVATE_SPONSORSHIP};
        use iroha_data_model::isi::nexus::CreateFeeSponsorProgram;
        use iroha_test_samples::ALICE_ID;

        let (state, ds, _) = crate::executor::root_fees::private_sponsor_fixture();
        let mut block = state.block(BlockHeader::new(2.try_into().unwrap(), None, None, 1, 0));
        let mut tx = block
            .transaction_for_fastpq_testing(iroha_crypto::Hash::new(b"private sponsor dispatch"));
        tx.current_dataspace_id = Some(ds);
        tx.world.current_dataspace_id = Some(ds);
        let id = FeeSponsorProgramId::new(ALICE_ID.clone(), "local".parse().unwrap());
        let create = InstructionBox::from(CreateFeeSponsorProgram {
            program: FeeSponsorProgram::new(id.clone(), ALICE_ID.clone()),
        });
        let wire = iroha_data_model::isi::instruction_wire_id(&create).unwrap();
        let (guard, definitions) = crate::runtime::release_catalog()
            .unwrap()
            .signed_child_foundation(
                crate::runtime::guarded_child_foundation_selection_id().unwrap(),
            )
            .unwrap();
        let guarded = guard.bindings.iter().find(|b| b.wire_id == wire).unwrap();
        let refuse = native_handler(Some(guarded.implementation), &create).unwrap();
        let complete = tx.world.runtime_selection().clone();
        for (key, descriptor) in definitions {
            tx.world.runtime_definitions.insert(key, descriptor);
        }
        // The custody handler must refuse both before and after sponsorship is selected.
        for selection in [guard, complete.clone()] {
            *tx.world.runtime_selection.get_mut() = selection;
            let error = refuse(&create, &ALICE_ID, &mut tx).unwrap().unwrap_err();
            assert!(matches!(
                error,
                Error::InvalidParameter(error::InvalidParameterError::SmartContract(reason))
                    if reason == "reserved private custody does not enable sponsor programs"
            ));
            assert!(tx.world.fee_sponsor_programs.get(&id).is_none());
        }

        let binding = complete
            .bindings
            .iter()
            .find(|b| b.wire_id == wire)
            .unwrap();
        let handler = native_handler(Some(binding.implementation), &create).unwrap();
        // Even the relay wire, which this root cannot invoke, belongs to the atomic family.
        let bindings = &mut tx.world.runtime_selection.get_mut().bindings;
        let count = bindings.len();
        bindings.retain(|b| b.wire_id != "nexus::RegisterVerifiedFeeSponsorVaultAllocation");
        assert_eq!(bindings.len() + 1, count);
        let error = handler(&create, &ALICE_ID, &mut tx).unwrap().unwrap_err();
        assert!(matches!(
            error,
            Error::InvalidParameter(error::InvalidParameterError::SmartContract(reason))
                if reason == "private sponsorship is not selected"
        ));
        assert!(tx.world.fee_sponsor_programs.get(&id).is_none());

        *tx.world.runtime_selection.get_mut() = complete;
        for owner in [PRIVATE_FEE_CUSTODY, PRIVATE_SPONSORSHIP] {
            assert_eq!(ADDITION_HANDLERS[owner.module].len(), 11);
        }
        execute_borrowed_instruction(&create, &ALICE_ID, &mut tx).unwrap();
        assert!(tx.world.fee_sponsor_programs.get(&id).is_some());
    }
    #[test]
    fn private_fee_selections_dispatch_the_rebound_program_instruction() {
        use crate::runtime::catalog::additions::{PRIVATE_FEE_CUSTODY, PRIVATE_SPONSORSHIP};
        use iroha_data_model::{isi::nexus::PauseFeeSponsorProgram, nexus::FeeSponsorProgramId};

        let instruction = InstructionBox::from(PauseFeeSponsorProgram {
            program_id: FeeSponsorProgramId::new(
                iroha_test_samples::ALICE_ID.clone(),
                "local".parse().unwrap(),
            ),
        });
        let catalog = crate::runtime::release_catalog().expect("release catalog");
        let handlers: [(_, InstructionHandler); 2] = [
            (PRIVATE_SPONSORSHIP, dispatch_private_sponsorship),
            (PRIVATE_FEE_CUSTODY, refuse_private_fee_program),
        ];
        for (addition, expected) in handlers {
            let selected = catalog
                .additions
                .iter()
                .find(|entry| entry.module == addition.module)
                .expect("private fee implementation");
            let handler = native_handler(Some(selected.implementation), &instruction)
                .expect("registered program handler");
            assert!(std::ptr::fn_addr_eq(handler, expected));
        }
    }
    #[test]
    fn private_sponsorship_registers_exactly_the_typed_program_family() {
        use crate::runtime::catalog::additions::PRIVATE_SPONSORSHIP;
        use iroha_data_model::isi::{Instruction, nexus, wire_id_of};

        fn wire<T: Instruction + NativeInstructionRegistered>() -> &'static str {
            wire_id_of::<T>().expect("registered sponsor instruction")
        }

        let reviewed = BTreeSet::from([
            wire::<nexus::CreateFeeSponsorProgram>(),
            wire::<nexus::StageFeeSponsorProgramRevision>(),
            wire::<nexus::ActivateFeeSponsorProgramRevision>(),
            wire::<nexus::PauseFeeSponsorProgram>(),
            wire::<nexus::BeginCloseFeeSponsorProgram>(),
            wire::<nexus::CloseFeeSponsorProgram>(),
            wire::<nexus::EnrollFeeSponsorBeneficiary>(),
            wire::<nexus::UnenrollFeeSponsorBeneficiary>(),
            wire::<nexus::FundFeeSponsorProgram>(),
            wire::<nexus::WithdrawFeeSponsorProgram>(),
            wire::<nexus::RegisterVerifiedFeeSponsorVaultAllocation>(),
        ]);
        let registered = &ADDITION_HANDLERS[PRIVATE_SPONSORSHIP.module];
        assert_eq!(reviewed.len(), PRIVATE_SPONSORSHIP.rebinds.len());
        assert_eq!(
            registered.keys().copied().collect::<BTreeSet<_>>(),
            reviewed
        );
    }
    #[test]
    fn the_bound_implementation_selects_the_handler() {
        let instruction = InstructionBox::from(iroha_data_model::isi::Log::new(
            iroha_data_model::level::Level::INFO,
            "routed".into(),
        ));
        let native = NATIVE_INSTRUCTIONS
            .get(&instruction)
            .map(|native| native.handler as usize);
        assert!(native.is_some(), "Log has a native handler");
        let bundle = crate::runtime::release_catalog()
            .expect("release catalog")
            .baseline
            .bindings[0]
            .implementation;
        assert_eq!(
            native_handler(Some(bundle), &instruction).map(|handler| handler as usize),
            native,
            "the baseline bundle executes the native handler"
        );
        assert_eq!(
            native_handler(None, &instruction).map(|handler| handler as usize),
            native,
            "a private primitive executes the native handler"
        );
    }
    #[test]
    fn native_instruction_table_matches_an_ordered_registration_scan() {
        let registrations = registered_native_instruction_registrations();
        for (type_id, _) in &registrations {
            let expected = registrations
                .iter()
                .filter(|(known, _)| known == type_id)
                .find_map(|(_, admission)| *admission);
            let native = NATIVE_INSTRUCTIONS
                .get_type(*type_id)
                .expect("every registered native instruction type is indexed");
            assert_eq!(native.initial_admission, expected);
        }
        let distinct: BTreeSet<_> = registrations.iter().map(|(type_id, _)| *type_id).collect();
        assert_eq!(NATIVE_INSTRUCTIONS.0.len(), distinct.len());
        assert!(
            NATIVE_INSTRUCTIONS
                .get(&InstructionBox::from(CustomInstruction::new(
                    "unregistered"
                )))
                .is_none(),
            "custom instructions have no native handler"
        );
    }
    #[test]
    fn native_instruction_table_keeps_the_first_handler_and_reviewed_disposition() {
        fn unused_handler(
            _: &InstructionBox,
            _: &AccountId,
            _: &mut StateTransaction<'_, '_>,
        ) -> Option<Result<(), Error>> {
            None
        }
        let first = core::any::TypeId::of::<u8>();
        let second = core::any::TypeId::of::<u16>();
        let table = NativeInstructionTable::new([
            NativeRegistration::of::<u8>(unused_handler, None),
            NativeRegistration::of::<u16>(
                unused_handler,
                Some(InitialNativeInstructionAdmission::Closed),
            ),
            NativeRegistration::of::<u8>(
                unused_handler,
                Some(InitialNativeInstructionAdmission::CoreAuthorized),
            ),
            NativeRegistration::of::<u8>(
                unused_handler,
                Some(InitialNativeInstructionAdmission::Closed),
            ),
        ]);
        assert_eq!(table.0.len(), 2);
        assert_eq!(
            table.get_type(first).map(|native| native.initial_admission),
            Some(Some(InitialNativeInstructionAdmission::CoreAuthorized))
        );
        assert_eq!(
            table
                .get_type(second)
                .map(|native| native.initial_admission),
            Some(Some(InitialNativeInstructionAdmission::Closed))
        );
        assert!(table.get_type(core::any::TypeId::of::<u32>()).is_none());
    }
    fn assert_native_registration<T: NativeInstructionRegistered>() {}
    fn assert_reviewed_initial_family(family: &str, expected_closed: &BTreeSet<&str>) {
        let wire_types: BTreeSet<_> = iroha_data_model::isi::registry::default()
            .names()
            .filter(|name| name.starts_with(family))
            .collect();
        let dispatch_types: BTreeSet<_> = registered_native_instruction_type_names()
            .into_iter()
            .filter(|name| name.starts_with(family))
            .collect();
        let dispositions: Vec<_> = registered_native_instruction_initial_dispositions()
            .into_iter()
            .filter(|(name, _)| name.starts_with(family))
            .collect();
        let reviewed_types: BTreeSet<_> = dispositions.iter().map(|(name, _)| *name).collect();
        assert!(
            !wire_types.is_empty(),
            "the canonical reviewed family must be found"
        );
        assert_eq!(
            wire_types, dispatch_types,
            "every wire type needs a native handler"
        );
        assert_eq!(
            dispatch_types, reviewed_types,
            "every reviewed-family handler needs an explicit reviewed Initial disposition"
        );
        assert_eq!(
            dispositions.len(),
            reviewed_types.len(),
            "duplicate disposition"
        );
        let closed_types: BTreeSet<_> = dispositions
            .into_iter()
            .filter_map(|(name, admission)| {
                (admission == InitialNativeInstructionAdmission::Closed).then_some(name)
            })
            .collect();
        assert_eq!(
            &closed_types, expected_closed,
            "closed native operations must not acquire admission"
        );
    }
    fn assert_reviewed_asset_effect_family(
        family: &str,
        expected_count: usize,
        expected_ds_capable: &BTreeSet<&str>,
    ) {
        let wire_types: BTreeSet<_> = iroha_data_model::isi::registry::default()
            .names()
            .filter(|name| name.starts_with(family))
            .collect();
        let effects: Vec<_> = registered_native_instruction_asset_effects()
            .into_iter()
            .filter(|(name, _)| name.starts_with(family))
            .collect();
        let reviewed_types: BTreeSet<_> = effects.iter().map(|(name, _)| *name).collect();
        assert_eq!(
            wire_types.len(),
            expected_count,
            "review the complete family on change"
        );
        assert_eq!(
            wire_types, reviewed_types,
            "every wire type needs an explicit asset-effect audit"
        );
        assert_eq!(
            effects.len(),
            reviewed_types.len(),
            "duplicate asset-effect audit"
        );
        let ds_capable: BTreeSet<_> = effects
            .into_iter()
            .filter_map(|(name, effect)| match effect {
                NativeInstructionAssetEffect::NoNumericAssetEffect => None,
                NativeInstructionAssetEffect::MayAffectNumericAssets => Some(name),
            })
            .collect();
        assert_eq!(
            &ds_capable, expected_ds_capable,
            "authority does not imply balance neutrality"
        );
    }
    #[test]
    fn kagemusha_ledger_has_reviewed_authority_and_numeric_effects() {
        let family = "iroha_data_model::isi::kagemusha_wallet::";
        assert_reviewed_initial_family(family, &(BTreeSet::new()));
        assert_reviewed_asset_effect_family(
            family,
            4,
            &(BTreeSet::from([
                core::any::type_name::<
                    iroha_data_model::isi::kagemusha_wallet::KagemushaWalletLedgerV1,
                >(),
                core::any::type_name::<
                    iroha_data_model::isi::kagemusha_wallet::spartan::UnloadKagemushaSpartanV1,
                >(),
            ])),
        );
    }
    #[test]
    fn typed_kaigi_calls_have_reviewed_authority_and_numeric_effects() {
        use iroha_data_model::isi::kaigi_session::{
            ClaimKaigiUsageV1, FundKaigiUsageV1, RefundKaigiUsageV1,
        };
        let family = "iroha_data_model::isi::kaigi_session::";
        assert_reviewed_initial_family(family, &BTreeSet::new());
        // Only the three deposit steps move money.
        assert_reviewed_asset_effect_family(
            family,
            6,
            &(BTreeSet::from([
                core::any::type_name::<FundKaigiUsageV1>(),
                core::any::type_name::<ClaimKaigiUsageV1>(),
                core::any::type_name::<RefundKaigiUsageV1>(),
            ])),
        );
    }
    #[test]
    fn citizen_referendum_creation_has_reviewed_authority_and_no_numeric_effect() {
        let family = "iroha_data_model::isi::citizen_referendum::";
        assert_reviewed_initial_family(family, &BTreeSet::new());
        assert_reviewed_asset_effect_family(family, 1, &BTreeSet::new());
    }
    #[test]
    fn every_soracloud_wire_instruction_has_a_reviewed_initial_disposition() {
        assert_reviewed_initial_family(
            "iroha_data_model::isi::soracloud::",
            &(BTreeSet::from([
                core::any::type_name::<
                    iroha_data_model::isi::soracloud::RecordSoracloudMailboxMessage,
                >(),
                core::any::type_name::<
                    iroha_data_model::isi::soracloud::ApplySoracloudOrderedMailboxResult,
                >(),
            ])),
        );
    }
    #[test]
    fn every_sccp_wire_instruction_has_a_reviewed_initial_disposition() {
        use iroha_data_model::isi::sccp::{
            FundSccpReconciliationV1, RecordSccpMessage, SettleSccpV1, SubmitSccpInboundMessageV1,
            SubmitSccpOutboundVoidV1,
        };
        let family = "iroha_data_model::isi::sccp::";
        assert_reviewed_initial_family(family, &BTreeSet::new());
        assert_reviewed_asset_effect_family(
            family,
            14,
            &BTreeSet::from([
                core::any::type_name::<iroha_data_model::isi::sccp::RegisterSccpTokenV1>(),
                core::any::type_name::<RecordSccpMessage>(),
                core::any::type_name::<FundSccpReconciliationV1>(),
                core::any::type_name::<SettleSccpV1>(),
                core::any::type_name::<SubmitSccpInboundMessageV1>(),
                core::any::type_name::<SubmitSccpOutboundVoidV1>(),
            ]),
        );
        for instruction in crate::smartcontracts::isi::sccp::test_support::SampleInstructions::all()
        {
            assert_eq!(
                registered_native_instruction_initial_admission(&instruction),
                Some(InitialNativeInstructionAdmission::CoreAuthorized),
                "{instruction:?}"
            );
        }
    }
    #[test]
    fn sccp_rebound_handlers_require_the_complete_accounting_selection() {
        use crate::{
            runtime::catalog::additions::SCCP_RISK,
            smartcontracts::isi::sccp::test_support::{
                SampleInstructions, authority, blank_state, header,
            },
        };
        let state = blank_state();
        crate::runtime::activate_additions_for_testing(&state.world, SCCP_RISK.module).unwrap();
        let mut block = state.block(header(2));
        let mut stx = block.transaction();
        let signer = authority(1);
        let mut rebound = Vec::new();
        for instruction in SampleInstructions::all() {
            let wire = iroha_data_model::isi::instruction_wire_id(&instruction).unwrap();
            if !SCCP_RISK.rebinds.contains(&wire) {
                continue;
            }
            let binding = stx
                .world
                .runtime_selection()
                .bindings
                .iter()
                .find(|binding| binding.wire_id == wire)
                .unwrap();
            let handler = native_handler(Some(binding.implementation), &instruction).unwrap();
            // With a complete selection the typed handler decides the missing route.
            if instruction
                .as_any()
                .is::<iroha_data_model::isi::sccp::RecordSccpMessage>()
            {
                let error = handler(&instruction, &signer, &mut stx)
                    .unwrap()
                    .unwrap_err();
                assert!(
                    error
                        .to_string()
                        .contains("SCCP does not exist on this network")
                );
            }
            rebound.push((instruction, handler));
        }
        assert_eq!(rebound.len(), SCCP_RISK.rebinds.len());
        // Even a previously resolved handler must refuse an incomplete group.
        stx.world
            .runtime_selection
            .get_mut()
            .bindings
            .retain(|binding| binding.wire_id != SCCP_RISK.instructions[0]);
        for (instruction, handler) in rebound {
            let error = handler(&instruction, &signer, &mut stx)
                .unwrap()
                .unwrap_err();
            assert!(
                error
                    .to_string()
                    .contains("SCCP risk accounting is not selected")
            );
        }
    }
    #[test]
    fn every_space_directory_wire_instruction_has_a_reviewed_initial_disposition() {
        assert_reviewed_initial_family(
            "iroha_data_model::isi::space_directory::",
            &(BTreeSet::new()),
        );
    }
    #[test]
    fn every_sorafs_wire_instruction_has_a_reviewed_initial_disposition() {
        assert_reviewed_initial_family(
            "iroha_data_model::isi::sorafs::",
            &(BTreeSet::from([
                core::any::type_name::<iroha_data_model::isi::sorafs::RegisterProviderOwner>(),
                core::any::type_name::<iroha_data_model::isi::sorafs::UnregisterProviderOwner>(),
                core::any::type_name::<
                    iroha_data_model::isi::sorafs::MutateSorafsReleaseManifestAuthority,
                >(),
                core::any::type_name::<iroha_data_model::isi::sorafs::MutateSorafsTopologyAuthority>(
                ),
            ])),
        );
    }
    #[test]
    fn game_and_committee_peer_instructions_have_native_handlers() {
        use iroha_data_model::isi::{game, register::RegisterCommitteePeerWithPop};

        assert_native_registration::<game::RegisterExecutionProofProfileV1>();
        assert_native_registration::<game::VerifyExecutionProofV1>();
        assert_native_registration::<game::SettleGameSessionV1>();
        assert_native_registration::<game::SettleStockSessionV1>();
        assert_native_registration::<game::OpenGameSessionV1>();
        assert_native_registration::<game::JoinGameSessionV1>();
        assert_native_registration::<game::StartGameSessionV1>();
        assert_native_registration::<game::CommitGameCheckpointV1>();
        assert_native_registration::<game::CommitStockCheckpointV1>();
        assert_native_registration::<game::ChallengeGameSessionV1>();
        assert_native_registration::<game::CommitGameInputsV1>();
        assert_native_registration::<game::RevealGameInputsV1>();
        assert_native_registration::<game::AdvanceGameDeadlineV1>();
        assert_native_registration::<game::ExpireGameSessionV1>();
        assert_native_registration::<game::ClaimGamePayoutV1>();
        assert_native_registration::<game::StakeGameItemV1>();
        assert_native_registration::<RegisterCommitteePeerWithPop>();
    }
    #[test]
    fn parliament_lifecycle_and_standalone_ballots_have_native_handlers() {
        use iroha_data_model::isi::governance;

        assert_native_registration::<governance::CreateParliamentGovernanceAttemptV1>();
        assert_native_registration::<governance::SubmitParliamentLifecycleTransitionV1>();
        assert_native_registration::<governance::CastZkBallot>();
        assert_native_registration::<governance::CastPlainBallot>();
        assert_native_registration::<governance::UpdatePlainConviction>();
    }
    #[test]
    fn every_canonical_privacy_instruction_has_a_native_dispatch_impl() {
        use iroha_data_model::isi::privacy;
        assert_native_registration::<privacy::SchedulePrivacyConsensusPolicyUpdateV1>();
        assert_native_registration::<privacy::SchedulePrivacyProtocolLimitsUpdateV1>();
        assert_native_registration::<privacy::PublishPrivacyRootV1>();
        assert_native_registration::<privacy::BootstrapPrivacyOrchardPoolV1>();
        assert_native_registration::<privacy::BootstrapPrivacyIronwoodPoolV1>();
        assert_native_registration::<privacy::BootstrapPrivacyProofManagedPoolV1>();
        assert_native_registration::<privacy::BootstrapPrivacyPgcAccountsV1>();
        assert_native_registration::<privacy::BootstrapPrivacyZkAmsRegistryV1>();
        assert_native_registration::<privacy::RegisterPrivacyZkAcePolicyV1>();
        assert_native_registration::<privacy::RotatePrivacyZkAcePolicyV1>();
        assert_native_registration::<privacy::RevokePrivacyZkAcePolicyV1>();
        assert_native_registration::<privacy::RegisterPrivacyBootleLanternIssuerPolicyV1>();
        assert_native_registration::<privacy::RotatePrivacyBootleLanternIssuerPolicyV1>();
        assert_native_registration::<privacy::RevokePrivacyBootleLanternIssuerPolicyV1>();
        assert_native_registration::<privacy::RegisterPrivacyVegaIssuerV1>();
        assert_native_registration::<privacy::RotatePrivacyVegaIssuerV1>();
        assert_native_registration::<privacy::RevokePrivacyVegaIssuerV1>();
        assert_native_registration::<privacy::RegisterPrivacyZkX509TrustAnchorV1>();
        assert_native_registration::<privacy::RotatePrivacyZkX509TrustAnchorV1>();
        assert_native_registration::<privacy::RevokePrivacyZkX509TrustAnchorV1>();
        assert_native_registration::<privacy::RegisterPrivacyZkX509CertificatePolicyV1>();
        assert_native_registration::<privacy::RotatePrivacyZkX509CertificatePolicyV1>();
        assert_native_registration::<privacy::RevokePrivacyZkX509CertificatePolicyV1>();
        assert_native_registration::<privacy::RegisterPrivacyZkX509CrlV1>();
        assert_native_registration::<privacy::RotatePrivacyZkX509CrlV1>();
        assert_native_registration::<privacy::RevokePrivacyZkX509CrlV1>();
        assert_native_registration::<privacy::SubmitPrivacyZkX509CertificateV1>();
        assert_native_registration::<privacy::SubmitPrivacyProofV1>();
        assert_native_registration::<privacy::SchedulePrivacyIronwoodLimitsUpdateV1>();
        assert_native_registration::<privacy::SubmitPrivacyIronwoodProofV1>();
        assert_reviewed_initial_family("iroha_data_model::isi::privacy::", &(BTreeSet::new()));
        // The two proof submissions, general and Ironwood, move shielded value; every other
        // privacy instruction publishes policy, roots or pool bootstraps and moves no numeric
        // asset.
        assert_reviewed_asset_effect_family(
            "iroha_data_model::isi::privacy::",
            30,
            &(BTreeSet::from([
                core::any::type_name::<privacy::SubmitPrivacyProofV1>(),
                core::any::type_name::<privacy::SubmitPrivacyIronwoodProofV1>(),
            ])),
        );
        // Pool activation and rotation, each also in its padded form, and the three atomic
        // settlement steps.
        assert_reviewed_asset_effect_family(
            "iroha_data_model::isi::private_settlement::",
            7,
            &(BTreeSet::new()),
        );
        assert_reviewed_initial_family(
            "iroha_data_model::isi::private_settlement::",
            &(BTreeSet::new()),
        );
        // The five priced-settlement instructions of the `iroha.private_swap.v1` addition.
        assert_reviewed_asset_effect_family(
            "iroha_data_model::isi::private_swap::",
            5,
            &(BTreeSet::new()),
        );
        assert_reviewed_initial_family("iroha_data_model::isi::private_swap::", &(BTreeSet::new()));
    }
    #[test]
    fn default_instruction_registry_entries_have_core_dispatch_handlers() {
        let registry = iroha_data_model::isi::registry::default();
        let custom_instruction = std::any::type_name::<CustomInstruction>();
        let missing = registry
            .names()
            .filter(|name| *name != custom_instruction)
            .filter(|name| !has_dispatch_handler(name))
            .collect::<BTreeSet<_>>();
        assert!(
            missing.is_empty(),
            "default registry entries missing core dispatch handlers: {missing:?}"
        );
    }
    #[test]
    fn custom_instruction_is_only_default_registry_entry_without_core_dispatch_handler() {
        let registry = iroha_data_model::isi::registry::default();
        let missing = registry
            .names()
            .filter(|name| !has_dispatch_handler(name))
            .collect::<BTreeSet<_>>();
        let expected = BTreeSet::from([std::any::type_name::<CustomInstruction>()]);
        assert_eq!(
            missing, expected,
            "only CustomInstruction should require a custom executor"
        );
    }
    #[test]
    fn custom_instruction_stays_custom_executor_only() {
        let registry = iroha_data_model::isi::registry::default();
        let custom_instruction = std::any::type_name::<CustomInstruction>();
        assert!(
            registry.contains(
                registry
                    .wire_id(custom_instruction)
                    .expect("canonical CustomInstruction wire id")
            ),
            "custom instructions must remain decodable for custom executors"
        );
        assert!(
            !has_dispatch_handler(custom_instruction),
            "custom instructions must not be executable by the default core dispatcher"
        );
    }
    #[test]
    fn direct_grouped_variants_stay_out_of_default_registry_even_with_handlers() {
        let registry = iroha_data_model::isi::registry::default();
        let direct_variants = [
            std::any::type_name::<iroha_data_model::isi::register::RegisterPeerWithPop>(),
            std::any::type_name::<Mint<Quantity, Asset>>(),
            std::any::type_name::<Burn<Quantity, Asset>>(),
            std::any::type_name::<Transfer<Asset, Quantity, Account>>(),
            std::any::type_name::<SetKeyValue<Trigger>>(),
            std::any::type_name::<iroha_data_model::isi::repo::RepoIsi>(),
            std::any::type_name::<iroha_data_model::isi::repo::ReverseRepoIsi>(),
            std::any::type_name::<iroha_data_model::isi::repo::RepoMarginCallIsi>(),
            std::any::type_name::<iroha_data_model::isi::bond::RegisterBond>(),
            std::any::type_name::<iroha_data_model::isi::bond::RecordBondCashflow>(),
            std::any::type_name::<iroha_data_model::isi::bond::FundBondCashflow>(),
            std::any::type_name::<iroha_data_model::isi::bond::ClaimBondCashflow>(),
            std::any::type_name::<iroha_data_model::isi::bond::CloseBondCashflow>(),
            std::any::type_name::<iroha_data_model::isi::bond::CallBond>(),
            std::any::type_name::<iroha_data_model::isi::bond::DeclareBondDefault>(),
            std::any::type_name::<iroha_data_model::isi::bond::ReplaceBondPayingAgent>(),
            std::any::type_name::<iroha_data_model::isi::bond::RetireBondTreasuryUnits>(),
            std::any::type_name::<iroha_data_model::isi::rwa::RegisterRwa>(),
            std::any::type_name::<iroha_data_model::isi::rwa::TransferRwa>(),
            std::any::type_name::<iroha_data_model::isi::rwa::MergeRwas>(),
            std::any::type_name::<iroha_data_model::isi::rwa::RedeemRwa>(),
            std::any::type_name::<iroha_data_model::isi::rwa::FreezeRwa>(),
            std::any::type_name::<iroha_data_model::isi::rwa::UnfreezeRwa>(),
            std::any::type_name::<iroha_data_model::isi::rwa::HoldRwa>(),
            std::any::type_name::<iroha_data_model::isi::settlement::DvpIsi>(),
            std::any::type_name::<iroha_data_model::isi::settlement::SettleAtomic>(),
            std::any::type_name::<iroha_data_model::isi::settlement::PvpIsi>(),
        ];
        for name in direct_variants {
            assert!(
                has_dispatch_handler(name),
                "{name} should remain an internal delegation target"
            );
            assert!(
                !registry.contains(name),
                "{name} is an internal handler target, not a public wire form"
            );
        }
    }
    #[test]
    fn removed_direct_stable_wire_ids_do_not_alias_boxed_dispatch_entries() {
        let registry = iroha_data_model::isi::registry::default();
        let removed_wire_ids = [
            iroha_data_model::isi::repo::RepoIsi::WIRE_ID,
            iroha_data_model::isi::repo::ReverseRepoIsi::WIRE_ID,
            iroha_data_model::isi::repo::RepoMarginCallIsi::WIRE_ID,
            iroha_data_model::isi::settlement::DvpIsi::WIRE_ID,
            iroha_data_model::isi::settlement::SettleAtomic::WIRE_ID,
            iroha_data_model::isi::settlement::PvpIsi::WIRE_ID,
        ];
        for wire_id in removed_wire_ids {
            assert!(
                !registry.contains(wire_id),
                "{wire_id} must not alias any default dispatcher entry"
            );
        }
    }
    #[test]
    fn retired_sns_mutations_have_no_native_dispatch_handler() {
        let registry = iroha_data_model::isi::registry::default();
        let removed_type_names = [
            "iroha_data_model::isi::sns::RegisterSnsName",
            "iroha_data_model::isi::sns::RenewSnsName",
            "iroha_data_model::isi::sns::TransferSnsName",
            "iroha_data_model::isi::sns::UpdateSnsNameControllers",
            "iroha_data_model::isi::sns::FreezeSnsName",
            "iroha_data_model::isi::sns::UnfreezeSnsName",
        ];
        let removed_wire_ids = [
            "iroha.sns.name.register",
            "iroha.sns.name.renew",
            "iroha.sns.name.transfer",
            "iroha.sns.name.controllers.update",
            "iroha.sns.name.freeze",
            "iroha.sns.name.unfreeze",
        ];
        for type_name in removed_type_names {
            assert!(!has_dispatch_handler(type_name));
            assert!(!registry.contains(type_name));
        }
        for wire_id in removed_wire_ids {
            assert!(!registry.contains(wire_id));
        }
    }
}
impl Execute for InstructionBox {
    fn execute(
        self,
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        execute_borrowed_instruction(&self, authority, state_transaction)
    }
}
impl Execute for iroha_data_model::isi::InvalidInstruction {
    fn execute(
        self,
        _authority: &AccountId,
        _state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        Err(Error::from(format!(
            "invalid instruction payload: wire_id={} payload_hash={} message={}",
            self.wire_id,
            hex::encode(self.payload_hash),
            self.message
        )))
    }
}
impl Execute for RegisterBox {
    #[iroha_logger::log(name = "register", skip_all, fields(id))]
    fn execute(
        self,
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        match self {
            Self::Peer(isi) => isi.execute(authority, state_transaction),
            Self::Domain(isi) => isi.execute(authority, state_transaction),
            Self::Account(isi) => isi.execute(authority, state_transaction),
            Self::AssetDefinition(isi) => isi.execute(authority, state_transaction),
            Self::Nft(isi) => isi.execute(authority, state_transaction),
            Self::Role(isi) => isi.execute(authority, state_transaction),
            Self::Trigger(isi) => isi.execute(authority, state_transaction),
        }
    }
}
impl Execute for UnregisterBox {
    #[iroha_logger::log(name = "unregister", skip_all, fields(id))]
    fn execute(
        self,
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        match self {
            Self::Peer(isi) => isi.execute(authority, state_transaction),
            Self::Domain(isi) => isi.execute(authority, state_transaction),
            Self::Account(isi) => isi.execute(authority, state_transaction),
            Self::AssetDefinition(isi) => isi.execute(authority, state_transaction),
            Self::Nft(isi) => isi.execute(authority, state_transaction),
            Self::Role(isi) => isi.execute(authority, state_transaction),
            Self::Trigger(isi) => isi.execute(authority, state_transaction),
        }
    }
}
impl Execute for MintBox {
    #[iroha_logger::log(name = "Mint", skip_all, fields(destination))]
    fn execute(
        self,
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        match self {
            Self::Asset(isi) => isi.execute(authority, state_transaction),
            Self::TriggerRepetitions(isi) => isi.execute(authority, state_transaction),
        }
    }
}
impl Execute for BurnBox {
    #[iroha_logger::log(name = "burn", skip_all, fields(destination))]
    fn execute(
        self,
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        match self {
            Self::Asset(isi) => isi.execute(authority, state_transaction),
            Self::TriggerRepetitions(isi) => isi.execute(authority, state_transaction),
        }
    }
}
impl Execute for TransferBox {
    #[iroha_logger::log(name = "transfer", skip_all, fields(from, to))]
    fn execute(
        self,
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        match self {
            Self::Domain(isi) => isi.execute(authority, state_transaction),
            Self::AssetDefinition(isi) => isi.execute(authority, state_transaction),
            Self::Asset(isi) => isi.execute(authority, state_transaction),
            Self::Nft(isi) => isi.execute(authority, state_transaction),
        }
    }
}
impl Execute for SetKeyValueBox {
    fn execute(
        self,
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        match self {
            Self::Domain(isi) => isi.execute(authority, state_transaction),
            Self::Account(isi) => isi.execute(authority, state_transaction),
            Self::AssetDefinition(isi) => isi.execute(authority, state_transaction),
            Self::Nft(isi) => isi.execute(authority, state_transaction),
            Self::Trigger(isi) => isi.execute(authority, state_transaction),
        }
    }
}
impl Execute for RemoveKeyValueBox {
    fn execute(
        self,
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        match self {
            Self::Domain(isi) => isi.execute(authority, state_transaction),
            Self::Account(isi) => isi.execute(authority, state_transaction),
            Self::AssetDefinition(isi) => isi.execute(authority, state_transaction),
            Self::Nft(isi) => isi.execute(authority, state_transaction),
            Self::Trigger(isi) => isi.execute(authority, state_transaction),
        }
    }
}
impl Execute for iroha_data_model::isi::rwa::RwaInstructionBox {
    fn execute(
        self,
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        match self {
            Self::Register(isi) => isi.execute(authority, state_transaction),
            Self::Transfer(isi) => isi.execute(authority, state_transaction),
            Self::Merge(isi) => isi.execute(authority, state_transaction),
            Self::Redeem(isi) => isi.execute(authority, state_transaction),
            Self::Freeze(isi) => isi.execute(authority, state_transaction),
            Self::Unfreeze(isi) => isi.execute(authority, state_transaction),
            Self::Hold(isi) => isi.execute(authority, state_transaction),
            Self::Release(isi) => isi.execute(authority, state_transaction),
            Self::ForceTransfer(isi) => isi.execute(authority, state_transaction),
            Self::SetControls(isi) => isi.execute(authority, state_transaction),
            Self::SetKeyValue(isi) => isi.execute(authority, state_transaction),
            Self::RemoveKeyValue(isi) => isi.execute(authority, state_transaction),
        }
    }
}
impl Execute for GrantBox {
    #[iroha_logger::log(name = "grant", skip_all, fields(object))]
    fn execute(
        self,
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        match self {
            Self::Permission(sub_isi) => sub_isi.execute(authority, state_transaction),
            Self::Role(sub_isi) => sub_isi.execute(authority, state_transaction),
            Self::RolePermission(sub_isi) => sub_isi.execute(authority, state_transaction),
        }
    }
}
impl Execute for RevokeBox {
    #[iroha_logger::log(name = "revoke", skip_all, fields(object))]
    fn execute(
        self,
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        match self {
            Self::Permission(sub_isi) => sub_isi.execute(authority, state_transaction),
            Self::Role(sub_isi) => sub_isi.execute(authority, state_transaction),
            Self::RolePermission(sub_isi) => sub_isi.execute(authority, state_transaction),
        }
    }
}
pub mod prelude {
    //! Re-export important traits and types for glob import `(::*)`
    pub use super::*;
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        block::ValidBlock,
        kura::Kura,
        query::store::LiveQueryStore,
        state::{State, World},
        tx::AcceptedTransaction,
    };
    use iroha_crypto::{Algorithm, KeyPair};
    use iroha_data_model::{
        events::execute_trigger::ExecuteTriggerEventFilter,
        isi::error::{InstructionExecutionError, InvalidParameterError},
        permission,
    };
    use iroha_executor_data_model::permission::trigger::CanRegisterTrigger;
    use iroha_model_base::domain::DomainId;
    use iroha_model_base::metadata::Metadata;
    use iroha_model_base::name::Name;

    use iroha_test_samples::{
        ALICE_ID, ALICE_KEYPAIR, SAMPLE_GENESIS_ACCOUNT_ID, SAMPLE_GENESIS_ACCOUNT_KEYPAIR,
        gen_account_in,
    };
    use std::sync::Arc;
    use tokio::test;
    /// A random Ed25519 key pair. The test genesis policy admits Ed25519 and Secp256k1 but
    /// not the default ML-DSA, which would refuse every account these fixtures register.
    fn checked_keypair() -> KeyPair {
        KeyPair::try_random_with_algorithm(Algorithm::Ed25519)
            .expect("ISI module fixture key generation should succeed")
    }
    #[test]
    async fn checked_keypair_helper_uses_an_admitted_algorithm() {
        assert_eq!(checked_keypair().algorithm(), Algorithm::Ed25519);
    }
    fn minimal_contract_artifact() -> (
        Vec<u8>,
        iroha_data_model::smart_contract::manifest::ContractManifest,
    ) {
        let meta = ivm::ProgramMetadata {
            version_major: 1,
            version_minor: 1,
            mode: 0,
            max_cycles: 0,
            abi_version: 1,
        };
        let interface = ivm::EmbeddedContractInterfaceV1 {
            events: Vec::new(),
            enum_types: Vec::new(),
            permissions: Vec::new(),
            callables: vec![ivm::call::EmbeddedCallableV1 {
                entry_pc: 0,
                frame_bytes: 0,
                arguments: ivm::call::CallSchemaV1::empty(),
                results: ivm::call::CallSchemaV1::unit(),
            }],
            seiyaku_name: "TestContract".to_owned(),
            compiler_fingerprint: "isi-mod-test".to_owned(),
            abi_hash: ivm::syscalls::compute_abi_hash(ivm::SyscallPolicy::AbiV1),
            features_bitmap: 0,
            access_set_hints: None,
            kotoba: Vec::new(),
            entrypoints: vec![ivm::EmbeddedEntrypointDescriptor {
                name: "main".to_owned(),
                kind: iroha_data_model::smart_contract::manifest::EntryPointKind::View,
                params: Vec::new(),
                argument_schema: None,
                return_type: Some("()".to_owned()),
                return_schema: Some(iroha_data_model::smart_contract::entrypoint::EntrypointValueTypeV1 {
                    nodes: vec![iroha_data_model::smart_contract::entrypoint::EntrypointValueTypeNodeV1::Unit],
                }),
                authorization: iroha_data_model::smart_contract::manifest::EntrypointAuthorizationV1::Anyone,
                read_keys: Vec::new(),
                write_keys: Vec::new(),
                access_hints_complete: None,
                access_hints_skipped: Vec::new(),
                triggers: Vec::new(),
                entry_pc: 0,
            }],
            error_messages: Vec::new(),
            error_types: Vec::new(),
            states: Vec::new(),
        };
        let mut code = Vec::new();
        for instruction in [
            ivm_abi::encoding::wide::encode_store(
                ivm_abi::instruction::wide::memory::STORE64,
                12,
                0,
                0,
            ),
            ivm_abi::encoding::wide::encode_ri(
                ivm_abi::instruction::wide::arithmetic::ADDI,
                10,
                12,
                0,
            ),
            ivm_abi::encoding::wide::encode_ri(
                ivm_abi::instruction::wide::arithmetic::ADDI,
                11,
                0,
                1,
            ),
            ivm_abi::encoding::wide::encode_rr(ivm_abi::instruction::wide::control::JALR, 0, 1, 0),
        ] {
            code.extend_from_slice(&instruction.to_le_bytes());
        }
        let mut artifact = meta.clone().encode();
        artifact.extend_from_slice(&interface.encode_section());
        artifact.extend_from_slice(&code);
        let verified = ivm::verify_contract_artifact_with_declared_profile(&artifact)
            .expect("valid test contract");
        (artifact, verified.manifest)
    }
    fn state_with_test_domains(kura: &Arc<Kura>) -> Result<State> {
        let world = World::with([], [], []);
        // Component registrations use an explicit policy authored before the block snapshot.
        let mut parameters = crate::state::parameter_cell_block_for_testing(&world)
            .expect("funded component parameter fixture");
        crate::state::set_parameter_cell_for_testing(
            &mut parameters,
            crate::sumeragi::test_chain::crypto_fixture_policy().into_parameter()?,
            world.sccp_committee_generations.allocation_budget(),
        )?;
        parameters.commit();
        let query_handle = LiveQueryStore::start_test();
        let state = State::new(world, kura.clone(), query_handle);
        let asset_definition_id =
            iroha_data_model::asset::AssetDefinitionId::derive_from_components(
                DomainId::try_new("wonderland", "universal")?,
                "rose".parse()?,
            );
        let block_header = ValidBlock::new_dummy(checked_keypair().private_key())
            .as_ref()
            .header();
        let mut state_block = state.block(block_header);
        let mut state_transaction = state_block.transaction();
        let wonderland: DomainId = DomainId::try_new("wonderland", "universal")?;
        Register::domain(Domain::new(wonderland.clone()))
            .execute(&SAMPLE_GENESIS_ACCOUNT_ID, &mut state_transaction)?;
        Register::account(Account::new(ALICE_ID.clone()))
            .execute(&SAMPLE_GENESIS_ACCOUNT_ID, &mut state_transaction)?;
        let trigger_perm: permission::Permission = CanRegisterTrigger {
            authority: ALICE_ID.clone(),
        }
        .into();
        Grant::account_permission(trigger_perm, ALICE_ID.clone())
            .execute(&SAMPLE_GENESIS_ACCOUNT_ID, &mut state_transaction)?;
        Register::asset_definition(AssetDefinition::numeric(
            asset_definition_id.clone(),
            "rose".to_owned(),
            iroha_data_model::asset::AssetBalancePolicy::Global,
            None,
        ))
        .execute(&SAMPLE_GENESIS_ACCOUNT_ID, &mut state_transaction)?;
        state_transaction.apply();
        state_block.commit_world_overlay_for_testing().unwrap();
        Ok(state)
    }
    fn authenticated_instruction_state(genesis_instructions: Vec<InstructionBox>) -> State {
        use crate::sumeragi::{
            startup,
            test_chain::{CertifiedTestChain, TestChainConfig},
        };

        let mut config = TestChainConfig::new(World::default(), 0);
        config.genesis_key = SAMPLE_GENESIS_ACCOUNT_KEYPAIR.clone();
        config.genesis_instructions = genesis_instructions;
        let genesis_account = AccountId::new(config.genesis_key.public_key().clone());
        let consensus_mode = config.consensus_mode;
        let prepared = CertifiedTestChain::prepare(config).expect("prepare signed ISI genesis");
        // Before spawning a worker, consume the original unique State and apply
        // its independently validated genesis. Root authority is never copied.
        let state = Arc::try_unwrap(prepared.state)
            .unwrap_or_else(|_| panic!("unpublished ISI State is unique"));
        startup::apply_genesis(
            &state,
            prepared.genesis.block().clone(),
            &genesis_account,
            consensus_mode.into(),
            None,
        )
        .expect("apply signed ISI genesis");
        state
    }
    fn authenticated_state_with_test_domains() -> Result<State> {
        let wonderland = DomainId::try_new("wonderland", "universal")?;
        let asset_definition_id =
            AssetDefinitionId::derive_from_components(wonderland.clone(), "rose".parse()?);
        let trigger_permission: permission::Permission = CanRegisterTrigger {
            authority: ALICE_ID.clone(),
        }
        .into();
        // These are the same original registrations and grant as the direct
        // component helper, now authored in the canonical signed genesis source.
        Ok(authenticated_instruction_state(vec![
            Register::domain(Domain::new(wonderland)).into(),
            Register::account(Account::new(ALICE_ID.clone())).into(),
            Grant::account_permission(trigger_permission, ALICE_ID.clone()).into(),
            Register::asset_definition(AssetDefinition::numeric(
                asset_definition_id,
                "rose".to_owned(),
                iroha_data_model::asset::AssetBalancePolicy::Global,
                None,
            ))
            .into(),
        ]))
    }
    fn ordinary_instruction_header(state: &State) -> BlockHeader {
        BlockHeader::new(
            std::num::NonZeroU64::new(
                u64::try_from(state.committed_height()).expect("ISI fixture height") + 1,
            )
            .expect("ordinary ISI successor"),
            state.view().latest_block_hash(),
            None,
            1_000,
            0,
        )
    }
    #[test]
    async fn authenticated_instruction_fixture_retains_original_registrations_and_root()
    -> Result<()> {
        let state = authenticated_state_with_test_domains()?;
        assert_eq!(state.committed_height(), 1);
        assert_eq!(state.kura().blocks_count(), 1);
        let genesis = state
            .kura()
            .get_block(
                std::num::NonZeroUsize::new(1).unwrap(),
                &state.ivm_execution_budget(),
            )
            .expect("completed original State read")
            .unwrap();
        assert_eq!(
            state.network_id_ref(),
            &NetworkId::from_genesis_hash(genesis.hash())
        );
        let signed =
            iroha_data_model::sumeragi_finality::signed_genesis_consensus_metadata(&genesis)
                .expect("original signed ISI root metadata");
        let view = state.view();
        assert_eq!(
            crate::sumeragi::lanes::routing::committed_root_scope(view.world()),
            Some(signed.sumeragi_context.root_scope)
        );
        assert_eq!(ordinary_instruction_header(&state).height().get(), 2);
        assert_eq!(
            ordinary_instruction_header(&state).prev_block_hash(),
            Some(genesis.hash())
        );
        let wonderland = DomainId::try_new("wonderland", "universal")?;
        assert_eq!(
            view.world.domain(&wonderland)?.owned_by(),
            &*SAMPLE_GENESIS_ACCOUNT_ID
        );
        assert!(view.world.account(&ALICE_ID).is_ok());
        let rose = AssetDefinitionId::derive_from_components(wonderland, "rose".parse()?);
        assert_eq!(
            view.world.asset_definition(&rose)?.owned_by(),
            &*SAMPLE_GENESIS_ACCOUNT_ID
        );
        let trigger_permission: permission::Permission = CanRegisterTrigger {
            authority: ALICE_ID.clone(),
        }
        .into();
        assert!(
            view.world
                .account_permissions
                .get(&ALICE_ID)
                .unwrap()
                .contains(&trigger_permission)
        );
        Ok(())
    }
    #[test]
    async fn the_selection_decides_whether_an_added_instruction_executes() -> Result<()> {
        use crate::runtime::{
            catalog::{
                additions::test_additions::{LOG, LOG_MODULE, LOG_WIRE_ID},
                test_catalog,
            },
            change_set::PublishedDefinitions,
        };
        use iroha_data_model::runtime::lifecycle::RuntimeRejectionV1;
        test_catalog::with_additions(&[LOG], || -> Result<()> {
            let state = authenticated_instruction_state(Vec::new());
            let network = *state.network_id_ref();
            let log = InstructionBox::from(iroha_data_model::isi::Log::new(
                iroha_data_model::level::Level::INFO,
                "added after the baseline".into(),
            ));
            let header = ordinary_instruction_header(&state);
            let height = header.height().get();
            let mut state_block = state.block(header);
            {
                let mut state_transaction = state_block.transaction();
                let err = execute_borrowed_instruction(&log, &ALICE_ID, &mut state_transaction)
                    .expect_err("an addition executes only once a change set activates it");
                assert_eq!(
                    err,
                    InstructionExecutionError::Runtime(RuntimeRejectionV1::DefinitionInactive {
                        wire_id: LOG_WIRE_ID.to_owned(),
                    })
                );
            }
            let catalog = crate::runtime::release_catalog()?;
            let current = state_block.world.runtime_selection.get().clone();
            let change = catalog.activation(
                LOG_MODULE,
                &current,
                &PublishedDefinitions(&state_block.world.runtime_definitions),
                network,
                height,
                [0; 32],
            )?;
            let applied = change.apply(
                &current,
                &PublishedDefinitions(&state_block.world.runtime_definitions),
            )?;
            for (definition, descriptor) in applied.published {
                state_block
                    .world
                    .runtime_definitions
                    .insert(definition, descriptor);
            }
            *state_block.world.runtime_selection.get_mut() = applied.selection;
            let mut state_transaction = state_block.transaction();
            execute_borrowed_instruction(&log, &ALICE_ID, &mut state_transaction)
                .expect("the addition's implementation executes its instruction");
            Ok(())
        })
    }
    #[test]
    async fn default_executor_rejects_invalid_instruction_placeholders() -> Result<()> {
        let state = authenticated_instruction_state(Vec::new());
        let mut state_block = state.block(ordinary_instruction_header(&state));
        let mut state_transaction = state_block.transaction();
        let instruction = InstructionBox::from(iroha_data_model::isi::InvalidInstruction::new(
            "iroha.register",
            [0xAB; 32],
            "malformed boxed payload",
        ));
        let err = execute_borrowed_instruction(&instruction, &ALICE_ID, &mut state_transaction)
            .expect_err("invalid instruction placeholders must fail execution");
        assert!(matches!(
            err,
            InstructionExecutionError::Conversion(message)
                if message.contains("invalid instruction payload")
                    && message.contains("wire_id=iroha.register")
                    && message.contains("malformed boxed payload")
        ));
        Ok(())
    }
    #[test]
    async fn default_executor_rejects_custom_instruction_without_custom_executor() -> Result<()> {
        let state = authenticated_instruction_state(Vec::new());
        let mut state_block = state.block(ordinary_instruction_header(&state));
        let mut state_transaction = state_block.transaction();
        let instruction = InstructionBox::from(CustomInstruction::new("requires custom executor"));
        let err = execute_borrowed_instruction(&instruction, &ALICE_ID, &mut state_transaction)
            .expect_err("custom instructions must not execute through the default dispatcher");
        assert!(matches!(
            err,
            InstructionExecutionError::Conversion(message)
                if message.contains("Custom instructions require an executor upgrade")
        ));
        Ok(())
    }
    #[test]
    async fn nft() -> Result<()> {
        let kura = Kura::blank_kura_for_testing();
        let state = state_with_test_domains(&kura)?;
        let block_header = ValidBlock::new_dummy(checked_keypair().private_key())
            .as_ref()
            .header();
        let mut state_block = state.block(block_header);
        let mut state_transaction = state_block.transaction();
        let account_id = ALICE_ID.clone();
        let nft_id: NftId = "rose$wonderland.universal".parse()?;
        let key = "Bytes".parse::<Name>()?;
        Register::nft(Nft::new(nft_id.clone(), Metadata::default()))
            .execute(&account_id, &mut state_transaction)?;
        SetKeyValue::nft(nft_id.clone(), key.clone(), vec![1_u32, 2_u32, 3_u32])
            .execute(&account_id, &mut state_transaction)?;
        state_transaction.apply();
        state_block.commit_world_overlay_for_testing().unwrap();
        let state_view = state.view();
        let nft = state_view.world.nft(&nft_id)?;
        let value = nft.content.get(&key).cloned();
        assert_eq!(value, Some(vec![1_u32, 2_u32, 3_u32,].into()));
        Ok(())
    }
    #[test]
    async fn account_metadata() -> Result<()> {
        let kura = Kura::blank_kura_for_testing();
        let state = state_with_test_domains(&kura)?;
        let block_header = ValidBlock::new_dummy(checked_keypair().private_key())
            .as_ref()
            .header();
        let mut state_block = state.block(block_header);
        let mut state_transaction = state_block.transaction();
        let account_id = ALICE_ID.clone();
        let key = "Bytes".parse::<Name>()?;
        SetKeyValue::account(account_id.clone(), key.clone(), vec![1_u32, 2_u32, 3_u32])
            .execute(&account_id, &mut state_transaction)?;
        state_transaction.apply();
        state_block.commit_world_overlay_for_testing().unwrap();
        let bytes = state.view().world.map_account(&account_id, |account| {
            account.value().metadata().get(&key).cloned()
        })?;
        assert_eq!(bytes, Some(vec![1_u32, 2_u32, 3_u32,].into()));
        Ok(())
    }
    #[test]
    async fn account_metadata_limit() -> Result<()> {
        use iroha_data_model::{
            parameter::{CustomParameter, CustomParameterId},
            prelude::Parameter,
        };
        use iroha_primitives::json::Json;
        use std::str::FromStr as _;
        let kura = Kura::blank_kura_for_testing();
        let state = state_with_test_domains(&kura)?;
        let block_header = ValidBlock::new_dummy(checked_keypair().private_key())
            .as_ref()
            .header();
        let mut state_block = state.block(block_header);
        let mut state_transaction = state_block.transaction();
        let account_id = ALICE_ID.clone();
        // Set a very small metadata size limit via custom parameter
        let param_id = CustomParameterId::from_str("max_metadata_value_bytes")?;
        let small_limit = 16_u64;
        let set_param = SetParameter::new(Parameter::Custom(CustomParameter::new(
            param_id,
            Json::new(small_limit),
        )));
        set_param.execute(&account_id, &mut state_transaction)?;
        // Attempt to set a metadata value exceeding the limit
        let key = "TooBig".parse::<Name>()?;
        let big = Json::new("X".repeat(32)); // 32 > 16
        let res = SetKeyValue::account(account_id.clone(), key.clone(), big)
            .execute(&account_id, &mut state_transaction);
        assert!(matches!(res, Err(Error::InvalidParameter(_))));
        // Now lower the value and ensure it succeeds
        let ok = Json::new("Y".repeat(8));
        SetKeyValue::account(account_id.clone(), key.clone(), ok)
            .execute(&account_id, &mut state_transaction)?;
        state_transaction.apply();
        state_block.commit_world_overlay_for_testing().unwrap();
        Ok(())
    }
    #[test]
    async fn registration_metadata_values_share_the_set_key_value_limit() -> Result<()> {
        use iroha_data_model::{
            asset::{AssetBalancePolicy, AssetDefinitionId},
            isi::rwa::RegisterRwa,
            parameter::{CustomParameter, CustomParameterId},
            prelude::Parameter,
            rwa::{NewRwa, RwaControlPolicy},
        };
        use iroha_primitives::json::Json;
        use iroha_primitives::numeric::{NumericSpec, Quantity};
        use std::str::FromStr as _;

        fn metadata_with_encoded_size(size: usize) -> Metadata {
            let value = Json::new("X".repeat(size.saturating_sub(2)));
            assert_eq!(
                value.get().len(),
                size,
                "fixture must hit the wire-size boundary"
            );
            let mut metadata = Metadata::default();
            metadata.insert("bounded".parse().expect("metadata key"), value);
            metadata
        }

        fn assert_metadata_limit(error: &Error, entity: &str) {
            assert!(
                matches!(error, Error::InvalidParameter(_)),
                "oversized {entity} registration returned {error:?}"
            );
        }

        let kura = Kura::blank_kura_for_testing();
        let state = state_with_test_domains(&kura)?;
        let block_header = ValidBlock::new_dummy(checked_keypair().private_key())
            .as_ref()
            .header();
        let mut state_block = state.block(block_header);
        let mut state_transaction = state_block.transaction();
        let limit_id = CustomParameterId::from_str("max_metadata_value_bytes")?;
        SetParameter::new(Parameter::Custom(CustomParameter::new(
            limit_id,
            Json::new(16_u64),
        )))
        .execute(&ALICE_ID, &mut state_transaction)?;

        let exact = metadata_with_encoded_size(16);
        let oversized = metadata_with_encoded_size(17);

        let exact_account = AccountId::new(checked_keypair().public_key().clone());
        Register::account(Account::new(exact_account.clone()).with_metadata(exact.clone()))
            .execute(&ALICE_ID, &mut state_transaction)?;
        let oversized_account = AccountId::new(checked_keypair().public_key().clone());
        assert_metadata_limit(
            &(Register::account(
                Account::new(oversized_account.clone()).with_metadata(oversized.clone()),
            )
            .execute(&ALICE_ID, &mut state_transaction)
            .expect_err("oversized account metadata must fail")),
            "account",
        );
        assert!(state_transaction.world.account(&oversized_account).is_err());

        let exact_domain = DomainId::try_new("metadata-exact", "universal")?;
        Register::domain(Domain::new(exact_domain).with_metadata(exact.clone()))
            .execute(&ALICE_ID, &mut state_transaction)?;
        let oversized_domain = DomainId::try_new("metadata-oversized", "universal")?;
        assert_metadata_limit(
            &(Register::domain(
                Domain::new(oversized_domain.clone()).with_metadata(oversized.clone()),
            )
            .execute(&ALICE_ID, &mut state_transaction)
            .expect_err("oversized domain metadata must fail")),
            "domain",
        );
        assert!(state_transaction.world.domain(&oversized_domain).is_err());

        let wonderland = DomainId::try_new("wonderland", "universal")?;
        let exact_definition = AssetDefinitionId::derive_from_components(
            wonderland.clone(),
            "metadata_exact".parse()?,
        );
        Register::asset_definition(
            AssetDefinition::numeric(
                exact_definition,
                "metadata exact",
                AssetBalancePolicy::Global,
                None,
            )
            .with_metadata(exact.clone()),
        )
        .execute(&ALICE_ID, &mut state_transaction)?;
        let oversized_definition = AssetDefinitionId::derive_from_components(
            wonderland.clone(),
            "metadata_oversized".parse()?,
        );
        assert_metadata_limit(
            &(Register::asset_definition(
                AssetDefinition::numeric(
                    oversized_definition.clone(),
                    "metadata oversized",
                    AssetBalancePolicy::Global,
                    None,
                )
                .with_metadata(oversized.clone()),
            )
            .execute(&ALICE_ID, &mut state_transaction)
            .expect_err("oversized asset-definition metadata must fail")),
            "asset definition",
        );
        assert!(
            state_transaction
                .world
                .asset_definition(&oversized_definition)
                .is_err()
        );

        let exact_nft: NftId = "metadata_exact$wonderland.universal".parse()?;
        Register::nft(Nft::new(exact_nft, exact.clone()))
            .execute(&ALICE_ID, &mut state_transaction)?;
        let oversized_nft: NftId = "metadata_oversized$wonderland.universal".parse()?;
        assert_metadata_limit(
            &(Register::nft(Nft::new(oversized_nft.clone(), oversized.clone()))
                .execute(&ALICE_ID, &mut state_transaction)
                .expect_err("oversized NFT metadata must fail")),
            "NFT",
        );
        assert!(state_transaction.world.nft(&oversized_nft).is_err());

        state_transaction.tx_call_hash = Some(iroha_crypto::Hash::new(b"metadata-limit-rwa"));
        RegisterRwa {
            rwa: NewRwa::new(
                wonderland.clone(),
                "1".parse::<Quantity>()?,
                NumericSpec::integer(),
                "metadata-exact".to_owned(),
                None,
                exact,
                Vec::new(),
                RwaControlPolicy::default(),
            ),
        }
        .execute(&ALICE_ID, &mut state_transaction)?;
        let rwa_count = state_transaction.world.rwas.len();
        assert_metadata_limit(
            &(RegisterRwa {
                rwa: NewRwa::new(
                    wonderland,
                    "1".parse::<Quantity>()?,
                    NumericSpec::integer(),
                    "metadata-oversized".to_owned(),
                    None,
                    oversized,
                    Vec::new(),
                    RwaControlPolicy::default(),
                ),
            }
            .execute(&ALICE_ID, &mut state_transaction)
            .expect_err("oversized RWA metadata must fail")),
            "RWA",
        );
        assert_eq!(state_transaction.world.rwas.len(), rwa_count);
        Ok(())
    }
    #[test]
    async fn register_contract_manifest_is_queryable_with_runtime_authority() -> Result<()> {
        use iroha_data_model::{
            isi::smart_contract_code, permission, prelude as dm, query::smart_contract::prelude,
        };

        let manifest_signing = crate::manifest_signing_test_support::ManifestSigningFixture::new();
        let state = authenticated_state_with_test_domains()?;
        let mut state_block = state.block(ordinary_instruction_header(&state));
        let mut stx = state_block.transaction();
        let alice = ALICE_ID.clone();
        let token =
            iroha_executor_data_model::permission::smart_contract::CanManageSmartContractCode;
        let permission: permission::Permission = token.into();
        dm::Grant::account_permission(permission, alice.clone()).execute(&alice, &mut stx)?;
        let (code, manifest) = minimal_contract_artifact();
        let h = manifest.code_hash.expect("manifest code hash");
        smart_contract_code::RegisterSmartContractBytes {
            artifact_id: iroha_data_model::smart_contract::ContractArtifactId::new(
                iroha_model_base::topology::DataSpaceId::UNIVERSAL,
                h,
            ),
            code,
        }
        .execute(&alice, &mut stx)?;
        let manifest = manifest
            .try_signed(
                manifest_signing.context(),
                manifest_signing.max_frame_bytes(),
                &ALICE_KEYPAIR,
            )
            .expect("sign bounded fixture manifest");
        {
            let scoped_manifest = manifest.clone();
            smart_contract_code::RegisterSmartContractCode {
                artifact_id: iroha_data_model::smart_contract::ContractArtifactId::new(
                    iroha_model_base::topology::DataSpaceId::UNIVERSAL,
                    scoped_manifest
                        .code_hash
                        .unwrap_or_else(|| iroha_crypto::Hash::new(b"missing test manifest hash")),
                ),
                manifest: scoped_manifest,
            }
        }
        .execute(&alice, &mut stx)?;
        stx.apply();
        state_block.commit_world_overlay_for_testing().unwrap();
        // Verify it is stored
        let got = state
            .view()
            .world()
            .contract_manifests()
            .get(&iroha_data_model::smart_contract::ContractArtifactId::new(
                iroha_model_base::topology::DataSpaceId::UNIVERSAL,
                h,
            ))
            .cloned();
        assert_eq!(got, Some(manifest.clone()));
        // Verify query returns it
        let q = prelude::FindContractManifestByArtifactId {
            artifact_id: iroha_data_model::smart_contract::ContractArtifactId::new(
                iroha_model_base::topology::DataSpaceId::UNIVERSAL,
                h,
            ),
        };
        let out = <_ as crate::smartcontracts::ValidSingularQuery<_>>::execute(&q, &state.view())?;
        assert_eq!(out, manifest);
        Ok(())
    }
    #[test]
    async fn register_contract_manifest_requires_provenance() -> Result<()> {
        use iroha_crypto::Hash;
        use iroha_data_model::{isi::smart_contract_code, permission, prelude as dm};
        let kura = Kura::blank_kura_for_testing();
        let state = state_with_test_domains(&kura)?;
        let block_header = ValidBlock::new_dummy(checked_keypair().private_key())
            .as_ref()
            .header();
        let mut state_block = state.block(block_header);
        let mut stx = state_block.transaction();
        let alice = ALICE_ID.clone();
        let h = Hash::new(b"dummy_code");
        let (_, mut manifest) = minimal_contract_artifact();
        manifest.code_hash = Some(h);
        manifest.provenance = None;
        let token =
            iroha_executor_data_model::permission::smart_contract::CanManageSmartContractCode;
        let perm: permission::Permission = token.into();
        dm::Grant::account_permission(perm, alice.clone()).execute(&alice, &mut stx)?;
        let err = {
            let scoped_manifest = manifest;
            smart_contract_code::RegisterSmartContractCode {
                artifact_id: iroha_data_model::smart_contract::ContractArtifactId::new(
                    iroha_model_base::topology::DataSpaceId::UNIVERSAL,
                    scoped_manifest
                        .code_hash
                        .unwrap_or_else(|| iroha_crypto::Hash::new(b"missing test manifest hash")),
                ),
                manifest: scoped_manifest,
            }
        }
        .execute(&alice, &mut stx)
        .expect_err("missing provenance must fail");
        match err {
            Error::InvalidParameter(InvalidParameterError::SmartContract(msg)) => {
                assert!(msg.contains("provenance"), "unexpected msg: {msg}");
            }
            other => panic!("unexpected error: {other:?}"),
        }
        Ok(())
    }
    #[test]
    async fn register_contract_manifest_rejects_wrong_signer() -> Result<()> {
        use iroha_crypto::Hash;
        use iroha_data_model::{isi::smart_contract_code, permission, prelude as dm};

        let manifest_signing = crate::manifest_signing_test_support::ManifestSigningFixture::new();
        let kura = Kura::blank_kura_for_testing();
        let state = state_with_test_domains(&kura)?;
        let block_header = ValidBlock::new_dummy(checked_keypair().private_key())
            .as_ref()
            .header();
        let mut state_block = state.block(block_header);
        let mut stx = state_block.transaction();
        let alice = ALICE_ID.clone();
        let h = Hash::new(b"dummy_code");
        let (_, mut manifest) = minimal_contract_artifact();
        manifest.code_hash = Some(h);
        let manifest = manifest
            .try_signed(
                manifest_signing.context(),
                manifest_signing.max_frame_bytes(),
                &checked_keypair(),
            )
            .expect("sign bounded fixture manifest");
        let token =
            iroha_executor_data_model::permission::smart_contract::CanManageSmartContractCode;
        let perm: permission::Permission = token.into();
        dm::Grant::account_permission(perm, alice.clone()).execute(&alice, &mut stx)?;
        let err = {
            let scoped_manifest = manifest;
            smart_contract_code::RegisterSmartContractCode {
                artifact_id: iroha_data_model::smart_contract::ContractArtifactId::new(
                    iroha_model_base::topology::DataSpaceId::UNIVERSAL,
                    scoped_manifest
                        .code_hash
                        .unwrap_or_else(|| iroha_crypto::Hash::new(b"missing test manifest hash")),
                ),
                manifest: scoped_manifest,
            }
        }
        .execute(&alice, &mut stx)
        .expect_err("wrong signer must fail");
        match err {
            Error::InvalidParameter(InvalidParameterError::SmartContract(msg)) => {
                assert!(
                    msg.contains("not authorised"),
                    "unexpected msg for wrong signer: {msg}"
                );
            }
            other => panic!("unexpected error: {other:?}"),
        }
        Ok(())
    }
    #[test]
    async fn burning_trigger_to_zero_removes_it() -> Result<()> {
        let kura = Kura::blank_kura_for_testing();
        let state = state_with_test_domains(&kura)?;
        let block_header = ValidBlock::new_dummy(checked_keypair().private_key())
            .as_ref()
            .header();
        let mut state_block = state.block(block_header);
        let mut state_transaction = state_block.transaction();
        let account_id = ALICE_ID.clone();
        let trigger_id = "will_be_removed".parse::<TriggerId>()?;
        // Register the trigger with Exactly(1) repeats
        let register_trigger = Register::trigger(Trigger::new(
            trigger_id.clone(),
            Action::new(
                Vec::<InstructionBox>::new(),
                Repeats::Exactly(1),
                account_id.clone(),
                ExecuteTriggerEventFilter::new()
                    .for_trigger(trigger_id.clone())
                    .under_authority(account_id.clone()),
            )
            .expect("trigger action fixture satisfies validation invariants"),
        ));
        register_trigger.execute(&account_id, &mut state_transaction)?;
        // Burn 1 repeat to reach zero; the trigger should be removed immediately
        Burn::trigger_repetitions(1, trigger_id.clone())
            .execute(&account_id, &mut state_transaction)?;
        state_transaction.apply();
        state_block.commit_world_overlay_for_testing().unwrap();
        // Verify trigger is no longer active
        let active = state
            .view()
            .world
            .triggers()
            .inspect_by_id(&trigger_id, |_| ())
            .is_some();
        assert!(!active, "trigger should be removed at zero repeats");
        Ok(())
    }
    #[test]
    async fn registering_zero_repeat_trigger_is_rejected() -> Result<()> {
        let kura = Kura::blank_kura_for_testing();
        let state = state_with_test_domains(&kura)?;
        let block_header = ValidBlock::new_dummy(checked_keypair().private_key())
            .as_ref()
            .header();
        let mut state_block = state.block(block_header);
        let mut state_transaction = state_block.transaction();
        let account_id = ALICE_ID.clone();
        let trigger_id = "no_effect".parse::<TriggerId>()?;
        // Attempt to register a trigger with Exactly(0) repeats
        let register_trigger = Register::trigger(Trigger::new(
            trigger_id.clone(),
            Action::new(
                Vec::<InstructionBox>::new(),
                Repeats::Exactly(0),
                account_id.clone(),
                ExecuteTriggerEventFilter::new()
                    .for_trigger(trigger_id.clone())
                    .under_authority(account_id.clone()),
            )
            .expect("trigger action fixture satisfies validation invariants"),
        ));
        let error = register_trigger
            .execute(&account_id, &mut state_transaction)
            .expect_err("a depleted trigger must not be accepted for registration");
        assert!(matches!(
            error,
            InstructionExecutionError::InvalidParameter(
                InvalidParameterError::SmartContract(message)
            ) if message == "trigger repeat count must be greater than zero"
        ));
        state_transaction.apply();
        state_block.commit_world_overlay_for_testing().unwrap();
        // Rejection must leave trigger state unchanged.
        let active = state
            .view()
            .world
            .triggers()
            .inspect_by_id(&trigger_id, |_| ())
            .is_some();
        assert!(!active, "a rejected zero-repeat trigger must not be stored");
        Ok(())
    }
    #[test]
    async fn register_box_trigger_executes() -> Result<()> {
        let kura = Kura::blank_kura_for_testing();
        let state = state_with_test_domains(&kura)?;
        let block_header = ValidBlock::new_dummy(checked_keypair().private_key())
            .as_ref()
            .header();
        let mut state_block = state.block(block_header);
        let mut state_transaction = state_block.transaction();
        let trigger_id = "boxed_trigger".parse::<TriggerId>()?;
        let trigger = Trigger::new(
            trigger_id.clone(),
            Action::new(
                Vec::<InstructionBox>::new(),
                Repeats::Indefinitely,
                ALICE_ID.clone(),
                ExecuteTriggerEventFilter::new()
                    .for_trigger(trigger_id.clone())
                    .under_authority(ALICE_ID.clone()),
            )
            .expect("trigger action fixture satisfies validation invariants"),
        );
        RegisterBox::Trigger(Register::trigger(trigger))
            .execute(&ALICE_ID, &mut state_transaction)?;
        state_transaction.apply();
        state_block.commit_world_overlay_for_testing().unwrap();
        let registered = state
            .view()
            .world
            .triggers()
            .inspect_by_id(&trigger_id, |_| ())
            .is_some();
        assert!(registered, "trigger should be registered via RegisterBox");
        Ok(())
    }
    #[test]
    async fn asset_definition_metadata() -> Result<()> {
        let kura = Kura::blank_kura_for_testing();
        let state = state_with_test_domains(&kura)?;
        let block_header = ValidBlock::new_dummy(checked_keypair().private_key())
            .as_ref()
            .header();
        let mut state_block = state.block(block_header);
        let mut state_transaction = state_block.transaction();
        let definition_id = AssetDefinitionId::derive_from_components(
            DomainId::try_new("wonderland", "universal")?,
            "rose".parse()?,
        );
        let account_id = ALICE_ID.clone();
        let key = "Bytes".parse::<Name>()?;
        SetKeyValue::asset_definition(
            definition_id.clone(),
            key.clone(),
            vec![1_u32, 2_u32, 3_u32],
        )
        .execute(&account_id, &mut state_transaction)?;
        state_transaction.apply();
        state_block.commit_world_overlay_for_testing().unwrap();
        let value = state
            .view()
            .world
            .asset_definition(&definition_id)?
            .metadata()
            .get(&key)
            .cloned();
        assert_eq!(value, Some(vec![1_u32, 2_u32, 3_u32,].into()));
        Ok(())
    }
    #[test]
    async fn instruction_box_handles_asset_metadata() -> Result<()> {
        let state = authenticated_state_with_test_domains()?;
        let mut state_block = state.block(ordinary_instruction_header(&state));
        let mut state_transaction = state_block.transaction_for_fastpq_testing(
            iroha_crypto::Hash::new(b"instruction_box_handles_asset_metadata"),
        );
        let account_id = ALICE_ID.clone();
        let asset_definition_id = AssetDefinitionId::derive_from_components(
            DomainId::try_new("wonderland", "universal")?,
            "rose".parse()?,
        );
        let asset_id = AssetId::new(asset_definition_id, account_id.clone());
        Mint::asset_quantity(1_u32, asset_id.clone())
            .execute(&account_id, &mut state_transaction)?;
        let key = "note".parse::<Name>()?;
        let value = Json::from(norito::json!("demo"));
        InstructionBox::from(SetAssetKeyValue::new(asset_id.clone(), key.clone(), value))
            .execute(&account_id, &mut state_transaction)?;
        InstructionBox::from(RemoveAssetKeyValue::new(asset_id.clone(), key))
            .execute(&account_id, &mut state_transaction)?;
        state_transaction.apply();
        state_block.commit_world_overlay_for_testing().unwrap();
        let view = state.view();
        let metadata = view.world.asset_metadata().get(&asset_id);
        assert!(metadata.is_none(), "asset metadata should be cleared");
        Ok(())
    }
    #[test]
    async fn domain_metadata() -> Result<()> {
        let kura = Kura::blank_kura_for_testing();
        let state = state_with_test_domains(&kura)?;
        let block_header = ValidBlock::new_dummy(checked_keypair().private_key())
            .as_ref()
            .header();
        let mut state_block = state.block(block_header);
        let mut state_transaction = state_block.transaction();
        let domain_id = DomainId::try_new("wonderland", "universal")?;
        let account_id = ALICE_ID.clone();
        let key = "Bytes".parse::<Name>()?;
        SetKeyValue::domain(domain_id.clone(), key.clone(), vec![1_u32, 2_u32, 3_u32])
            .execute(&account_id, &mut state_transaction)?;
        state_transaction.apply();
        state_block.commit_world_overlay_for_testing().unwrap();
        let bytes = state
            .view()
            .world
            .domain(&domain_id)?
            .metadata()
            .get(&key)
            .cloned();
        assert_eq!(bytes, Some(vec![1_u32, 2_u32, 3_u32,].into()));
        Ok(())
    }
    #[test]
    async fn executing_unregistered_trigger_should_return_error() -> Result<()> {
        let kura = Kura::blank_kura_for_testing();
        let state = state_with_test_domains(&kura)?;
        let block_header = ValidBlock::new_dummy(checked_keypair().private_key())
            .as_ref()
            .header();
        let mut state_block = state.block(block_header);
        let mut state_transaction = state_block.transaction();
        let account_id = ALICE_ID.clone();
        let trigger_id = "test_trigger_id".parse()?;
        assert!(matches!(
            ExecuteTrigger::new(trigger_id)
                .execute(&account_id, &mut state_transaction)
                .expect_err("Error expected"),
            Error::Find(_)
        ));
        state_transaction.apply();
        state_block.commit_world_overlay_for_testing().unwrap();
        Ok(())
    }
    #[test]
    async fn unauthorized_trigger_execution_should_return_error() -> Result<()> {
        let kura = Kura::blank_kura_for_testing();
        let state = state_with_test_domains(&kura)?;
        let block_header = ValidBlock::new_dummy(checked_keypair().private_key())
            .as_ref()
            .header();
        let mut state_block = state.block(block_header);
        let mut state_transaction = state_block.transaction_for_callback_testing();
        let account_id = ALICE_ID.clone();
        let (fake_account_id, _fake_account_keypair) = gen_account_in("wonderland");
        let trigger_id = "test_trigger_id".parse::<TriggerId>()?;
        // register fake account
        let register_account = Register::account(Account::new(fake_account_id.clone()));
        register_account.execute(&account_id, &mut state_transaction)?;
        // register the trigger
        let register_trigger = Register::trigger(Trigger::new(
            trigger_id.clone(),
            Action::new(
                Vec::<InstructionBox>::new(),
                Repeats::Indefinitely,
                account_id.clone(),
                ExecuteTriggerEventFilter::new()
                    .for_trigger(trigger_id.clone())
                    .under_authority(account_id.clone()),
            )
            .expect("trigger action fixture satisfies validation invariants"),
        ));
        register_trigger.execute(&account_id, &mut state_transaction)?;
        // execute with the valid account
        ExecuteTrigger::new(trigger_id.clone()).execute(&account_id, &mut state_transaction)?;
        // execute with the fake account
        assert!(matches!(
            ExecuteTrigger::new(trigger_id)
                .execute(&fake_account_id, &mut state_transaction)
                .expect_err("Error expected"),
            Error::InvalidParameter(InvalidParameterError::SmartContract(message))
                if message.contains("trigger cannot be executed manually")
        ));
        state_transaction
            .apply_callback_for_testing()
            .expect("capture successful component callbacks");
        state_block.commit_world_overlay_for_testing().unwrap();
        Ok(())
    }
    #[test]
    async fn time_trigger_with_single_execution_is_not_mintable() -> Result<()> {
        use iroha_data_model::events::time::{ExecutionTime, Schedule, TimeEventFilter};
        let kura = Kura::blank_kura_for_testing();
        let state = state_with_test_domains(&kura)?;
        let block_header = ValidBlock::new_dummy(checked_keypair().private_key())
            .as_ref()
            .header();
        let mut state_block = state.block(block_header);
        let mut state_transaction = state_block.transaction();
        let account_id = ALICE_ID.clone();
        let trigger_id = "single_time".parse::<TriggerId>()?;
        // Schedule with no period (single execution) is not mintable; repeats must be Exactly(1)
        let filter = TimeEventFilter::new(ExecutionTime::Schedule(Schedule {
            start_ms: 0,
            period_ms: None,
        }));
        let bad = Register::trigger(Trigger::new(
            trigger_id.clone(),
            Action::new(
                Vec::<InstructionBox>::new(),
                Repeats::Exactly(2), // invalid for non-mintable filter
                account_id.clone(),
                filter,
            )
            .expect("trigger action fixture satisfies validation invariants"),
        ));
        assert!(matches!(
            bad.execute(&account_id, &mut state_transaction)
                .expect_err("expected error"),
            Error::Math(_)
        ));
        state_transaction.apply();
        state_block.commit_world_overlay_for_testing().unwrap();
        Ok(())
    }
    #[test]
    async fn not_allowed_to_register_genesis_domain_but_genesis_account_can_be_linked() -> Result<()>
    {
        let kura = Kura::blank_kura_for_testing();
        let state = state_with_test_domains(&kura)?;
        let block_header = ValidBlock::new_dummy(checked_keypair().private_key())
            .as_ref()
            .header();
        let mut state_block = state.block(block_header);
        let mut state_transaction = state_block.transaction();
        let account_id = ALICE_ID.clone();
        assert!(matches!(
            Register::domain(Domain::new(DomainId::try_new("genesis", "universal")?))
                .execute(&account_id, &mut state_transaction)
                .expect_err("Error expected"),
            Error::InvariantViolation(_)
        ));
        Register::account(Account::new(SAMPLE_GENESIS_ACCOUNT_ID.clone()))
            .execute(&account_id, &mut state_transaction)?;
        let genesis_account = state_transaction
            .world
            .account(&SAMPLE_GENESIS_ACCOUNT_ID)?;
        assert!(
            genesis_account.id() == &*SAMPLE_GENESIS_ACCOUNT_ID,
            "genesis account should remain canonical after registration"
        );
        state_transaction.apply();
        state_block.commit_world_overlay_for_testing().unwrap();
        Ok(())
    }
    #[test]
    async fn transaction_signed_by_genesis_account_is_statelessly_accepted() -> Result<()> {
        let kura = Kura::blank_kura_for_testing();
        let state = state_with_test_domains(&kura)?;
        let (max_clock_drift, tx_limits) = {
            let state_view = state.world.view();
            let params = state_view.parameters();
            (params.sumeragi().max_clock_drift(), params.transaction())
        };
        let tx = TransactionBuilder::new(
            state.network_id,
            SAMPLE_GENESIS_ACCOUNT_ID.clone(),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(
            Level::INFO,
            "genesis stateless admission".to_owned(),
        )])
        .sign(SAMPLE_GENESIS_ACCOUNT_KEYPAIR.private_key());
        let (_clock, time_source) =
            iroha_primitives::time::TimeSource::new_mock(tx.creation_time());
        assert!(
            AcceptedTransaction::accept_with_time_source(
                tx,
                &state.network_id,
                max_clock_drift,
                tx_limits,
                &iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1::new(vec![
                    iroha_crypto::Algorithm::Ed25519,
                    iroha_crypto::Algorithm::Secp256k1
                ])
                .expect("this stateless fixture explicitly selects Ed25519 and Secp256k1"),
                &time_source,
            )
            .is_ok(),
            "stateless admission should not special-case genesis authority"
        );
        Ok(())
    }
}
