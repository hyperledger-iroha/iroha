//! Explicit original-genesis source and funded, State/network-bound pre-adoption policy DATA.
//!
//! This is not an adoption record or authored genesis parameter. Original source authentication
//! and both signed policy commitments remain mandatory. The foundation snapshot/history owner
//! is separate: this module never authorizes replay of predecessor blocks or a new genesis.
//! No process/thread-local fallback or ordinary missing-policy constructor is supplied here.
//!
//! The explicit snapshot context below retains the same original pool and Native source through
//! whole-State parameter ingress. TODO: qualify complete original public inputs and the legitimate
//! foundation snapshot/history owner before selecting this source candidate in a daemon.
//! This module alone is not a network-compatible release or a checkpoint/adoption mechanism.

use iroha_allocation::{AllocationBudget, AllocationRefusal, ChargedBuffer, ChargedShared};
use iroha_config::parameters::actual::{self, LegacyGenesisV1};
use iroha_crypto::{Hash, HashOf};
use iroha_data_model::{
    NetworkId,
    account::AccountId,
    block::{
        BlockHeader, SignedBlock,
        consensus::{
            AdmittedPublicLaneStakingPolicy, PublicLaneStakingPolicy, RootFeePolicy,
            SumeragiRootScope,
        },
    },
    crypto_admission_policy::{AdmittedCryptoAdmissionPolicy, CryptoAdmissionPolicyV1},
    isi::SetParameter,
    parameter::Parameter,
    sumeragi_finality::{AuthenticatedGenesis, authenticated_genesis},
    transaction::Executable,
};
use norito::{Encode, json};

use crate::{
    block::{BlockValidationError, InvalidGenesisError, authenticate_genesis_block_intents},
    execution_attempt::{ExecutionAttemptError, genesis_read_attempt_error},
    pipeline_gas_policy::{ParameterIngressError, ParameterRetentionError},
};

/// The exact charged original recipe backing could not be borrowed coherently.
/// This is an internal representation invariant, never an allocation or decoder refusal.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("retained pre-adoption recipe spans or UTF-8 are inconsistent")]
pub(crate) struct PreAdoptionRecipeInvariant;

/// Failure before lending an authenticated, original-pool snapshot source.
#[derive(Debug, thiserror::Error)]
pub enum PreAdoptionSnapshotSourceError {
    /// The original source or selected profile no longer matches its authenticated identity.
    #[error(transparent)]
    Original(#[from] BlockValidationError),
    /// The actual finite-pool or Native decoder operation refused admission.
    #[error(transparent)]
    Admission(#[from] crate::pipeline_gas_policy::ParameterIngressAttemptError),
}

/// Opaque, move-only source for one explicit pre-adoption snapshot restore.
///
/// Only an authenticated original-source capability can create this context. The Native
/// signed source is borrowed, while the exact policy graph and raw recipe bytes are charged
/// to the destination State's original pool. This grants no genesis execution, checkpoint,
/// replay, adoption or parameter-write authority and has no wire encoding.
pub struct PreAdoptionSnapshotContextV1<'source> {
    native_source: &'source AuthenticatedGenesis,
    owner: AdmittedPreAdoptionParametersV1,
}
impl PreAdoptionSnapshotContextV1<'_> {
    pub(crate) fn require_destination(
        &self,
        budget: &AllocationBudget,
    ) -> Result<(), ParameterRetentionError> {
        self.owner.require_scope(self.native_source, budget)
    }
    pub(crate) fn network_id(&self) -> NetworkId {
        self.native_source.network_id()
    }
    pub(crate) fn parts(&self) -> (&AuthenticatedGenesis, &AdmittedPreAdoptionParametersV1) {
        (self.native_source, &self.owner)
    }
    pub(crate) fn from_retained<'a>(
        native_source: &'a AuthenticatedGenesis,
        parameters: &crate::pipeline_gas_policy::StateParameters,
        budget: &AllocationBudget,
    ) -> Result<Option<PreAdoptionSnapshotContextV1<'a>>, ParameterRetentionError> {
        parameters
            .pre_adoption_owner()
            .map(|owner| {
                owner.require_scope(native_source, budget)?;
                Ok(PreAdoptionSnapshotContextV1 {
                    native_source,
                    owner: owner.clone(),
                })
            })
            .transpose()
    }
}

