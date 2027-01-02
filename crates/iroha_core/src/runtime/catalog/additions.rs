//! What this release adds after its frozen baseline (`specs/live_runtime_upgrades.md` §3.1, §4).
//!
//! A running network that installed the baseline executes it unchanged forever, so a release that
//! adds an instruction or a World field declares it here instead of letting it join the baseline;
//! the pinned baseline inventory (`specs/runtime_baseline_catalog.json`) fails otherwise. Each
//! addition is one native implementation module:
//!
//! - every instruction it adds becomes a new interface it answers. Its wire ID is registered
//!   tolerantly (`built_in_wire_id!(T => "id", tolerant)`), so a frame the decoder refuses stays
//!   an opaque envelope, exactly as on a release without the addition (§5.2);
//! - every earlier wire ID it rebinds (a fix within that interface's contract, §4) is answered by
//!   its own handler, registered beside the native instruction table;
//! - every World field it adds becomes a new storage definition: a table starts empty, and a cell
//!   starts at the canonical value its [`CellAddition::initial`] encodes.
//!
//! The catalog publishes these definitions without installing or activating any of them. A
//! governed change set does that ([`super::ReleaseCatalog::activation`]): until it activates, a
//! node of this release executes exactly what a node of the previous release executes, and the
//! fields stay empty, uncommitted and out of snapshots.
//!
//! Like the baseline bundle, an addition declares a conservative superset of dependencies: every
//! storage definition and interface of the baseline and of the additions before it. Additions are
//! therefore activated in declaration order, except the explicitly independent additions (the
//! repair, authority, restricted-read, anonymous Parliament, runtime lifecycle, multisig
//! registration, Kaigi session, NPoS election, Inrou watermark, application poll, citizen referendum and
//! staking commission additions)
//! whose dependencies are exactly the baseline. Published dependency
//! descriptors never change after a selection contains them.

use crate::state::WorldTransaction;
use iroha_data_model::isi::private_settlement::{
    ActivatePaddedPrivateSettlementPoolV1, ActivatePrivateSettlementPoolV1,
    RotatePaddedPrivateSettlementPoolPolicyV1, RotatePrivateSettlementPoolPolicyV1,
};

/// One native implementation a release adds after the frozen baseline.
#[derive(Clone, Copy, Debug)]
pub struct Addition {
    /// Native module of the implementation; unique in the release.
    pub(crate) module: &'static str,
    /// Wire IDs of the instructions it adds, each a new interface.
    pub(crate) instructions: &'static [&'static str],
    /// Wire IDs of earlier interfaces it rebinds to its own handlers.
    pub(crate) rebinds: &'static [&'static str],
    /// The canonical World fields it adds.
    pub(crate) storage: &'static [StorageAddition],
}

/// One canonical World field an addition adds.
#[derive(Clone, Copy, Debug)]
pub enum StorageAddition {
    /// A table, installed empty: its registry identity.
    Table(&'static str),
    /// A cell, installed at its initial value.
    Cell(CellAddition),
}

impl StorageAddition {
    /// Registry identity of the World field.
    pub(crate) const fn field(&self) -> &'static str {
        match self {
            Self::Table(field) => field,
            Self::Cell(cell) => cell.field,
        }
    }
}

/// A World cell an addition adds, with the value its installation writes.
#[derive(Clone, Copy, Debug)]
pub struct CellAddition {
    /// Registry identity of the World field.
    pub(crate) field: &'static str,
    /// Canonical Norito bytes of the initial value, published in the storage definition.
    pub(crate) initial: fn() -> Result<Vec<u8>, String>,
    /// Decode the published initial bytes into the typed cell and write them.
    pub(crate) install: CellInstaller,
}

/// Writes a cell's published initial bytes into the World when its storage is installed.
pub type CellInstaller = fn(&mut WorldTransaction<'_, '_>, &[u8]) -> Result<(), String>;

