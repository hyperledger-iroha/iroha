//! Nonshipping signed Parliament history, without authoritative state injection.
//!
//! The test owns participant and validator keys, but every proposal, key installation,
//! ballot and support attestation enters through normal signed instructions. Native block
//! execution alone constructs the governance certificate, enacts its schedule and activates
//! the selected runtime. Cryptographic fixture transcripts do not claim a live DKG ceremony.

use std::{collections::BTreeMap, num::NonZeroU64};

use iroha_config::parameters::actual::{Governance, ParliamentTimedOvn};
use iroha_crypto::{
    Algorithm, Hash, KeyPair, Signature,
    threshold_bls::{
        AdaptiveThresholdBlsParameters, AdaptiveThresholdBlsSecretShare, DasRenDealerSecret,
        ThresholdBlsSession, TleReleasePurpose,
    },
    timed_ovn::{TimedOvnChoiceV1, TimedOvnRegistrationSecretV1},
};
use iroha_data_model::{
    account::{Account, AccountId},
    asset::{AssetBalancePolicy, AssetDefinition, AssetId},
    consensus::{
        GLOBAL_THRESHOLD_BEACON_VERSION_V1, GlobalThresholdBeaconChainAnchorV1,
        GlobalThresholdBeaconDkgSessionV1, GlobalThresholdBeaconPulseContextV1,
    },
    governance::types::{
        BallotAttemptId, BodyElectionAttemptId, BodyElectionAttemptStatusV1, GovernanceAttemptId,
        GovernanceAttemptStatusV1, ParliamentBody, ProposalKind,
        parliament_ballot_participant_hash_v1, parliament_quorum_seats_v1,
    },
    isi::{
        Grant, InstructionBox, Mint, Register,
        consensus_keys::{
            ApplyThresholdKeyLifecycleCertificateV1, ThresholdKeyLifecycleActionV1,
            ThresholdKeyLifecycleCertificateV1, ThresholdKeyLifecycleSignatureV1,
        },
        governance::{
            CreateParliamentGovernanceAttemptV1, ParliamentEndorsePublicFindingV1,
            ParliamentFinalizeOpenedBallotV1, ParliamentFreezeTimedOvnCorpusV1,
            ParliamentInvitationDecisionV1, ParliamentLifecycleTransitionV1,
            ParliamentRecordInvitationResponseV1, ParliamentRegisterBallotParticipantV1,
            ParliamentTleFinalReleaseSignatureV1, ProposeRuntimeUpgradeProposal, RegisterCitizen,
            SubmitParliamentLifecycleTransitionV1,
        },
        runtime_upgrade::AttestRuntimeSupportV1,
    },
    parameter::{
        Parameter,
        runtime_upgrade_policy::RuntimeUpgradePolicyV1,
        system::{SumeragiConsensusMode, SumeragiNposParameters, SumeragiParameter},
    },
    runtime::lifecycle::{ChangeSetStatusV1, ChangeSetV1, RuntimeNoticeV1, RuntimeUpgradeActionV1},
    transaction::SignedTransaction,
};
use iroha_executor_data_model::permission::governance::{
    CanManageParliament, CanProposeRuntimeChangeSet,
};
use iroha_model_base::peer::PeerId;
use iroha_primitives::numeric::NumericSpec;
use mv::storage::StorageReadOnly;
use rand::{SeedableRng, rngs::StdRng};

use super::{CertifiedTestChain, Signers, TestChainConfig, fixture_keys};
use crate::{
    beacon::{
        FinalizedGlobalThresholdBeaconKeySessionRecordV1, GlobalThresholdBeaconPartialSignerV1,
        GlobalThresholdBeaconPulseAggregatorV1, global_threshold_beacon_roster_hash_v1,
        prepared_session_and_signers_fixture_for_keys_v1,
    },
    governance::{
        parliament::{ParliamentAttemptStateV1, plan_parliament_attempt_v1},
        timed_ovn::TimedOvnLifecycleStateV1,
    },
    runtime::{attestation, change_set::PublishedDefinitions, release_catalog},
    state::{
        THRESHOLD_KEY_LIFECYCLE_CERTIFICATE_VERSION_V1, WorldReadOnly,
        threshold_key_lifecycle_certificate_preimage_v1,
        verify_threshold_key_lifecycle_certificate_v1,
    },
    tle_release::{
        InMemoryTlePartialReleaseSignerV1, TlePartialReleaseSignerV1, ValidatedTleKeySessionV1,
        authorize_parliament_timed_ovn_casting_context_v1, authorize_parliament_tle_release_v1,
    },
};

const EPOCH_BLOCKS: u64 = 32;
const ACTIVATION_BUDGET_BLOCKS: u64 = 256;
const CITIZENS: u8 = 24;

fn error(value: impl std::fmt::Display) -> String {
    value.to_string()
}

fn key(label: &str) -> KeyPair {
    KeyPair::from_seed(label.as_bytes().to_vec(), Algorithm::Ed25519)
}

fn account(key: &KeyPair) -> AccountId {
    AccountId::new(key.public_key().clone())
}

fn hash(label: &[u8]) -> [u8; 32] {
    Hash::new(label).into()
}

/// Original engineering actors and phase policy authored before signed genesis.
pub struct ParliamentRuntimeFixture {
    manager: KeyPair,
    citizens: BTreeMap<AccountId, KeyPair>,
    governance: Governance,
}