// Public original network identity selected for this one historical Taira source.
// It does not supply any crypto/staking value or authorize a different genesis.
const TAIRA_PRE_ADOPTION_NETWORK: &str =
    "hash:4978D0BD15FC32B834672B27BBD8A03653B1DF060A1EEE7E9374D29AF3886D91#6774";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SourceIdentity {
    network: NetworkId,
    root_scope: SumeragiRootScope,
    genesis: HashOf<BlockHeader>,
    configured_authority: HashOf<AccountId>,
    profile: Hash,
    crypto: HashOf<CryptoAdmissionPolicyV1>,
    staking: HashOf<PublicLaneStakingPolicy>,
    signed_execution_policy: [u8; 32],
    signed_amx_context: [u8; 32],
}

// A local source join only. Its encoding is not a protocol frame or new World member.
#[derive(Encode)]
struct ConfiguredProfile<'a> {
    crypto_policy: norito::core::PayloadRef<'a, CryptoAdmissionPolicyV1>,
    staking_policy: norito::core::PayloadRef<'a, PublicLaneStakingPolicy>,
    default_hash: &'a str,
    algorithms: norito::core::PayloadRef<'a, Vec<iroha_crypto::Algorithm>>,
    sm2_distid: &'a str,
    curves: &'a [u8],
    min_stake: norito::core::PayloadRef<'a, iroha_primitives::numeric::Quantity>,
    max_stake_shares: u32,
    max_pending_unbonds: u32,
    unbonding_delay_ns: u128,
    max_slash_bps: u16,
    stake_asset_literal: &'a str,
    stake_escrow_literal: &'a str,
    slash_sink_literal: &'a str,
}
fn profile_identity(profile: &LegacyGenesisV1) -> Result<Hash, norito::Error> {
    HashOf::try_new(&ConfiguredProfile {
        crypto_policy: norito::core::PayloadRef(&profile.crypto.policy),
        staking_policy: norito::core::PayloadRef(&profile.staking.policy),
        default_hash: &profile.crypto.default_hash,
        algorithms: norito::core::PayloadRef(&profile.crypto.allowed_signing),
        sm2_distid: &profile.crypto.sm2_distid_default,
        curves: &profile.crypto.allowed_curve_ids,
        min_stake: norito::core::PayloadRef(&profile.staking.min_validator_stake),
        max_stake_shares: profile.staking.max_stake_shares_per_validator.get(),
        max_pending_unbonds: profile.staking.max_pending_unbonds_per_share.get(),
        unbonding_delay_ns: profile.staking.unbonding_delay.as_nanos(),
        max_slash_bps: profile.staking.max_slash_bps,
        stake_asset_literal: &profile.staking.stake_asset_id,
        stake_escrow_literal: &profile.staking.stake_escrow_account_id,
        slash_sink_literal: &profile.staking.slash_sink_account_id,
    })
    .map(Into::into)
}
fn codec_error(error: norito::Error) -> BlockValidationError {
    match crate::execution_attempt::norito_decode_attempt_error(error, |error| {
        invalid(&error.to_string())
    }) {
        ExecutionAttemptError::Rejected(error) => error,
        ExecutionAttemptError::Deferred(error) => BlockValidationError::ExecutionDeferred(error),
    }
}
fn original_fee_parameter(
    fees: &RootFeePolicy,
) -> Result<iroha_data_model::parameter::CustomParameter, BlockValidationError> {
    let payload =
        norito::core::classify_decode_attempt(|| iroha_primitives::json::Json::try_new(fees))
            .map_err(|error| {
                match crate::execution_attempt::canonical_decode_attempt_error(error, |error| {
                    invalid(&error.to_string())
                }) {
                    ExecutionAttemptError::Rejected(error) => error,
                    ExecutionAttemptError::Deferred(error) => {
                        BlockValidationError::ExecutionDeferred(error)
                    }
                }
            })?;
    Ok(iroha_data_model::parameter::CustomParameter::new(
        RootFeePolicy::parameter_id(),
        payload,
    ))
}
fn invalid(message: &str) -> BlockValidationError {
    InvalidGenesisError::CryptoPolicy(message.into()).into()
}