/// What this release adds after its frozen baseline, in activation order.
///
/// A World field an addition adds is a top-level World member or a member of a nested owner
/// whose snapshot reader applies the selection: snapshots leave it out, and a restore reads it
/// empty, until a change set installs its storage
/// ([`crate::runtime::uninstalled_world_members`]).
pub const ADDITIONS: &[Addition] = &[
    ENDORSED_RUNTIME_UPGRADE_PROPOSAL,
    GAME_PARTITIONS,
    // Keep account signing keys independent of the Taira-only repair boundary.
    ACCOUNT_SIGNING_KEYS,
    SORAFS_REPAIR,
    SORAFS_AUTHORITY,
    RESTRICTED_DATASPACE_READ,
    // Independent of every addition before it, like the three above.
    PARLIAMENT_ANONYMOUS,
    // These independent additions are excluded from the ordered dependency chain.
    // Later additions must explicitly compose with their selected services and tables.
    RUNTIME_LIFECYCLE,
    DEFERRED_CONSENT,
    NATIVE_ESCROW_CAPTURE,
    NATIVE_AMX_CAPTURE,
    NATIVE_GAME_CAPTURE,
    CONTRACT_LIFECYCLE,
    RUNTIME_RETIREMENT,
    IVM_C10,
    KAGEMUSHA_SPARTAN,
    CHILD_ADMIN,
    GENERIC_CARRIER_ARTIFACTS,
    MULTISIG_REGISTRATION,
    // Independent of every addition before it: its dependencies are exactly the baseline.
    PRIVATE_SWAP,
    SORAFS_RELIABILITY,
    SCCP_RISK,
    PRIVATE_SETTLEMENT_PADDING,
    KAGEMUSHA_REDEMPTION,
    STOCK_REPLAY,
    // Independent of every addition before it: its dependencies are exactly the baseline.
    KAIGI_SESSIONS,
    NPOS_ELECTION,
    INROU_WATERMARKS,
    CITIZEN_REFERENDA,
    STAKING_COMMISSION,
    PRIVATE_SPONSORSHIP,
    PRIVATE_FEE_CUSTODY,
    CITIZEN_REFERENDA_KEYLESS,
    PARLIAMENT_ECONOMICS,
    APPLICATION_POLLS,
    MLDSA_APPLICATION_POLLS,
    SCCP_TOKEN_REGISTRATION,
    MLDSA_THRESHOLD_POLLS,
];

/// Paid registration of a Taira asset, independent of verifier and route upgrades.
pub const SCCP_TOKEN_REGISTRATION: Addition = Addition {
    module: "iroha.sccp.tokens.v1",
    instructions: &[iroha_data_model::isi::sccp::RegisterSccpTokenV1::WIRE_ID],
    rebinds: &[],
    storage: &[StorageAddition::Table("world.sccp_tokens")],
};

/// Only this selected owner recognizes the self-enrollment metadata selector.
/// Anonymous inputs still require the separately governed ballot entrypoint.
pub const APPLICATION_POLLS: Addition = Addition {
    module: "iroha.governance.application_polls.v1",
    instructions: &[],
    rebinds: &[iroha_data_model::isi::SetKeyValueBox::WIRE_ID],
    storage: &[],
};

/// Independent metadata owner for direct ML-DSA-65 enrollment on an ML-DSA
/// consensus schedule. No existing metadata owner acquires these semantics.
pub const MLDSA_APPLICATION_POLLS: Addition = Addition {
    module: "iroha.governance.application_polls_mldsa.v1",
    ..APPLICATION_POLLS
};

/// Direct ML-DSA-65 registration, 22-bit work and public ballot history.
/// The signed XMSS roster fixes the NPoS seats and the original beacon family.
/// The published module identifier is unchanged for either family.
pub const MLDSA_THRESHOLD_POLLS: Addition = Addition {
    module: "iroha.governance.application_polls_mldsa_threshold.v1",
    ..APPLICATION_POLLS
};

/// Signed, governed facility operations and their authenticated records.
/// Selecting the service alone grants no spending power.
pub const PARLIAMENT_ECONOMICS: Addition = Addition {
    module: "iroha.governance.economics.v1",
    instructions: &[iroha_data_model::isi::producer_finance::ExecuteEconomicOperationV1::WIRE_ID],
    rebinds: &[],
    storage: &[StorageAddition::Table("world.economic_records")],
};

/// Reserve custody before activation or keep it isolated after final retirement.
/// Rebinding all wires together prevents a partial program family from running.
pub const PRIVATE_FEE_CUSTODY: Addition = Addition {
    module: "iroha.dataspace.fee_custody.v1",
    instructions: &[],
    rebinds: PRIVATE_SPONSORSHIP.rebinds,
    storage: &[],
};

/// Root-local fee vaults. Only a governed child can select this complete program family.
/// Each World already owns one immutable scope and one immutable fee currency.
pub const PRIVATE_SPONSORSHIP: Addition = Addition {
    module: "iroha.dataspace.fee_sponsorship.v1",
    instructions: &[],
    rebinds: &[
        "nexus::CreateFeeSponsorProgram",
        "nexus::StageFeeSponsorProgramRevision",
        "nexus::ActivateFeeSponsorProgramRevision",
        "nexus::PauseFeeSponsorProgram",
        "nexus::BeginCloseFeeSponsorProgram",
        "nexus::CloseFeeSponsorProgram",
        "nexus::EnrollFeeSponsorBeneficiary",
        "nexus::UnenrollFeeSponsorBeneficiary",
        "nexus::FundFeeSponsorProgram",
        "nexus::WithdrawFeeSponsorProgram",
        "nexus::RegisterVerifiedFeeSponsorVaultAllocation",
    ],
    storage: &[],
};

