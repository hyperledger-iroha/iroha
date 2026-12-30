#[test]
fn genesis_preexecution_preserves_selected_profile_across_threads() {
    use iroha_data_model::account::address::{ChainDiscriminantGuard, chain_discriminant};

    let _ambient = ChainDiscriminantGuard::enter(777);
    let network = build_with_isolated_permit(
        NetworkBuilder::new()
            .with_peers(4)
            .with_npos_consensus()
            .with_config_layer(|layer| {
                layer
                    .write("chain", "fc56984b-2be7-431d-840e-21514d1883f0")
                    .write("chain_discriminant", 369_i64);
            }),
    );
    assert_eq!(chain_discriminant(), 777, "builder leaked its profile");
    let genesis = network.genesis();
    assert_eq!(
        chain_discriminant(),
        777,
        "genesis getter leaked its profile"
    );
    let layers = network
        .config_layers()
        .map(Cow::into_owned)
        .collect::<Vec<_>>();
    let actual = resolve_final_actual_config(&network.peers[0], &layers);
    assert_eq!(*actual.common.chain_discriminant.value(), 369);
    let topology = network
        .peers
        .iter()
        .map(NetworkPeer::id)
        .collect::<Vec<_>>();
    let topology_entries = network.topology_entries.clone();
    let genesis_key_pair = network
        .genesis_key_pair
        .clone()
        .expect("generated genesis must retain its signing owner");
    let staking_policy = network
        .generated_staking_policy
        .clone()
        .expect("exact generated monetary recipe");
    let extra = network.genesis_isi.clone();
    let post_topology = network.genesis_post_topology_isi.clone();
    let chain = network.chain_id();
    let handshake = consensus_handshake_parameter(&network.consensus_profile);
    let expected_nexus = CryptoHash::prehashed(
        network
            .consensus_profile
            .params
            .sumeragi_context
            .nexus_amx_context_hash,
    );
    let expected_execution = CryptoHash::prehashed(
        network
            .consensus_profile
            .params
            .sumeragi_context
            .execution_policy_hash,
    );

    std::thread::spawn(move || {
        let _foreign = ChainDiscriminantGuard::enter(888);
        let genesis_account = AccountId::new(genesis_key_pair.public_key().clone());
        // Call the native executor directly. A validated Network cache cannot satisfy this
        // assertion or mask a missing execution profile after the builder has returned.
        let (executed, staged) = config::preexecute_genesis_with_runtime_config(
            &genesis,
            &genesis_account,
            &topology,
            &genesis_key_pair,
            crate::config::GenesisRuntimeConfig {
                pipeline_config: None,
                nexus_config: None,
                zk_config: None,
                runtime_config: Some(&actual),
            },
        )
        .expect("selected-profile signed genesis must execute on a foreign-profile thread");
        assert!(
            executed
                .output_results()
                .all(|result| result.as_ref().is_ok())
        );
        assert_eq!(staged.nexus_amx, expected_nexus);
        assert_eq!(staged.execution_policy, expected_execution);
        assert_eq!(chain_discriminant(), 888, "preexecution leaked its profile");

        // This independent generator constructs the permission JSON on this worker before
        // entering preexecution, so the generation boundary must also own its profile.
        let (generated, generated_staged, _) =
            config::genesis_with_keypair_and_post_topology_with_policies_and_staged_hash(
                extra,
                post_topology,
                topology.iter().cloned().collect(),
                topology_entries,
                genesis_key_pair.clone(),
                chain,
                crate::config::GenesisPolicyConfig {
                    genesis_crypto: config::test_network_crypto_admission_policy(),
                    staking_policy: staking_policy.clone(),
                    da_proof_policies: Some(iroha_core::da::proof_policy_bundle(
                        &actual.nexus.lane_config,
                    )),
                    pipeline_config: None,
                    nexus_config: Some(actual.nexus.clone()),
                    zk_config: Some(actual.zk.clone()),
                    runtime_config: Some(actual.clone()),
                    consensus_handshake_meta: Some(handshake),
                    consensus_mode_override: None,
                    confidential_policy_hash: Some(
                        iroha_core::state::default_genesis_confidential_policy_hash(),
                    ),
                    preview_cadence_ms: None,
                    creation_time_base_ms: None,
                },
            );
        assert!(
            generated
                .0
                .output_results()
                .all(|result| result.as_ref().is_ok())
        );
        assert_eq!(generated_staged.nexus_amx, expected_nexus);
        assert_eq!(generated_staged.execution_policy, expected_execution);
        assert_eq!(chain_discriminant(), 888, "generation leaked its profile");

        // Monetary accounts are typed identities in the original signed policy. A foreign
        // address literal must be rejected at that policy's JSON authoring boundary, before
        // it can become a signed parameter; there is no node-local staking account override.
        {
            let _selected = ChainDiscriminantGuard::enter(369);
            let original = norito::json::to_value(&staking_policy)
                .expect("serialize the exact original staking policy under its selected profile");
            let decoded: iroha_data_model::block::consensus::PublicLaneStakingPolicy =
                norito::json::from_value(original.clone())
                    .expect("the selected-profile original policy must decode");
            assert_eq!(decoded, staking_policy);
            let foreign_literal = staking_policy
                .stake_escrow_account_id
                .to_i105_for_discriminant(888)
                .expect("foreign escrow literal");
            let prefix_error =
                iroha_data_model::account::AccountId::parse_encoded(&foreign_literal)
                    .expect_err("the selected account parser rejects the foreign escrow prefix");
            assert!(matches!(
                prefix_error,
                iroha_data_model::account::AccountIdParseError::Address(
                    iroha_data_model::account::AccountAddressError::UnexpectedNetworkPrefix {
                        expected: 369,
                        found: 888,
                    }
                )
            ));
            let mut wrong = original.clone();
            let previous = wrong
                .as_object_mut()
                .expect("staking policy is an object")
                .insert(
                    "stake_escrow_account_id".into(),
                    norito::json::Value::String(foreign_literal.clone()),
                );
            assert_eq!(
                previous,
                original
                    .as_object()
                    .expect("original staking object")
                    .get("stake_escrow_account_id")
                    .cloned()
            );
            assert_ne!(
                wrong, original,
                "only the escrow address profile was changed"
            );
            assert_eq!(
                wrong.as_object().unwrap().get("stake_escrow_account_id"),
                Some(&norito::json::Value::String(foreign_literal))
            );
            let error = norito::json::from_value::<
                iroha_data_model::block::consensus::PublicLaneStakingPolicy,
            >(wrong)
            .expect_err("the original staking policy rejects a foreign account prefix");
            let diagnostic = error.to_string();
            assert!(
                diagnostic.contains("invalid I105 account identifier"),
                "{diagnostic}"
            );
            let retried: iroha_data_model::block::consensus::PublicLaneStakingPolicy =
                norito::json::from_value(original)
                    .expect("rejection must leave the original policy valid");
            assert_eq!(retried, staking_policy);
        }
        assert_eq!(
            chain_discriminant(),
            888,
            "policy authoring leaked its profile"
        );

        // Keep a real native preexecution failure on this foreign-profile worker. The
        // rejected proposal has an extra signature, while its original signed inputs,
        // header and monetary policy remain unchanged. This checks scoped-profile cleanup
        // on the actual validator's error path without reviving removed local settings.
        let proposal = GenesisBlock(
            genesis
                .0
                .canonical_resultless_proposal()
                .expect("valid original proposal"),
        );
        assert!(proposal.0.is_resultless_proposal());
        assert_eq!(proposal.0.header(), genesis.0.header());
        assert_eq!(proposal.0.hash(), genesis.0.hash());
        assert!(proposal.0.external_transactions().next().is_some());
        let proposal_wire = proposal.0.encode_wire().expect("original proposal wire");
        let mut invalid = proposal.clone();
        invalid
            .0
            .try_sign(genesis_key_pair.private_key(), 1)
            .expect("add the deliberately noncanonical second genesis signature");
        assert_eq!(invalid.0.signatures().count(), 2);
        assert_eq!(invalid.0.header(), proposal.0.header());
        assert_eq!(invalid.0.hash(), proposal.0.hash());
        let invalid_wire = invalid.0.encode_wire().expect("invalid fixture wire");
        let error = config::preexecute_genesis_with_runtime_config(
            &invalid,
            &genesis_account,
            &topology,
            &genesis_key_pair,
            crate::config::GenesisRuntimeConfig {
                runtime_config: Some(&actual),
                ..Default::default()
            },
        )
        .expect_err("native genesis validation must reject the extra signature");
        // Bootstrap authenticates this same signed source before the later ValidBlock
        // validator runs. Keep the actual typed refusal from that earlier native boundary.
        let native_error = error
            .downcast_ref::<iroha_core::sns::SnsError>()
            .unwrap_or_else(|| panic!("retain the native SNS bootstrap refusal: {error:?}"));
        assert!(
            matches!(
                native_error,
                iroha_core::sns::SnsError::BadRequest(reason)
                    if reason == "invalid SNS bootstrap genesis: genesis must carry exactly its index-zero authority signature"
            ),
            "the original extra signature must fail bootstrap authentication: {error:?}"
        );
        assert_eq!(invalid.0.encode_wire().unwrap(), invalid_wire);
        assert_eq!(proposal.0.encode_wire().unwrap(), proposal_wire);
        assert_eq!(
            chain_discriminant(),
            888,
            "failed execution leaked its profile"
        );

        let (retried, retried_staged) = config::preexecute_genesis_with_runtime_config(
            &proposal,
            &genesis_account,
            &topology,
            &genesis_key_pair,
            crate::config::GenesisRuntimeConfig {
                pipeline_config: None,
                nexus_config: None,
                zk_config: None,
                runtime_config: Some(&actual),
            },
        )
        .expect("the unchanged original proposal must still execute after native rejection");
        assert!(
            retried
                .output_results()
                .all(|result| result.as_ref().is_ok())
        );
        assert_eq!(retried_staged.nexus_amx, expected_nexus);
        assert_eq!(retried_staged.execution_policy, expected_execution);
        assert_eq!(proposal.0.encode_wire().unwrap(), proposal_wire);
        assert_eq!(chain_discriminant(), 888, "native retry leaked its profile");
    })
    .join()
    .expect("profile-aware native genesis worker must complete");
    assert_eq!(chain_discriminant(), 777, "worker changed caller profile");
}