/// Evidence identities produced by the actual approved and activated native history.
pub struct ParliamentRuntimeActivation {
    /// Exact runtime change set admitted, approved, attested and activated.
    pub change_set: ChangeSetV1,
    /// Exact Parliament attempt which constructed the approval certificate.
    pub governance_attempt_id: GovernanceAttemptId,
    /// Native block height which enacted the approved scheduling operation.
    pub enacted_height: u64,
    /// Native effective block height which selected the successor runtime.
    pub activated_height: u64,
}

impl ParliamentRuntimeFixture {
    /// Add signed genesis actors, positive citizenship bond policy, NPoS cadence and explicit
    /// engineering governance policy while retaining the caller's existing instructions,
    /// assets, routes and unrelated parameters. No new runtime selection is installed.
    ///
    /// # Errors
    /// Refuses an already authored NPoS/runtime-upgrade policy or invalid fixture policy.
    pub fn configure(config: &mut TestChainConfig) -> Result<Self, String> {
        let npos = SumeragiNposParameters {
            epoch_length_blocks: NonZeroU64::new(EPOCH_BLOCKS).unwrap(),
            epoch_seed: hash(b"certified-parliament-runtime-epoch"),
            evidence_horizon_blocks: 1,
            slashing_delay_blocks: 1,
            ..SumeragiNposParameters::default()
        };
        npos.validate().map_err(error)?;
        let npos_parameter = npos.clone().into_custom_parameter();
        if config.genesis_parameters.iter().any(|parameter| {
            matches!(parameter, Parameter::Custom(custom)
                if custom.id() == npos_parameter.id()
                || custom.id() == RuntimeUpgradePolicyV1::parameter_id())
                || matches!(
                    parameter,
                    Parameter::Sumeragi(SumeragiParameter::EpochLengthBlocks(_))
                )
        }) {
            return Err(
                "Parliament fixture requires unassigned NPoS and runtime-upgrade genesis policies"
                    .into(),
            );
        }
        let escrow = account(&key("certified-parliament-runtime-citizenship-escrow"));
        let mut governance = config.governance.clone().unwrap_or_default();
        if governance.citizenship_bond_amount.is_zero() {
            return Err("Parliament fixture requires a positive citizenship bond".into());
        }
        governance.citizenship_asset_id = npos.xor_asset_definition_id.clone();
        governance.citizenship_escrow_account = escrow.clone();
        governance.parliament_alternate_size = 0;
        governance.rules_committee_size = 3;
        governance.agenda_council_size = 3;
        governance.interest_panel_size = 3;
        governance.review_panel_size = 3;
        governance.coordination_council_size = 3;
        governance.oversight_committee_size = 3;
        governance.policy_jury_size = 3;
        governance.confirmation_jury_size = 3;
        governance.parliament_sortition_pulse_delay_blocks = 2;
        governance.parliament_invitation_phase_blocks = 8;
        governance.parliament_public_finding_phase_blocks = 8;
        governance.min_enactment_delay = 3;
        governance.parliament_timed_ovn = ParliamentTimedOvn {
            registration_phase_blocks: 4,
            survivor_freeze_phase_blocks: 3,
            commitment_phase_blocks: 2,
            release_delay_blocks: 2,
            opening_phase_blocks: 8,
            max_ballot_retries: 0,
            max_corpus_entries: 3,
        };
        governance.parliament_timed_ovn.assert_valid();
        config.consensus_mode = SumeragiConsensusMode::Npos;
        config.clock_bootstrap_in_genesis = true;
        config.governance = Some(governance.clone());
        let notice = RuntimeNoticeV1 {
            blocks: 4,
            ms: 10,
            approval_cushion_ms: 3,
        };
        config.genesis_parameters.extend([
            Parameter::Sumeragi(SumeragiParameter::EpochLengthBlocks(
                npos.epoch_length_blocks,
            )),
            Parameter::Custom(npos_parameter),
            Parameter::Custom(
                RuntimeUpgradePolicyV1 {
                    activation: notice,
                    disable: notice,
                }
                .to_custom_parameter()
                .map_err(error)?,
            ),
        ]);
        let manager = config.genesis_key.clone();
        config.genesis_instructions.extend([
            Register::account(Account::new(escrow)).into(),
            Register::asset_definition(AssetDefinition::new(
                npos.xor_asset_definition_id.clone(),
                "Parliament fixture XOR",
                NumericSpec::fractional(9),
                AssetBalancePolicy::Global,
                None,
            ))
            .into(),
            Grant::account_permission(CanManageParliament, account(&manager)).into(),
            Grant::account_permission(CanProposeRuntimeChangeSet, account(&manager)).into(),
        ]);
        let citizens = (0..CITIZENS)
            .map(|index| {
                let key = key(&format!("certified-parliament-runtime-citizen-{index}"));
                (account(&key), key)
            })
            .collect::<BTreeMap<_, _>>();
        config.genesis_instructions.extend(
            citizens
                .keys()
                .map(|citizen| Register::account(Account::new(citizen.clone())).into()),
        );
        Ok(Self {
            manager,
            citizens,
            governance,
        })
    }

