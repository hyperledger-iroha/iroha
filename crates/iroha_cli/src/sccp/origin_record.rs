//! Original World authority used before creating an outbound transfer.

use super::*;
use iroha::data_model::sccp::{
    control::SccpControlRecordV1,
    governance::{SccpGovernanceBaseRevisionV1, SccpGovernanceSubjectV1},
    reconciliation::SccpReconciliationStateV1,
    registry::SccpRouteRevisionV1,
    risk::{SccpRiskV1, risk_key},
};
use iroha::data_model::{
    parameter::sccp_outbound_seats::{parameter_id, seats},
    sumeragi::epoch::ValidatorEpochContextV1,
};

impl AuthenticatedOrigin {
    /// Only authenticated omission permits treating an uninitialized risk row as empty.
    pub(crate) fn verify_risk(
        &self,
        network: SccpNetworkV1,
        revision: u32,
        risk: Option<SccpRiskV1>,
    ) -> Result<SccpRiskV1> {
        if let Some(row) = risk {
            self.world
                .verify_table_value("world.sccp_risk", &risk_key(network, revision), &row)?;
            Ok(row)
        } else {
            self.world.verify_sccp_risk_absent(network, revision)?;
            Ok(SccpRiskV1::default())
        }
    }

    /// A fresh initialization replaces the light client's trust root. A proof from a
    /// different governance revision can neither support release nor prevent reproof.
    pub(crate) fn verified_progress(
        &self,
        network: SccpNetworkV1,
        revision: u32,
        risk: Option<SccpRiskV1>,
        light_client: &iroha::data_model::sccp::light_client::SccpLightClientV1,
        revisions: &[SccpGovernanceBaseRevisionV1],
    ) -> Result<VerifiedProgress> {
        let risk = self.verify_risk(network, revision, risk)?;
        self.verify_light_client(network, light_client)?;
        ensure!(!light_client.is_frozen(), "rotation light client is frozen");
        let subject = SccpGovernanceSubjectV1::LightClient(network.source_chain());
        let mut matches = revisions.iter().filter(|row| row.subject == subject);
        let candidate = matches
            .next()
            .ok_or_else(|| eyre!("light-client revision is absent"))?;
        ensure!(
            candidate.revision > 0 && matches.next().is_none(),
            "zero or duplicate light-client revision"
        );
        self.world.verify_table_value(
            "world.sccp_governance_revisions",
            &subject,
            &candidate.revision,
        )?;
        Ok(VerifiedProgress {
            rotation: risk
                .proven_rotation
                .filter(|_| risk.rotation_client_revision == candidate.revision),
            frozen_void: risk.frozen_void_client_revision == candidate.revision,
        })
    }

    /// Check the exact reconciliation and pending refunds independently of discovery.
    pub(crate) fn verify_funding_window(
        &self,
        network: SccpNetworkV1,
        revision: u32,
        window: &SccpReconciliationStateV1,
        pending_refunds: Option<u128>,
    ) -> Result<u128> {
        let key = (network, revision);
        self.world
            .verify_table_value("world.sccp_reconciliations", &key, window)?;
        if let Some(amount) = pending_refunds {
            self.world
                .verify_table_value("world.sccp_pending_refund_amount", &key, &amount)?;
            Ok(amount)
        } else {
            self.world
                .verify_sccp_pending_refunds_absent(network, revision)?;
            Ok(0)
        }
    }

    /// Identify the independently verified native cut that authenticated receipt checkpoints.
    pub(crate) fn receipt_authority_evidence(
        &self,
    ) -> Result<iroha_sccp_wallet::journal::SccpEvidenceItemV1> {
        crate::sccp::flows::evidence(
            "taira.evm_receipt_authority",
            &norito::json!({
                "network": (hex::encode(self.network)),
                "instance": (hex::encode(self.instance)),
                "height": (self.world.height()),
                "context_id": (self.world.context_id().to_string()),
                "world_root": (self.world.world_root().to_string()),
                "schema_hash": (self.world.schema_hash().to_string()),
            }),
        )
    }

    /// Block time of the certified cut.
    pub(crate) fn cut_time_ms(&self) -> u64 {
        self.world.block_time_ms()
    }

    pub(crate) fn source_verification_time_ms(&self, wall_time_ms: u64) -> u64 {
        self.world.block_time_ms().max(wall_time_ms)
    }

    pub(crate) fn verify_light_client_set(
        &self,
        network: SccpNetworkV1,
        set: &iroha::data_model::sccp::light_client::SccpLcConsensusSetV1,
    ) -> Result<()> {
        let network = network.source_chain();
        self.world.verify_table_value(
            "world.sccp_light_client_sets",
            &(network, set.set_id),
            set,
        )?;
        Ok(())
    }

    pub(crate) fn verify_light_client(
        &self,
        network: SccpNetworkV1,
        client: &iroha::data_model::sccp::light_client::SccpLightClientV1,
    ) -> Result<()> {
        let network = network.source_chain();
        ensure!(
            client.params.network == network,
            "light client names a different network"
        );
        self.world
            .verify_table_value("world.sccp_light_clients", &network, client)
            .wrap_err(CutPassed)?;
        Ok(())
    }

    pub(crate) fn verify_light_client_checkpoint(
        &self,
        network: SccpNetworkV1,
        checkpoint: &iroha::data_model::sccp::light_client::SccpLcCheckpointV1,
    ) -> Result<()> {
        let network = network.source_chain();
        self.world.verify_table_value(
            "world.sccp_light_client_checkpoints",
            &(network, checkpoint.data.source_height),
            checkpoint,
        )?;
        Ok(())
    }