/// The selected validator registration owner sets the terms for new direct
/// and candidate registrations. Existing signed delegation limits remain binding.
pub const STAKING_COMMISSION: Addition = Addition {
    module: "iroha.staking.commission.v1",
    instructions: &[],
    rebinds: &["iroha.instruction.v1::staking::RegisterPublicLaneValidator"],
    storage: &[],
};

/// Preserve the latest Inrou advert time beyond expiry so delayed adverts
/// cannot replace newer ones. The original binding prunes stale capabilities.
pub const INROU_WATERMARKS: Addition = Addition {
    module: "iroha.soracloud.inrou_watermarks.v1",
    instructions: &[],
    rebinds: &["soracloud::AdvertiseSoracloudInrouHost"],
    storage: &[],
};

/// Keep the registered candidate interface and custody checks. Its selected owner
/// determines the rule for drawing the next committee from eligible candidates.
pub const NPOS_ELECTION: Addition = Addition {
    module: "iroha.npos.election.v1",
    instructions: &[],
    rebinds: &["iroha.staking.register_public_lane_candidate"],
    storage: &[],
};

/// Public referenda that citizens create and in which every citizen can vote
/// (`specs/governance_pipeline.md`, "Citizen referenda").
///
/// The rebound ballot handlers look a selector up in the citizen table first. Every other
/// selector keeps the baseline rule: a permission that names it exactly.
pub const CITIZEN_REFERENDA: Addition = Addition {
    module: "iroha.governance.referenda.v1",
    instructions: &[iroha_data_model::isi::citizen_referendum::CreateCitizenReferendumV1::WIRE_ID],
    rebinds: &iroha_data_model::runtime::CITIZEN_REFERENDUM_BALLOT_WIRE_IDS,
    storage: &[
        StorageAddition::Table("world.citizen_referenda"),
        StorageAddition::Table("world.citizen_referendum_proposers"),
    ],
};

/// A root without citizen referenda can adopt the same three interfaces and two tables with
/// protocol custody for new citizen ballots. The original addition owns those definitions.
/// Only the implementation changes, so neither the wire nor the tables are claimed twice.
pub const CITIZEN_REFERENDA_KEYLESS: Addition = Addition {
    module: "iroha.governance.referenda.keyless.v1",
    instructions: &[],
    rebinds: CITIZEN_REFERENDA.rebinds,
    storage: &[],
};

/// Typed Kaigi calls: bounded headers, paged rosters, per-member media keys and payment for
/// acknowledged service (`specs/kaigi_sessions.md`).
///
/// A call keeps the module that created it. The rebound handlers look a call up in the typed
/// tables first and leave a call that is still in domain metadata to the baseline rules.
pub const KAIGI_SESSIONS: Addition = Addition {
    module: "iroha.kaigi.sessions.v1",
    instructions: &[
        iroha_data_model::isi::kaigi_session::SetKaigiMediaKeyV1::WIRE_ID,
        iroha_data_model::isi::kaigi_session::PruneKaigiV1::WIRE_ID,
        iroha_data_model::isi::kaigi_session::SetKaigiTariffV1::WIRE_ID,
        iroha_data_model::isi::kaigi_session::ClaimKaigiUsageV1::WIRE_ID,
        iroha_data_model::isi::kaigi_session::FundKaigiUsageV1::WIRE_ID,
        iroha_data_model::isi::kaigi_session::RefundKaigiUsageV1::WIRE_ID,
    ],
    rebinds: &[
        "iroha.instruction.v1::kaigi::CreateKaigi",
        "iroha.instruction.v1::kaigi::EndKaigi",
        "iroha.instruction.v1::kaigi::JoinKaigi",
        "iroha.instruction.v1::kaigi::LeaveKaigi",
        "iroha.instruction.v1::kaigi::RecordKaigiUsage",
        "iroha.instruction.v1::kaigi::RegisterKaigiRelay",
        "iroha.instruction.v1::kaigi::ReportKaigiRelayHealth",
        "iroha.instruction.v1::kaigi::SetKaigiRelayManifest",
        "iroha.instruction.v1::kaigi::UnregisterKaigiRelay",
    ],
    storage: &[
        StorageAddition::Table("world.kaigi_calls"),
        StorageAddition::Table("world.kaigi_deposits"),
        StorageAddition::Table("world.kaigi_roster_pages"),
        StorageAddition::Table("world.kaigi_seats"),
    ],
};