    /// Approve one compiled release module through genuine Parliament instructions and
    /// activate it with every actual validator's support at the exact effective height.
    /// The returned chain history is engineering evidence, not release provenance.
    ///
    /// # Errors
    /// Refuses wrong fixture actors/policies, any rejected native action, phase timeout,
    /// unsupported module, missing approval, missing support or lapsed activation.
    pub fn activate_release_module(
        &self,
        chain: &mut CertifiedTestChain,
        module: &str,
    ) -> Result<ParliamentRuntimeActivation, String> {
        if chain.state().governance_snapshot().parliament_timed_ovn
            != self.governance.parliament_timed_ovn
        {
            return Err("Parliament fixture governance differs from signed genesis".into());
        }
        let validators = fixture_keys();
        let roster = validators
            .iter()
            .map(|key| PeerId::new(key.public_key().clone()))
            .collect::<Vec<_>>();
        if chain
            .validators()
            .iter()
            .map(|(peer, _)| peer)
            .ne(roster.iter())
        {
            return Err("Parliament fixture requires its exact original committee custody".into());
        }
        let tle_signers = self.install_keys(chain, &validators, &roster)?;
        self.fund_and_register_citizens(chain)?;
        self.before_ordinary_carrier(chain)?;
        let minimum_height = chain
            .height()
            .checked_add(ACTIVATION_BUDGET_BLOCKS)
            .ok_or("fixture effective height overflow")?;
        // Leave the consuming mint fixture at least eight ordinary carriers before the
        // next native pulse, without changing any already signed transaction inputs.
        let effective_height = minimum_height
            .checked_add(EPOCH_BLOCKS - 1)
            .and_then(|height| (height / EPOCH_BLOCKS).checked_mul(EPOCH_BLOCKS))
            .and_then(|height| height.checked_add(8))
            .ok_or("fixture activation alignment overflow")?;
        let catalog = release_catalog().map_err(error)?;
        let change = {
            let view = chain.state().view();
            catalog
                .activation(
                    module,
                    view.world.runtime_selection.get(),
                    &PublishedDefinitions(&view.world.runtime_definitions),
                    chain.network_id(),
                    effective_height,
                    hash(b"engineering-instruction-only-parliament-fixture"),
                )
                .map_err(error)?
        };
        let change_id = change.id().map_err(error)?;
        self.submit(
            chain,
            &self.manager,
            vec![
                ProposeRuntimeUpgradeProposal {
                    action: RuntimeUpgradeActionV1::Schedule(change.clone()),
                }
                .into(),
            ],
        )?;
        let proposal = {
            let view = chain.state().view();
            let proposal = view
                .world
                .governance_proposals()
                .iter()
                .find_map(|(_, record)| match &record.kind {
                    ProposalKind::RuntimeUpgrade(proposal)
                        if proposal.action == RuntimeUpgradeActionV1::Schedule(change.clone()) =>
                    {
                        Some(record.kind.clone())
                    }
                    _ => None,
                })
                .ok_or("native runtime proposal was not stored")?;
            proposal
        };
        let create = CreateParliamentGovernanceAttemptV1 {
            proposal,
            attempt_sequence: 0,
        };
        let attempt_id = create.governance_attempt_id();
        self.submit(chain, &self.manager, vec![create.into()])?;
        let mut ballot_secrets = BTreeMap::new();
        let enacted_height = loop {
            if chain.height() + 8 >= effective_height {
                return Err(
                    "genuine Parliament approval exceeded its bounded fixture window".into(),
                );
            }
            self.before_ordinary_carrier(chain)?;
            if chain
                .state()
                .view()
                .world
                .runtime_selection
                .get()
                .id()
                .map_err(error)?
                != change.predecessor
            {
                return Err("runtime selection changed before native activation".into());
            }
            let attempt = Self::attempt(chain, attempt_id)?;
            match attempt.attempt().status {
                GovernanceAttemptStatusV1::Enacted => {
                    break attempt.terminal_height().ok_or("missing enacted height")?;
                }
                GovernanceAttemptStatusV1::Active | GovernanceAttemptStatusV1::Certified => {}
                status => {
                    return Err(format!(
                        "Parliament attempt terminated without enactment: {status:?}"
                    ));
                }
            }
            if self.participant_work(
                chain,
                attempt_id,
                &attempt,
                &mut ballot_secrets,
                &tle_signers,
            )? {
                continue;
            }
            let plan = {
                let view = chain.state().view();
                plan_parliament_attempt_v1(&view, &chain.network_id(), &self.governance, attempt_id)
                    .ok_or("native Parliament planner lost the attempt")?
                    .2
            };
            let mut transitions = plan.due;
            for exact in plan.exact {
                if exact.height != chain.height() + 1 {
                    continue;
                }
                if let ParliamentLifecycleTransitionV1::RegisterBallotAttempt(ref ballot) =
                    exact.transition
                {
                    if (ballot.release_height + 1) % EPOCH_BLOCKS != 0 {
                        continue;
                    }
                }
                transitions.push(exact.transition);
            }
            if transitions.iter().any(|transition| {
                matches!(
                    transition,
                    ParliamentLifecycleTransitionV1::FailBallotNoResult(_)
                        | ParliamentLifecycleTransitionV1::FailBodyElectionNoRoster(_)
                        | ParliamentLifecycleTransitionV1::FailPublicFindingNoResult(_)
                )
            }) {
                return Err(format!(
                    "native Parliament phase would fail at {}: {transitions:?}",
                    chain.height() + 1
                ));
            }
            if transitions.is_empty() {
                self.advance(chain)?;
            } else {
                self.transitions(chain, &self.manager, attempt_id, transitions)?;
            }
        };
        let scheduled = chain
            .state()
            .view()
            .world
            .runtime_change_sets()
            .get(&change_id)
            .cloned()
            .ok_or("Parliament did not schedule the approved change set")?;
        if scheduled.status != ChangeSetStatusV1::Scheduled || scheduled.change_set != change {
            return Err("native approved schedule differs from the original proposal".into());
        }
        // An explicitly local build identity is honest engineering evidence. The caller's
        // release custody is independently qualified by the official build corridor.
        let build = crate::release_identity::BuildIdentity::from_compiled_parts(
            env!("CARGO_PKG_VERSION"),
            Some("local-fast-build"),
            None,
            None,
            None,
            None,
        )
        .map_err(error)?;
        let release = attestation::release_digest(&build.status(), catalog).map_err(error)?;
        let committee = roster
            .iter()
            .map(|peer| peer.public_key().clone())
            .collect::<Vec<_>>();
        for validator in &validators {
            self.before_ordinary_carrier(chain)?;
            let signed = {
                let view = chain.state().view();
                attestation::sign_support(
                    view.world(),
                    &committee,
                    chain.height(),
                    change_id,
                    validator,
                    release,
                )
                .map_err(error)?
            };
            self.submit(
                chain,
                &self.manager,
                vec![
                    AttestRuntimeSupportV1 {
                        attestation: signed,
                    }
                    .into(),
                ],
            )?;
        }
        while chain.height() < effective_height {
            self.advance(chain)?;
            if chain.height() < effective_height
                && chain
                    .state()
                    .view()
                    .world
                    .runtime_selection
                    .get()
                    .id()
                    .map_err(error)?
                    != change.predecessor
            {
                return Err(
                    "runtime selection changed before its approved effective height".into(),
                );
            }
        }
        let view = chain.state().view();
        let record = view
            .world
            .runtime_change_sets()
            .get(&change_id)
            .ok_or("approved schedule disappeared")?;
        if record.status != ChangeSetStatusV1::Activated(effective_height)
            || view.world.runtime_selection.get().id().map_err(error)? != change.successor
        {
            return Err(format!(
                "native runtime activation did not select its approved successor: {:?}",
                record.status
            ));
        }
        Ok(ParliamentRuntimeActivation {
            change_set: change,
            governance_attempt_id: attempt_id,
            enacted_height,
            activated_height: effective_height,
        })
    }