    pub(crate) fn verify_burn_light_client(
        &self,
        network: SccpNetworkV1,
        client: &iroha::data_model::sccp::light_client::SccpLightClientV1,
        newest_set: &iroha::data_model::sccp::light_client::SccpLcConsensusSetV1,
    ) -> Result<u64> {
        let network = network.source_chain();
        ensure!(
            client.params.network == network && client.head.latest_set_id == newest_set.set_id,
            "burn light client and signing set name different original identities"
        );
        self.world
            .verify_table_value("world.sccp_light_clients", &network, client)
            .wrap_err(CutPassed)?;
        self.world.verify_table_value(
            "world.sccp_light_client_sets",
            &(network, newest_set.set_id),
            newest_set,
        )?;
        Ok(self.world.block_time_ms())
    }

    pub(crate) fn record_margin(inclusion_ms: u64) -> Result<u64> {
        // CT4 bounds every committed current and future drift allowance, so the
        // record remains conservative even when a later block changes that cell.
        inclusion_ms
            .checked_add(iroha::data_model::sccp::params::SCCP_RECORD_DRIFT_MARGIN_MS_V1)
            .ok_or_else(|| eyre!("record inclusion margin overflows"))
    }

    /// Rebuild the registered TON address even after the original generation ceases to
    /// be slashable (§4.11). The exact revision is already authenticated by `verify_route`.
    /// Only its initial key bytes are needed here. Take them from the signed genesis or the
    /// authenticated native schedule at the pin's first height. Current destination keys
    /// never stand in for that committee. `parameters` reads the endpoint's complete
    /// `world.parameters`, which only voters without BLS keys of their own need.
    pub(crate) fn verify_registered_ton_minter(
        &self,
        network: SccpNetworkV1,
        revision: &SccpRouteRevisionV1,
        fetch: impl FnOnce(NonZeroU64) -> Result<SumeragiFinalityProof>,
        parameters: impl FnOnce() -> Result<Parameters>,
    ) -> Result<()> {
        use iroha::data_model::sccp::deployment::SccpDeploymentV1;
        use iroha_sccp::v1::ton_cell::{TonMinterInitV1, locked_code_refs, minter_account_id};

        let SccpDeploymentV1::Ton(deployment) = revision.deployment else {
            return Err(eyre!("expected a registered TON minter"));
        };
        let pin = revision.initial_committee;
        ensure!(
            pin.is_well_formed()
                && pin.start_height <= revision.registered_at_height
                && revision.registered_at_height <= self.height()
                && revision.destination_word == deployment.master_account
                && [
                    deployment.minter_code,
                    deployment.wallet_code,
                    deployment.bucket_code
                ] == locked_code_refs(),
            "registered TON pin, deployment or code differs"
        );
        let block;
        let epoch = if pin.start_height == 1 {
            ensure!(pin.generation == 1, "invalid genesis committee generation");
            self.verifier.initial_epoch()
        } else {
            let height =
                NonZeroU64::new(pin.start_height).ok_or_else(|| eyre!("zero pin height"))?;
            block = self.verify_retained_block(&fetch(height)?)?;
            ensure!(
                block.height() == pin.start_height,
                "wrong TON pin witness height"
            );
            &block.commitment().schedule.current
        };
        let keys = self.destination_keys(epoch, parameters)?;
        ensure!(
            iroha_sccp::v1::committee::successor_keys_match(&keys, &pin.committee_root),
            "TON pin root differs from its original native committee"
        );
        let init = TonMinterInitV1 {
            network,
            taira_network_id: self.network,
            consensus_instance: self.instance,
            route_revision: revision.revision,
            max_supply: revision.max_wrapped_supply,
            pin,
            keys,
            wallet_code: deployment.wallet_code,
            bucket_code: deployment.bucket_code,
        };
        ensure!(
            minter_account_id(&init, deployment.minter_code)? == deployment.master_account,
            "registered minter differs from its canonical StateInit"
        );
        Ok(())
    }

    /// The keys under which destinations know the voters of `epoch`, in ascending order
    /// (§4.2.2 G0).
    ///
    /// A voter with BLS is its own answer. A voter with ML-DSA-65 has the key that signed genesis
    /// binds to it in `sccp_outbound_seats_v1`. Nothing else writes that parameter, and genesis
    /// writes it once, so the value of this cut also holds for every earlier epoch. A voter that
    /// joined later has no key in it. Taira starts no generation with such a voter, and this
    /// refuses it.
    fn destination_keys(
        &self,
        epoch: &ValidatorEpochContextV1,
        parameters: impl FnOnce() -> Result<Parameters>,
    ) -> Result<Vec<[u8; 48]>> {
        let mut own = Vec::with_capacity(epoch.committee.len());
        for member in &epoch.committee {
            let (algorithm, key) = member.validator.public_key().try_to_bytes()?;
            if algorithm == iroha_crypto::Algorithm::BlsNormal {
                own.push(<[u8; 48]>::try_from(key)?);
            }
        }
        if own.len() == epoch.committee.len() {
            return Ok(own);
        }
        let parameters = parameters()?;
        self.world
            .verify_cell_value("world.parameters", &parameters)
            .wrap_err(CutPassed)?;
        let bound = parameters
            .custom()
            .get(parameter_id())
            .ok_or_else(|| eyre!("signed genesis binds no SCCP keys to its validators"))?;
        let bound = seats(bound)?;
        let mut keys = Vec::with_capacity(epoch.committee.len());
        for member in &epoch.committee {
            let seat = bound
                .iter()
                .find(|seat| seat.validator == member.validator)
                .ok_or_else(|| {
                    eyre!(
                        "signed genesis binds no SCCP key to the validator {}",
                        member.validator
                    )
                })?;
            keys.push(seat.key);
        }
        // The schedule orders voters by their own keys, destinations by these ones.
        keys.sort_unstable();
        Ok(keys)
    }