fn assert_signed_generation_zero_is_the_voter_roster(network: &Network) {
    let epoch = iroha_data_model::sumeragi_finality::authenticated_genesis(&network.genesis().0)
        .map(|genesis| genesis.into_parts().0)
        .expect("genesis must commit a canonical native epoch");
    let mut expected = network
        .validators()
        .iter()
        .map(|peer| {
            assert!(
                get_nested_value(
                    &peer.base_config_table(),
                    &["sumeragi", "mint_finality_seed_fd"]
                )
                .is_none(),
                "no voter launches with a retired seed descriptor"
            );
            peer.id()
        })
        .collect::<Vec<_>>();
    expected.sort();
    assert_eq!(epoch.authorization.authority_generation, 0);
    assert_eq!(
        epoch.generation().validators,
        expected,
        "signed generation zero is exactly the ordered voter roster"
    );
    assert_eq!(
        epoch.authorization.authority_id,
        epoch.generation().generation_id().unwrap()
    );
}

#[test]
fn generated_genesis_generation_zero_is_the_signed_voter_roster() {
    let network =
        build_with_isolated_permit(NetworkBuilder::new().with_peers(4).with_npos_consensus());
    assert_signed_generation_zero_is_the_voter_roster(&network);
}

#[test]
fn permissioned_and_custom_npos_genesis_sign_their_voter_roster() {
    init_instruction_registry();
    let permissioned = build_with_isolated_permit(NetworkBuilder::new().with_peers(4));
    assert_signed_generation_zero_is_the_voter_roster(&permissioned);
    let custom_npos = build_with_isolated_permit(
        NetworkBuilder::new()
            .with_peers(4)
            .with_npos_consensus()
            .with_genesis_block(|topology, topology_entries| {
                unexecuted_genesis_factory_with_post_topology(
                    Vec::new(),
                    Vec::new(),
                    topology,
                    topology_entries,
                    config::default_test_network_staking_policy(),
                )
            }),
    );
    assert_signed_generation_zero_is_the_voter_roster(&custom_npos);
}