    fn attempt(
        chain: &CertifiedTestChain,
        id: GovernanceAttemptId,
    ) -> Result<ParliamentAttemptStateV1, String> {
        chain
            .state()
            .view()
            .world
            .parliament_attempts()
            .get(&id)
            .cloned()
            .ok_or("Parliament attempt missing".into())
    }

    fn fund_and_register_citizens(&self, chain: &mut CertifiedTestChain) -> Result<(), String> {
        // The frozen FASTPQ intrinsic bound applies to each genuine transaction.
        // Funding stays outside the separately bounded signed-genesis input budget.
        let accounts = self.citizens.keys().cloned().collect::<Vec<_>>();
        for batch in accounts.chunks(4) {
            self.submit(
                chain,
                &self.manager,
                batch
                    .iter()
                    .map(|citizen| {
                        Mint::asset_quantity(
                            self.governance.citizenship_bond_amount.clone(),
                            AssetId::new(
                                self.governance.citizenship_asset_id.clone(),
                                citizen.clone(),
                            ),
                        )
                        .into()
                    })
                    .collect(),
            )?;
        }
        // The frozen source policy also bounds network inputs per carrier. Each citizen
        // still signs its own original registration; split genuine carriers rather than
        // widening the policy or replacing the signatures with a manager authorization.
        let citizens = self.citizens.iter().collect::<Vec<_>>();
        for batch in citizens.chunks(4) {
            self.before_ordinary_carrier(chain)?;
            let at_ms = chain.committed(chain.height()).block_time_ms() + 1;
            let registrations = batch
                .iter()
                .map(|(citizen, signer)| {
                    chain.sign(
                        signer,
                        [RegisterCitizen {
                            owner: (*citizen).clone(),
                            amount: self.governance.citizenship_bond_amount.clone(),
                        }
                        .into()],
                        at_ms,
                    )
                })
                .collect();
            if chain.commit(registrations).iter().any(|accepted| !accepted) {
                return Err("native citizen-signed positive bond registration was rejected".into());
            }
        }
        Ok(())
    }

    fn submit(
        &self,
        chain: &mut CertifiedTestChain,
        signer: &KeyPair,
        instructions: Vec<InstructionBox>,
    ) -> Result<(), String> {
        self.before_ordinary_carrier(chain)?;
        let transaction = chain.sign(
            signer,
            instructions,
            chain.committed(chain.height()).block_time_ms() + 1,
        );
        let results = chain.commit(vec![transaction]);
        if results != vec![true] {
            return Err(format!(
                "native Parliament fixture transaction rejected at {}: {:?}",
                chain.height(),
                chain
                    .committed(chain.height())
                    .block()
                    .network_output_at(0)
                    .map(|(_, output)| &output.result.0)
            ));
        }
        Ok(())
    }