/// Commit a pool's capsule class in new governed instructions and storage. The two
/// digest-only interfaces move to refusal handlers in the same selection.
pub const PRIVATE_SETTLEMENT_PADDING: Addition = Addition {
    module: "iroha.private_settlement.padding.v1",
    instructions: &[
        ActivatePaddedPrivateSettlementPoolV1::WIRE_ID,
        RotatePaddedPrivateSettlementPoolPolicyV1::WIRE_ID,
    ],
    rebinds: &[
        ActivatePrivateSettlementPoolV1::WIRE_ID,
        RotatePrivateSettlementPoolPolicyV1::WIRE_ID,
    ],
    storage: &[StorageAddition::Table("world.private_settlement_padding")],
};

/// SCCP authenticated claim population and per-revision withdrawal budgets.
pub const SCCP_RISK: Addition = Addition {
    module: "iroha.sccp.risk.v1",
    instructions: &[
        iroha_data_model::isi::sccp::FundSccpReconciliationV1::WIRE_ID,
        iroha_data_model::isi::sccp::ProveSccpRotationV1::WIRE_ID,
    ],
    rebinds: &[
        "iroha.instruction.v1::sccp::ProveSccpForgedMintV1",
        "iroha.instruction.v1::sccp::RecordSccpMessage",
        "iroha.instruction.v1::sccp::SettleSccpV1",
        "iroha.instruction.v1::sccp::SubmitSccpInboundMessageV1",
        "iroha.instruction.v1::sccp::SubmitSccpOutboundVoidV1",
    ],
    storage: &[
        StorageAddition::Table("world.sccp_release_at"),
        StorageAddition::Table("world.sccp_risk"),
    ],
};

/// Atomic SoraFS placement, retention, metering, orderbook custody and buyer-receipt successor.
/// All interfaces retain their canonical wire encoding and the same storage owners.
pub const SORAFS_RELIABILITY: Addition = Addition {
    module: "iroha.sorafs.reliability.v1",
    instructions: &[],
    rebinds: &[
        "iroha.instruction.v1::sorafs::ApprovePinManifest",
        "iroha.instruction.v1::sorafs::BindManifestAlias",
        "iroha.instruction.v1::sorafs::CancelSorafsOrderbookOrder",
        "iroha.instruction.v1::sorafs::CompleteReplicationOrder",
        "iroha.instruction.v1::sorafs::ExpireReplicationOrder",
        "iroha.instruction.v1::sorafs::IssueReplicationOrder",
        "iroha.instruction.v1::sorafs::MaintainSorafsOrderbook",
        "iroha.instruction.v1::sorafs::MatchSorafsOrderbook",
        "iroha.instruction.v1::sorafs::RecordCapacityTelemetry",
        "iroha.instruction.v1::sorafs::RecordSorafsOrderbookSettlementReceipt",
        "iroha.instruction.v1::sorafs::RegisterCapacityDeclaration",
        "iroha.instruction.v1::sorafs::RegisterPinManifest",
        "iroha.instruction.v1::sorafs::RetirePinManifest",
        "iroha.instruction.v1::sorafs::ReviseReplicationOrderAssignments",
        "iroha.instruction.v1::sorafs::SubmitSorafsOrderbookOrder",
        "iroha.instruction.v1::sorafs::SubmitSorafsProofOutcome",
        "iroha.sorafs.v1.publication.assert",
    ],
    storage: &[],
};

/// Priced private settlement (`crate::private_swap`, `specs/private_swap.md`): payment
/// versus payment between two currencies at the price of a swap pool, each currency staying in
/// its issuer's private data space. Five instructions, each a new interface: pool registration
/// and update by the liquidity provider, registration of a priced Prepare barrier by the intent
/// sponsor, recording of one Commit certificate by any fee-paying account, and release of an
/// expired registration by any fee-paying account. Four tables, installed empty: swap pools,
/// priced bundles, the per-pool exclusion key of a live registration, and every pool
/// transition.
///
/// It rebinds nothing: the three ordinary `AtomicPrivateSettlementV1` carriers keep their
/// handlers and cannot act on a priced bundle. Priced and ordinary settlements share the
/// baseline note tables (`world.private_settlement_*`), which the baseline already installs.
/// A new global root may explicitly select it at signed genesis. Otherwise the instructions
/// remain inactive and the tables stay empty and outside snapshots until a governed change
/// set activates the module.
///
/// TODO: compose this addition with the selected service families (runtime lifecycle,
/// deferred consent, native captures, child administration, generic carriers) so that a root
/// that already selected one of them can activate it, and publish its own selected event
/// definition for `PrivateSwapEventV1`; today the generic addition builder names the baseline
/// event and a root activates the addition from the baseline family only.
pub const PRIVATE_SWAP: Addition = Addition {
    module: "iroha.private_swap.v1",
    instructions: &[
        "iroha.private_swap.register_pool.v1",
        "iroha.private_swap.update_pool.v1",
        "iroha.private_swap.register_priced_prepare.v1",
        "iroha.private_swap.record_priced_commit.v1",
        "iroha.private_swap.release_expired.v1",
    ],
    rebinds: &[],
    storage: &[
        StorageAddition::Table("world.private_swap_pools"),
        StorageAddition::Table("world.priced_settlement_bundles"),
        StorageAddition::Table("world.private_swap_head_locks"),
        StorageAddition::Table("world.private_swap_transitions"),
    ],
};