/// Explicit public inputs to the historical signed execution and AMX recipes.
///
/// These are caller-owned originals, not defaults inferred from network absence. The source
/// constructor recomputes both signed commitments itself. Current frozen retired slots must
/// reproduce the original terms; a non-default historical slot causes refusal, not a rewrite.
pub struct PreAdoptionPolicyInputsV1<'a> {
    /// Parsed historical crypto and staking terms.
    pub profile: &'a LegacyGenesisV1,
    /// Exact effective original pipeline terms.
    pub pipeline: &'a actual::Pipeline,
    /// Original oracle terms.
    pub oracle: &'a actual::Oracle,
    /// Original fraud validity terms.
    pub fraud: &'a actual::FraudMonitoring,
    /// Original governance terms.
    pub governance: &'a actual::Governance,
    /// Original content terms.
    pub content: &'a actual::Content,
    /// Original settlement terms.
    pub settlement: &'a actual::Settlement,
    /// Original SORA Nexus terms, including configured/effective catalogs.
    pub nexus: &'a actual::Nexus,
    /// Exact fee policy authored once in the authenticated original genesis.
    pub root_fees: &'a RootFeePolicy,
    /// Native original ZK policy commitment, supplied by its maintained owner.
    pub zk_policy_digest: [u8; 32],
    /// Authenticated original compliance bundle identity, or original absence.
    pub compliance_policy_digest: Option<[u8; 32]>,
    /// Authenticated original lane-manifest bundle identity, or original absence.
    pub lane_manifest_policy_digest: Option<[u8; 32]>,
    /// Original native active-validator projection.
    pub active_validators: &'a [iroha_data_model::block::consensus::GenesisActiveNexusLaneRecord],
    /// Original retained lane-incarnation lineage.
    pub retained_lane_lineage: &'a [actual::SumeragiLaneLifecycleEntry],
}

fn require_profile_consistency(profile: &LegacyGenesisV1) -> Result<(), BlockValidationError> {
    use iroha_data_model::{account::curve::CurveId, asset::AssetDefinitionId};
    let crypto = &profile.crypto;
    let policy = CryptoAdmissionPolicyV1::new(crypto.allowed_signing.clone())
        .map_err(|_| invalid("configured crypto terms are intrinsically invalid"))?;
    let mut curves = policy
        .allowed_curves()
        .map(CurveId::as_u8)
        .collect::<Vec<_>>();
    curves.sort_unstable();
    curves.dedup();
    if policy != crypto.policy
        || curves != crypto.allowed_curve_ids
        || !crypto
            .allowed_signing
            .contains(&iroha_crypto::Algorithm::Ed25519)
        || crypto
            .allowed_signing
            .contains(&iroha_crypto::Algorithm::Sm2)
            != crypto.default_hash.eq_ignore_ascii_case("sm3-256")
    {
        return Err(invalid(
            "configured crypto DATA differs from its parsed policy",
        ));
    }
    let terms = &profile.staking;
    terms
        .policy
        .validate()
        .map_err(|_| invalid("configured staking terms are intrinsically invalid"))?;
    let asset = AssetDefinitionId::parse_address_literal(&terms.stake_asset_id)
        .map_err(|_| invalid("configured staking asset is invalid"))?;
    let escrow = AccountId::parse_encoded(&terms.stake_escrow_account_id)
        .map_err(|_| invalid("configured staking escrow is invalid"))?;
    let sink = AccountId::parse_encoded(&terms.slash_sink_account_id)
        .map_err(|_| invalid("configured slash sink is invalid"))?;
    if terms.min_validator_stake != terms.policy.min_validator_stake
        || terms.max_stake_shares_per_validator != terms.policy.max_stake_shares_per_validator
        || terms.max_pending_unbonds_per_share != terms.policy.max_pending_unbonds_per_share
        || terms.unbonding_delay.as_nanos() % 1_000_000 != 0
        || terms.unbonding_delay.as_millis() != u128::from(terms.policy.unbonding_delay_ms)
        || terms.max_slash_bps != terms.policy.max_slash_bps
        || asset != terms.policy.stake_asset_id
        || escrow != terms.policy.stake_escrow_account_id
        || sink != terms.policy.slash_sink_account_id
    {
        return Err(invalid(
            "configured staking DATA differs from its parsed policy",
        ));
    }
    Ok(())
}