    fn transitions(
        &self,
        chain: &mut CertifiedTestChain,
        signer: &KeyPair,
        id: GovernanceAttemptId,
        transitions: Vec<ParliamentLifecycleTransitionV1>,
    ) -> Result<(), String> {
        self.submit(
            chain,
            signer,
            transitions
                .into_iter()
                .map(|transition| {
                    SubmitParliamentLifecycleTransitionV1 {
                        governance_attempt_id: id,
                        transition,
                    }
                    .into()
                })
                .collect(),
        )
    }

    fn before_ordinary_carrier(&self, chain: &mut CertifiedTestChain) -> Result<(), String> {
        while (chain.height() + 2) % EPOCH_BLOCKS == 0 || (chain.height() + 1) % EPOCH_BLOCKS == 0 {
            self.advance(chain)?;
        }
        Ok(())
    }

    fn advance(&self, chain: &mut CertifiedTestChain) -> Result<(), String> {
        self.commit_ordinary_carrier(chain, None, Vec::new())
            .map(|_| ())
    }

    /// Execute ordinary signed work with the fixture's genuine native beacon
    /// control witness when this authenticated NPoS epoch requires one.
    /// Transaction bytes and the requested block time remain unchanged; normal
    /// production payload, native epoch and threshold-witness admission all run.
    /// # Errors
    /// Returns the original beacon custody/context/threshold verification error.
    pub fn commit_ordinary_carrier(
        &self,
        chain: &mut CertifiedTestChain,
        time_ms: Option<u64>,
        transactions: Vec<SignedTransaction>,
    ) -> Result<Vec<bool>, String> {
        let height = chain.height() + 1;
        if (height + 1) % EPOCH_BLOCKS != 0 {
            return Ok(chain.commit_with(time_ms, transactions, Signers::Quorum));
        }
        let (epoch, session) = {
            let view = chain.state().view();
            let epoch = view
                .world
                .consensus_schedule()
                .ready(height)
                .map_err(error)?
                .epoch
                .clone();
            let id = view
                .world
                .active_global_beacon_key_session()
                .ok_or("native beacon key missing")?;
            let record = view
                .world
                .global_beacon_key_sessions()
                .get(&id)
                .ok_or("native beacon record missing")?;
            if !record.is_active_at(height) {
                return Err("native beacon key is not active at its pulse".into());
            }
            (epoch, record.session.clone())
        };
        let parent = chain.committed(height - 1);
        let epoch_id = super::super::schedule::core_epoch(&epoch)
            .map_err(error)?
            .id;
        let mut aggregator = GlobalThresholdBeaconPulseAggregatorV1::new(
            session,
            height,
            GlobalThresholdBeaconChainAnchorV1 {
                height: height - 1,
                block_hash: parent.block_hash(),
            },
            GlobalThresholdBeaconPulseContextV1 {
                instance: chain.instance.0,
                epoch: epoch_id.epoch,
                epoch_context_id: epoch_id.context.0,
                parent_consensus_hash: parent.core_hash().0,
                parent_result: parent.result().0,
            },
        )
        .map_err(error)?;
        let signers = chain
            .npos_beacon_signers
            .as_ref()
            .ok_or("original native beacon signing custody missing")?;
        for signer in signers.iter().take(2) {
            aggregator
                .accept_partial(
                    signer
                        .sign_partial(aggregator.session(), aggregator.payload())
                        .map_err(error)?,
                )
                .map_err(error)?;
        }
        let pulse = aggregator.finalize().map_err(error)?;
        let control = super::super::epoch_beacon::control::encode(Some(&pulse)).map_err(error)?;
        Ok(chain.commit_with_control(time_ms, transactions, Signers::Quorum, control))
    }