/// Multisig registration anchored at the identity its specification derives
/// ([`crate::runtime::multisig_registration`]).
pub const MULTISIG_REGISTRATION: Addition = Addition {
    module: "iroha.multisig.derived_registration.v1",
    instructions: &[],
    rebinds: &[iroha_data_model::isi::CustomInstruction::WIRE_ID],
    storage: &[],
};

/// Stage exact restricted-profile artifacts before a governed carrier-kernel transition.
/// Its own retained artifact table never widens the installed contract artifact codecs.
pub const GENERIC_CARRIER_ARTIFACTS: Addition = Addition {
    module: "iroha.runtime.generic_carrier_artifacts.v1",
    instructions: &["iroha.runtime.generic_carrier.stage_artifact.v1"],
    rebinds: &[],
    storage: &[StorageAddition::Table("world.runtime_generic_artifacts")],
};

/// Explicit administrator authorization for an independently signed child root.
/// Installation creates no authority: only the authenticated genesis foundation can seed it.
pub const CHILD_ADMIN: Addition = Addition {
    module: "iroha.runtime.child_admin.v1",
    instructions: &[
        "iroha.runtime.child_admin.authorize.v1",
        "iroha.runtime.child_admin.attest.v1",
    ],
    rebinds: &[],
    storage: &[StorageAddition::Cell(CellAddition {
        field: "world.runtime_child_admin_state",
        initial: child_admin_initial,
        install: install_child_admin_initial,
    })],
};

fn child_admin_initial() -> Result<Vec<u8>, String> {
    norito::to_bytes(&None::<iroha_data_model::runtime::child_admin::ChildRuntimeAdminStateV1>)
        .map_err(|error| error.to_string())
}

fn install_child_admin_initial(
    world: &mut WorldTransaction<'_, '_>,
    bytes: &[u8],
) -> Result<(), String> {
    let value = norito::decode_from_bytes::<
        Option<iroha_data_model::runtime::child_admin::ChildRuntimeAdminStateV1>,
    >(bytes)
    .map_err(|error| error.to_string())?;
    if value.is_some() {
        return Err("child administrator storage installation cannot create authority".into());
    }
    *world.runtime_child_admin_state.get_mut() = value;
    Ok(())
}

/// Replay-bearing Stock checkpoints and the separately migrated session table.
pub const STOCK_REPLAY: Addition = Addition {
    module: "iroha.game.stock_replay.v1",
    instructions: &iroha_data_model::runtime::STOCK_REPLAY_WIRE_IDS,
    rebinds: &[],
    storage: &[StorageAddition::Table("world.replay_game_sessions")],
};

/// Ordinary ledger with reserve-attributed payout links and a root-local debt index.
/// The existing ledger table carries the new tags only under this implementation.
pub const KAGEMUSHA_REDEMPTION: Addition = Addition {
    module: "iroha.kagemusha.redemption.v1",
    instructions: &[],
    rebinds: &[iroha_data_model::isi::kagemusha_wallet::KagemushaWalletLedgerV1::WIRE_ID],
    storage: &[],
};

/// Spartan verifier installation, activation and payout. The selected ledger successor keeps the
/// same segregated reserve from acquiring a second verifier family.
pub const KAGEMUSHA_SPARTAN: Addition = Addition {
    module: "iroha.kagemusha.spartan.v1",
    instructions: &iroha_data_model::runtime::KAGEMUSHA_SPARTAN_WIRE_IDS,
    rebinds: &[iroha_data_model::isi::kagemusha_wallet::KagemushaWalletLedgerV1::WIRE_ID],
    storage: &[StorageAddition::Table("world.kagemusha_spartan_programs")],
};

/// Independently governed contract, trigger and certified output families of the C10 IVM.
pub const IVM_C10: Addition = Addition {
    module: "iroha.runtime.ivm_c10.v1",
    instructions: &[
        iroha_data_model::ivm_c10::RegisterSmartContractCodeC10V1::WIRE_ID,
        iroha_data_model::ivm_c10::RegisterTriggerC10V1::WIRE_ID,
    ],
    rebinds: &[],
    storage: &[
        StorageAddition::Table("world.c10_contract_manifests"),
        StorageAddition::Table("world.c10_contract_profiles"),
        StorageAddition::Table("world.c10_triggers"),
    ],
};

/// Permanent runtime history and certified exclusion receipts, independently governed.
pub const RUNTIME_RETIREMENT: Addition = Addition {
    module: "iroha.runtime.retirement.v1",
    instructions: &["iroha.runtime.retirement.finalize.v1"],
    rebinds: &[],
    storage: &[StorageAddition::Table("world.runtime_retirements")],
};