/// Opaque authenticated original identity plus explicitly configured pre-adoption terms.
///
/// Construction authenticates the original signed source and reproduces its two policy
/// commitments, not successful execution or a live adoption record. Ordinary authored-policy
/// bootstrap stays strict and separate for every other genesis.
#[derive(Debug)]
pub struct PreAdoptionGenesisSourceV1(SourceIdentity);
impl PreAdoptionGenesisSourceV1 {
    /// Authenticate the one selected original Taira source and forbid any authored policy.
    /// No policy value is learned from a missing parameter or a caller-selected genesis hash.
    ///
    /// # Errors
    /// Preserves original signature/commitment/metadata/local-decoder refusal and rejects a
    /// foreign network, mixed authored policy or empty signed deterministic commitments.
    pub fn authenticate(
        genesis: &SignedBlock,
        configured_authority: &AccountId,
        inputs: &PreAdoptionPolicyInputsV1<'_>,
    ) -> Result<Self, BlockValidationError> {
        let profile = inputs.profile;
        let authenticated = authenticate_genesis_block_intents(genesis, configured_authority)?;
        authenticated
            .account_for(genesis)
            .map_err(|_| invalid("pre-adoption original source changed"))?;
        let network = NetworkId::from_genesis_hash(genesis.hash());
        let selected: NetworkId = TAIRA_PRE_ADOPTION_NETWORK
            .parse()
            .map_err(|_| invalid("invalid compiled pre-adoption identity"))?;
        if network != selected {
            return Err(invalid(
                "configured pre-adoption terms do not select this original network",
            ));
        }
        // The selected historic address namespace is local to this synchronous read only.
        let _address_scope = iroha_data_model::account::address::ChainDiscriminantGuard::enter(369);
        require_profile_consistency(profile)?;
        let expected_fees = original_fee_parameter(inputs.root_fees)?;
        let mut fee_count = 0_usize;
        for transaction in genesis.external_transactions() {
            let Executable::Instructions(instructions) = transaction.instructions() else {
                return Err(invalid(
                    "pre-adoption genesis requires original explicit instructions",
                ));
            };
            for instruction in instructions.iter() {
                if let Some(set) = instruction.as_any().downcast_ref::<SetParameter>()
                    && let Parameter::Custom(custom) = set.inner()
                    && custom.id() == &RootFeePolicy::parameter_id()
                {
                    fee_count += 1;
                    if custom != &expected_fees {
                        return Err(invalid(
                            "configured fee policy differs from its authenticated original",
                        ));
                    }
                }
                if let Some(set) = instruction.as_any().downcast_ref::<SetParameter>()
                    && matches!(set.inner(), Parameter::Custom(custom)
                        if custom.id() == &CryptoAdmissionPolicyV1::parameter_id()
                            || custom.id() == &PublicLaneStakingPolicy::parameter_id())
                {
                    return Err(invalid(
                        "configured pre-adoption terms cannot accompany authored genesis policy",
                    ));
                }
            }
        }
        if fee_count != 1 {
            return Err(invalid(
                "pre-adoption source must author exactly one original root fee policy",
            ));
        }
        // Retain the maintained Native signed-source owner; a decoded scope label cannot
        // establish an independent root. Its metadata belongs to this exact authenticated body.
        let native_source = authenticated_genesis(genesis).map_err(|error| {
            match genesis_read_attempt_error(error, |error| invalid(&error.to_string())) {
                ExecutionAttemptError::Rejected(error) => error,
                ExecutionAttemptError::Deferred(error) => {
                    BlockValidationError::ExecutionDeferred(error)
                }
            }
        })?;
        if native_source.network_id() != network {
            return Err(invalid("Native source belongs to another original network"));
        }
        let metadata = native_source.metadata();
        if metadata.sumeragi_context.execution_policy_hash == [0; 32]
            || metadata.sumeragi_context.nexus_amx_context_hash == [0; 32]
        {
            return Err(invalid(
                "pre-adoption source omits signed deterministic policy commitments",
            ));
        }
        inputs
            .root_fees
            .validate_for_scope(&metadata.sumeragi_context.root_scope)
            .map_err(|_| invalid("original root fee policy is invalid for its signed scope"))?;
        let nexus_preimage = actual::pre_adoption_nexus_consensus_policy_preimage_v1(
            inputs.nexus,
            inputs.root_fees,
            inputs.compliance_policy_digest,
            inputs.lane_manifest_policy_digest,
            profile.recipe_ref(),
        )
        .map_err(|_| invalid("original SORA Nexus policy inputs cannot be represented"))?;
        let nexus_digest: [u8; 32] =
            Hash::new_from_chunks(&[b"iroha:nexus:consensus-policy:v1\0", &nexus_preimage]).into();
        let actual_execution = actual::pre_adoption_execution_policy_digest_v1(
            inputs.pipeline,
            inputs.oracle,
            inputs.fraud,
            inputs.governance,
            inputs.content,
            inputs.settlement,
            nexus_digest,
            inputs.zk_policy_digest,
            profile.recipe_ref(),
        );
        let actual_amx: [u8; 32] =
            Hash::new(actual::pre_adoption_sumeragi_nexus_amx_context_preimage_v1(
                inputs.nexus,
                inputs.root_fees,
                inputs.pipeline,
                inputs.active_validators,
                inputs.retained_lane_lineage,
                profile.recipe_ref(),
            ))
            .into();
        if actual_execution != metadata.sumeragi_context.execution_policy_hash
            || actual_amx != metadata.sumeragi_context.nexus_amx_context_hash
        {
            return Err(invalid(
                "configured pre-adoption terms do not reproduce both signed original commitments",
            ));
        }
        Ok(Self(SourceIdentity {
            network,
            root_scope: metadata.sumeragi_context.root_scope,
            genesis: genesis.hash(),
            configured_authority: HashOf::try_new(configured_authority).map_err(codec_error)?,
            profile: profile_identity(profile).map_err(codec_error)?,
            crypto: HashOf::try_new(&profile.crypto.policy).map_err(codec_error)?,
            staking: HashOf::try_new(&profile.staking.policy).map_err(codec_error)?,
            signed_execution_policy: metadata.sumeragi_context.execution_policy_hash,
            signed_amx_context: metadata.sumeragi_context.nexus_amx_context_hash,
        }))
    }