    fn install_keys(
        &self,
        chain: &mut CertifiedTestChain,
        validators: &[KeyPair],
        roster: &[PeerId],
    ) -> Result<Vec<InMemoryTlePartialReleaseSignerV1>, String> {
        if chain.npos_beacon_signers.is_some() {
            return Err("Parliament fixture refuses replacing existing beacon custody".into());
        }
        let budget = chain.state().ivm_execution_budget();
        let (session, signers) = prepared_session_and_signers_fixture_for_keys_v1(
            GlobalThresholdBeaconDkgSessionV1 {
                version: GLOBAL_THRESHOLD_BEACON_VERSION_V1,
                network_id: chain.network_id(),
                session_id: hash(b"certified-parliament-runtime-beacon"),
                attempt_id: hash(b"certified-parliament-runtime-beacon"),
                authority_generation: 0,
                roster_hash: global_threshold_beacon_roster_hash_v1(roster),
                committee_size: 4,
                threshold: 2,
                start_height: 1,
                commitments_end_height: 2,
                deliveries_end_height: 3,
                acceptances_end_height: 4,
            },
            validators,
            &budget,
        );
        while chain.height() < session.record().adaptive_dkg.finalized_at_height {
            chain.commit(Vec::new());
        }
        let record = FinalizedGlobalThresholdBeaconKeySessionRecordV1::new(
            session.record().clone(),
            &budget,
        )
        .map_err(error)?;
        self.install_key(
            chain,
            validators,
            roster,
            ThresholdKeyLifecycleActionV1::FinalizeGlobalBeaconKey,
            record.session.session_id,
            record.session.transcript_hash,
            norito::encode_canonical(&record).map_err(error)?,
        )?;
        // Local signing custody is not chain authority: the previous instruction installed
        // and verified the public record. Later pulses resolve that exact committed record.
        chain.npos_beacon_signers = Some(signers);
        let threshold_session = ThresholdBlsSession::<TleReleasePurpose>::new(
            *chain.network_id().as_bytes(),
            hash(b"certified-parliament-runtime-tle"),
            global_threshold_beacon_roster_hash_v1(roster),
            4,
            2,
        )
        .map_err(error)?;
        let parameters =
            AdaptiveThresholdBlsParameters::derive(&threshold_session).map_err(error)?;
        let mut rng = StdRng::from_seed(hash(b"certified-parliament-runtime-tle-dealers"));
        let mut secrets = Vec::new();
        let mut dealers = Vec::new();
        for index in 1..=4 {
            let (secret, dealer) =
                DasRenDealerSecret::generate_with_rng(&parameters, index, &mut rng)
                    .map_err(error)?;
            secrets.push(secret);
            dealers.push(dealer);
        }
        let session = ValidatedTleKeySessionV1::from_qualified_dealers(
            threshold_session,
            &dealers,
            &[1, 2, 3, 4],
            hash(b"certified-parliament-runtime-tle-transcript"),
        )
        .map_err(error)?;
        let mut providers = Vec::new();
        for recipient in 1..=2 {
            let contributions = secrets
                .iter()
                .zip(&dealers)
                .map(|(secret, dealer)| {
                    secret
                        .private_share(&parameters, dealer, recipient)
                        .map_err(error)
                })
                .collect::<Result<Vec<_>, _>>()?;
            let share = AdaptiveThresholdBlsSecretShare::from_dealer_shares(
                session.transcript(),
                &contributions,
            )
            .map_err(error)?;
            providers.push(
                InMemoryTlePartialReleaseSignerV1::from_validated_share(session.clone(), share)
                    .map_err(error)?,
            );
        }
        let public = session.public_state();
        self.install_key(
            chain,
            validators,
            roster,
            ThresholdKeyLifecycleActionV1::InstallParliamentTleKey,
            *public.key_session_id.as_bytes(),
            public.transcript_hash,
            norito::encode_canonical(public).map_err(error)?,
        )?;
        Ok(providers)
    }

    fn install_key(
        &self,
        chain: &mut CertifiedTestChain,
        validators: &[KeyPair],
        roster: &[PeerId],
        action: ThresholdKeyLifecycleActionV1,
        session_id: [u8; 32],
        transcript_hash: [u8; 32],
        public_state: Vec<u8>,
    ) -> Result<(), String> {
        self.before_ordinary_carrier(chain)?;
        let mut certificate = ThresholdKeyLifecycleCertificateV1 {
            version: THRESHOLD_KEY_LIFECYCLE_CERTIFICATE_VERSION_V1,
            action,
            expected_active_session_id: None,
            effective_height: chain.height() + 1,
            network_id: chain.network_id(),
            roster_hash: global_threshold_beacon_roster_hash_v1(roster),
            committee_size: 4,
            quorum: 3,
            session_id,
            transcript_hash,
            public_state,
            signatures: Vec::new(),
        };
        let preimage =
            threshold_key_lifecycle_certificate_preimage_v1(&certificate).map_err(error)?;
        certificate.signatures = validators
            .iter()
            .take(3)
            .enumerate()
            .map(|(index, key)| {
                Ok(ThresholdKeyLifecycleSignatureV1 {
                    signer_index: index as u16,
                    signature: Signature::try_new(key.private_key(), &preimage).map_err(error)?,
                })
            })
            .collect::<Result<Vec<_>, String>>()?;
        verify_threshold_key_lifecycle_certificate_v1(
            &certificate,
            &chain.network_id(),
            chain.height() + 1,
            roster,
        )
        .map_err(error)?;
        self.submit(
            chain,
            &self.manager,
            vec![ApplyThresholdKeyLifecycleCertificateV1 { certificate }.into()],
        )
    }