/// Reserved native game transfers retain their original certified completion closure.
pub const NATIVE_GAME_CAPTURE: Addition = Addition {
    module: "iroha.runtime.native_game_capture.v1",
    instructions: &[
        "iroha.game_partition.request_export.v1",
        "iroha.game_partition.reserve_import.v1",
        "iroha.game_partition.export_reserved.v1",
        "iroha.game_partition.import_reserved.v1",
        "iroha.game_partition.acknowledge_import.v1",
        "iroha.game_partition.cancel_export_request.v1",
        "iroha.game_partition.cancel_import_reservation.v1",
    ],
    rebinds: &[
        "iroha.game_partition.export.v1",
        "iroha.game_partition.import.v1",
    ],
    storage: &[StorageAddition::Table("world.runtime_game_transfers")],
};

/// Native AMX original decision/settlement captures, including the fixed deadline finalizer.
pub const NATIVE_AMX_CAPTURE: Addition = Addition {
    module: "iroha.runtime.native_amx_capture.v1",
    instructions: &[],
    rebinds: &[
        "iroha.sumeragi.amx.begin.v1",
        "iroha.sumeragi.amx.prepare.v1",
    ],
    storage: &[StorageAddition::Table("world.runtime_amx_captures")],
};

/// Kernel-owned native escrow captures, installed independently after earlier custody drains.
pub const NATIVE_ESCROW_CAPTURE: Addition = Addition {
    module: "iroha.runtime.native_escrow_capture.v1",
    instructions: &[],
    rebinds: &["iroha.instruction.v1::escrow::OpenAssetEscrow"],
    storage: &[StorageAddition::Table("world.runtime_escrow_captures")],
};

/// Deferred execution consent, independently installed through a new services profile.
/// Existing proposal and trigger layouts stay unchanged; the kernel owns their captures.
pub const DEFERRED_CONSENT: Addition = Addition {
    module: "iroha.runtime.deferred_consent.v1",
    instructions: &[
        "iroha.runtime.consent.trigger.current.v1",
        "iroha.runtime.consent.multisig.current.v1",
    ],
    rebinds: &[],
    storage: &[StorageAddition::Table("world.runtime_deferred_consents")],
};

/// The kernel's lifecycle State (`specs/live_runtime_upgrades.md` §5.4, §7.2, §7.3, §13):
///
/// - `world.runtime_obligations`, the registry of obligations
///   (`crate::runtime::obligations::registry`): `RegisterRuntimeObligationV1` commits an owner's
///   terminal effects with their captured completion closure, and `CompleteRuntimeObligationV1`
///   ends the obligation;
/// - `world.runtime_migrations`, the committed cursor of every migration
///   (`crate::runtime::migration`);
/// - `world.runtime_boundaries`, the boundaries of the root's history by height
///   (`crate::runtime::checkpoint`): `RatifyRuntimeAdoptionAnchorV1` commits the adoption anchor
///   and `RaiseRuntimeStartupFloorV1` a startup floor, each with every validator's statement.
///
/// A root that has activated it also admits what needs that State: a migration, the retirement
/// of drained storage and the committed checkpoint policy. Until a change set activates the
/// addition the tables stay empty and out of snapshots, the instructions stay inactive, and the
/// root executes exactly what the frozen baseline executes. Its dependencies are exactly the
/// frozen baseline.
pub const RUNTIME_LIFECYCLE: Addition = Addition {
    module: "iroha.runtime.lifecycle.v1",
    instructions: &[
        "iroha.runtime.obligation.register.v1",
        "iroha.runtime.obligation.complete.v1",
        "iroha.runtime.boundary.anchor.v1",
        "iroha.runtime.boundary.floor.v1",
    ],
    rebinds: &[],
    storage: &[
        StorageAddition::Table("world.runtime_obligations"),
        StorageAddition::Table("world.runtime_migrations"),
        StorageAddition::Table("world.runtime_boundaries"),
    ],
};

/// Exact restricted data space reads delegated by their active native SNS owner.
/// This independent successor preserves the baseline's genesis-only grant policy until the
/// four permission/role mutation interfaces are explicitly rebound by governance.
pub const RESTRICTED_DATASPACE_READ: Addition = Addition {
    module: "iroha.dataspace.restricted_read_delegation.v1",
    instructions: &[],
    rebinds: &iroha_data_model::runtime::RESTRICTED_READ_WIRE_IDS,
    storage: &[],
};