    /// Require the same original source/profile before selecting a historical recipe.
    ///
    /// # Errors
    /// Rejects source, network or configured-term substitution without changing authority.
    pub fn require_original(
        &self,
        genesis: &SignedBlock,
        state_source: &AuthenticatedGenesis,
        profile: &LegacyGenesisV1,
    ) -> Result<(), BlockValidationError> {
        genesis
            .validate_proposal_commitments()
            .map_err(|_| invalid("pre-adoption source commitments changed"))?;
        if genesis.hash() != self.0.genesis
            || state_source.network_id() != self.0.network
            || state_source.metadata().sumeragi_context.root_scope != self.0.root_scope
            || NetworkId::from_genesis_hash(genesis.hash()) != self.0.network
            || profile_identity(profile).map_err(codec_error)? != self.0.profile
        {
            return Err(invalid(
                "pre-adoption original/profile belongs to another source or State network",
            ));
        }
        Ok(())
    }

    /// Lend only the source-authenticated crypto policy to a local verifier inspector.
    /// This never installs the profile, executes genesis or changes ordinary missing-policy rules.
    ///
    /// # Errors
    /// Rejects a changed profile or its original Native encoding refusal before inspection.
    pub fn with_crypto_policy<R>(
        &self,
        profile: &LegacyGenesisV1,
        inspect: impl FnOnce(&CryptoAdmissionPolicyV1) -> R,
    ) -> Result<R, BlockValidationError> {
        if profile_identity(profile).map_err(codec_error)? != self.0.profile {
            return Err(invalid(
                "selected pre-adoption profile changed before inspection",
            ));
        }
        Ok(inspect(&profile.crypto.policy))
    }

    /// Admit one explicit snapshot source into the destination State's original finite pool.
    /// JSON arguments are typed policy DATA projections, not authored genesis parameters. No
    /// synthetic CustomParameter is inserted into canonical snapshot or World bytes.
    ///
    /// # Errors
    /// Preserves changed-source, original decoder and finite-pool refusals. The returned context
    /// is usable only with the same Native signed root and original allocation pool.
    #[allow(clippy::too_many_arguments)]
    pub fn snapshot_context<'source>(
        &self,
        genesis: &SignedBlock,
        native_source: &'source AuthenticatedGenesis,
        profile: &LegacyGenesisV1,
        crypto_projection: &str,
        staking_projection: &str,
        budget: &AllocationBudget,
    ) -> Result<PreAdoptionSnapshotContextV1<'source>, PreAdoptionSnapshotSourceError> {
        self.require_original(genesis, native_source, profile)?;
        let owner = crate::pipeline_gas_policy::ParameterIngressAttemptError::observe(|| {
            AdmittedPreAdoptionParametersV1::try_admit(
                self,
                native_source,
                profile,
                crypto_projection,
                staking_projection,
                budget,
            )
        })?;
        Ok(PreAdoptionSnapshotContextV1 {
            native_source,
            owner,
        })
    }
}