    fn participant_work(
        &self,
        chain: &mut CertifiedTestChain,
        id: GovernanceAttemptId,
        attempt: &ParliamentAttemptStateV1,
        secrets: &mut BTreeMap<BallotAttemptId, Vec<TimedOvnRegistrationSecretV1>>,
        tle_signers: &[InMemoryTlePartialReleaseSignerV1],
    ) -> Result<bool, String> {
        // Timed ballot custody has its own short native deadlines. Service it before
        // independent public findings so batching those findings cannot consume the
        // ballot registration or opening window.
        if self.ballot_work(chain, id, attempt, secrets, tle_signers)? {
            return Ok(true);
        }
        // Sign every member response independently. Many signed actors may share one native
        // carrier; no manager instruction can substitute for a selected member's authority.
        let mut transactions = Vec::<SignedTransaction>::new();
        for required in attempt.required_bodies() {
            let election_id = BodyElectionAttemptId::derive_v1(id, required.body, 0);
            let Some(election) = attempt.election(&election_id) else {
                continue;
            };
            if election.attempt().status == BodyElectionAttemptStatusV1::AcceptingInvitations {
                for assignment in election.primary_assignments() {
                    if election
                        .accepted_assignments()
                        .contains(&assignment.assignment_id)
                    {
                        continue;
                    }
                    let signer = self
                        .citizens
                        .get(&assignment.member)
                        .ok_or("selected citizen signing custody missing")?;
                    transactions.push(
                        chain.sign(
                            signer,
                            [SubmitParliamentLifecycleTransitionV1 {
                                governance_attempt_id: id,
                                transition:
                                    ParliamentLifecycleTransitionV1::RecordInvitationResponse(
                                        ParliamentRecordInvitationResponseV1 {
                                            election_attempt_id: election_id,
                                            body: required.body,
                                            decision: ParliamentInvitationDecisionV1::Accept,
                                        },
                                    ),
                            }
                            .into()],
                            chain.committed(chain.height()).block_time_ms() + 1,
                        ),
                    );
                }
            }
            let Some(body) = attempt.sealed_body_for_role(required.body) else {
                continue;
            };
            if required.body != ParliamentBody::PolicyJury
                && body.public_finding_opened_at_height().is_some()
                && body.result_root().is_none()
            {
                for assignment in body
                    .assignments()
                    .iter()
                    .take(parliament_quorum_seats_v1(body.instance().original_seats) as usize)
                {
                    if body
                        .public_finding_endorsements()
                        .contains_key(&assignment.assignment_id)
                    {
                        continue;
                    }
                    let signer = self
                        .citizens
                        .get(&assignment.member)
                        .ok_or("public finding signer missing")?;
                    // Deterministic engineering evidence is retained as exact reviewed bytes.
                    // It is not an injected certificate or a substitute for member signatures.
                    let evidence = norito::encode_canonical(&(
                        id,
                        body.instance().id,
                        "engineering runtime activation evidence",
                    ))
                    .map_err(error)?;
                    transactions.push(
                        chain.sign(
                            signer,
                            [SubmitParliamentLifecycleTransitionV1 {
                                governance_attempt_id: id,
                                transition: ParliamentLifecycleTransitionV1::EndorsePublicFinding(
                                    ParliamentEndorsePublicFindingV1 {
                                        body_instance_id: body.instance().id,
                                        result_root: hash(&evidence),
                                    },
                                ),
                            }
                            .into()],
                            chain.committed(chain.height()).block_time_ms() + 1,
                        ),
                    );
                }
            }
        }
        if !transactions.is_empty() {
            // The native source-input budget also includes due governance work. Admit
            // a bounded set of actual member signatures per carrier; the next turn
            // re-reads the committed attempt and authors the remaining responses.
            transactions.truncate(4);
            let results = chain.commit(transactions);
            if results.iter().any(|ok| !ok) {
                return Err(format!(
                    "native member action rejected at {}",
                    chain.height()
                ));
            }
            return Ok(true);
        }
        Ok(false)
    }

