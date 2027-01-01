// Model-owned ordinary storage pairs. Core retains its own field order and admission checks.
use iroha_crypto::{Hash, HashOf, PublicKey};
use iroha_data_model::account::rekey::{AccountAlias, AccountRekeyRecord};
use iroha_data_model::account::signing_key::{
    AccountSigningKeyRecordV1, AccountSigningKeyReservationV1,
};
use iroha_data_model::account::{
    AccountAliasDomain, AccountController, AccountId, AccountRecoveryPolicy,
    AccountRecoveryRequest, AccountValue, OpaqueAccountId,
};
use iroha_data_model::asset::id::AssetId;
use iroha_data_model::asset::{
    AssetDefinition, AssetDefinitionAlias, AssetDefinitionDirectHomeV1, AssetDefinitionId,
    AssetValue,
};
use iroha_data_model::bond::{BondEntitlement, BondEntitlementId, BondRecord};
use iroha_data_model::content::{ContentBundleId, ContentBundleRecord, ContentChunk};
use iroha_data_model::da::pin_intent::DaPinIntentWithLocation;
use iroha_data_model::da::types::StorageTicketId;
use iroha_data_model::domain::Domain;
use iroha_data_model::escrow::{AssetEscrowRecord, AssetEscrowStatus, EscrowId};
use iroha_data_model::execution_proofs::{ExecutionProofProfileV1, ExecutionProofVerificationV1};
use iroha_data_model::game::{GameSessionRecordV1, ReplayGameSessionV1};
use iroha_data_model::game_partition::GamePartitionStateV1;
use iroha_data_model::governance::anonymous_ballot::{
    BallotScopeV1, ParliamentBallotBoardRecordV1, ParliamentCredentialRecordV1,
    RuntimeEnactmentReceiptV1,
};
use iroha_data_model::governance::citizen_referendum::CitizenReferendumV1;
use iroha_data_model::governance::types::{
    AssignmentId, BeaconSessionId, GovernanceAttemptId, TleKeySessionId,
};
use iroha_data_model::identifier::{IdentifierClaimRecord, IdentifierPolicy, IdentifierPolicyId};
use iroha_data_model::isi::settlement::{SettlementId, SettlementReceipt};
use iroha_data_model::kaigi::{
    KaigiId,
    session::{
        KaigiCallV1, KaigiDepositV1, KaigiRosterPageKeyV1, KaigiRosterPageV1, KaigiSeatKeyV1,
        KaigiSeatV1,
    },
};
use iroha_data_model::musubi::{
    ArchiveId, MusubiAliasHistoryEntryV1, MusubiAliasHistoryKeyV1, MusubiAliasNameV1,
    MusubiAliasRecordV1, MusubiArchiveAvailabilityV1, MusubiArchiveLocationKeyV1,
    MusubiArchiveLocationV1, MusubiArchiveRecordV1, MusubiArchiveReverseReferencesV1,
    MusubiGovernanceDecisionConsumptionV1, MusubiInviteIdV1, MusubiMaintainerDirectoryEntryV1,
    MusubiMaintainerDirectoryKeyV1, MusubiMaintainerInvitationV1, MusubiNamespaceBindingV1,
    MusubiNamespaceV1, MusubiOrderedPackageEntryV1, MusubiPackageIdV1, MusubiPackageMemberKeyV1,
    MusubiPackageMemberV1, MusubiPackageMetadataRecordV1, MusubiPackageRecordV1,
    MusubiPackageSelectorV1, MusubiPinLocationReferenceV1, MusubiPinOutboxHighWaterV1,
    MusubiProviderBundleAttestationKeyV1, MusubiProviderBundleAttestationRecordV1,
    MusubiProviderLocationKeyV1, MusubiReleaseIdV1, MusubiReleaseRecordV1,
    MusubiReplicationOrderLocationReferenceV1, MusubiResolverReleaseRowV1,
};
use iroha_data_model::nexus::{
    AxtAnchoredSpendReplayKeyV1, AxtAssetIncarnationV1, AxtHandleBudgetKey, AxtHandleBudgetRecord,
    AxtHandleCounterRecord, AxtHandleReplayKey, AxtPolicyEntry, AxtReplayRecord,
    AxtSourceTransferReplayKeyV1, AxtSourceTransferReplayRecordV1, DomainCommittee,
    DomainEndorsement, DomainEndorsementPolicy, DomainEndorsementRecord, FeeSponsorBudgetCounter,
    FeeSponsorBudgetCounterKey, FeeSponsorEnrollment, FeeSponsorEnrollmentKey, FeeSponsorProgram,
    FeeSponsorProgramId, FeeSponsorProgramRevision, FeeSponsorProgramRevisionKey, FeeSponsorVault,
    FeeSponsorVaultKey, PricedBundleIdV1, PricedBundleStateV1, PrivateSettlementPaddingKeyV1,
    PrivateSettlementPaddingRevisionV1, PrivateSettlementPoolGovernanceProjectionV1,
    PrivateSettlementPoolKeyV1, PrivateSettlementPoolStateV1, PublicLaneStakeShare,
    PublicLaneValidatorRecord, SwapHeadLockV1, SwapPoolIdV1, SwapPoolRecordV1, SwapTransitionKeyV1,
    SwapTransitionRecordV1, UniversalAccountId,
};
use iroha_data_model::nft::{NftId, NftValue};
use iroha_data_model::nft_market::{NftCustodyRecordV1, NftSaleRecordV1};
use iroha_data_model::oracle::{
    DefiOracleAttestation, DefiOracleAttestationKey, OracleDispute, OracleDisputeId,
    OracleProviderKey, OracleProviderStats, TwitterBindingRecord,
};
use iroha_data_model::permission::Permissions;
use iroha_data_model::ram_lfe::{RamLfeProgramId, RamLfeProgramPolicy};
use iroha_data_model::repo::{RepoAgreement, RepoAgreementId};
use iroha_data_model::role::{Role, RoleId, RoleIdWithOwner};
use iroha_data_model::rwa::{RwaId, RwaValue};
use iroha_data_model::smart_contract::{ContractAddress, ContractAlias, ContractArtifactId};
use iroha_data_model::social::{ViralDailyCounter, ViralEscrowRecord};
use iroha_data_model::soracloud::{
    SoraAgentApartmentAuditEventV1, SoraAgentApartmentRecordV1, SoraAppInfraAuditEventV1,
    SoraAppInfraStateV1, SoraDecryptionRequestRecordV1, SoraDeploymentBundleV1,
    SoraHfSharedLeaseAuditEventV1, SoraHfSharedLeaseMemberV1, SoraHfSharedLeasePoolV1,
    SoraHfSourceRecordV1, SoraInrouHostCapabilityRecordV1, SoraInrouReplicaRuntimeStateV1,
    SoraInrouServicePlacementRecordV1, SoraModelArtifactAuditEventV1, SoraModelArtifactRecordV1,
    SoraModelRegistryV1, SoraModelWeightAuditEventV1, SoraModelWeightVersionRecordV1,
    SoraRuntimeReceiptV1, SoraServiceAuditEventV1, SoraServiceDeploymentStateV1,
    SoraServiceMailboxMessageV1, SoraServiceRuntimeStateV1, SoraServiceStateEntryV1,
    SoraTrainingJobAuditEventV1, SoraTrainingJobRecordV1, SoraUploadedModelBundleV1,
};
use iroha_data_model::soradns::{
    DirectoryId, PendingDirectoryDraftV1, ResolverDirectoryRecordV1, ResolverId,
    ResolverRevocationRecordV1,
};
use iroha_data_model::sorafs::capacity::{
    CapacityDeclarationRecord, CapacityDisputeId, CapacityDisputeRecord, CapacityFeeLedgerEntry,
    ProviderId,
};
use iroha_data_model::sorafs::pin_registry::{
    ManifestAliasId, ManifestAliasRecord, ManifestDigest, PinManifestRecord,
    ProviderIngestCompletionAuthorityV1, ReplicationOrderId, ReplicationOrderRecord,
};
use iroha_data_model::sorafs::pricing::ProviderCreditRecord;
use iroha_data_model::soranet::vpn::{VpnAddressSlotV1, VpnLeaseRecordV1};
use iroha_model_base::domain::DomainId;
use iroha_model_base::metadata::Metadata;
use iroha_model_base::name::Name;
use iroha_model_base::peer::PeerId;
use iroha_model_base::state_path::StatePath;
use iroha_model_base::topology::{DataSpaceId, LaneId};
use iroha_primitives::numeric::Quantity;
use std::collections::{BTreeMap, BTreeSet};