    pub(crate) fn record_interval(&self, from: u64, current: u64) -> Result<()> {
        selected_interval(Some(from), current, self.element_count).map(|_| ())
    }

    pub(crate) fn verify_record_control(
        &self,
        network: SccpNetworkV1,
        revision: &SccpRouteRevisionV1,
        nonce: u64,
        control: &SccpControlRecordV1,
    ) -> Result<()> {
        ensure!(
            nonce.checked_add(1) == Some(revision.next_control_nonce) && control.has_valid_shape(),
            "control is not the selected revision's latest control"
        );
        self.world.verify_table_value(
            "world.sccp_control_messages",
            &(network, revision.revision, nonce),
            control,
        )?;
        ensure!(
            control.parliament_paused == revision.destination_paused,
            "latest control disagrees with the original revision pause"
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha::data_model::{
        sccp::deployment::{SccpCommitteePinV1, SccpDeploymentV1, SccpEvmDeploymentV1},
        sumeragi_finality::{
            WorldStateElementKindV1, WorldStateSnapshotEntryV1, world_state_value_hash_v1,
        },
        testing::native_finality::NativeFinalityFixture,
    };

    #[test]
    fn only_the_current_unfrozen_light_client_can_authenticate_progress() {
        use iroha::data_model::sccp::light_client::{
            SccpLcFreezeReasonV1, SccpLcHeadV1, SccpLcParliamentFreezeV1, SccpLcPointV1,
            SccpLightClientParamsV1, SccpLightClientV1,
        };
        let network = SccpNetworkV1::EthereumMainnet;
        let subject = SccpGovernanceSubjectV1::LightClient(network);
        let mut client = SccpLightClientV1 {
            params: SccpLightClientParamsV1::defaults_for(network).unwrap(),
            head: SccpLcHeadV1 {
                latest_set_id: 9,
                latest_finalized: SccpLcPointV1 {
                    source_height: 10,
                    block_hash: [1; 32],
                    source_time_ms: 20,
                },
                last_progress_taira_ms: 21,
            },
            frozen: None,
            state_hash: [2; 32],
        };
        let risk = SccpRiskV1 {
            proven_rotation: Some(SccpCommitteePinV1 {
                generation: 2,
                committee_root: [9; 32],
                start_height: 7,
                until_ms: 9_000,
            }),
            rotation_client_revision: 2,
            frozen_void_client_revision: 2,
            ..SccpRiskV1::default()
        };
        let certify = |client: &SccpLightClientV1, revision: u64| {
            let entry = |field: &str, key, value| WorldStateSnapshotEntryV1 {
                field_id: field.into(),
                kind: WorldStateElementKindV1::Table,
                key_hash: Some(key),
                value_hash: value,
            };
            let snapshot = WorldStateSnapshotV1 {
                schema_hash: Hash::new(b"rotation authority"),
                entries: vec![
                    entry(
                        "world.sccp_governance_revisions",
                        world_state_value_hash_v1(&subject).unwrap(),
                        world_state_value_hash_v1(&revision).unwrap(),
                    ),
                    entry(
                        "world.sccp_light_clients",
                        world_state_value_hash_v1(&network).unwrap(),
                        world_state_value_hash_v1(client).unwrap(),
                    ),
                    entry(
                        "world.sccp_risk",
                        world_state_value_hash_v1(&risk_key(network, 3)).unwrap(),
                        world_state_value_hash_v1(&risk).unwrap(),
                    ),
                ],
            };
            let mut native = NativeFinalityFixture::new();
            let block = native.block_with_submitted_work(native.next_header());
            let proof = native.certify_with_world_root(block, snapshot.root().unwrap());
            let tip = native.verifier().verify_retained_decision(&proof).unwrap();
            AuthenticatedOrigin {
                network: [1; 32],
                instance: [2; 32],
                world: snapshot.authenticate(&tip).unwrap(),
                element_count: snapshot.entries.len(),
                verifier: native.verifier(),
                earlier: None,
            }
        };
        let current = SccpGovernanceBaseRevisionV1 {
            subject,
            revision: 2,
        };
        let next = SccpGovernanceBaseRevisionV1 {
            subject,
            revision: 3,
        };
        let original = certify(&client, 2);
        assert_eq!(
            original
                .verified_progress(network, 3, Some(risk), &client, &[current])
                .unwrap(),
            VerifiedProgress {
                rotation: risk.proven_rotation,
                frozen_void: true
            },
        );
        for rows in [
            vec![],
            vec![next],
            vec![current, current],
            vec![SccpGovernanceBaseRevisionV1 {
                subject,
                revision: 0,
            }],
        ] {
            assert!(
                original
                    .verified_progress(network, 3, Some(risk), &client, &rows)
                    .is_err()
            );
        }
        // An authentic reinitialization makes the old proof irrelevant, allowing reproof.
        assert_eq!(
            certify(&client, 3)
                .verified_progress(network, 3, Some(risk), &client, &[next])
                .unwrap(),
            VerifiedProgress::default(),
        );
        client.frozen = Some(SccpLcFreezeReasonV1::Parliament(SccpLcParliamentFreezeV1 {
            proposal_id: [9; 32],
        }));
        assert!(
            certify(&client, 2)
                .verified_progress(network, 3, Some(risk), &client, &[current])
                .is_err()
        );
    }

    #[test]
    fn recovery_preimages_cannot_hide_or_substitute_committed_obligations() {
        let network = SccpNetworkV1::EthereumMainnet;
        let key = (network, 3_u32);
        let risk = SccpRiskV1 {
            pending_inbound_amount: 9,
            rotation_client_revision: 2,
            proven_rotation: Some(SccpCommitteePinV1 {
                generation: 2,
                committee_root: [9; 32],
                start_height: 7,
                until_ms: 9_000,
            }),
            ..SccpRiskV1::default()
        };
        let window = SccpReconciliationStateV1 {
            opened_at_ms: 123,
            closes_at_ms: 456,
            forged_supply: 1,
            rho: None,
            settled_face: 0,
        };
        let entry = |field: &str, key, value| WorldStateSnapshotEntryV1 {
            field_id: field.into(),
            kind: WorldStateElementKindV1::Table,
            key_hash: Some(key),
            value_hash: value,
        };
        let hash = world_state_value_hash_v1(&key).unwrap();
        let snapshot = WorldStateSnapshotV1 {
            schema_hash: Hash::new(b"original SCCP accounting"),
            entries: vec![
                entry(
                    "world.sccp_pending_refund_amount",
                    hash,
                    world_state_value_hash_v1(&5_u128).unwrap(),
                ),
                entry(
                    "world.sccp_reconciliations",
                    hash,
                    world_state_value_hash_v1(&window).unwrap(),
                ),
                entry(
                    "world.sccp_risk",
                    world_state_value_hash_v1(&risk_key(network, 3)).unwrap(),
                    world_state_value_hash_v1(&risk).unwrap(),
                ),
            ],
        };
        let mut native = NativeFinalityFixture::new();
        let block = native.block_with_submitted_work(native.next_header());
        let proof = native.certify_with_world_root(block, snapshot.root().unwrap());
        let tip = native.verifier().verify_retained_decision(&proof).unwrap();
        let original = AuthenticatedOrigin {
            network: [1; 32],
            instance: [2; 32],
            world: snapshot.authenticate(&tip).unwrap(),
            element_count: snapshot.entries.len(),
            verifier: native.verifier(),
            earlier: None,
        };
        assert_eq!(original.verify_risk(network, 3, Some(risk)).unwrap(), risk);
        assert!(original.verify_risk(network, 3, None).is_err());
        assert_eq!(
            original.verify_risk(network, 4, None).unwrap(),
            SccpRiskV1::default()
        );
        let mut other = risk;
        other.proven_rotation.as_mut().unwrap().until_ms += 1;
        assert!(original.verify_risk(network, 3, Some(other)).is_err());
        assert_eq!(
            original
                .verify_funding_window(network, 3, &window, Some(5))
                .unwrap(),
            5
        );
        for altered in [None, Some(6)] {
            assert!(
                original
                    .verify_funding_window(network, 3, &window, altered)
                    .is_err()
            );
        }
        let changed = SccpReconciliationStateV1 {
            opened_at_ms: 124,
            ..window
        };
        assert!(
            original
                .verify_funding_window(network, 3, &changed, Some(5))
                .is_err()
        );
    }

    /// A certified prefix whose third block has a synthetic World after pruning: it holds the
    /// registered route and the parameters, but no generation row for an original committee.
    struct TonCut {
        original: AuthenticatedOrigin,
        route: SccpRouteV1,
        /// Certificates of the blocks 2 and 3.
        first: SumeragiFinalityProof,
        tip: SumeragiFinalityProof,
    }

    /// Register a minter for a pin at genesis and another one for a pin at block 2, both over
    /// `keys`.
    fn ton_cut(
        mut native: NativeFinalityFixture,
        keys: &[[u8; 48]],
        parameters: &Parameters,
    ) -> TonCut {
        use iroha::data_model::sccp::{
            deployment::SccpTonDeploymentV1, registry::SccpRouteActivationV1,
        };
        use iroha_sccp::v1::ton_cell::{TonMinterInitV1, locked_code_refs, minter_account_id};

        let first = native.certify(native.block_with_submitted_work(native.next_header()));
        let network = SccpNetworkV1::TonTestnet;
        let [minter_code, wallet_code, bucket_code] = locked_code_refs();
        let mut route = SccpRouteV1::empty(
            network,
            iroha::data_model::account::AccountId::new(first.committee[0].public_key.clone()),
        )
        .unwrap();
        for generation in [1, 2] {
            let pin = SccpCommitteePinV1 {
                generation,
                committee_root: committee_root(keys).unwrap(),
                start_height: generation,
                until_ms: 1_234_567,
            };
            let init = TonMinterInitV1 {
                network,
                taira_network_id: *native.network_id().as_bytes(),
                consensus_instance: native.verifier().instance().0,
                route_revision: u32::try_from(generation).unwrap(),
                max_supply: 500,
                pin,
                keys: keys.to_vec(),
                wallet_code,
                bucket_code,
            };
            let mut revision = SccpRouteRevisionV1::staged(
                init.route_revision,
                SccpDeploymentV1::Ton(SccpTonDeploymentV1 {
                    master_account: minter_account_id(&init, minter_code).unwrap(),
                    minter_code,
                    wallet_code,
                    bucket_code,
                }),
                pin,
                init.max_supply,
                2,
            );
            revision.activation = if generation == 1 {
                SccpRouteActivationV1::InboundOnly
            } else {
                SccpRouteActivationV1::Bidirectional
            };
            revision.ever_activated = true;
            route.revisions.insert(revision.revision, revision);
        }
        let snapshot = WorldStateSnapshotV1 {
            schema_hash: Hash::new(b"post-pruning TON deployment"),
            entries: vec![
                WorldStateSnapshotEntryV1 {
                    field_id: "world.parameters".into(),
                    kind: WorldStateElementKindV1::Cell,
                    key_hash: None,
                    value_hash: world_state_value_hash_v1(parameters).unwrap(),
                },
                WorldStateSnapshotEntryV1 {
                    field_id: "world.sccp_routes".into(),
                    kind: WorldStateElementKindV1::Table,
                    key_hash: Some(world_state_value_hash_v1(&network).unwrap()),
                    value_hash: world_state_value_hash_v1(&route).unwrap(),
                },
            ],
        };
        let block = native.block_with_submitted_work(native.next_header());
        let tip = native.certify_with_world_root(block, snapshot.root().unwrap());
        let original = test_cut(&native, &snapshot, &tip);
        original.verify_route(network, &route).unwrap();
        TonCut {
            original,
            route,
            first,
            tip,
        }
    }

    impl TonCut {
        /// Check the minter of the pin at genesis, and the one of the pin at block 2.
        fn check(&self, parameters: impl Fn() -> Result<Parameters>) -> [Result<()>; 2] {
            let network = SccpNetworkV1::TonTestnet;
            [
                self.original.verify_registered_ton_minter(
                    network,
                    &self.route.revisions[&1],
                    |_| panic!("genesis keys must come from the original signed epoch"),
                    &parameters,
                ),
                self.original.verify_registered_ton_minter(
                    network,
                    self.route.live_revision().unwrap(),
                    |height| {
                        assert_eq!(height.get(), 2);
                        Ok(self.first.clone())
                    },
                    &parameters,
                ),
            ]
        }

        /// Everything else than the registered original is refused.
        fn refuse_changes(&self, parameters: impl Fn() -> Result<Parameters>) {
            let network = SccpNetworkV1::TonTestnet;
            let revision = self.route.live_revision().unwrap();
            let mut foreign = self.first.clone();
            foreign.committee.swap(0, 1);
            for other in [&self.tip, &foreign] {
                assert!(
                    self.original
                        .verify_registered_ton_minter(
                            network,
                            revision,
                            |_| Ok(other.clone()),
                            &parameters,
                        )
                        .is_err()
                );
            }
            for field in 0..4 {
                let mut changed = *revision;
                match field {
                    0 => changed.initial_committee.committee_root[0] ^= 1,
                    1 => changed.initial_committee.until_ms += 1,
                    2 => changed.max_wrapped_supply += 1,
                    _ => changed.destination_word[0] ^= 1,
                }
                assert!(
                    self.original
                        .verify_registered_ton_minter(
                            network,
                            &changed,
                            |_| Ok(self.first.clone()),
                            &parameters,
                        )
                        .is_err()
                );
            }
        }
    }

    #[test]
    fn registered_ton_minter_survives_initial_generation_pruning() {
        let native = NativeFinalityFixture::start("sccp-ton-minter");
        let keys = native
            .genesis_proof()
            .committee
            .iter()
            .map(|member| <[u8; 48]>::try_from(member.public_key.to_bytes().1).unwrap())
            .collect::<Vec<_>>();
        let cut = ton_cut(native, &keys, &Parameters::default());
        let unread = || panic!("voters with BLS are their own keys");
        for checked in cut.check(unread) {
            checked.unwrap();
        }
        cut.refuse_changes(unread);
    }

    #[test]
    fn registered_ton_minter_has_the_keys_that_genesis_binds_to_ml_dsa_voters() {
        use iroha::data_model::parameter::sccp_outbound_seats::{
            SccpOutboundSeatV1, custom_parameter,
        };
        use iroha_crypto::{Algorithm, KeyPair};
        use iroha_model_base::peer::PeerId;

        let native = || NativeFinalityFixture::start_pq("sccp-ton-minter-ml-dsa");
        let voters = native()
            .genesis_proof()
            .committee
            .iter()
            .map(|member| PeerId::new(member.public_key.clone()))
            .collect::<Vec<_>>();
        // The last voter has the smallest key, so the two orders differ.
        let mut pairs = (1..=5_u8)
            .map(|seed| KeyPair::from_seed(vec![seed; 32], Algorithm::BlsNormal))
            .collect::<Vec<_>>();
        pairs.sort_by_key(|pair| std::cmp::Reverse(pair.public_key().to_bytes().1.to_vec()));
        let key = |pair: &KeyPair| <[u8; 48]>::try_from(pair.public_key().to_bytes().1).unwrap();
        let ascending = |pairs: &[KeyPair]| pairs.iter().rev().map(key).collect::<Vec<_>>();
        let bind = |voters: &[PeerId]| {
            let seats = voters
                .iter()
                .zip(&pairs)
                .map(|(voter, pair)| SccpOutboundSeatV1::new(voter.clone(), pair).unwrap())
                .collect();
            let mut parameters = Parameters::default();
            parameters.custom.insert(custom_parameter(seats).unwrap());
            parameters
        };
        let parameters = bind(&voters);
        let keys = ascending(&pairs[..4]);
        let cut = ton_cut(native(), &keys, &parameters);
        for checked in cut.check(|| Ok(parameters.clone())) {
            checked.unwrap();
        }
        cut.refuse_changes(|| Ok(parameters.clone()));
        let refused = |cut: &TonCut, parameters: &Parameters, why: &str| {
            for checked in cut.check(|| Ok(parameters.clone())) {
                let error = format!("{:#}", checked.unwrap_err());
                assert!(error.contains(why), "{error}");
            }
        };
        // An endpoint cannot name other keys than the cut.
        let mut exchanged = voters.clone();
        exchanged.swap(0, 1);
        for other in [bind(&exchanged), Parameters::default()] {
            refused(&cut, &other, "differs from the selected cut");
        }
        // A minter over another committee, and one over the keys with which the voters vote.
        let votes = voters
            .iter()
            .map(|voter| <[u8; 48]>::try_from(&voter.public_key().to_bytes().1[..48]).unwrap())
            .collect::<Vec<_>>();
        for other in [ascending(&pairs[1..]), votes] {
            let cut = ton_cut(native(), &other, &parameters);
            refused(&cut, &parameters, "TON pin root differs");
        }
        // A voter without a key, as one that joined after genesis, and a genesis without any.
        let mut later = voters;
        later[3] = PeerId::new(
            KeyPair::from_seed(vec![9; 32], Algorithm::MlDsa)
                .public_key()
                .clone(),
        );
        for (parameters, why) in [
            (bind(&later), "binds no SCCP key to the validator"),
            (
                Parameters::default(),
                "binds no SCCP keys to its validators",
            ),
        ] {
            refused(&ton_cut(native(), &keys, &parameters), &parameters, why);
        }
    }

    #[test]
    fn burn_guards_authenticate_exact_light_client_and_newest_set() {
        use iroha::data_model::sccp::light_client::{
            SccpLcConsensusSetV1, SccpLcHeadV1, SccpLcPointV1, SccpLightClientParamsV1,
            SccpLightClientV1,
        };
        let network = SccpNetworkV1::BscMainnet;
        let client = SccpLightClientV1 {
            params: SccpLightClientParamsV1::defaults_for(network).unwrap(),
            head: SccpLcHeadV1 {
                latest_set_id: 9,
                latest_finalized: SccpLcPointV1 {
                    source_height: 10,
                    block_hash: [1; 32],
                    source_time_ms: 20,
                },
                last_progress_taira_ms: 21,
            },
            frozen: None,
            state_hash: [2; 32],
        };
        let set = SccpLcConsensusSetV1 {
            set_id: 9,
            valid_from_source_height: 10,
            superseded_at_source_ms: None,
            set_bytes: vec![1, 2, 3],
        };
        let checkpoint = iroha::data_model::sccp::light_client::SccpLcCheckpointV1 {
            data: iroha::data_model::sccp::light_client::SccpLcCheckpointDataV1 {
                source_height: 10,
                block_hash: [3; 32],
                state_root: Some([4; 32]),
                receipts_or_tx_root: [5; 32],
                source_time_ms: 20,
            },
            recorded_at_taira_ms: 21,
            origin: iroha::data_model::sccp::light_client::SccpLcCheckpointOriginV1::Proof,
        };
        let mut snapshot = WorldStateSnapshotV1 {
            schema_hash: Hash::new(b"burn original sources"),
            entries: vec![
                WorldStateSnapshotEntryV1 {
                    field_id: "world.sccp_light_client_checkpoints".into(),
                    kind: WorldStateElementKindV1::Table,
                    key_hash: Some(
                        world_state_value_hash_v1(&(network, checkpoint.data.source_height))
                            .unwrap(),
                    ),
                    value_hash: world_state_value_hash_v1(&checkpoint).unwrap(),
                },
                WorldStateSnapshotEntryV1 {
                    field_id: "world.sccp_light_clients".into(),
                    kind: WorldStateElementKindV1::Table,
                    key_hash: Some(world_state_value_hash_v1(&network).unwrap()),
                    value_hash: world_state_value_hash_v1(&client).unwrap(),
                },
                WorldStateSnapshotEntryV1 {
                    field_id: "world.sccp_light_client_sets".into(),
                    kind: WorldStateElementKindV1::Table,
                    key_hash: Some(world_state_value_hash_v1(&(network, set.set_id)).unwrap()),
                    value_hash: world_state_value_hash_v1(&set).unwrap(),
                },
            ],
        };
        snapshot
            .entries
            .sort_by(|left, right| left.field_id.cmp(&right.field_id));
        let mut fixture = NativeFinalityFixture::new();
        let block = fixture.block_with_submitted_work(fixture.next_header());
        let proof = fixture.certify_with_world_root(block, snapshot.root().unwrap());
        let tip = fixture.verifier().verify_retained_decision(&proof).unwrap();
        let original = AuthenticatedOrigin {
            network: [1; 32],
            instance: [2; 32],
            world: snapshot.authenticate(&tip).unwrap(),
            element_count: 3,
            verifier: fixture.verifier(),
            earlier: None,
        };
        let authority = original.receipt_authority_evidence().unwrap();
        assert_eq!(authority.label, "taira.evm_receipt_authority");
        let authority: norito::json::Value = norito::json::from_slice(&authority.bytes).unwrap();
        assert_eq!(
            authority
                .get("network")
                .and_then(norito::json::Value::as_str),
            Some(hex::encode(original.network).as_str())
        );
        assert_eq!(
            authority
                .get("height")
                .and_then(norito::json::Value::as_u64),
            Some(original.world.height())
        );
        assert_eq!(
            authority
                .get("world_root")
                .and_then(norito::json::Value::as_str),
            Some(original.world.world_root().to_string().as_str())
        );
        original.verify_light_client(network, &client).unwrap();
        original.verify_light_client_set(network, &set).unwrap();
        let later_time = original.world.block_time_ms() + 1_000_000;
        assert_eq!(
            original.source_verification_time_ms(0),
            original.world.block_time_ms()
        );
        assert_eq!(original.source_verification_time_ms(later_time), later_time);
        original
            .verify_light_client_checkpoint(network, &checkpoint)
            .unwrap();
        for field in 0..3 {
            let mut changed = checkpoint;
            match field {
                0 => changed.data.source_height += 1,
                1 => changed.data.state_root = Some([99; 32]),
                _ => changed.recorded_at_taira_ms += 1,
            }
            assert!(
                original
                    .verify_light_client_checkpoint(network, &changed)
                    .is_err()
            );
        }
        assert!(
            original
                .verify_light_client_checkpoint(SccpNetworkV1::EthereumMainnet, &checkpoint)
                .is_err()
        );
        assert_eq!(
            original
                .verify_burn_light_client(network, &client, &set)
                .unwrap(),
            original.world.block_time_ms()
        );
        let mut changed = client;
        changed.head.latest_finalized.source_time_ms += 1;
        assert!(original.verify_light_client(network, &changed).is_err());
        assert!(
            original
                .verify_light_client(SccpNetworkV1::EthereumMainnet, &client)
                .is_err()
        );
        assert!(
            original
                .verify_burn_light_client(network, &changed, &set)
                .is_err()
        );
        let mut changed_set = set.clone();
        changed_set.set_bytes.push(4);
        assert!(
            original
                .verify_light_client_set(network, &changed_set)
                .is_err()
        );
        assert!(
            original
                .verify_burn_light_client(network, &client, &changed_set)
                .is_err()
        );
        changed_set = set.clone();
        changed_set.set_id += 1;
        assert!(
            original
                .verify_burn_light_client(network, &client, &changed_set)
                .is_err()
        );
        assert!(
            original
                .verify_burn_light_client(SccpNetworkV1::EthereumMainnet, &client, &set)
                .is_err()
        );
    }

    #[test]
    fn record_guards_bind_full_control_preimage_and_checked_clock_margin() {
        let network = SccpNetworkV1::EthereumMainnet;
        let mut revision = SccpRouteRevisionV1::staged(
            1,
            SccpDeploymentV1::Evm(SccpEvmDeploymentV1 {
                address: [1; 20],
                runtime_code_hash: [2; 32],
            }),
            SccpCommitteePinV1 {
                generation: 1,
                committee_root: [3; 32],
                start_height: 1,
                until_ms: 1000,
            },
            100,
            1,
        );
        revision.next_control_nonce = 3;
        let control = SccpControlRecordV1 {
            track: 2,
            parliament_paused: false,
            fast_pause_until_ms: 800,
            certificate_id: [1; 32],
            effect_hash: [2; 32],
            height: 2,
            commitment_index: 0,
            leaf: [3; 32],
        };
        let snapshot = WorldStateSnapshotV1 {
            schema_hash: Hash::new(b"control"),
            entries: vec![WorldStateSnapshotEntryV1 {
                field_id: "world.sccp_control_messages".into(),
                kind: WorldStateElementKindV1::Table,
                key_hash: Some(world_state_value_hash_v1(&(network, 1_u32, 2_u64)).unwrap()),
                value_hash: world_state_value_hash_v1(&control).unwrap(),
            }],
        };
        let mut fixture = NativeFinalityFixture::new();
        let block = fixture.block_with_submitted_work(fixture.next_header());
        let proof = fixture.certify_with_world_root(block, snapshot.root().unwrap());
        let tip = fixture.verifier().verify_retained_decision(&proof).unwrap();
        let original = AuthenticatedOrigin {
            network: [1; 32],
            instance: [2; 32],
            world: snapshot.authenticate(&tip).unwrap(),
            element_count: 3,
            verifier: fixture.verifier(),
            earlier: None,
        };
        assert_eq!(AuthenticatedOrigin::record_margin(60_000).unwrap(), 180_000);
        assert!(AuthenticatedOrigin::record_margin(u64::MAX).is_err());
        assert!(original.record_interval(1, 3).is_ok());
        assert!(original.record_interval(1, 4).is_err());
        original
            .verify_record_control(network, &revision, 2, &control)
            .unwrap();
        for changed in [
            SccpControlRecordV1 {
                fast_pause_until_ms: 799,
                ..control
            },
            SccpControlRecordV1 {
                parliament_paused: true,
                ..control
            },
            SccpControlRecordV1 {
                leaf: [9; 32],
                ..control
            },
        ] {
            assert!(
                original
                    .verify_record_control(network, &revision, 2, &changed)
                    .is_err()
            );
        }
        assert!(
            original
                .verify_record_control(network, &revision, 1, &control)
                .is_err()
        );
        assert!(
            original
                .verify_record_control(SccpNetworkV1::BscMainnet, &revision, 2, &control)
                .is_err()
        );
    }

    #[test]
    fn receipt_authority_authenticates_exact_light_client_and_checkpoint_rows() {
        use iroha::data_model::sccp::light_client::{
            SccpLcCheckpointDataV1, SccpLcCheckpointOriginV1, SccpLcCheckpointV1, SccpLcHeadV1,
            SccpLcPointV1, SccpLightClientParamsV1, SccpLightClientV1,
        };
        let network = SccpNetworkV1::EthereumMainnet;
        let client = SccpLightClientV1 {
            params: SccpLightClientParamsV1::defaults_for(network).unwrap(),
            head: SccpLcHeadV1 {
                latest_set_id: 9,
                latest_finalized: SccpLcPointV1 {
                    source_height: 10,
                    block_hash: [1; 32],
                    source_time_ms: 20,
                },
                last_progress_taira_ms: 21,
            },
            frozen: None,
            state_hash: [2; 32],
        };
        let checkpoint = SccpLcCheckpointV1 {
            data: SccpLcCheckpointDataV1 {
                source_height: 10,
                block_hash: [1; 32],
                state_root: Some([3; 32]),
                receipts_or_tx_root: [4; 32],
                source_time_ms: 20,
            },
            recorded_at_taira_ms: 21,
            origin: SccpLcCheckpointOriginV1::Advance,
        };
        let mut snapshot = WorldStateSnapshotV1 {
            schema_hash: Hash::new(b"receipt original sources"),
            entries: vec![
                WorldStateSnapshotEntryV1 {
                    field_id: "world.sccp_light_clients".into(),
                    kind: WorldStateElementKindV1::Table,
                    key_hash: Some(world_state_value_hash_v1(&network).unwrap()),
                    value_hash: world_state_value_hash_v1(&client).unwrap(),
                },
                WorldStateSnapshotEntryV1 {
                    field_id: "world.sccp_light_client_checkpoints".into(),
                    kind: WorldStateElementKindV1::Table,
                    key_hash: Some(
                        world_state_value_hash_v1(&(network, checkpoint.data.source_height))
                            .unwrap(),
                    ),
                    value_hash: world_state_value_hash_v1(&checkpoint).unwrap(),
                },
            ],
        };
        snapshot
            .entries
            .sort_by(|left, right| left.field_id.cmp(&right.field_id));
        let mut fixture = NativeFinalityFixture::new();
        let block = fixture.block_with_submitted_work(fixture.next_header());
        let proof = fixture.certify_with_world_root(block, snapshot.root().unwrap());
        let verifier = fixture.verifier();
        let tip = verifier.verify_retained_decision(&proof).unwrap();
        let original = AuthenticatedOrigin {
            network: *fixture.network_id().as_bytes(),
            instance: verifier.instance().0,
            world: snapshot.authenticate(&tip).unwrap(),
            element_count: 2,
            verifier,
            earlier: None,
        };
        original.verify_retained_block(&proof).unwrap();
        let evidence = original.receipt_authority_evidence().unwrap();
        assert_eq!(evidence.label, "taira.evm_receipt_authority");
        let metadata: norito::json::Value = norito::json::from_slice(&evidence.bytes).unwrap();
        assert_eq!(
            metadata,
            norito::json!({
                "network": (hex::encode(original.network)),
                "instance": (hex::encode(original.instance)),
                "height": (original.world.height()),
                "context_id": (original.world.context_id().to_string()),
                "world_root": (original.world.world_root().to_string()),
                "schema_hash": (original.world.schema_hash().to_string()),
            })
        );
        original.verify_light_client(network, &client).unwrap();
        original
            .verify_light_client_checkpoint(network, &checkpoint)
            .unwrap();
        let mut changed_client = client;
        changed_client.state_hash[0] ^= 1;
        assert!(
            original
                .verify_light_client(network, &changed_client)
                .is_err()
        );
        assert!(
            original
                .verify_light_client(SccpNetworkV1::BscMainnet, &client)
                .is_err()
        );
        assert!(
            original
                .verify_light_client_checkpoint(SccpNetworkV1::BscMainnet, &checkpoint)
                .is_err()
        );
        for changed in [
            SccpLcCheckpointV1 {
                data: SccpLcCheckpointDataV1 {
                    source_height: 11,
                    ..checkpoint.data
                },
                ..checkpoint
            },
            SccpLcCheckpointV1 {
                data: SccpLcCheckpointDataV1 {
                    block_hash: [5; 32],
                    ..checkpoint.data
                },
                ..checkpoint
            },
            SccpLcCheckpointV1 {
                data: SccpLcCheckpointDataV1 {
                    state_root: Some([6; 32]),
                    ..checkpoint.data
                },
                ..checkpoint
            },
            SccpLcCheckpointV1 {
                data: SccpLcCheckpointDataV1 {
                    receipts_or_tx_root: [7; 32],
                    ..checkpoint.data
                },
                ..checkpoint
            },
            SccpLcCheckpointV1 {
                data: SccpLcCheckpointDataV1 {
                    source_time_ms: 22,
                    ..checkpoint.data
                },
                ..checkpoint
            },
            SccpLcCheckpointV1 {
                recorded_at_taira_ms: 22,
                ..checkpoint
            },
            SccpLcCheckpointV1 {
                origin: SccpLcCheckpointOriginV1::Parliament,
                ..checkpoint
            },
        ] {
            assert!(
                original
                    .verify_light_client_checkpoint(network, &changed)
                    .is_err()
            );
        }
    }
}

#[cfg(test)]
#[path = "origin_record/receipt_adapter_tests.rs"]
mod receipt_adapter_tests;