#[derive(Clone, Copy, Default)]
struct OriginalSpan {
    start: usize,
    end: usize,
}

// The exact five raw strings and original curve sequence share one finite-pool backing.
// Fixed offsets live inside the prepaid shared graph; no String/Vec/Arc survives outside it.
struct RetainedRecipeOriginals {
    bytes: ChargedBuffer<u8>,
    spans: [OriginalSpan; 6],
}
impl RetainedRecipeOriginals {
    fn try_retain(
        profile: &LegacyGenesisV1,
        budget: &AllocationBudget,
    ) -> Result<Self, ParameterIngressError> {
        let strings = [
            profile.crypto.default_hash.as_str(),
            profile.crypto.sm2_distid_default.as_str(),
            profile.staking.stake_asset_id.as_str(),
            profile.staking.stake_escrow_account_id.as_str(),
            profile.staking.slash_sink_account_id.as_str(),
        ];
        let mut total = profile.crypto.allowed_curve_ids.len();
        for value in strings {
            total = total
                .checked_add(value.len())
                .ok_or(ParameterRetentionError::Admission(
                    AllocationRefusal::DemandOverflow,
                ))?;
        }
        let mut bytes = ChargedBuffer::new(total, budget)?;
        let mut spans = [OriginalSpan::default(); 6];
        for (index, value) in strings
            .iter()
            .map(|value| value.as_bytes())
            .chain(std::iter::once(profile.crypto.allowed_curve_ids.as_slice()))
            .enumerate()
        {
            let start = bytes.as_slice().len();
            for byte in value {
                bytes
                    .try_push(*byte)
                    .map_err(|_| ParameterRetentionError::PlanMismatch)?;
            }
            spans[index] = OriginalSpan {
                start,
                end: bytes.as_slice().len(),
            };
        }
        Ok(Self { bytes, spans })
    }
    fn original_bytes(&self, index: usize) -> Result<&[u8], PreAdoptionRecipeInvariant> {
        let span = self.spans.get(index).ok_or(PreAdoptionRecipeInvariant)?;
        self.bytes
            .as_slice()
            .get(span.start..span.end)
            .ok_or(PreAdoptionRecipeInvariant)
    }
    fn original_text(&self, index: usize) -> Result<&str, PreAdoptionRecipeInvariant> {
        std::str::from_utf8(self.original_bytes(index)?).map_err(|_| PreAdoptionRecipeInvariant)
    }
}