world_tables! {
    // Canonical snapshot readers and ordinary writer acquisition.
    [
        domains: (DomainId, Domain),
        accounts: (AccountId, AccountValue),
        account_controllers: (AccountId, AccountController),
        account_aliases: (AccountAlias, AccountId),
        ram_lfe_program_policies: (RamLfeProgramId, RamLfeProgramPolicy),
        identifier_policies: (IdentifierPolicyId, IdentifierPolicy),
        fee_sponsor_programs: (FeeSponsorProgramId, FeeSponsorProgram),
        fee_sponsor_program_revisions: (FeeSponsorProgramRevisionKey, FeeSponsorProgramRevision),
        fee_sponsor_enrollments: (FeeSponsorEnrollmentKey, FeeSponsorEnrollment),
        fee_sponsor_vaults: (FeeSponsorVaultKey, FeeSponsorVault),
        fee_sponsor_budget_counters: (FeeSponsorBudgetCounterKey, FeeSponsorBudgetCounter),
        identifier_claims: (OpaqueAccountId, IdentifierClaimRecord),
        account_rekey_records: (AccountAlias, AccountRekeyRecord),
        account_recovery_policies: (AccountAlias, AccountRecoveryPolicy),
        account_recovery_requests: (AccountAlias, AccountRecoveryRequest),
        asset_definitions: (AssetDefinitionId, AssetDefinition),
        assets: (AssetId, AssetValue),
        asset_metadata: (AssetId, Metadata),
        nfts: (NftId, NftValue),
        rwas: (RwaId, RwaValue),
        roles: (RoleId, Role),
        account_permissions: (AccountId, Permissions),
        account_roles: (RoleIdWithOwner, ()),
        oracle_feeds: (iroha_data_model::oracle::FeedId, iroha_data_model::oracle::FeedConfig),
        oracle_history: (iroha_data_model::oracle::FeedId, Vec<iroha_data_model::events::data::oracle::FeedEventRecord>),
        oracle_provider_stats: (OracleProviderKey, OracleProviderStats),
        oracle_disputes: (OracleDisputeId, OracleDispute),
        oracle_changes: (iroha_data_model::oracle::OracleChangeId, iroha_data_model::oracle::OracleChangeProposal),
        defi_oracle_attestations: (DefiOracleAttestationKey, Vec<DefiOracleAttestation>),
        twitter_bindings: (Hash, TwitterBindingRecord),
        twitter_bindings_by_uaid: (UniversalAccountId, Vec<Hash>),
        viral_daily_counters: (UniversalAccountId, ViralDailyCounter),
        viral_binding_claims: (Hash, u32),
        viral_escrows: (Hash, ViralEscrowRecord),
        viral_bonus_paid: (Hash, bool),
        asset_escrows: (EscrowId, AssetEscrowRecord),
        execution_proof_profiles: (Hash, ExecutionProofProfileV1),
        execution_proof_verifications: (Hash, ExecutionProofVerificationV1),
        game_sessions: (Hash, GameSessionRecordV1),
        replay_game_sessions: (Hash, ReplayGameSessionV1),
        game_partitions: (Hash, GamePartitionStateV1),
        account_signing_keys: (AccountId, AccountSigningKeyRecordV1),
        account_signing_key_reservations: (AccountId, AccountSigningKeyReservationV1),
        private_swap_pools: (SwapPoolIdV1, SwapPoolRecordV1),
        kaigi_calls: (KaigiId, KaigiCallV1),
        kaigi_roster_pages: (KaigiRosterPageKeyV1, KaigiRosterPageV1),
        kaigi_seats: (KaigiSeatKeyV1, KaigiSeatV1),
        kaigi_deposits: (KaigiSeatKeyV1, KaigiDepositV1),
        citizen_referenda: (String, CitizenReferendumV1),
        citizen_referendum_proposers: (AccountId, String),
        economic_records: (String, Vec<u8>),
        sccp_risk: (u64, iroha_data_model::sccp::risk::SccpRiskV1),
        sccp_release_at: (String, u64),
        sccp_tokens: (AssetDefinitionId, iroha_data_model::sccp::registry::SccpTokenRegistrationV1),
        priced_settlement_bundles: (PricedBundleIdV1, PricedBundleStateV1),
        private_swap_head_locks: (SwapPoolIdV1, SwapHeadLockV1),
        private_settlement_padding: (PrivateSettlementPaddingKeyV1, PrivateSettlementPaddingRevisionV1),
        private_swap_transitions: (SwapTransitionKeyV1, SwapTransitionRecordV1),
        runtime_obligations: (iroha_data_model::runtime::obligation::ObligationId, iroha_data_model::runtime::obligation::ObligationRecordV1),
        runtime_deferred_consents: (iroha_data_model::runtime::deferred::DeferredConsentKeyV1, iroha_data_model::runtime::deferred::DeferredConsentRecordV1),
        runtime_amx_captures: (iroha_data_model::runtime::obligation::ObligationId, iroha_data_model::runtime::native_amx::NativeAmxCaptureV1),
        runtime_game_transfers: (iroha_crypto::Hash, iroha_data_model::runtime::native_game::NativeGameTransferV1),
        c10_contract_manifests: (iroha_data_model::smart_contract::ContractArtifactId, iroha_data_model::ivm_c10::ContractManifestC10V1),
        c10_contract_profiles: (iroha_data_model::smart_contract::ContractArtifactId, iroha_data_model::runtime::definition::DefinitionId),
        c10_triggers: (iroha_data_model::trigger::TriggerId, iroha_data_model::ivm_c10::StoredC10TriggerV1),
        kagemusha_spartan_programs: ([u8; 32], iroha_data_model::isi::kagemusha_wallet::spartan::InstallKagemushaSpartanProgramsV1),
        runtime_retirements: (iroha_data_model::runtime::definition::DefinitionId, iroha_data_model::runtime::retirement::RuntimeRetirementStateV1),
        runtime_escrow_captures: (EscrowId, iroha_data_model::runtime::native_escrow::NativeEscrowCaptureV1),
        runtime_migrations: (iroha_data_model::runtime::definition::DefinitionId, iroha_data_model::runtime::obligation::MigrationRecordV1),
        runtime_boundaries: (u64, iroha_data_model::runtime::checkpoint::RuntimeBoundaryV1),
        parliament_anonymous_registrations: (AssignmentId, ParliamentCredentialRecordV1),
        parliament_anonymous_boards: (BallotScopeV1, ParliamentBallotBoardRecordV1),
        parliament_anonymous_due: (GovernanceAttemptId, Vec<BallotScopeV1>),
        parliament_anonymous_runtime_enactments: (GovernanceAttemptId, RuntimeEnactmentReceiptV1),
        nft_sale_offers: (Hash, NftSaleRecordV1),
        nft_custody_records: (AccountId, NftCustodyRecordV1),
        vpn_leases: ([u8; 32], VpnLeaseRecordV1),
        axt_policies: (DataSpaceId, AxtPolicyEntry),
        axt_handle_counters: (DataSpaceId, AxtHandleCounterRecord),
        axt_asset_incarnations: (AssetDefinitionId, AxtAssetIncarnationV1),
        asset_definition_direct_homes: (AssetDefinitionId, AssetDefinitionDirectHomeV1),
        axt_replay_ledger: (AxtHandleReplayKey, AxtReplayRecord),
        axt_spend_nonce_ledger: (AxtAnchoredSpendReplayKeyV1, u64),
        axt_source_transfer_replay_ledger: (AxtSourceTransferReplayKeyV1, AxtSourceTransferReplayRecordV1),
        axt_handle_budget_ledger: (AxtHandleBudgetKey, AxtHandleBudgetRecord),
        tx_sequences: (AccountId, u64),
        verifying_keys: (iroha_data_model::proof::VerifyingKeyId, iroha_data_model::proof::VerifyingKeyRecord),
        verifying_keys_by_circuit: ((String, u32), iroha_data_model::proof::VerifyingKeyId),
        consensus_keys: (iroha_data_model::consensus::ConsensusKeyId, iroha_data_model::consensus::ConsensusKeyRecord),
        consensus_keys_by_pk: (String, Vec<iroha_data_model::consensus::ConsensusKeyId>),
        domain_committees: (String, DomainCommittee),
        domain_endorsement_policies: (DomainId, DomainEndorsementPolicy),
        domain_endorsements: (HashOf<DomainEndorsement>, DomainEndorsementRecord),
        domain_endorsements_by_domain: (DomainId, Vec<HashOf<DomainEndorsement>>),
        pedersen_params: (iroha_data_model::confidential::ConfidentialParamsId, iroha_data_model::confidential::PedersenParams),
        poseidon_params: (iroha_data_model::confidential::ConfidentialParamsId, iroha_data_model::confidential::PoseidonParams),
        runtime_change_sets: (iroha_data_model::runtime::lifecycle::ChangeSetId, iroha_data_model::runtime::lifecycle::ChangeSetRecordV1),
        runtime_containments: ([u8; 32], iroha_data_model::runtime::lifecycle::ContainmentRecordV1),
        runtime_definitions: (iroha_data_model::runtime::definition::DefinitionId, iroha_data_model::runtime::definition::DefinitionDescriptorV1),
        privacy_protocol_policies: (iroha_data_model::privacy::PrivacyProtocolPolicyKeyV1, iroha_data_model::privacy::PrivacyProtocolPolicyV1),
        kagemusha_wallet_ledger: (iroha_data_model::kagemusha::KagemushaWalletLedgerKeyV1, Vec<u8>),
        private_settlement_governance: (PrivateSettlementPoolKeyV1, PrivateSettlementPoolGovernanceProjectionV1),
        private_settlement_pools: (PrivateSettlementPoolKeyV1, PrivateSettlementPoolStateV1),
        private_settlement_receipts: (Hash, iroha_data_model::nexus::PrivateSettlementReceiptV1),
        private_settlement_aborts: (Hash, iroha_data_model::nexus::PrivateSettlementAbortReceiptV1),
        proofs: (iroha_data_model::proof::ProofId, iroha_data_model::proof::ProofRecord),
        proof_tags: (iroha_data_model::proof::ProofId, Vec<[u8; 4]>),
        contract_manifests: (ContractArtifactId, iroha_data_model::smart_contract::manifest::ContractManifest),
        contract_code: (ContractArtifactId, Vec<u8>),
        contract_instances: (iroha_data_model::smart_contract::ContractAddress, iroha_crypto::Hash),
        smart_contract_state: (StatePath, Vec<u8>),
        musubi_namespace_bindings: (MusubiNamespaceV1, MusubiNamespaceBindingV1),
        musubi_domain_ownership_generations: (DomainId, u64),
        musubi_packages: (MusubiPackageIdV1, MusubiPackageRecordV1),
        musubi_package_metadata: (MusubiPackageIdV1, MusubiPackageMetadataRecordV1),
        musubi_package_members: (MusubiPackageMemberKeyV1, MusubiPackageMemberV1),
        musubi_package_invitations: (MusubiInviteIdV1, MusubiMaintainerInvitationV1),
        musubi_maintainer_directory: (MusubiMaintainerDirectoryKeyV1, MusubiMaintainerDirectoryEntryV1),
        musubi_releases: (MusubiReleaseIdV1, MusubiReleaseRecordV1),
        musubi_archives: (ArchiveId, MusubiArchiveRecordV1),
        musubi_pin_outbox_high_waters: (AccountId, MusubiPinOutboxHighWaterV1),
        musubi_provider_bundle_attestations: (MusubiProviderBundleAttestationKeyV1, MusubiProviderBundleAttestationRecordV1),
        musubi_archive_locations: (MusubiArchiveLocationKeyV1, MusubiArchiveLocationV1),
        musubi_locations_by_pin: (ManifestDigest, MusubiPinLocationReferenceV1),
        musubi_locations_by_replication_order: (ReplicationOrderId, MusubiReplicationOrderLocationReferenceV1),
        musubi_locations_by_provider: (MusubiProviderLocationKeyV1, ()),
        musubi_archive_availability: (ArchiveId, MusubiArchiveAvailabilityV1),
        musubi_archive_reverse_references: (ArchiveId, MusubiArchiveReverseReferencesV1),
        musubi_resolver_index: (MusubiReleaseIdV1, MusubiResolverReleaseRowV1),
        musubi_public_directory: (MusubiPackageSelectorV1, MusubiOrderedPackageEntryV1),
        musubi_aliases: (MusubiAliasNameV1, MusubiAliasRecordV1),
        musubi_alias_history: (MusubiAliasHistoryKeyV1, MusubiAliasHistoryEntryV1),
        musubi_governance_decisions: ([u8; 32], MusubiGovernanceDecisionConsumptionV1),
        soracloud_service_revisions: ((String, String), SoraDeploymentBundleV1),
        soracloud_service_deployments: (Name, SoraServiceDeploymentStateV1),
        soracloud_app_infra_states: (Name, SoraAppInfraStateV1),
        soracloud_service_runtime: (Name, SoraServiceRuntimeStateV1),
        soracloud_inrou_replica_runtime: ((String, String, String), SoraInrouReplicaRuntimeStateV1),
        soracloud_service_audit_events: (u64, SoraServiceAuditEventV1),
        soracloud_app_infra_audit_events: (u64, SoraAppInfraAuditEventV1),
        soracloud_service_state_entries: ((String, String, String), SoraServiceStateEntryV1),
        soracloud_decryption_request_records: ((String, String), SoraDecryptionRequestRecordV1),
        soracloud_agent_apartments: (String, SoraAgentApartmentRecordV1),
        soracloud_agent_apartment_audit_events: (u64, SoraAgentApartmentAuditEventV1),
        soracloud_training_jobs: ((String, String), SoraTrainingJobRecordV1),
        soracloud_training_job_audit_events: (u64, SoraTrainingJobAuditEventV1),
        soracloud_model_registries: ((String, String), SoraModelRegistryV1),
        soracloud_model_weight_versions: ((String, String, String), SoraModelWeightVersionRecordV1),
        soracloud_model_weight_audit_events: (u64, SoraModelWeightAuditEventV1),
        soracloud_model_artifacts: ((String, String), SoraModelArtifactRecordV1),
        soracloud_model_artifact_audit_events: (u64, SoraModelArtifactAuditEventV1),
        soracloud_uploaded_model_bundles: ((String, String, String), SoraUploadedModelBundleV1),
        soracloud_inrou_host_capabilities: (AccountId, SoraInrouHostCapabilityRecordV1),
        soracloud_hf_sources: (Hash, SoraHfSourceRecordV1),
        soracloud_hf_shared_lease_pools: (Hash, SoraHfSharedLeasePoolV1),
        soracloud_hf_shared_lease_members: ((String, String), SoraHfSharedLeaseMemberV1),
        soracloud_hf_shared_lease_audit_events: (u64, SoraHfSharedLeaseAuditEventV1),
        soracloud_inrou_service_placements: ((String, String), SoraInrouServicePlacementRecordV1),
        soracloud_mailbox_messages: (Hash, SoraServiceMailboxMessageV1),
        soracloud_runtime_receipts: (Hash, SoraRuntimeReceiptV1),
        capacity_declarations: (ProviderId, CapacityDeclarationRecord),
        provider_owners: (ProviderId, AccountId),
        provider_ingest_completion_authorities: (ProviderId, ProviderIngestCompletionAuthorityV1),
        da_pin_intents_by_ticket: (StorageTicketId, DaPinIntentWithLocation),
        da_pin_intents_by_alias: (String, StorageTicketId),
        da_pin_intents_by_manifest: (ManifestDigest, StorageTicketId),
        da_pin_intents_by_lane_epoch: ((LaneId, u64, u64), StorageTicketId),
        pin_manifests: (ManifestDigest, PinManifestRecord),
        manifest_aliases: (ManifestAliasId, ManifestAliasRecord),
        replication_orders: (ReplicationOrderId, ReplicationOrderRecord),
        content_bundles: (ContentBundleId, ContentBundleRecord),
        content_chunks: ([u8; 32], ContentChunk),
        repo_agreements: (RepoAgreementId, RepoAgreement),
        settlement_receipts: (SettlementId, SettlementReceipt),
        bonds: (AssetDefinitionId, BondRecord),
        bond_entitlements: (BondEntitlementId, BondEntitlement),
        ministry_agenda_proposals: (String, iroha_data_model::ministry::AgendaProposalRecordV1),
        tle_key_session_rosters: (TleKeySessionId, Vec<PeerId>),
        tle_active_key_session: (u64, TleKeySessionId),
        validator_committee_transitions: (u64, iroha_data_model::nexus::ValidatorCommitteeTransitionV1),
        global_beacon_active_session: (u64, [u8; 32]),
        global_beacon_pulses: ([u8; 32], iroha_data_model::consensus::FinalizedGlobalThresholdBeaconPulseV1),
    ]
    // Derived or custom-restored tables with ordinary writer acquisition.
    [
        domains_by_owner: ((AccountId, DomainId), ()),
        kaigi_relay_registry: (AccountId, DomainId),
        kaigi_account_dependencies: ((AccountId, (u8, DomainId, Name)), ()),
        uaid_accounts: (UniversalAccountId, AccountId),
        account_aliases_by_account: (AccountId, BTreeSet<AccountAlias>),
        account_scope_accounts: (((DataSpaceId, AccountAliasDomain), AccountId), ()),
        account_scope_account_counts: ((DataSpaceId, AccountAliasDomain), u64),
        opaque_uaids: (OpaqueAccountId, UniversalAccountId),
        fee_sponsor_activation_index: ((u64, FeeSponsorProgramId), ()),
        asset_definition_aliases: (AssetDefinitionAlias, AssetDefinitionId),
        contract_aliases: (ContractAlias, ContractAddress),
        asset_definition_domains: (AssetDefinitionId, DomainId),
        domain_asset_definitions: ((DomainId, AssetDefinitionId), ()),
        asset_definitions_by_owner: ((AccountId, AssetDefinitionId), ()),
        asset_definition_holders: ((AssetDefinitionId, AccountId), ()),
        asset_definition_assets: ((AssetDefinitionId, AssetId), ()),
        asset_definition_asset_counts: (AssetDefinitionId, u64),
        assets_by_domain: ((DomainId, AssetId), ()),
        nfts_by_owner: ((AccountId, NftId), ()),
        nfts_by_domain: ((DomainId, NftId), ()),
        rwas_by_owner: ((AccountId, RwaId), ()),
        rwas_by_status: ((Option<Name>, RwaId), ()),
        rwas_by_frozen: ((bool, RwaId), ()),
        asset_escrows_by_seller: ((AccountId, EscrowId), ()),
        asset_escrows_by_status: ((AssetEscrowStatus, EscrowId), ()),
        c10_trigger_candidates: (iroha_data_model::trigger::TriggerId, iroha_data_model::events::TriggeringEventType),
        nft_custody_by_nft: (NftId, AccountId),
        nft_custody_owner_refs: (AccountId, u32),
        nft_custody_domain_refs: (DomainId, u32),
        game_custody_by_account: (AccountId, Hash),
        game_asset_references: (AssetDefinitionId, u32),
        vpn_active_lease_by_account: (AccountId, [u8; 32]),
        vpn_active_lease_by_address_slot: (VpnAddressSlotV1, [u8; 32]),
        vpn_settled_leases_by_account: (AccountId, BTreeSet<(u64, [u8; 32])>),
        private_settlement_lock_counts: (Hash, usize),
        private_settlement_lock_expiries: ((u64, Hash), ()),
        proofs_by_status: (( iroha_data_model::proof::ProofStatus, iroha_data_model::proof::ProofId, ), ()),
        proofs_by_tag: (([u8; 4], iroha_data_model::proof::ProofId), ()),
        contract_subject_addresses: (AccountId, iroha_data_model::smart_contract::ContractAddress),
        capacity_fee_ledger: (ProviderId, CapacityFeeLedgerEntry),
        capacity_disputes: (CapacityDisputeId, CapacityDisputeRecord),
        provider_credit_ledger: (ProviderId, ProviderCreditRecord),
        soradns_directory_records: (DirectoryId, ResolverDirectoryRecordV1),
        soradns_directory_pending: (DirectoryId, PendingDirectoryDraftV1),
        soradns_directory_prev_of: (DirectoryId, DirectoryId),
        soradns_directory_revocations: (ResolverId, ResolverRevocationRecordV1),
        soradns_release_signers: (PublicKey, ()),
        repo_agreements_by_initiator: ((AccountId, RepoAgreementId), ()),
        bond_vaults: (AccountId, AssetDefinitionId),
        public_lane_validators: ((LaneId, AccountId), PublicLaneValidatorRecord),
        public_lane_stake_shares: ((LaneId, AccountId, AccountId), PublicLaneStakeShare),
        public_lane_stake_custody: ((LaneId, AccountId), (AssetId, Quantity)),
        public_lane_stake_reserves: (AssetId, Quantity),
        confidential_policy_transition_index: ((u64, AssetDefinitionId), ()),
        confidential_policy_transition_counts: (u64, u32),
        governance_lock_expiry_index: (u64, BTreeSet<(String, iroha_data_model::account::AccountId)>),
        validation_fee_proposal_index: ((u64, [u8; 32]), ()),
        parliament_required_beacon_pulse_slots: ((BeaconSessionId, u64), BTreeSet<GovernanceAttemptId>),
        parliament_certified_enactments: (u64, BTreeSet<GovernanceAttemptId>),
        parliament_tle_key_session_retention_deadlines: (TleKeySessionId, BTreeMap<u64, BTreeSet<GovernanceAttemptId>>),
        tle_key_session_selection_intervals: (u64, (u64, TleKeySessionId)),
        global_beacon_pulse_slots: ((BeaconSessionId, u64), [u8; 32]),
        sccp_destination_pending_generations: (u64, ()),
        sccp_block_leaves: ((u64, u32), iroha_data_model::sccp::control::SccpLeafRefV1),
        sccp_block_commitments: (u64, iroha_data_model::sccp::commitment::SccpBlockCommitmentV1),
        sccp_history_leaves: (u64, (u64, [u8; 32])),
        sccp_outbound_messages: ([u8; 32], iroha_data_model::sccp::outbound::SccpOutboundMessageRecordV1),
        sccp_outbound_by_nonce: ((iroha_data_model::bridge::SccpNetworkV1, u32, u64), [u8; 32]),
        sccp_control_messages: ((iroha_data_model::bridge::SccpNetworkV1, u32, u64), iroha_data_model::sccp::control::SccpControlRecordV1),
        sccp_fast_pause_suspended_until_ms: (iroha_data_model::bridge::SccpNetworkV1, u64),
        sccp_routes: (iroha_data_model::bridge::SccpNetworkV1, iroha_data_model::sccp::registry::SccpRouteV1),
        sccp_destination_words: ([u8; 32], (iroha_data_model::bridge::SccpNetworkV1, u32)),
        sccp_governance_revisions: (iroha_data_model::sccp::governance::SccpGovernanceSubjectV1, u64),
        sccp_inbound_messages: ([u8; 32], iroha_data_model::sccp::inbound::SccpInboundRecordV1),
        sccp_pending_counts: ((iroha_data_model::bridge::SccpNetworkV1, u32), (u64, u64)),
        sccp_light_clients: (iroha_data_model::bridge::SccpNetworkV1, iroha_data_model::sccp::light_client::SccpLightClientV1),
        sccp_light_client_checkpoints: ((iroha_data_model::bridge::SccpNetworkV1, u64), iroha_data_model::sccp::light_client::SccpLcCheckpointV1),
        sccp_light_client_stride_index: ((iroha_data_model::bridge::SccpNetworkV1, u64), u64),
        sccp_light_client_profiles: ((iroha_data_model::bridge::SccpNetworkV1, u32), iroha_data_model::sccp::light_client::SccpLcProfileActivationV1),
    ]
    // Additional fields sharing the exact key and value of an entry above.
    [
        account_rekey_records_by_account, // account_aliases_by_account
        asset_definition_nonzero_holders, // asset_definition_holders
        asset_escrows_by_buyer, // asset_escrows_by_seller
        game_account_references, // nft_custody_owner_refs
        soradns_directory_history, // global_beacon_active_session
        repo_agreements_by_counterparty, // repo_agreements_by_initiator
        repo_agreements_by_custodian, // repo_agreements_by_initiator
    ]
}