    fn ballot_work(
        &self,
        chain: &mut CertifiedTestChain,
        id: GovernanceAttemptId,
        attempt: &ParliamentAttemptStateV1,
        secrets: &mut BTreeMap<BallotAttemptId, Vec<TimedOvnRegistrationSecretV1>>,
        tle_signers: &[InMemoryTlePartialReleaseSignerV1],
    ) -> Result<bool, String> {
        let Some(body) = attempt.sealed_body_for_role(ParliamentBody::PolicyJury) else {
            return Ok(false);
        };
        let Some(ballot) = attempt.active_ballot_for_body(&body.instance().id) else {
            return Ok(false);
        };
        let ballot_id = ballot.attempt().id;
        let lifecycle = chain
            .state()
            .view()
            .world
            .timed_ovn_evidence()
            .get(&ballot_id)
            .cloned()
            .ok_or("native hidden ballot evidence missing")?;
        match lifecycle {
            TimedOvnLifecycleStateV1::Registered(_) if !secrets.contains_key(&ballot_id) => {
                let context = authorize_parliament_timed_ovn_casting_context_v1(
                    &chain.state().view(),
                    ballot_id,
                )
                .map_err(error)?;
                let crypto = context
                    .session()
                    .rebuild(context.tle_key_session())
                    .map_err(error)?;
                let mut rng = StdRng::from_seed(hash(ballot_id.as_bytes()));
                let mut registrations = Vec::new();
                for assignment in body.assignments() {
                    let participant =
                        parliament_ballot_participant_hash_v1(ballot_id, &assignment.member);
                    let (secret, registration) = TimedOvnRegistrationSecretV1::generate_with_rng(
                        &crypto,
                        participant,
                        &mut rng,
                    )
                    .map_err(error)?;
                    registrations.push((
                        participant,
                        assignment.member.clone(),
                        secret,
                        registration.to_bytes(),
                    ));
                }
                registrations.sort_by_key(|row| row.0);
                let mut txs = Vec::new();
                let mut retained = Vec::new();
                for (_, member, secret, registration_record) in registrations {
                    let signer = self
                        .citizens
                        .get(&member)
                        .ok_or("ballot registration signer missing")?;
                    txs.push(
                        chain.sign(
                            signer,
                            [SubmitParliamentLifecycleTransitionV1 {
                                governance_attempt_id: id,
                                transition:
                                    ParliamentLifecycleTransitionV1::RegisterBallotParticipant(
                                        ParliamentRegisterBallotParticipantV1 {
                                            ballot_attempt_id: ballot_id,
                                            registration_record,
                                        },
                                    ),
                            }
                            .into()],
                            chain.committed(chain.height()).block_time_ms() + 1,
                        ),
                    );
                    retained.push(secret);
                }
                // Each registration verifies an actual cryptographic proof. Two fit
                // the unchanged four-million block gas budget; three do not. Preserve
                // every original signature and submit the third in the next carrier.
                for batch in txs.chunks(2) {
                    self.before_ordinary_carrier(chain)?;
                    if chain.commit(batch.to_vec()).iter().any(|ok| !ok) {
                        let committed = chain.committed(chain.height());
                        let reasons = (0..batch.len())
                            .filter_map(|index| {
                                committed
                                    .block()
                                    .network_output_at(
                                        u32::try_from(index).expect("bounded registration batch"),
                                    )
                                    .map(|(_, output)| format!("{:?}", output.result.0))
                            })
                            .collect::<Vec<_>>();
                        return Err(format!(
                            "native member registration proof refused at {}: {reasons:?}",
                            chain.height()
                        ));
                    }
                }
                secrets.insert(ballot_id, retained);
                Ok(true)
            }
            TimedOvnLifecycleStateV1::SurvivorsFrozen(frozen) => {
                let context = authorize_parliament_timed_ovn_casting_context_v1(
                    &chain.state().view(),
                    ballot_id,
                )
                .map_err(error)?;
                let prepared = frozen.validate(context.tle_key_session()).map_err(error)?;
                let retained = secrets
                    .get(&ballot_id)
                    .ok_or("original private ballot custody missing")?;
                let mut rng =
                    StdRng::from_seed(hash(b"certified-parliament-runtime-affirmative-ballot"));
                let ballot_records = retained
                    .iter()
                    .map(|secret| {
                        secret
                            .cast_ballot_with_rng(
                                prepared.survivor_roster(),
                                TimedOvnChoiceV1::Aye,
                                &mut rng,
                            )
                            .map(|ballot| ballot.to_bytes())
                            .map_err(error)
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                self.transitions(
                    chain,
                    &self.manager,
                    id,
                    vec![ParliamentLifecycleTransitionV1::FreezeTimedOvnCorpus(
                        ParliamentFreezeTimedOvnCorpusV1 {
                            ballot_attempt_id: ballot_id,
                            ballot_records,
                        },
                    )],
                )?;
                Ok(true)
            }
            TimedOvnLifecycleStateV1::Sealed(_)
                if ballot.attempt().status
                    == iroha_data_model::governance::types::BallotAttemptStatusV1::Opening =>
            {
                let context = authorize_parliament_tle_release_v1(&chain.state().view(), ballot_id)
                    .map_err(error)?;
                let partials = tle_signers
                    .iter()
                    .map(|signer| signer.sign_partial_release(&context).map_err(error))
                    .collect::<Result<Vec<_>, _>>()?;
                let release = context
                    .session()
                    .combine_partial_releases(
                        context.identity(),
                        context.finalized_height(),
                        &partials,
                    )
                    .map_err(error)?;
                context
                    .session()
                    .verify_final_release(context.identity(), context.finalized_height(), &release)
                    .map_err(error)?;
                self.transitions(
                    chain,
                    &self.manager,
                    id,
                    vec![ParliamentLifecycleTransitionV1::FinalizeOpenedBallot(
                        ParliamentFinalizeOpenedBallotV1 {
                            ballot_attempt_id: ballot_id,
                            final_release: ParliamentTleFinalReleaseSignatureV1 {
                                key_session_id: release.key_session_id,
                                identity_digest: release.identity_digest,
                                signature: release.signature,
                            },
                        },
                    )],
                )?;
                secrets.remove(&ballot_id);
                Ok(true)
            }
            _ => Ok(false),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parliament_runtime_fixture_preserves_inputs_and_positive_bond_policy() {
        let mut config = TestChainConfig::new(crate::state::World::new(), 1_000);
        let original = config.genesis_parameters.clone();
        let sentinel = InstructionBox::from(iroha_data_model::isi::Log::new(
            iroha_logger::Level::INFO,
            "original fixture instruction".to_owned(),
        ));
        config.genesis_instructions.push(sentinel.clone());
        let fixture = ParliamentRuntimeFixture::configure(&mut config).unwrap();
        assert_eq!(config.genesis_instructions.first(), Some(&sentinel));
        assert_eq!(
            &config.genesis_parameters[..original.len()],
            original.as_slice()
        );
        assert_eq!(fixture.citizens.len(), usize::from(CITIZENS));
        assert!(!fixture.governance.citizenship_bond_amount.is_zero());
        assert!(config.clock_bootstrap_in_genesis);
        assert!(ParliamentRuntimeFixture::configure(&mut config).is_err());
    }

    #[test]
    fn parliament_runtime_fixture_genuinely_activates_header_clock() {
        let mut config = TestChainConfig::new(crate::state::World::new(), 1_000);
        let fixture = ParliamentRuntimeFixture::configure(&mut config).unwrap();
        let mut chain = CertifiedTestChain::start(config).unwrap();
        let baseline = chain
            .state()
            .view()
            .world
            .runtime_selection
            .get()
            .id()
            .unwrap();
        let activated = fixture
            .activate_release_module(&mut chain, crate::runtime::catalog::HEADER_CLOCK_MODULE)
            .unwrap();
        assert_eq!(activated.change_set.predecessor, baseline);
        assert!(activated.enacted_height < activated.activated_height);
        assert_eq!(chain.height(), activated.activated_height);
        let attempt =
            ParliamentRuntimeFixture::attempt(&chain, activated.governance_attempt_id).unwrap();
        assert_eq!(attempt.attempt().status, GovernanceAttemptStatusV1::Enacted);
        assert!(attempt.certificate().is_some());
    }
}