/// Parliament-owned nondelegable SoraFS authorities, independent of game partitions.
pub const SORAFS_AUTHORITY: Addition = Addition {
    module: "iroha.sorafs.authority_governance.v1",
    instructions: &[
        "iroha.sorafs.authority.propose.v1",
        "iroha.sorafs.authority.attempt.create.v1",
    ],
    rebinds: &["iroha.governance.parliament.transition.submit.v1"],
    storage: &[
        StorageAddition::Table("world.sorafs_authority_proposals"),
        StorageAddition::Table("world.sorafs_authority_heads"),
        StorageAddition::Table("world.sorafs_authority_leases"),
    ],
};

/// The owner-authorized, all-four-certified Taira initialization. Its dependency closure is
/// exactly the frozen baseline, independently of the unfinished game-partition addition.
/// Its separate kernel boundary is specified in `specs/sorafs/taira_repair_v1.md`.
pub const SORAFS_REPAIR: Addition = Addition {
    module: "iroha.sorafs.bootstrap.repair.v1",
    instructions: &["iroha.sorafs.bootstrap.repair.apply.v1"],
    rebinds: &[],
    storage: &[],
};

/// Runtime-upgrade proposals that carry the trusted release signers' endorsements
/// (`specs/runtime_upgrades.md`, "Provenance policy"). The baseline
/// `ProposeRuntimeUpgradeProposal` keeps its frozen layout and semantics, which check no
/// provenance; a root that activates this addition can then restrict the baseline proposal so
/// every scheduled change set carries endorsements.
pub const ENDORSED_RUNTIME_UPGRADE_PROPOSAL: Addition = Addition {
    module: "iroha.runtime.endorsed_change_set_proposal.v1",
    instructions: &["iroha.instruction.v1::governance::ProposeEndorsedRuntimeUpgradeProposal"],
    rebinds: &[],
    storage: &[],
};

/// Native game partitions of independent roots (`crate::smartcontracts::isi::game_partition`):
/// partition installation, peer registration, unit seeding and stepping, and certified unit
/// export and import, with the `world.game_partitions` table they keep. Until a change set
/// activates it the instructions stay inactive and the table stays empty and out of snapshots.
///
/// The original unreserved export does not capture destination completion. Local release
/// qualification therefore refuses this addition on its own; `NATIVE_GAME_CAPTURE` installs
/// these immutable dependencies atomically with its certified transfer and cancellation service.
pub const GAME_PARTITIONS: Addition = Addition {
    module: "iroha.game_partition.v1",
    instructions: &[
        "iroha.game_partition.install.v1",
        "iroha.game_partition.register_peer.v1",
        "iroha.game_partition.seed.v1",
        "iroha.game_partition.advance.v1",
        "iroha.game_partition.export.v1",
        "iroha.game_partition.import.v1",
    ],
    rebinds: &[],
    storage: &[StorageAddition::Table("world.game_partitions")],
};

/// Off-chain signing keys of accounts (`crate::smartcontracts::isi::account_signing_key`,
/// `specs/account_signing_keys.md`): `SetAccountSigningKeyV1` installs, rotates and revokes
/// the key an account signs off-chain messages with, separate from the controller that signs
/// its transactions, with the `world.account_signing_keys` table and the
/// `world.account_signing_key_reservations` table of keys that can never be reused. Until a
/// change set activates it the instruction stays inactive, both tables stay empty and out of
/// snapshots, and Torii authenticates every account with its controller exactly as before.
///
/// Rekey and recovery need no rebind. A signing key is bound to the `AccountId`, which is the
/// controller, so a controller change yields an account without a signing key, while the old
/// key stays reserved.
pub const ACCOUNT_SIGNING_KEYS: Addition = Addition {
    module: "iroha.account.signing_key.v1",
    instructions: &["iroha.account.signing_key.set.v1"],
    rebinds: &[],
    storage: &[
        StorageAddition::Table("world.account_signing_keys"),
        StorageAddition::Table("world.account_signing_key_reservations"),
    ],
};