/// One funded immutable policy backing, retained only by this State's parameter versions.
/// It grants no genesis execution result, adoption, parameter-write or finality authority.
pub(crate) struct AdmittedPreAdoptionParametersV1(ChargedShared<PreAdoptionGraph>);
struct PreAdoptionGraph {
    source: SourceIdentity,
    crypto: AdmittedCryptoAdmissionPolicy,
    staking: AdmittedPublicLaneStakingPolicy,
    originals: RetainedRecipeOriginals,
}
impl AdmittedPreAdoptionParametersV1 {
    /// Decode selected public policy originals directly into the State's original finite pool.
    /// Reserve the shared shell first; every leaf keeps its own exact Native custody.
    pub(crate) fn try_admit(
        source: &PreAdoptionGenesisSourceV1,
        state_source: &AuthenticatedGenesis,
        profile: &LegacyGenesisV1,
        crypto_original: &str,
        staking_original: &str,
        budget: &AllocationBudget,
    ) -> Result<Self, ParameterIngressError> {
        let state_network = state_source.network_id();
        let state_root_scope = state_source.metadata().sumeragi_context.root_scope;
        if state_network != source.0.network || state_root_scope != source.0.root_scope {
            return Err(ParameterRetentionError::ForeignPreAdoptionScope.into());
        }
        if profile_identity(profile)? != source.0.profile {
            return Err(ParameterRetentionError::ForeignPreAdoptionScope.into());
        }
        let mut reservation = budget
            .try_reserve_bytes(ChargedShared::<PreAdoptionGraph>::allocation_layout().size())
            .map_err(ParameterRetentionError::from)?;
        let shell =
            ChargedShared::reserve_from(&mut reservation).map_err(ParameterRetentionError::from)?;
        let originals = RetainedRecipeOriginals::try_retain(profile, budget)?;
        let mut crypto_parser = json::Parser::new(crypto_original);
        crypto_parser.preflight_document()?;
        let crypto = AdmittedCryptoAdmissionPolicy::try_decode_json(&mut crypto_parser, budget)?;
        crypto_parser.finish_document()?;
        let mut staking_parser = json::Parser::new(staking_original);
        staking_parser.preflight_document()?;
        let staking =
            AdmittedPublicLaneStakingPolicy::try_decode_json(&mut staking_parser, budget)?;
        staking_parser.finish_document()?;
        staking.get().validate()?;
        if HashOf::try_new(crypto.get())? != source.0.crypto
            || HashOf::try_new(staking.get())? != source.0.staking
        {
            return Err(ParameterRetentionError::ForeignPreAdoptionScope.into());
        }
        Ok(Self(shell.initialize(PreAdoptionGraph {
            source: source.0,
            crypto,
            staking,
            originals,
        })))
    }
    pub(crate) fn crypto(&self) -> &CryptoAdmissionPolicyV1 {
        self.0.crypto.get()
    }
    pub(crate) fn staking(&self) -> &PublicLaneStakingPolicy {
        self.0.staking.get()
    }
    /// Borrow exact original historical recipe inputs from this same funded owner.
    /// Raw identifier/hash/SM2 spellings are never reconstructed from normalized IDs.
    pub(crate) fn recipe_profile(
        &self,
    ) -> Result<actual::LegacyGenesisRefV1<'_>, PreAdoptionRecipeInvariant> {
        let raw = &self.0.originals;
        let staking = self.staking();
        Ok(actual::LegacyGenesisRefV1 {
            crypto: actual::LegacyGenesisCryptoRefV1 {
                default_hash: raw.original_text(0)?,
                allowed_signing: self.crypto().allowed_algorithms(),
                sm2_distid_default: raw.original_text(1)?,
                allowed_curve_ids: raw.original_bytes(5)?,
            },
            staking: actual::LegacyGenesisStakingRefV1 {
                min_validator_stake: &staking.min_validator_stake,
                max_stake_shares_per_validator: staking.max_stake_shares_per_validator,
                max_pending_unbonds_per_share: staking.max_pending_unbonds_per_share,
                unbonding_delay: std::time::Duration::from_millis(staking.unbonding_delay_ms),
                max_slash_bps: staking.max_slash_bps,
                stake_asset_id: raw.original_text(2)?,
                stake_escrow_account_id: raw.original_text(3)?,
                slash_sink_account_id: raw.original_text(4)?,
            },
        })
    }
    pub(crate) fn require_scope(
        &self,
        state_source: &AuthenticatedGenesis,
        budget: &AllocationBudget,
    ) -> Result<(), ParameterRetentionError> {
        if self.0.source.network != state_source.network_id()
            || self.0.source.root_scope != state_source.metadata().sumeragi_context.root_scope
        {
            return Err(ParameterRetentionError::ForeignPreAdoptionScope);
        }
        if !self.belongs_to(budget) {
            return Err(ParameterRetentionError::ForeignPool);
        }
        Ok(())
    }
    pub(crate) fn belongs_to(&self, budget: &AllocationBudget) -> bool {
        self.0.belongs_to(budget)
            && self.0.crypto.belongs_to(budget)
            && self.0.staking.belongs_to(budget)
            && self.0.originals.bytes.belongs_to(budget)
    }
    pub(crate) fn same_owner(&self, other: &Self) -> bool {
        ChargedShared::ptr_eq(&self.0, &other.0)
    }
}
impl Clone for AdmittedPreAdoptionParametersV1 {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}
impl PartialEq for AdmittedPreAdoptionParametersV1 {
    fn eq(&self, other: &Self) -> bool {
        self.same_owner(other)
    }
}
impl Eq for AdmittedPreAdoptionParametersV1 {}
impl std::fmt::Debug for AdmittedPreAdoptionParametersV1 {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.debug_struct("AdmittedPreAdoptionParametersV1")
            .field("source", &self.0.source)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
#[path = "pre_adoption/tests.rs"]
mod tests;

/// Structural fixture support only. This cannot authenticate production source or be compiled
/// into a node. Its synthetic identities exercise physical owner/decoder boundaries only.
#[cfg(test)]
pub(crate) mod fixture {
    use super::*;
    use iroha_config::parameters::actual::{LegacyGenesisCryptoV1, LegacyGenesisStakingV1};
    use iroha_data_model::asset::AssetDefinitionId;
    use std::{num::NonZeroU32, time::Duration};