/// The anonymous Parliament family (`crate::governance::parliament_anonymous`,
/// `specs/parliament_private_ballot_design.md` §8.1 and §12.3). Its interfaces are
/// `CreateAnonymousParliamentAttemptV1` and `CreateAnonymousRuntimeUpgradeAttemptV1`,
/// which create attempts below the admission cap,
/// `SubmitAnonymousParliamentTransitionV1`, which records an account-signed fact or intent of
/// one, and `RegisterParliamentCredentialV1`, which accepts a binding seat together with its
/// verified credential. Its tables are `world.parliament_anonymous_attempts`, the State of
/// each attempt, `world.parliament_anonymous_registrations`, the credential of each accepted
/// binding assignment, `world.parliament_anonymous_boards`, the board of each sealed binding
/// jury, `world.parliament_anonymous_due`, its due index of nonterminal attempts and
/// their boards, and `world.parliament_anonymous_runtime_enactments`, the committed G3 receipt
/// of each runtime attempt the selected result owner executed (N14). Until a change set
/// activates it the instructions stay inactive and the tables stay empty and out of
/// snapshots. Its dependencies are exactly the frozen baseline.
///
/// Its services (the positioned block-start pass, the signerless ballot entrypoint and the
/// committed outputs) run on a root whose selection installs its tables. The release
/// composes the family with its G3 result service over every compiled native services
/// profile, and its only activation moves a root to that composition and closes timed-OVN
/// admission (`parliament_runtime_enactment`).
///
/// TODO(`specs/parliament_private_ballot_design.md` §12.2, §12.3): the proof profile is not
/// qualified. Production attempts exist only under a deployment's network-bootstrap
/// authority (runtime upgrades on Taira); every other attempt has the candidate-testing
/// purpose. The real-peer corridor of the signerless path is still open.
pub const PARLIAMENT_ANONYMOUS: Addition = Addition {
    module: "iroha.governance.parliament.anonymous.v1",
    instructions: &iroha_data_model::runtime::PARLIAMENT_ANONYMOUS_WIRE_IDS,
    rebinds: &[],
    storage: &[
        StorageAddition::Table("world.parliament_anonymous_attempts"),
        StorageAddition::Table("world.parliament_anonymous_registrations"),
        StorageAddition::Table("world.parliament_anonymous_boards"),
        StorageAddition::Table("world.parliament_anonymous_due"),
        StorageAddition::Table("world.parliament_anonymous_runtime_enactments"),
    ],
};

/// Additions of a hypothetical later release, claiming compiled items the real baseline holds.
#[cfg(test)]
pub mod test_additions {
    use super::{Addition, CellAddition, StorageAddition};

    /// Module of [`LOG`].
    pub const LOG_MODULE: &str = "iroha.test.addition.log";
    /// Wire ID [`LOG`] adds.
    pub const LOG_WIRE_ID: &str = "iroha.log";
    /// The table [`LOG`] adds.
    pub const TABLE: &str = "world.viral_bonus_paid";
    /// The cell [`LOG`] adds, a top-level World member.
    pub const CELL: &str = "world.soracloud_sequence_watermark";
    /// The value the cell [`LOG`] adds starts at.
    pub const CELL_INITIAL: u64 = 7;

    /// A release that adds the `Log` instruction, one table and one cell after its baseline.
    pub const LOG: Addition = Addition {
        module: LOG_MODULE,
        instructions: &[LOG_WIRE_ID],
        rebinds: &[],
        storage: &[
            StorageAddition::Table(TABLE),
            StorageAddition::Cell(CellAddition {
                field: CELL,
                initial: || norito::encode_canonical(&CELL_INITIAL).map_err(|e| e.to_string()),
                install: |world, bytes| {
                    *world.soracloud_sequence_watermark.get_mut() =
                        norito::decode_canonical::<u64>(bytes).map_err(|e| e.to_string())?;
                    Ok(())
                },
            }),
        ],
    };

    /// The table [`NESTED`] adds: a member of the trigger set, a nested World owner.
    pub const NESTED_TABLE: &str = "triggers.contracts";
    /// The member [`NESTED_TABLE`] is written as inside the World's `triggers` member.
    pub const NESTED_MEMBER: &str = "contracts";

    /// A release that adds the `Log` instruction and one table inside a nested World owner.
    pub const NESTED: Addition = Addition {
        module: "iroha.test.addition.nested",
        instructions: &[LOG_WIRE_ID],
        rebinds: &[],
        storage: &[StorageAddition::Table(NESTED_TABLE)],
    };

    /// A release that adds the `Log` instruction and two tables a migration moves rows between
    /// (`super::super::migrations::test_migrations`). No baseline definition declares either
    /// table, so the old one can be retired without replacing the baseline bundle.
    pub const MIGRATED: Addition = Addition {
        module: "iroha.test.addition.migrated",
        instructions: &[LOG_WIRE_ID],
        rebinds: &[],
        storage: &[
            StorageAddition::Table("world.tx_sequences"),
            StorageAddition::Table(TABLE),
        ],
    };

    /// A later addition that rebinds `Log`, which [`LOG`] adds, to its own handler.
    pub const REBIND_LOG: Addition = Addition {
        module: "iroha.test.addition.log_fix",
        instructions: &[],
        rebinds: &[LOG_WIRE_ID],
        storage: &[],
    };
}

/// Authenticated executing-contract registration under a separately named ABI V1 host profile.
/// The governed draft requires the existing kernel lifecycle storage; it adds no storage layout.
pub const CONTRACT_LIFECYCLE: Addition = Addition {
    module: "iroha.runtime.contract_lifecycle.v1",
    instructions: &["iroha.runtime.obligation.contract.register.v1"],
    rebinds: &[],
    storage: &[],
};