    pub(crate) fn profile() -> LegacyGenesisV1 {
        let _scope = iroha_data_model::account::address::ChainDiscriminantGuard::enter(369);
        let account = iroha_test_samples::ALICE_ID.clone();
        let literal = account.canonical_i105().expect("public fixture identity");
        let crypto = CryptoAdmissionPolicyV1::new(vec![iroha_crypto::Algorithm::Ed25519]).unwrap();
        let staking = PublicLaneStakingPolicy {
            min_validator_stake: 3_u64.into(),
            max_stake_shares_per_validator: NonZeroU32::new(17).unwrap(),
            max_pending_unbonds_per_share: NonZeroU32::new(2).unwrap(),
            unbonding_delay_ms: 73_000,
            max_slash_bps: 700,
            stake_asset_id: AssetDefinitionId::parse_address_literal(
                "6TEAJqbb8oEPmLncoNiMRbLEK6tw",
            )
            .unwrap(),
            stake_escrow_account_id: account.clone(),
            slash_sink_account_id: account,
        };
        LegacyGenesisV1 {
            crypto: LegacyGenesisCryptoV1 {
                default_hash: "blake2b-256".into(),
                allowed_signing: vec![iroha_crypto::Algorithm::Ed25519],
                sm2_distid_default: "1234567812345678".into(),
                allowed_curve_ids: vec![1],
                policy: crypto,
            },
            staking: LegacyGenesisStakingV1 {
                min_validator_stake: staking.min_validator_stake.clone(),
                max_stake_shares_per_validator: staking.max_stake_shares_per_validator,
                max_pending_unbonds_per_share: staking.max_pending_unbonds_per_share,
                unbonding_delay: Duration::from_millis(staking.unbonding_delay_ms),
                max_slash_bps: staking.max_slash_bps,
                stake_asset_id: staking.stake_asset_id.canonical_address(),
                stake_escrow_account_id: literal.clone(),
                slash_sink_account_id: literal,
                policy: staking,
            },
        }
    }
    pub(crate) fn source(
        profile: &LegacyGenesisV1,
    ) -> (PreAdoptionGenesisSourceV1, AuthenticatedGenesis) {
        let (_, source, native) = source_with_original(profile);
        (source, native)
    }
    pub(crate) fn source_with_original(
        profile: &LegacyGenesisV1,
    ) -> (
        SignedBlock,
        PreAdoptionGenesisSourceV1,
        AuthenticatedGenesis,
    ) {
        let original = crate::sumeragi::epoch::tests::genesis_fixture(
            iroha_data_model::parameter::system::SumeragiConsensusMode::Permissioned,
            1,
            false,
        );
        let native = authenticated_genesis(&original).unwrap();
        let source = PreAdoptionGenesisSourceV1(SourceIdentity {
            network: native.network_id(),
            root_scope: native.metadata().sumeragi_context.root_scope,
            genesis: native.network_id().into_genesis_hash(),
            configured_authority: HashOf::new(&*iroha_test_samples::ALICE_ID),
            profile: profile_identity(profile).unwrap(),
            crypto: HashOf::new(&profile.crypto.policy),
            staking: HashOf::new(&profile.staking.policy),
            signed_execution_policy: [11; 32],
            signed_amx_context: [12; 32],
        });
        (original, source, native)
    }
    pub(crate) fn context<'source>(
        native_source: &'source AuthenticatedGenesis,
        owner: &AdmittedPreAdoptionParametersV1,
    ) -> PreAdoptionSnapshotContextV1<'source> {
        PreAdoptionSnapshotContextV1 {
            native_source,
            owner: owner.clone(),
        }
    }
    pub(crate) fn owner(
        pool: &AllocationBudget,
    ) -> (AuthenticatedGenesis, AdmittedPreAdoptionParametersV1) {
        let profile = profile();
        let (source, native) = source(&profile);
        let crypto = json::to_json(&profile.crypto.policy).unwrap();
        let staking = json::to_json(&profile.staking.policy).unwrap();
        let owner = AdmittedPreAdoptionParametersV1::try_admit(
            &source, &native, &profile, &crypto, &staking, pool,
        )
        .unwrap();
        (native, owner)
    }
}
